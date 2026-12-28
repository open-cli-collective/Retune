import { plural, t } from '@lingui/core/macro'
import { Trans, useLingui } from '@lingui/react/macro'
import { messageText } from './messages.ts'
import { useCallback, useEffect, useEffectEvent, useMemo, useRef, useState } from 'react'
import { flushSync } from 'react-dom'
import { appGateway } from './appGateway.ts'
import { diagnosticLevels, formatDiagnosticReport, reportWindow, type DiagnosticLevel, type DiagnosticReport } from './diagnostics.ts'
import type { AudioCacheUsage, LastFmImportState, LastFmState, MetadataValues, PlaybackAuthorizationPrompt, PlayThresholdPercent, PlaylistTrack, Settings, Theme, TrackInfo } from './types.ts'
import { clearedTrackRating, completePrefix, overlayEditTargets, prepareCompletion } from './ui.ts'
import { formatDate, formatList, formatMoment, formatNumber, formatPercent, formatTenths, perLanguage } from './formats.ts'
import { UNCATEGORIZED } from './labels.ts'
import { ModalDialog, RatingStars } from './viewShared.tsx'
import { libraryGateway } from './libraryGateway.ts'
import { spotifyGateway } from './spotifyGateway.ts'
import { languageFor, languageNames } from './language.ts'
import { openExternalDestination } from './ipc.ts'
import { lastfmGateway } from './lastfmGateway.ts'
import { RemovedTracksManager, SourcesList } from './trackDecisionDialogs.tsx'

const streamingQualities = perLanguage(() => [
  [t({ message: 'Normal', comment: 'Streaming quality' }), 96],
  [t({ message: 'High', comment: 'Streaming quality' }), 160],
  [t({ message: 'Very High', comment: 'Streaming quality' }), 320],
] as const)
const audioCacheSizes = [1, 2, 5, 10, 25]
const maxAudioCacheGb = 500
const bytesPerGb = 1024 ** 3
const playThresholds: PlayThresholdPercent[] = [50, 75, 90, 100]

export function AutocompleteInput({ suggestions, value, onValue, placeholder, disabled, ariaLabel, onBlur, onKeyDown }: {
  suggestions: string[]
  value: string
  onValue: (value: string) => void
  placeholder?: string
  disabled?: boolean
  ariaLabel?: string
  onBlur?: React.FocusEventHandler<HTMLInputElement>
  onKeyDown?: React.KeyboardEventHandler<HTMLInputElement>
}) {
  useEffect(() => prepareCompletion(suggestions), [suggestions])
  return <input aria-label={ariaLabel} disabled={disabled} value={value} placeholder={placeholder} onBlur={onBlur} onKeyDown={onKeyDown} onChange={(event) => {
    const input = event.target
    const typed = input.value
    const insertion = (event.nativeEvent as InputEvent).inputType === 'insertText' && input.selectionStart === typed.length
    const suggestion = insertion && completePrefix(suggestions, typed)
    if (suggestion) {
      input.value = suggestion
      input.setSelectionRange(typed.length, suggestion.length)
    }
    onValue(suggestion || typed)
  }} />
}

