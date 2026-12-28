import { useLingui } from '@lingui/react/macro'
import { useCallback, useEffect, useEffectEvent, useMemo, useRef, useState } from 'react'
import { flushSync } from 'react-dom'
import { appGateway } from './appGateway.ts'
import { diagnosticLevels, formatDiagnosticReport, reportWindow, type DiagnosticLevel, type DiagnosticReport } from './diagnostics.ts'
import type { AudioCacheUsage, LastFmImportState, LastFmState, MetadataValues, PlaybackAuthorizationPrompt, PlayThresholdPercent, PlaylistTrack, Settings, Theme, TrackInfo } from './types.ts'
import { clearedTrackRating, completePrefix, overlayEditTargets, prepareCompletion, UNCATEGORIZED } from './ui.ts'
import { ModalDialog, RatingStars } from './viewShared.tsx'
import { libraryGateway } from './libraryGateway.ts'
import { spotifyGateway } from './spotifyGateway.ts'
import { languageFor, languageNames } from './language.ts'
import { openExternalDestination } from './ipc.ts'
import { lastfmGateway } from './lastfmGateway.ts'
import { RemovedTracksManager, SourcesList } from './trackDecisionDialogs.tsx'

const streamingQualities = [
  ['Normal', 96],
  ['High', 160],
  ['Very High', 320],
] as const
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
  const [draft, setDraft] = useState({ name: track.name, artist: track.artist, album: track.album, genre: track.genre === UNCATEGORIZED ? '' : track.genre })
  const [suggestions, setSuggestions] = useState<MetadataValues>({ artists: [], albums: [], genres: [] })
  const [rating, setRating] = useState(track.rating)
  const [enabled, setEnabled] = useState(track.enabled)
  const [busy, setBusy] = useState(false)
  const [decisionError, setDecisionError] = useState('')
  const reportError = useEffectEvent(onError)
  useEffect(() => {
    libraryGateway.metadataValues().then(setSuggestions).catch(() => reportError('Couldn’t load metadata suggestions. Existing values are unchanged. Try again.'))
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
      onError('Couldn’t confirm this save. Check the track before trying again.')
    } finally {
      setBusy(false)
    }
  }
  const toggleEnabled = async (next: boolean) => {
    setBusy(true); setDecisionError('')
    try { await libraryGateway.setTrackEnabled(track.id, next); setEnabled(next) }
    catch { setDecisionError('Couldn’t update playback inclusion. Your library is unchanged. Try again.') }
    finally { setBusy(false) }
  }
  const undoMerge = async () => {
    setBusy(true); setDecisionError('')
    try { await libraryGateway.undoMerge(track.id); onSaved() }
    catch { setDecisionError('Couldn’t undo this merge. Your library is unchanged. Try again.'); setBusy(false) }
  }
  const dirty = draft.name !== track.name || draft.artist !== track.artist || draft.album !== track.album || draft.genre !== (track.genre === UNCATEGORIZED ? '' : track.genre) || rating?.stars !== track.rating?.stars || rating?.explicit !== track.rating?.explicit
  const field = (key: keyof typeof draft) => ({
    value: draft[key],
    disabled: busy,
    onChange: (event: React.ChangeEvent<HTMLInputElement>) => setDraft({ ...draft, [key]: event.target.value }),
  })
  return <ModalDialog className="get-info track-info-details" labelledBy="get-info-title" onCancel={busy ? undefined : onCancel} onSubmit={save}>
      <h2 id="get-info-title">Get Info</h2>
      {track.localPath ? <label>File<input className="file-path" value={track.localPath} title={track.localPath} readOnly /></label> : <label>Spotify ID<input value={track.uri} readOnly /></label>}
      <label>Name<input {...field('name')} /></label>
      <label>Artist<AutocompleteInput disabled={busy} suggestions={suggestions.artists} value={draft.artist} onValue={(artist) => setDraft({ ...draft, artist })} /></label>
      <label>Album<AutocompleteInput disabled={busy} suggestions={suggestions.albums} value={draft.album} onValue={(album) => setDraft({ ...draft, album })} /></label>
      <label>Genre<AutocompleteInput disabled={busy} suggestions={genres} value={draft.genre} onValue={(genre) => setDraft({ ...draft, genre })} placeholder={track.genre === UNCATEGORIZED ? 'Uncategorized' : undefined} /></label>
      <div className="genre-hint">normalize freely, e.g. “Operatic Rock” → “Rock”</div>
      <div className="info-rating"><span>Track Rating</span><RatingStars rating={rating?.stars ?? null} explicit={rating?.explicit} onRate={busy ? undefined : rate} /><button type="button" disabled={busy || !rating?.explicit} onClick={() => setRating(clearedTrackRating(track.inheritedRating))}>Clear rating</button></div>
      {track.originalGenre && draft.genre !== track.originalGenre && <div className="override-banner">Spotify reports this as “{track.originalGenre}”. Your overlay wins in Retune.</div>}
      <section className="info-lineage"><h3>Library sources</h3><SourcesList sources={track.sources} />
        <div className="info-history">Play history · {track.playCount.toLocaleString()} plays (including imported history)<br />First added: {track.addedAt === null ? 'Unknown' : new Date(track.addedAt * 1000).toLocaleDateString()}<br />Last played: {track.lastPlayedAt === null ? 'Unknown' : new Date(track.lastPlayedAt * 1000).toLocaleString()}</div>
        <label className="info-enabled"><input type="checkbox" checked={enabled} disabled={busy} onChange={(event) => void toggleEnabled(event.target.checked)} />Include in sequential playback</label>
        {track.mergedSources.length > 0 && <details><summary>Merged recordings ({track.mergedSources.length})</summary>{track.mergedSources.map((original) => <div className="decision-track" key={original.uri}><strong>{original.name}</strong><span>{original.artist} · {original.album} · {original.playCount.toLocaleString()} plays before merge</span><small>{original.uri}</small><SourcesList sources={original.sources} /></div>)}</details>}
        {track.latestMergeAt !== null && <><p className="info-history">Last merged {new Date(track.latestMergeAt * 1000).toLocaleDateString()}. Undo restores originals and keeps later saved edits and plays.</p><button type="button" disabled={busy || dirty} onClick={() => void undoMerge()}>Undo last merge</button>{dirty && <p className="info-history">Save or revert your field edits before undoing the merge.</p>}</>}
        {decisionError && <p className="decision-error" role="alert">{decisionError}</p>}
      </section>
      <div className="modal-actions"><button type="button" disabled={busy} onClick={onCancel}>Cancel</button><button type="submit" className="primary" disabled={busy}>{busy ? 'Saving…' : 'Save Overlay'}</button></div>
  </ModalDialog>
}