export function GetInfo({ track, onCancel, onSaved, onError }: { track: TrackInfo; onCancel: () => void; onSaved: () => void; onError: (error: string) => void }) {
  const { t } = useLingui()
  const [draft, setDraft] = useState({ name: track.name, artist: track.artist, album: track.album, genre: track.genre === UNCATEGORIZED ? '' : track.genre })
  const [suggestions, setSuggestions] = useState<MetadataValues>({ artists: [], albums: [], genres: [] })
  const [rating, setRating] = useState(track.rating)
  const [enabled, setEnabled] = useState(track.enabled)
  const [busy, setBusy] = useState(false)
  const [decisionError, setDecisionError] = useState('')
  const reportSuggestionsError = useEffectEvent(() => onError(t`Couldn’t load metadata suggestions. Existing values are unchanged. Try again.`))
  useEffect(() => {
    libraryGateway.metadataValues().then(setSuggestions).catch(() => reportSuggestionsError())
  }, [])
  const genres = useMemo(() => [...new Map([...suggestions.genres, ...(suggestions.sourceGenres?.[track.source] ?? [])].filter((genre) => genre && genre !== UNCATEGORIZED).map((genre) => [genre.toLowerCase(), genre] as const)).values()]
    .sort((left, right) => left.toLowerCase().localeCompare(right.toLowerCase())), [suggestions, track.source])
  const rate = (stars: number) => setRating((current) => current?.explicit && current.stars === stars
    ? track.inheritedRating === null ? null : { stars: track.inheritedRating, explicit: false }
    : { stars, explicit: true })
  const save = async () => {
    if (busy) return
    setBusy(true)
    try {
      const ratingChange = { stars: rating?.explicit ? rating.stars : null }
      const edit = Object.fromEntries(Object.entries(draft).filter(([, value]) => value.trim() !== ''))
      await libraryGateway.editTrack(track.id, { ...edit, ratingChange })
      onSaved()
    } catch {
      onError(t`Couldn’t confirm this save. Check the track before trying again.`)
    } finally {
      setBusy(false)
    }
  }
  const toggleEnabled = async (next: boolean) => {
    setBusy(true); setDecisionError('')
    try { await libraryGateway.setTrackEnabled(track.id, next); setEnabled(next) }
    catch { setDecisionError(t`Couldn’t update playback inclusion. Your library is unchanged. Try again.`) }
    finally { setBusy(false) }
  }
  const undoMerge = async () => {
    setBusy(true); setDecisionError('')
    try { await libraryGateway.undoMerge(track.id); onSaved() }
    catch { setDecisionError(t`Couldn’t undo this merge. Your library is unchanged. Try again.`); setBusy(false) }
  }
  const dirty = draft.name !== track.name || draft.artist !== track.artist || draft.album !== track.album || draft.genre !== (track.genre === UNCATEGORIZED ? '' : track.genre) || rating?.stars !== track.rating?.stars || rating?.explicit !== track.rating?.explicit
  const field = (key: keyof typeof draft) => ({
    value: draft[key],
    disabled: busy,
    onChange: (event: React.ChangeEvent<HTMLInputElement>) => setDraft({ ...draft, [key]: event.target.value }),
  })
  const { originalGenre } = track
  const unknown = t({ message: 'Unknown', comment: 'In place of a date' })
  const added = track.addedAt === null ? unknown : formatDate(track.addedAt)
  const lastPlayed = track.lastPlayedAt === null ? unknown : formatMoment(track.lastPlayedAt)
  const mergedCount = formatNumber(track.mergedSources.length)
  const lastMerged = track.latestMergeAt !== null && formatDate(track.latestMergeAt)
  return <ModalDialog className="get-info track-info-details" labelledBy="get-info-title" onCancel={busy ? undefined : onCancel} onSubmit={save}>
      <h2 id="get-info-title"><Trans>Get Info</Trans></h2>
      {track.localPath ? <label><Trans comment="Label of a path">File</Trans><input className="file-path" value={track.localPath} title={track.localPath} readOnly /></label> : <label><Trans>Spotify ID</Trans><input value={track.uri} readOnly /></label>}
      <label><Trans comment="The title of a track">Name</Trans><input {...field('name')} /></label>
      <label><Trans>Artist</Trans><AutocompleteInput disabled={busy} suggestions={suggestions.artists} value={draft.artist} onValue={(artist) => setDraft({ ...draft, artist })} /></label>
      <label><Trans>Album</Trans><AutocompleteInput disabled={busy} suggestions={suggestions.albums} value={draft.album} onValue={(album) => setDraft({ ...draft, album })} /></label>
      <label><Trans>Genre</Trans><AutocompleteInput disabled={busy} suggestions={genres} value={draft.genre} onValue={(genre) => setDraft({ ...draft, genre })} placeholder={track.genre === UNCATEGORIZED ? t`Uncategorized` : undefined} /></label>
      <div className="genre-hint"><Trans>normalize freely, e.g. “Operatic Rock” → “Rock”</Trans></div>
      <div className="info-rating"><span><Trans>Track Rating</Trans></span><RatingStars rating={rating?.stars ?? null} explicit={rating?.explicit} onRate={busy ? undefined : rate} /><button type="button" disabled={busy || !rating?.explicit} onClick={() => setRating(clearedTrackRating(track.inheritedRating))}><Trans>Clear rating</Trans></button></div>
      {track.originalGenre && draft.genre !== track.originalGenre && <div className="override-banner"><Trans>Spotify reports this as “{originalGenre}”. Your overlay wins in Retune.</Trans></div>}
      <section className="info-lineage"><h3><Trans>Library sources</Trans></h3><SourcesList sources={track.sources} />
        <div className="info-history"><Trans>Play history</Trans> · {plural(track.playCount, { one: '# play (including imported history)', other: '# plays (including imported history)' })}<br /><Trans>First added: {added}</Trans><br /><Trans>Last played: {lastPlayed}</Trans></div>
        <label className="info-enabled"><input type="checkbox" checked={enabled} disabled={busy} onChange={(event) => void toggleEnabled(event.target.checked)} /><Trans>Include in sequential playback</Trans></label>
        {track.mergedSources.length > 0 && <details><summary><Trans>Merged recordings ({mergedCount})</Trans></summary>{track.mergedSources.map((original) => <div className="decision-track" key={original.uri}><strong>{original.name}</strong><span>{original.artist} · {original.album} · {plural(original.playCount, { one: '# play before merge', other: '# plays before merge' })}</span><small>{original.uri}</small><SourcesList sources={original.sources} /></div>)}</details>}
        {lastMerged && <><p className="info-history"><Trans>Last merged {lastMerged}. Undo restores originals and keeps later saved edits and plays.</Trans></p><button type="button" disabled={busy || dirty} onClick={() => void undoMerge()}><Trans>Undo last merge</Trans></button>{dirty && <p className="info-history"><Trans>Save or revert your field edits before undoing the merge.</Trans></p>}</>}
        {decisionError && <p className="decision-error" role="alert">{decisionError}</p>}
      </section>
      <div className="modal-actions"><button type="button" disabled={busy} onClick={onCancel}><Trans>Cancel</Trans></button><button type="submit" className="primary" disabled={busy}>{busy ? t`Saving…` : t`Save Overlay`}</button></div>
  </ModalDialog>
}

export function MultipleItemInformation({ tracks, onCancel, onSaved, onError }: { tracks: PlaylistTrack[]; onCancel: () => void; onSaved: () => void; onError: (error: string) => void }) {
  const { t } = useLingui()
  type Field = 'artist' | 'album' | 'genre'
  const [draft, setDraft] = useState<Partial<Record<Field, string>>>({})
  const [suggestions, setSuggestions] = useState<MetadataValues>({ artists: [], albums: [], genres: [] })
  const [rating, setRating] = useState<number | null | undefined>(undefined)
  const [confirming, setConfirming] = useState(false)
  const [saving, setSaving] = useState(false)
  const reportSuggestionsError = useEffectEvent(() => onError(t`Couldn’t load metadata suggestions. Existing values are unchanged. Try again.`))
  useEffect(() => {
    libraryGateway.metadataValues().then(setSuggestions).catch(() => reportSuggestionsError())
  }, [])
  const placeholder = (key: Field) => tracks.every((track) => track[key] === tracks[0][key]) ? tracks[0][key] : t`Mixed`
  const { ids, missingUris } = overlayEditTargets(tracks)
  const save = async (addMissing: boolean) => {
    setSaving(true)
    let adding = addMissing
    try {
      const addedIds = addMissing ? await spotifyGateway.addTracks(missingUris) : []
      adding = false
      const targetIds = [...new Set([...ids, ...addedIds])]
      if (targetIds.length) await libraryGateway.editTracks(targetIds, { ...draft, ...(rating === undefined ? {} : { ratingChange: { stars: rating } }) })
      onSaved()
    } catch {
      onError(adding
        ? t`Couldn’t finish adding the selected tracks to Retune. Refresh your library and try again.`
        : t`Couldn’t confirm this save. Check the selected tracks before trying again.`)
    } finally {
      setSaving(false)
    }
  }
  const field = (key: Field, values: string[]) => ({
    suggestions: values,
    value: draft[key] ?? '',
    placeholder: placeholder(key),
    onValue: (value: string) => setDraft((current) => {
      const next = { ...current }
      if (value.trim()) next[key] = value
      else delete next[key]
      return next
    }),
  })
  if (confirming) return <ModalDialog key="confirm" className="get-info playlist-confirm" labelledBy="add-missing-tracks-title" onCancel={saving ? undefined : () => setConfirming(false)} onSubmit={saving ? undefined : () => save(true)}>
      <h2 id="add-missing-tracks-title"><Trans>Add missing tracks?</Trans></h2>
      <p>{plural(missingUris.length, {
        one: `# of the ${plural(tracks.length, { one: '# selected track is', other: '# selected tracks are' })} not in your Library. Add it before applying this overlay?`,
        other: `# of the ${plural(tracks.length, { one: '# selected track is', other: '# selected tracks are' })} not in your Library. Add them before applying this overlay?`,
      })}</p>
      <div className="modal-actions"><button type="button" disabled={saving} onClick={() => setConfirming(false)}><Trans>Cancel</Trans></button><button type="button" disabled={saving} onClick={() => void save(false)}><Trans>No</Trans></button><button type="submit" className="primary" autoFocus disabled={saving}>{saving ? t`Working…` : t`Yes`}</button></div>
  </ModalDialog>
  return <ModalDialog key="edit" className="get-info" labelledBy="multiple-item-information-title" onCancel={onCancel} onSubmit={() => missingUris.length ? setConfirming(true) : save(false)}>
      <h2 id="multiple-item-information-title">{plural(tracks.length, { one: 'Editing # item', other: 'Editing # items' })}</h2>
      <label><Trans>Artist</Trans><AutocompleteInput {...field('artist', suggestions.artists)} /></label>
      <label><Trans>Album</Trans><AutocompleteInput {...field('album', suggestions.albums)} /></label>
      <label><Trans>Genre</Trans><AutocompleteInput {...field('genre', suggestions.genres)} /></label>
      <div className="info-rating bulk-rating"><span><Trans>Rating</Trans></span><RatingStars rating={rating ?? null} explicit={rating !== undefined && rating !== null} onRate={setRating} /><button type="button" className={rating === undefined ? 'active' : ''} onClick={() => setRating(undefined)}><Trans>No Change</Trans></button><button type="button" className={rating === null ? 'active' : ''} onClick={() => setRating(null)}><Trans comment="Button: remove the rating">Clear</Trans></button></div>
      <div className="modal-actions"><button type="button" onClick={onCancel}><Trans>Cancel</Trans></button><button type="submit" className="primary" disabled={saving}><Trans>Save Overlay</Trans></button></div>
  </ModalDialog>
}

export function SetupLibrary({ settings, saving, connected, connectionHydrated, onCancel, onConnect, onSync }: {
  settings: Settings
  saving: boolean
  connected: boolean
  connectionHydrated: boolean
  onCancel: () => void
  onConnect: (clientId: string) => void
  onSync: (clientId: string) => void
}) {
  const { t } = useLingui()
  const [clientId, setClientId] = useState(settings.spotifyClientId)
  const [webApi, setWebApi] = useState(true)
  const trimmedClientId = clientId.trim()
  const canSync = Boolean(trimmedClientId && webApi && connected && !saving)
  return <ModalDialog className="get-info preferences setup-library" labelledBy="setup-library-title" onCancel={saving ? undefined : onCancel} onSubmit={canSync ? () => onSync(trimmedClientId) : undefined}>
      <h2 id="setup-library-title"><Trans>Set Up Your Library</Trans></h2>
      <div className="setup-content">
        <p><Trans>Retune reads your Spotify library through the Web API and builds a local overlay. Confirm three things, then sync.</Trans></p>
        <div className="setup-step"><span className="step-number">1</span><label><strong><Trans>Spotify app Client ID</Trans></strong><input value={clientId} disabled={saving} onChange={(event) => setClientId(event.target.value)} /><small><Trans>Create one at developer.spotify.com → Dashboard → your app.</Trans></small></label></div>
        <div className="setup-step"><span className="step-number">2</span><div><label className="setup-check"><input type="checkbox" checked={webApi} disabled={saving} onChange={(event) => setWebApi(event.target.checked)} /><strong><Trans>Web API enabled</Trans></strong></label><small><Trans>The app must have the Web API scope turned on in its dashboard settings.</Trans></small></div></div>
        <div className="setup-step"><span className="step-number">3</span><div><strong><Trans>Spotify connection</Trans></strong><div className={`setup-status ${connected ? 'connected' : ''}`}><span className="connection-dot" /><span>{!connectionHydrated ? t`Checking connection…` : connected ? t`Connected` : t`Not connected`}</span>{connected ? <span className="detected"><Trans>✓ auto-detected</Trans></span> : connectionHydrated ? <button type="button" disabled={saving} onClick={() => onConnect(trimmedClientId)}><Trans>Connect…</Trans></button> : null}</div></div></div>
      </div>
      <div className="modal-actions"><button type="button" disabled={saving} onClick={onCancel}><Trans>Cancel</Trans></button><button type="submit" className="primary" disabled={!canSync}><Trans comment="Button: start syncing">Sync</Trans></button></div>
  </ModalDialog>
}