export function MultipleItemInformation({ tracks, onCancel, onSaved, onError }: { tracks: PlaylistTrack[]; onCancel: () => void; onSaved: () => void; onError: (error: string) => void }) {
  type Field = 'artist' | 'album' | 'genre'
  const [draft, setDraft] = useState<Partial<Record<Field, string>>>({})
  const [suggestions, setSuggestions] = useState<MetadataValues>({ artists: [], albums: [], genres: [] })
  const [rating, setRating] = useState<number | null | undefined>(undefined)
  const [confirming, setConfirming] = useState(false)
  const [saving, setSaving] = useState(false)
  const reportError = useEffectEvent(onError)
  useEffect(() => {
    libraryGateway.metadataValues().then(setSuggestions).catch(() => reportError('Couldn’t load metadata suggestions. Existing values are unchanged. Try again.'))
  }, [])
  const placeholder = (key: Field) => tracks.every((track) => track[key] === tracks[0][key]) ? tracks[0][key] : 'Mixed'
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
        ? 'Couldn’t finish adding the selected tracks to Retune. Refresh your library and try again.'
        : 'Couldn’t confirm this save. Check the selected tracks before trying again.')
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
      <h2 id="add-missing-tracks-title">Add missing tracks?</h2>
      <p>{missingUris.length} of the {tracks.length} selected {tracks.length === 1 ? 'track is' : 'tracks are'} not in your Library. Add {missingUris.length === 1 ? 'it' : 'them'} before applying this overlay?</p>
      <div className="modal-actions"><button type="button" disabled={saving} onClick={() => setConfirming(false)}>Cancel</button><button type="button" disabled={saving} onClick={() => void save(false)}>No</button><button type="submit" className="primary" autoFocus disabled={saving}>{saving ? 'Working…' : 'Yes'}</button></div>
  </ModalDialog>
  return <ModalDialog key="edit" className="get-info" labelledBy="multiple-item-information-title" onCancel={onCancel} onSubmit={() => missingUris.length ? setConfirming(true) : save(false)}>
      <h2 id="multiple-item-information-title">Editing {tracks.length} items</h2>
      <label>Artist<AutocompleteInput {...field('artist', suggestions.artists)} /></label>
      <label>Album<AutocompleteInput {...field('album', suggestions.albums)} /></label>
      <label>Genre<AutocompleteInput {...field('genre', suggestions.genres)} /></label>
      <div className="info-rating bulk-rating"><span>Rating</span><RatingStars rating={rating ?? null} explicit={rating !== undefined && rating !== null} onRate={setRating} /><button type="button" className={rating === undefined ? 'active' : ''} onClick={() => setRating(undefined)}>No Change</button><button type="button" className={rating === null ? 'active' : ''} onClick={() => setRating(null)}>Clear</button></div>
      <div className="modal-actions"><button type="button" onClick={onCancel}>Cancel</button><button type="submit" className="primary" disabled={saving}>Save Overlay</button></div>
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
  const [clientId, setClientId] = useState(settings.spotifyClientId)
  const [webApi, setWebApi] = useState(true)
  const trimmedClientId = clientId.trim()
  const canSync = Boolean(trimmedClientId && webApi && connected && !saving)
  return <ModalDialog className="get-info preferences setup-library" labelledBy="setup-library-title" onCancel={saving ? undefined : onCancel} onSubmit={canSync ? () => onSync(trimmedClientId) : undefined}>
      <h2 id="setup-library-title">Set Up Your Library</h2>
      <div className="setup-content">
        <p>Retune reads your Spotify library through the Web API and builds a local overlay. Confirm three things, then sync.</p>
        <div className="setup-step"><span className="step-number">1</span><label><strong>Spotify app Client ID</strong><input value={clientId} disabled={saving} onChange={(event) => setClientId(event.target.value)} /><small>Create one at developer.spotify.com → Dashboard → your app.</small></label></div>
        <div className="setup-step"><span className="step-number">2</span><div><label className="setup-check"><input type="checkbox" checked={webApi} disabled={saving} onChange={(event) => setWebApi(event.target.checked)} /><strong>Web API enabled</strong></label><small>The app must have the Web API scope turned on in its dashboard settings.</small></div></div>
        <div className="setup-step"><span className="step-number">3</span><div><strong>Spotify connection</strong><div className={`setup-status ${connected ? 'connected' : ''}`}><span className="connection-dot" /><span>{!connectionHydrated ? 'Checking connection…' : connected ? 'Connected' : 'Not connected'}</span>{connected ? <span className="detected">✓ auto-detected</span> : connectionHydrated ? <button type="button" disabled={saving} onClick={() => onConnect(trimmedClientId)}>Connect…</button> : null}</div></div></div>
      </div>
      <div className="modal-actions"><button type="button" disabled={saving} onClick={onCancel}>Cancel</button><button type="submit" className="primary" disabled={!canSync}>Sync</button></div>
  </ModalDialog>
}

export function PlaybackAuthorization({ prompt, onCancel, onAuthorize }: {
  prompt: PlaybackAuthorizationPrompt
  onCancel: () => void
  onAuthorize: () => void | Promise<void>
}) {
  const [authorizing, setAuthorizing] = useState(false)
  const [error, setError] = useState<string>()
  const authorize = async () => {
    setError(undefined)
    setAuthorizing(true)
    try {
      await onAuthorize()
    } catch {
      setError('Couldn’t authorize Spotify playback. Your library connection is unchanged. Try again.')
    } finally {
      setAuthorizing(false)
    }
  }
  return <ModalDialog className="get-info playback-authorization" labelledBy="playback-authorization-title" onCancel={authorizing ? undefined : onCancel} onSubmit={authorizing ? undefined : authorize}>
    <h2 id="playback-authorization-title">Authorize Spotify playback</h2>
    <p>{prompt.message}</p>
    <p>Your Spotify library access remains connected.</p>
    {error && <p className="dialog-error" role="alert">{error}</p>}
    <div className="modal-actions"><button type="button" disabled={authorizing} onClick={onCancel}>Cancel</button><button type="submit" className="primary" autoFocus disabled={authorizing}>{authorizing ? 'Opening Spotify…' : 'Open Spotify'}</button></div>
  </ModalDialog>
}