export function PlaybackAuthorization({ prompt, onCancel, onAuthorize }: {
  prompt: PlaybackAuthorizationPrompt
  onCancel: () => void
  onAuthorize: () => void | Promise<void>
}) {
  const { t } = useLingui()
  const [authorizing, setAuthorizing] = useState(false)
  const [error, setError] = useState<string>()
  const authorize = async () => {
    setError(undefined)
    setAuthorizing(true)
    try {
      await onAuthorize()
    } catch {
      setError(t`Couldn’t authorize Spotify playback. Your library connection is unchanged. Try again.`)
    } finally {
      setAuthorizing(false)
    }
  }
  return <ModalDialog className="get-info playback-authorization" labelledBy="playback-authorization-title" onCancel={authorizing ? undefined : onCancel} onSubmit={authorizing ? undefined : authorize}>
    <h2 id="playback-authorization-title"><Trans>Authorize Spotify playback</Trans></h2>
    <p>{prompt.message}</p>
    <p><Trans>Your Spotify library access remains connected.</Trans></p>
    {error && <p className="dialog-error" role="alert">{error}</p>}
    <div className="modal-actions"><button type="button" disabled={authorizing} onClick={onCancel}><Trans>Cancel</Trans></button><button type="submit" className="primary" autoFocus disabled={authorizing}>{authorizing ? t`Opening Spotify…` : t`Open Spotify`}</button></div>
  </ModalDialog>
}

function BugPreferences() {
  const { t } = useLingui()
  const [report, setReport] = useState<DiagnosticReport>({ entries: [], emailAvailable: false })
  const [levels, setLevels] = useState<Set<DiagnosticLevel>>(() => new Set(diagnosticLevels))
  const [error, setError] = useState<string>()
  const [loadFailed, setLoadFailed] = useState(false)
  const [copied, setCopied] = useState(false)
  useEffect(() => {
    let active = true
    const refresh = () => appGateway.diagnostics()
      .then((next) => { if (active) { setReport(next); setLoadFailed(false) } })
      .catch(() => { if (active) setLoadFailed(true) })
    void refresh()
    const timer = window.setInterval(() => void refresh(), 3000)
    return () => { active = false; window.clearInterval(timer) }
  }, [])
  const counts = Object.fromEntries(diagnosticLevels.map((level) => [level, report.entries.filter((entry) => entry.level === level).length])) as Record<DiagnosticLevel, number>
  const visible = report.entries.filter((entry) => levels.has(entry.level))
  const reportEntries = reportWindow(report.entries)
  const body = formatDiagnosticReport(reportEntries)
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(body)
      setCopied(true)
      window.setTimeout(() => setCopied(false), 1600)
    } catch {
      setError(t`Couldn’t copy diagnostics. Try again.`)
    }
  }
  const email = async () => {
    try {
      await appGateway.emailDiagnostics(body)
    } catch {
      setError(t`Couldn’t email diagnostics. Copy Logs and share the report instead.`)
    }
  }
  const toggleLevel = (level: DiagnosticLevel) => setLevels((current) => {
    const next = new Set(current)
    if (next.has(level)) next.delete(level)
    else next.add(level)
    return next
  })
  const problemCount = counts.WARN + counts.ERROR
  return <>
    <section className="preference-group diagnostic-group">
      <h3><Trans comment="Heading: the diagnostic log">Log</Trans> <small>{plural(report.entries.length, { one: '# entry this session', other: '# entries this session' })} · {plural(counts.WARN, { one: '# warning', other: '# warnings' })} · {plural(counts.ERROR, { one: '# error', other: '# errors' })}</small></h3>
      <div className="preference-inset diagnostic-card">
        <div className="diagnostic-filters">
          {diagnosticLevels.map((level) => <label className="preference-choice" key={level}><input type="checkbox" checked={levels.has(level)} onChange={() => toggleLevel(level)} /><span>{level} <small>{formatNumber(counts[level])}</small></span></label>)}
          <button type="button" onClick={() => setLevels(new Set(['WARN', 'ERROR']))}><Trans>Problems only</Trans></button>
        </div>
        <div className="diagnostic-log" role="log" aria-label={t`Retune diagnostics`}>
          {visible.length ? visible.map((entry, index) => <div className={`diagnostic-entry ${entry.level.toLowerCase()}`} key={`${entry.date}-${entry.time}-${index}`}><span>{entry.date} {entry.time}</span><strong>{entry.level}</strong><span>{entry.target}</span><span>{entry.message}</span></div>) : <div className="diagnostic-empty"><Trans>No entries at these levels.</Trans></div>}
        </div>
      </div>
    </section>
    <section className="preference-group"><h3><Trans>Report a problem</Trans></h3><div className="preference-inset diagnostic-report">
      <div><strong>{problemCount ? plural(reportEntries.length, { one: 'Copies # entry — the session run-up through the last problem.', other: 'Copies # entries — the session run-up through the last problem.' }) : t`No warnings or errors this session.`}</strong><small><Trans>Filters change the view only. Reports always include the full diagnostic window.</Trans></small></div>
      <div className="diagnostic-actions"><button type="button" disabled={!body} onClick={() => void copy()}>{copied ? t`✓ Copied` : t`Copy Logs`}</button><button type="button" className="primary" disabled={!body || !report.emailAvailable} title={report.emailAvailable ? undefined : t`Email support is unavailable in this build.`} onClick={() => void email()}><Trans comment="Button: write an email">Email…</Trans></button></div>
      {loadFailed && <small className="error-text" role="alert"><Trans>Couldn’t load diagnostics. Try again.</Trans></small>}
      {error && <small className="error-text" role="alert">{error}</small>}
      {!report.emailAvailable && <small><Trans>Email support is unavailable in this build. Copy Logs and share the report instead.</Trans></small>}
    </div></section>
  </>
}