const counted = (count: number, one: string, many: string) => `${count} ${count === 1 ? one : many}`

function BugPreferences() {
  const [report, setReport] = useState<DiagnosticReport>({ entries: [], emailAvailable: false })
  const [levels, setLevels] = useState<Set<DiagnosticLevel>>(() => new Set(diagnosticLevels))
  const [error, setError] = useState<string>()
  const [loadError, setLoadError] = useState<string>()
  const [copied, setCopied] = useState(false)
  useEffect(() => {
    let active = true
    const refresh = () => appGateway.diagnostics()
      .then((next) => { if (active) { setReport(next); setLoadError(undefined) } })
      .catch(() => { if (active) setLoadError('Couldn’t load diagnostics. Try again.') })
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
      setError('Couldn’t copy diagnostics. Try again.')
    }
  }
  const email = async () => {
    try {
      await appGateway.emailDiagnostics(body)
    } catch {
      setError('Couldn’t email diagnostics. Copy Logs and share the report instead.')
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
      <h3>Log <small>{counted(report.entries.length, 'entry', 'entries')} this session · {counted(counts.WARN, 'warning', 'warnings')} · {counted(counts.ERROR, 'error', 'errors')}</small></h3>
      <div className="preference-inset diagnostic-card">
        <div className="diagnostic-filters">
          {diagnosticLevels.map((level) => <label className="preference-choice" key={level}><input type="checkbox" checked={levels.has(level)} onChange={() => toggleLevel(level)} /><span>{level} <small>{counts[level]}</small></span></label>)}
          <button type="button" onClick={() => setLevels(new Set(['WARN', 'ERROR']))}>Problems only</button>
        </div>
        <div className="diagnostic-log" role="log" aria-label="Retune diagnostics">
          {visible.length ? visible.map((entry, index) => <div className={`diagnostic-entry ${entry.level.toLowerCase()}`} key={`${entry.date}-${entry.time}-${index}`}><span>{entry.date} {entry.time}</span><strong>{entry.level}</strong><span>{entry.target}</span><span>{entry.message}</span></div>) : <div className="diagnostic-empty">No entries at these levels.</div>}
        </div>
      </div>
    </section>
    <section className="preference-group"><h3>Report a problem</h3><div className="preference-inset diagnostic-report">
      <div><strong>{problemCount ? `Copies ${counted(reportEntries.length, 'entry', 'entries')} — the session run-up through the last problem.` : 'No warnings or errors this session.'}</strong><small>Filters change the view only. Reports always include the full diagnostic window.</small></div>
      <div className="diagnostic-actions"><button type="button" disabled={!body} onClick={() => void copy()}>{copied ? '✓ Copied' : 'Copy Logs'}</button><button type="button" className="primary" disabled={!body || !report.emailAvailable} title={report.emailAvailable ? undefined : 'Email support is unavailable in this build.'} onClick={() => void email()}>Email…</button></div>
      {loadError && <small className="error-text" role="alert">{loadError}</small>}
      {error && <small className="error-text" role="alert">{error}</small>}
      {!report.emailAvailable && <small>Email support is unavailable in this build. Copy Logs and share the report instead.</small>}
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
      setMeasureError('Couldn’t measure the audio cache.')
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
      setClearError('Couldn’t clear the audio cache. Try again.')
    } finally {
      isClearing.current = false
      setClearing(undefined)
      // The saved quality changed meanwhile, so the result is for the old one.
      if (latestMeasure.current !== measure) void latestMeasure.current()
    }
  }
  return { usage, clearing, error: clearError ?? measureError, measure, clear }
}

function formatCacheGb(bytes: number) {
  return bytes < bytesPerGb / 10 ? 'less than 0.1' : (bytes / bytesPerGb).toFixed(1)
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
  const { usage, clearing, error, measure, clear } = cache
  useEffect(() => { void measure() }, [measure])
  const size = audioCacheGb(draft)
  // Until OK, this would clear the files of the newly picked quality.
  const otherBytes = usage?.bitrate === savedBitrate && bitrate === savedBitrate ? usage.otherQualityBytes : 0
  const hint = !builtIn ? 'Only used by built-in playback.'
    : size !== undefined && usage !== undefined && usage.bytes > size * bytesPerGb ? 'Least recently played tracks are removed when you click OK.'
      : size !== undefined && `About ${Math.round(size * bytesPerGb / (bitrate * 125 * 3600)).toLocaleString()} hours at this quality.`
  return <PreferenceLine label="Audio cache">
    <div className={`preference-row audio-cache-sizes ${builtIn ? '' : 'dimmed'}`}>
      {audioCacheSizes.map((gb) => <label className="preference-choice" key={gb}><input type="radio" name="audio-cache" checked={!draft.custom && draft.size === gb} onChange={() => onDraft({ ...draft, custom: false, size: gb })} /><span>{gb} GB</span></label>)}
      <span className="audio-cache-other">
        <label className="preference-choice"><input type="radio" name="audio-cache" checked={draft.custom} onChange={() => onDraft({ ...draft, custom: true })} /><span>Other:</span></label>
        <input ref={inputRef} className="preference-text" inputMode="numeric" aria-label="Other audio cache size in GB" aria-invalid={size === undefined} value={draft.text} onChange={(event) => onDraft({ ...draft, custom: true, text: event.target.value })} /> GB
      </span>
    </div>
    {size === undefined ? <small className="error-text" role="alert">Enter a whole number from 1 to {maxAudioCacheGb}.</small> : <small>{hint}</small>}
    <div className="preference-row">
      {usage !== undefined && <span className="audio-cache-usage">{usage.bytes === 0 ? 'Empty' : `${formatCacheGb(usage.bytes)} of ${limit} GB used`}{otherBytes > 0 && `, ${formatCacheGb(otherBytes)} GB at other qualities`}</span>}
    </div>
    <div className="preference-row">
      <button type="button" className="preference-pill" disabled={clearing !== undefined || otherBytes === 0} onClick={() => void clear('other')}>{clearing === 'other' ? 'Clearing…' : 'Clear other qualities'}</button>
      <button type="button" className="preference-pill" disabled={clearing !== undefined || usage?.bytes === 0} onClick={() => void clear('all')}>{clearing === 'all' ? 'Clearing…' : 'Clear all'}</button>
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
  const [removedTracksOpen, setRemovedTracksOpen] = useState(false)
  const tabs: [PreferenceTab, string, string][] = [
    ['appearance', '◑', 'Appearance'],
    ['library', '♫', 'Library'],
    ['audio', '◉', 'Audio'],
    ['bug', '⚠', 'Bug'],
  ]
  const themeOptions: [Theme, string][] = [['system', 'System'], ['light', 'Light'], ['dark', 'Dark']]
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
      setLastfmError(`Couldn’t ${action} Last.fm. Your account connection is unchanged. Try again.`)
    } finally {
      setLastfmBusy(false)
    }
  }
  return <ModalDialog className="get-info preferences" labelledBy="preferences-title" onCancel={onCancel} onSubmit={save}>
      <h2 id="preferences-title">Preferences</h2>
      <div className="preference-toolbar" role="tablist">
        {tabs.map(([value, glyph, label]) => <button type="button" key={value} id={`preferences-${value}-tab`} className={tab === value ? 'active' : ''} role="tab" aria-selected={tab === value} aria-controls={`preferences-${value}`} onClick={() => setTab(value)}><span aria-hidden="true">{glyph}</span>{label}</button>)}
      </div>
      <div className={`preference-content${tab === 'bug' ? ' preference-bug' : ''}`} id={`preferences-${tab}`} role="tabpanel" aria-labelledby={`preferences-${tab}-tab`}>
        {tab === 'appearance' && <>
          <PreferenceSection>
            <LanguagePreference language={settings.language} onChange={onLanguage} />
          </PreferenceSection>
          <PreferenceSection>
            <PreferenceLine label="Theme"><div className="preference-row">
              {themeOptions.map(([value, label]) => <label className="preference-choice" key={value}><input type="radio" name="theme" value={value} checked={theme === value} onChange={() => setTheme(value)} /><span>{label}</span></label>)}
            </div></PreferenceLine>
          </PreferenceSection>
          <PreferenceSection>
            <PreferenceLine label="Text size" labelled><div className="preference-row preference-size">
              <input className="preference-range" type="range" aria-label="Text size" min="0.7" max="1.8" step="0.1" value={settings.zoom} onChange={(event) => onZoom(Number(event.target.value))} />
              <output>{Math.round(settings.zoom * 100)}%</output><small>⌘+ · ⌘− · ⌘0</small>
            </div></PreferenceLine>
          </PreferenceSection>
          <PreferenceSection>
            <PreferenceLine label="Column browser">
              <div className="preference-row">{([['Show', true], ['Hide', false]] as const).map(([label, visible]) => <label className="preference-choice" key={label}><input type="radio" name="browser-visible" checked={browserVisible === visible} onChange={() => setBrowserVisible(visible)} /><span>{label}</span></label>)}<small>⌘B</small></div>
              <div className={`preference-row browser-checks ${browserVisible ? '' : 'dimmed'}`}>{([['cat', 'Genre'], ['art', 'Artist'], ['alb', 'Album']] as const).map(([pane, label]) => <label className="preference-choice" key={pane}><input type="checkbox" checked={browserPanes[pane]} onChange={() => setBrowserPanes({ ...browserPanes, [pane]: !browserPanes[pane] })} /><span>{label}</span></label>)}</div>
            </PreferenceLine>
          </PreferenceSection>
        </>}
        {tab === 'library' && (removedTracksOpen ? <RemovedTracksManager onBack={() => { setRemovedTracksOpen(false); setTab('library') }} onChanged={onLibraryChanged} /> : <>
          <PreferenceSection>
            <PreferenceLine label="Sorting">
              <label className="preference-choice"><input type="checkbox" checked={ignoreLeadingThe} onChange={(event) => setIgnoreLeadingThe(event.target.checked)} /><span>Ignore leading “The”<small>Sort The Beatles under B. Names and playlist order stay unchanged.</small></span></label>
            </PreferenceLine>
          </PreferenceSection>
          <PreferenceSection>
            <PreferenceLine label="Spotify client ID" labelled>
              <input className="preference-text" aria-label="Spotify client ID" value={clientId} onChange={(event) => setClientId(event.target.value)} placeholder="From developer.spotify.com" />
              <small>{clientId.trim() && clientId.trim() !== settings.spotifyClientId ? 'OK opens Spotify in your browser, so you can sign in.' : 'From your Spotify Developer dashboard. Stored on this Mac only.'}</small>
            </PreferenceLine>
            <PreferenceLine label="Syncing">
              <label className="preference-choice"><input type="checkbox" checked={autoAdd} onChange={(event) => setAutoAdd(event.target.checked)} /><span>Automatically add my entire Spotify library</span></label>
              <label className="preference-choice"><input type="checkbox" checked={autoConnect} onChange={(event) => setAutoConnect(event.target.checked)} /><span>Connect to Spotify automatically at launch</span></label>
            </PreferenceLine>
          </PreferenceSection>
          <PreferenceSection>
            <PreferenceLine label="Last.fm">
              {!lastfm.available ? <p className="lastfm-unavailable">{lastfm.problem ?? 'Last.fm scrobbling is unavailable in this build.'}</p> : lastfm.connected ? <>
                <div className="preference-split">
                  <span className="lastfm-status-label"><span className="lastfm-status-dot connected" aria-hidden="true" />Connected as <strong>{lastfm.username ?? 'Last.fm'}</strong></span>
                  <button type="button" className="preference-pill" onClick={() => void lastfmAction('disconnect')} disabled={lastfmBusy}>Disconnect</button>
                </div>
                <label className="preference-choice"><input type="checkbox" checked={lastfmScrobbling} onChange={(event) => setLastfmScrobbling(event.target.checked)} /><span>Scrobble tracks to Last.fm<small>
                  {lastfmImport.syncProblem ?? (lastfmImport.pendingReview ? `${lastfmImport.pendingReview.toLocaleString()} plays need review.` : lastfmImport.lastSyncedAt ? `Last synced ${new Date(lastfmImport.lastSyncedAt * 1000).toLocaleString()}.` : 'Exact play reconciliation starts with the next sync.')}
                </small></span></label>
              </> : <div className="preference-split">
                <span className="lastfm-status-label"><span className={`lastfm-status-dot${lastfm.pending ? ' pending' : ''}`} aria-hidden="true" />{lastfm.pending ? 'Authorization pending' : 'No Last.fm account'}</span>
                {lastfm.pending ? <button type="button" className="preference-pill primary" onClick={() => void lastfmAction('finish')} disabled={lastfmBusy}>{lastfmBusy ? 'Finishing…' : 'Finish…'}</button> : <button type="button" className="preference-pill primary" onClick={() => void lastfmAction('connect')} disabled={lastfmBusy}>{lastfmBusy ? 'Opening…' : 'Connect…'}</button>}
              </div>}
              {lastfm.problem && lastfm.available && <small className="error-text" role="alert">{lastfm.problem}</small>}
              {lastfmError && lastfmError !== lastfm.problem && <small className="error-text" role="alert">{lastfmError}</small>}
              <div className="preference-split">
                <button type="button" className="preference-pill" onClick={onImport}>Open Last.fm importer</button>
                <small className="lastfm-attribution">Powered by <a href="https://www.last.fm/" onClick={(event) => { event.preventDefault(); void openExternalDestination({ kind: 'lastFm' }).catch(() => setLastfmError('Couldn’t open Last.fm. Try again.')) }}>Last.fm</a>.</small>
              </div>
            </PreferenceLine>
          </PreferenceSection>
          <PreferenceSection>
            <PreferenceLine label="Removed tracks"><div className="preference-split"><small>Recover tracks removed from Retune</small><button type="button" className="preference-pill" onClick={() => setRemovedTracksOpen(true)}>Manage…</button></div></PreferenceLine>
          </PreferenceSection>
        </>)}
        {tab === 'audio' && <>
          <PreferenceSection>
            <PreferenceLine label="Streaming quality"><div className="preference-row">
              {streamingQualities.map(([label, bitrate]) => <label className="preference-choice" key={label}><input type="radio" name="streaming-quality" aria-label={`${label}, ${bitrate} kbps`} checked={streamingBitrate === bitrate} onChange={() => setStreamingBitrate(bitrate)} /><span>{label}</span></label>)}
              <small>{streamingBitrate} kbps</small>
            </div></PreferenceLine>
          </PreferenceSection>
          <PreferenceSection>
            <PreferenceLine label="Play through">
              <div className="preference-row">
                <label className="preference-choice"><input type="radio" name="playback-backend" checked={playbackBackend === 'local'} onChange={() => setPlaybackBackend('local')} /><span>Built-in (librespot)</span></label>
                <label className="preference-choice"><input type="radio" name="playback-backend" checked={playbackBackend === 'connect'} onChange={() => setPlaybackBackend('connect')} /><span>Spotify app (Connect)</span></label>
              </div>
              <small>{playbackBackend === 'local' ? 'Plays inside Retune. No Spotify window needed.' : 'Uses the running Spotify desktop app.'}</small>
              <label className="preference-choice"><input type="checkbox" checked={normalizeVolume} onChange={(event) => setNormalizeVolume(event.target.checked)} /><span>Normalize volume across tracks</span></label>
              <label className="preference-choice"><input type="checkbox" checked={gapless} onChange={(event) => setGapless(event.target.checked)} /><span>Gapless album playback</span></label>
            </PreferenceLine>
          </PreferenceSection>
          <PreferenceSection>
            <PreferenceLine label="Count as played"><div className="preference-row">
              {playThresholds.map((percent) => <label className="preference-choice" key={percent}><input type="radio" name="play-threshold" checked={playThresholdPercent === percent} onChange={() => setPlayThresholdPercent(percent)} /><span>{percent === 100 ? 'When finished' : `${percent}%`}</span></label>)}
            </div></PreferenceLine>
          </PreferenceSection>
          <PreferenceSection>
            <AudioCachePreference inputRef={cacheSizeInput} cache={cacheUsage} limit={settings.audioCacheGb} draft={audioCache} onDraft={setAudioCache} bitrate={streamingBitrate} savedBitrate={settings.streamingBitrate} builtIn={playbackBackend === 'local'} />
          </PreferenceSection>
        </>}
        {tab === 'bug' && <BugPreferences />}
      </div>
      <div className="modal-actions"><button type="button" disabled={saving} onClick={onCancel}>Cancel</button><button type="submit" disabled={saving} className="primary">{saving ? 'Saving…' : 'OK'}</button></div>
  </ModalDialog>
}