function PreferenceSection({ children }: { children: React.ReactNode }) {
  return <section className="preference-section">{children}</section>
}

/** `labelled` marks a line whose only control already carries this name. */
function PreferenceLine({ label, labelled = false, children }: { label: string; labelled?: boolean; children: React.ReactNode }) {
  return <div className="preference-line" {...(labelled ? {} : { role: 'group', 'aria-label': label })}>
    <span className="preference-label" aria-hidden="true">{label}:</span>
    <div className="preference-controls">{children}</div>
  </div>
}

type AudioCacheDraft = { custom: boolean; size: number; text: string }

function audioCacheGb({ custom, size, text }: AudioCacheDraft): number | undefined {
  const value = custom ? Number(text) : size
  return Number.isInteger(value) && value >= 1 && value <= maxAudioCacheGb ? value : undefined
}

/** Lives above the Audio tab, so a running clear survives switching tabs. */
function useAudioCacheUsage(bitrate: number) {
  const [usage, setUsage] = useState<AudioCacheUsage & { bitrate: number }>()
  const [clearing, setClearing] = useState<'all' | 'other'>()
  const [measureError, setMeasureError] = useState<string>()
  const [clearError, setClearError] = useState<string>()
  const latest = useRef(0)
  const isClearing = useRef(false)
  const measure = useCallback(async () => {
    if (isClearing.current) return
    const request = ++latest.current
    try {
      const next = await appGateway.audioCacheUsage(bitrate)
      if (request !== latest.current) return
      setUsage({ ...next, bitrate })
      setMeasureError(undefined)
    } catch {
      if (request !== latest.current) return
      // An old value could wrongly say “Empty” and disable clearing.
      setUsage(undefined)
      setMeasureError(t`Couldn’t measure the audio cache.`)
    }
  }, [bitrate])
  const latestMeasure = useRef(measure)
  useEffect(() => { latestMeasure.current = measure }, [measure])
  const clear = async (target: 'all' | 'other') => {
    // Drops the result of a measurement that is still running.
    latest.current++
    isClearing.current = true
    setClearing(target)
    setMeasureError(undefined)
    setClearError(undefined)
    try {
      setUsage({ ...await appGateway.clearAudioCache(bitrate, target === 'other'), bitrate })
    } catch {
      setClearError(t`Couldn’t clear the audio cache. Try again.`)
    } finally {
      isClearing.current = false
      setClearing(undefined)
      // The saved quality changed meanwhile, so the result is for the old one.
      if (latestMeasure.current !== measure) void latestMeasure.current()
    }
  }
  return { usage, clearing, error: clearError ?? measureError, measure, clear }
}

function AudioCachePreference({ inputRef, cache, limit, draft, onDraft, bitrate, savedBitrate, builtIn }: {
  inputRef: React.RefObject<HTMLInputElement | null>
  cache: ReturnType<typeof useAudioCacheUsage>
  /** The saved limit, which applies until OK. */
  limit: number
  draft: AudioCacheDraft
  onDraft: (draft: AudioCacheDraft) => void
  bitrate: number
  savedBitrate: number
  builtIn: boolean
}) {
  const { t } = useLingui()
  const { usage, clearing, error, measure, clear } = cache
  useEffect(() => { void measure() }, [measure])
  const size = audioCacheGb(draft)
  // Until OK, this would clear the files of the newly picked quality.
  const otherBytes = usage?.bitrate === savedBitrate && bitrate === savedBitrate ? usage.otherQualityBytes : 0
  const smallest = formatTenths(0.1)
  const tiny = (bytes: number) => bytes < bytesPerGb / 10
  const usageText = () => {
    if (!usage?.bytes) return t({ message: 'Empty', comment: 'The audio cache has no files' })
    const used = formatTenths(usage.bytes / bytesPerGb)
    const maximum = formatNumber(limit)
    return tiny(usage.bytes) ? t`less than ${smallest} of ${maximum} GB used` : t`${used} of ${maximum} GB used`
  }
  const otherText = () => {
    const other = formatTenths(otherBytes / bytesPerGb)
    return tiny(otherBytes) ? t`less than ${smallest} GB at other qualities` : t`${other} GB at other qualities`
  }
  const highest = formatNumber(maxAudioCacheGb)
  const hint = !builtIn ? t`Only used by built-in playback.`
    : size !== undefined && usage !== undefined && usage.bytes > size * bytesPerGb ? t`Least recently played tracks are removed when you click OK.`
      : size !== undefined && plural(Math.round(size * bytesPerGb / (bitrate * 125 * 3600)), { one: 'About # hour at this quality.', other: 'About # hours at this quality.' })
  return <PreferenceLine label={t`Audio cache`}>
    <div className={`preference-row audio-cache-sizes ${builtIn ? '' : 'dimmed'}`}>
      {audioCacheSizes.map((gb) => <label className="preference-choice" key={gb}><input type="radio" name="audio-cache" checked={!draft.custom && draft.size === gb} onChange={() => onDraft({ ...draft, custom: false, size: gb })} /><span><Trans>{gb} GB</Trans></span></label>)}
      <span className="audio-cache-other">
        <label className="preference-choice"><input type="radio" name="audio-cache" checked={draft.custom} onChange={() => onDraft({ ...draft, custom: true })} /><span><Trans comment="Another size, typed into the field after it">Other:</Trans></span></label>
        <input ref={inputRef} className="preference-text" inputMode="numeric" aria-label={t`Other audio cache size in GB`} aria-invalid={size === undefined} value={draft.text} onChange={(event) => onDraft({ ...draft, custom: true, text: event.target.value })} /> <Trans comment="Gigabytes, after the field for the size">GB</Trans>
      </span>
    </div>
    {size === undefined ? <small className="error-text" role="alert"><Trans>Enter a whole number from 1 to {highest}.</Trans></small> : <small>{hint}</small>}
    <div className="preference-row">
      {usage !== undefined && <span className="audio-cache-usage">{formatList([usageText(), ...(otherBytes > 0 ? [otherText()] : [])])}</span>}
    </div>
    <div className="preference-row">
      <button type="button" className="preference-pill" disabled={clearing !== undefined || otherBytes === 0} onClick={() => void clear('other')}>{clearing === 'other' ? t`Clearing…` : t`Clear other qualities`}</button>
      <button type="button" className="preference-pill" disabled={clearing !== undefined || usage?.bytes === 0} onClick={() => void clear('all')}>{clearing === 'all' ? t`Clearing…` : t`Clear all`}</button>
    </div>
    {error && <small className="error-text" role="alert">{error}</small>}
  </PreferenceLine>
}

/** Applies at once, in every window, so that a wrong choice can be read and undone. */
function LanguagePreference({ language, onChange }: { language: string | null; onChange: (language: string | null) => void }) {
  const { t } = useLingui()
  const label = t`Language`
  return <PreferenceLine label={label} labelled>
    <select className="preference-select" aria-label={label} value={(language && languageFor(language)) ?? ''} onChange={(event) => onChange(event.target.value || null)}>
      <option value="">{t`Same as the system`}</option>
      {languageNames.map(([tag, name]) => <option key={tag} value={tag} lang={tag}>{name}</option>)}
    </select>
  </PreferenceLine>
}

export function Preferences({ settings, saving = false, lastfm, lastfmImport, onZoom, onLanguage, onCancel, onLastfm, onImport, onSave, onLibraryChanged = () => {} }: {
  settings: Settings
  saving?: boolean
  lastfm: LastFmState
  lastfmImport: LastFmImportState
  onZoom: (zoom: number) => void
  onLanguage: (language: string | null) => void
  onCancel: () => void
  onLastfm: (state: LastFmState) => void
  onImport: () => void
  onLibraryChanged?: () => void
  onSave: (settings: Pick<Settings, 'theme' | 'browserVisible' | 'browserPanes' | 'autoAddSpotifyLibrary' | 'autoConnect' | 'spotifyClientId' | 'playbackBackend' | 'streamingBitrate' | 'normalizeVolume' | 'gapless' | 'audioCacheGb' | 'playThresholdPercent' | 'lastfmScrobbling' | 'ignoreLeadingThe'>) => void
}) {
  const { t } = useLingui()
  type PreferenceTab = 'appearance' | 'library' | 'audio' | 'bug'
  const [tab, setTab] = useState<PreferenceTab>('appearance')
  const [theme, setTheme] = useState(settings.theme)
  const [browserVisible, setBrowserVisible] = useState(settings.browserVisible)
  const [browserPanes, setBrowserPanes] = useState(settings.browserPanes)
  const [ignoreLeadingThe, setIgnoreLeadingThe] = useState(settings.ignoreLeadingThe)
  const [autoAdd, setAutoAdd] = useState(settings.autoAddSpotifyLibrary)
  const [autoConnect, setAutoConnect] = useState(settings.autoConnect)
  const [clientId, setClientId] = useState(settings.spotifyClientId)
  const [playbackBackend, setPlaybackBackend] = useState(settings.playbackBackend)
  const [streamingBitrate, setStreamingBitrate] = useState(settings.streamingBitrate)
  const [normalizeVolume, setNormalizeVolume] = useState(settings.normalizeVolume)
  const [gapless, setGapless] = useState(settings.gapless)
  const [audioCache, setAudioCache] = useState<AudioCacheDraft>(() => audioCacheSizes.includes(settings.audioCacheGb)
    ? { custom: false, size: settings.audioCacheGb, text: '50' }
    : { custom: true, size: 2, text: String(settings.audioCacheGb) })
  const cacheUsage = useAudioCacheUsage(settings.streamingBitrate)
  const cacheSizeInput = useRef<HTMLInputElement>(null)
  const [playThresholdPercent, setPlayThresholdPercent] = useState(settings.playThresholdPercent)
  const [lastfmScrobblingDraft, setLastfmScrobbling] = useState<boolean | null>(null)
  const lastfmScrobbling = lastfmScrobblingDraft ?? settings.lastfmScrobbling
  const [lastfmBusy, setLastfmBusy] = useState(false)
  const [lastfmError, setLastfmError] = useState<string>()
  const lastfmProblem = lastfm.problem && messageText(lastfm.problem)
  const [removedTracksOpen, setRemovedTracksOpen] = useState(false)
  const tabs: [PreferenceTab, string, string][] = [
    ['appearance', '◑', t`Appearance`],
    ['library', '♫', t`Library`],
    ['audio', '◉', t`Audio`],
    ['bug', '⚠', t({ message: 'Bug', comment: 'Tab with the log, to report a problem' })],
  ]
  const themeOptions: [Theme, string][] = [['system', t({ message: 'System', comment: 'Theme: the same as the system' })], ['light', t({ message: 'Light', comment: 'Theme' })], ['dark', t({ message: 'Dark', comment: 'Theme' })]]
  const save = () => {
    const cacheGb = audioCacheGb(audioCache)
    if (cacheGb === undefined) {
      // Mounts the field first, so that focusing it scrolls it into view.
      flushSync(() => setTab('audio'))
      cacheSizeInput.current?.focus()
      return
    }
    onSave({ theme, browserVisible, browserPanes, ignoreLeadingThe, autoAddSpotifyLibrary: autoAdd, autoConnect, spotifyClientId: clientId.trim(), playbackBackend, streamingBitrate, normalizeVolume, gapless, audioCacheGb: cacheGb, playThresholdPercent, lastfmScrobbling })
  }
  const lastfmAction = async (action: 'connect' | 'finish' | 'disconnect') => {
    setLastfmBusy(true)
    setLastfmError(undefined)
    try {
      const next = await {
        connect: lastfmGateway.connectAccount,
        finish: lastfmGateway.finishAccount,
        disconnect: lastfmGateway.disconnectAccount,
      }[action]()
      onLastfm(next)
      if (action === 'finish') {
        setLastfmScrobbling(true)
      }
    } catch {
      setLastfmError(action === 'connect' ? t`Couldn’t connect Last.fm. Your account connection is unchanged. Try again.`
        : action === 'finish' ? t`Couldn’t finish Last.fm. Your account connection is unchanged. Try again.`
        : t`Couldn’t disconnect Last.fm. Your account connection is unchanged. Try again.`)
    } finally {
      setLastfmBusy(false)
    }
  }
  const username = lastfm.username ?? 'Last.fm'
  const lastSynced = lastfmImport.lastSyncedAt && formatMoment(lastfmImport.lastSyncedAt)
  return <ModalDialog className="get-info preferences" labelledBy="preferences-title" onCancel={onCancel} onSubmit={save}>
      <h2 id="preferences-title"><Trans>Preferences</Trans></h2>
      <div className="preference-toolbar" role="tablist">
        {tabs.map(([value, glyph, label]) => <button type="button" key={value} id={`preferences-${value}-tab`} className={tab === value ? 'active' : ''} role="tab" aria-selected={tab === value} aria-controls={`preferences-${value}`} onClick={() => setTab(value)}><span aria-hidden="true">{glyph}</span>{label}</button>)}
      </div>
      <div className={`preference-content${tab === 'bug' ? ' preference-bug' : ''}`} id={`preferences-${tab}`} role="tabpanel" aria-labelledby={`preferences-${tab}-tab`}>
        {tab === 'appearance' && <>
          <PreferenceSection>
            <LanguagePreference language={settings.language} onChange={onLanguage} />
          </PreferenceSection>
          <PreferenceSection>
            <PreferenceLine label={t`Theme`}><div className="preference-row">
              {themeOptions.map(([value, label]) => <label className="preference-choice" key={value}><input type="radio" name="theme" value={value} checked={theme === value} onChange={() => setTheme(value)} /><span>{label}</span></label>)}
            </div></PreferenceLine>
          </PreferenceSection>
          <PreferenceSection>
            <PreferenceLine label={t`Text size`} labelled><div className="preference-row preference-size">
              <input className="preference-range" type="range" aria-label={t`Text size`} min="0.7" max="1.8" step="0.1" value={settings.zoom} onChange={(event) => onZoom(Number(event.target.value))} />
              <output>{formatPercent(settings.zoom)}</output><small>⌘+ · ⌘− · ⌘0</small>
            </div></PreferenceLine>
          </PreferenceSection>
          <PreferenceSection>
            <PreferenceLine label={t`Column browser`}>
              <div className="preference-row">{([[t`Show`, true], [t`Hide`, false]] as const).map(([label, visible]) => <label className="preference-choice" key={String(visible)}><input type="radio" name="browser-visible" checked={browserVisible === visible} onChange={() => setBrowserVisible(visible)} /><span>{label}</span></label>)}<small>⌘B</small></div>
              <div className={`preference-row browser-checks ${browserVisible ? '' : 'dimmed'}`}>{([['cat', t`Genre`], ['art', t`Artist`], ['alb', t`Album`]] as const).map(([pane, label]) => <label className="preference-choice" key={pane}><input type="checkbox" checked={browserPanes[pane]} onChange={() => setBrowserPanes({ ...browserPanes, [pane]: !browserPanes[pane] })} /><span>{label}</span></label>)}</div>
            </PreferenceLine>
          </PreferenceSection>
        </>}
        {tab === 'library' && (removedTracksOpen ? <RemovedTracksManager onBack={() => { setRemovedTracksOpen(false); setTab('library') }} onChanged={onLibraryChanged} /> : <>
          <PreferenceSection>
            <PreferenceLine label={t`Sorting`}>
              <label className="preference-choice"><input type="checkbox" checked={ignoreLeadingThe} onChange={(event) => setIgnoreLeadingThe(event.target.checked)} /><span><Trans>Ignore leading “The”</Trans><small><Trans>Sort The Beatles under B. Names and playlist order stay unchanged.</Trans></small></span></label>
            </PreferenceLine>
          </PreferenceSection>
          <PreferenceSection>
            <PreferenceLine label={t`Spotify client ID`} labelled>
              <input className="preference-text" aria-label={t`Spotify client ID`} value={clientId} onChange={(event) => setClientId(event.target.value)} placeholder={t`From developer.spotify.com`} />
              <small>{clientId.trim() && clientId.trim() !== settings.spotifyClientId ? t`OK opens Spotify in your browser, so you can sign in.` : t`From your Spotify Developer dashboard. Stored on this Mac only.`}</small>
            </PreferenceLine>
            <PreferenceLine label={t`Syncing`}>
              <label className="preference-choice"><input type="checkbox" checked={autoAdd} onChange={(event) => setAutoAdd(event.target.checked)} /><span><Trans>Automatically add my entire Spotify library</Trans></span></label>
              <label className="preference-choice"><input type="checkbox" checked={autoConnect} onChange={(event) => setAutoConnect(event.target.checked)} /><span><Trans>Connect to Spotify automatically at launch</Trans></span></label>
            </PreferenceLine>
          </PreferenceSection>
          <PreferenceSection>
            <PreferenceLine label="Last.fm">
              {!lastfm.available ? <p className="lastfm-unavailable">{lastfmProblem ?? t`Last.fm scrobbling is unavailable in this build.`}</p> : lastfm.connected ? <>
                <div className="preference-split">
                  <span className="lastfm-status-label"><span className="lastfm-status-dot connected" aria-hidden="true" /><Trans>Connected as <strong>{username}</strong></Trans></span>
                  <button type="button" className="preference-pill" onClick={() => void lastfmAction('disconnect')} disabled={lastfmBusy}><Trans>Disconnect</Trans></button>
                </div>
                <label className="preference-choice"><input type="checkbox" checked={lastfmScrobbling} onChange={(event) => setLastfmScrobbling(event.target.checked)} /><span><Trans>Scrobble tracks to Last.fm</Trans><small>
                  {(lastfmImport.syncProblem && messageText(lastfmImport.syncProblem)) ?? (lastfmImport.pendingReview ? plural(lastfmImport.pendingReview, { one: '# play needs review.', other: '# plays need review.' }) : lastSynced ? t`Last synced ${lastSynced}.` : t`Exact play reconciliation starts with the next sync.`)}
                </small></span></label>
              </> : <div className="preference-split">
                <span className="lastfm-status-label"><span className={`lastfm-status-dot${lastfm.pending ? ' pending' : ''}`} aria-hidden="true" />{lastfm.pending ? t`Authorization pending` : t`No Last.fm account`}</span>
                {lastfm.pending ? <button type="button" className="preference-pill primary" onClick={() => void lastfmAction('finish')} disabled={lastfmBusy}>{lastfmBusy ? t`Finishing…` : t`Finish…`}</button> : <button type="button" className="preference-pill primary" onClick={() => void lastfmAction('connect')} disabled={lastfmBusy}>{lastfmBusy ? t`Opening…` : t`Connect…`}</button>}
              </div>}
              {lastfmProblem && lastfm.available && <small className="error-text" role="alert">{lastfmProblem}</small>}
              {lastfmError && lastfmError !== lastfmProblem && <small className="error-text" role="alert">{lastfmError}</small>}
              <div className="preference-split">
                <button type="button" className="preference-pill" onClick={onImport}><Trans>Open Last.fm importer</Trans></button>
                <small className="lastfm-attribution"><Trans>Powered by <a href="https://www.last.fm/" onClick={(event) => { event.preventDefault(); void openExternalDestination({ kind: 'lastFm' }).catch(() => setLastfmError(t`Couldn’t open Last.fm. Try again.`)) }}>Last.fm</a>.</Trans></small>
              </div>
            </PreferenceLine>
          </PreferenceSection>
          <PreferenceSection>
            <PreferenceLine label={t`Removed tracks`}><div className="preference-split"><small><Trans>Recover tracks removed from Retune</Trans></small><button type="button" className="preference-pill" onClick={() => setRemovedTracksOpen(true)}><Trans>Manage…</Trans></button></div></PreferenceLine>
          </PreferenceSection>
        </>)}
        {tab === 'audio' && <>
          <PreferenceSection>
            <PreferenceLine label={t`Streaming quality`}><div className="preference-row">
              {streamingQualities().map(([label, bitrate]) => <label className="preference-choice" key={bitrate}><input type="radio" name="streaming-quality" aria-label={t`${label}, ${bitrate} kbps`} checked={streamingBitrate === bitrate} onChange={() => setStreamingBitrate(bitrate)} /><span>{label}</span></label>)}
              <small><Trans>{streamingBitrate} kbps</Trans></small>
            </div></PreferenceLine>
          </PreferenceSection>
          <PreferenceSection>
            <PreferenceLine label={t({ message: 'Play through', comment: 'Which player Retune uses: “Play through: Built-in (librespot)”' })}>
              <div className="preference-row">
                <label className="preference-choice"><input type="radio" name="playback-backend" checked={playbackBackend === 'local'} onChange={() => setPlaybackBackend('local')} /><span><Trans>Built-in (librespot)</Trans></span></label>
                <label className="preference-choice"><input type="radio" name="playback-backend" checked={playbackBackend === 'connect'} onChange={() => setPlaybackBackend('connect')} /><span><Trans>Spotify app (Connect)</Trans></span></label>
              </div>
              <small>{playbackBackend === 'local' ? t`Plays inside Retune. No Spotify window needed.` : t`Uses the running Spotify desktop app.`}</small>
              <label className="preference-choice"><input type="checkbox" checked={normalizeVolume} onChange={(event) => setNormalizeVolume(event.target.checked)} /><span><Trans>Normalize volume across tracks</Trans></span></label>
              <label className="preference-choice"><input type="checkbox" checked={gapless} onChange={(event) => setGapless(event.target.checked)} /><span><Trans>Gapless album playback</Trans></span></label>
            </PreferenceLine>
          </PreferenceSection>
          <PreferenceSection>
            <PreferenceLine label={t`Count as played`}><div className="preference-row">
              {playThresholds.map((percent) => <label className="preference-choice" key={percent}><input type="radio" name="play-threshold" checked={playThresholdPercent === percent} onChange={() => setPlayThresholdPercent(percent)} /><span>{percent === 100 ? t`When finished` : formatPercent(percent / 100)}</span></label>)}
            </div></PreferenceLine>
          </PreferenceSection>
          <PreferenceSection>
            <AudioCachePreference inputRef={cacheSizeInput} cache={cacheUsage} limit={settings.audioCacheGb} draft={audioCache} onDraft={setAudioCache} bitrate={streamingBitrate} savedBitrate={settings.streamingBitrate} builtIn={playbackBackend === 'local'} />
          </PreferenceSection>
        </>}
        {tab === 'bug' && <BugPreferences />}
      </div>
      <div className="modal-actions"><button type="button" disabled={saving} onClick={onCancel}><Trans>Cancel</Trans></button><button type="submit" disabled={saving} className="primary">{saving ? t`Saving…` : t`OK`}</button></div>
  </ModalDialog>
}
