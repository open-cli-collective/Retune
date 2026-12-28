import { plural, t } from '@lingui/core/macro'
import { Trans, useLingui } from '@lingui/react/macro'
import { useCallback, useEffect, useEffectEvent, useRef, useState } from 'react'
import { libraryGateway } from './libraryGateway.ts'
import { spotifyGateway } from './spotifyGateway.ts'
import type { DecisionTrack, LibrarySources, MergePlayCount, Track, TrackInfo, TrackMergeEdit, TrackMergePreview, SearchTrack } from './types.ts'
import { ModalDialog } from './viewShared.tsx'
import { beginRequestGeneration, formatTime } from './ui.ts'
import { formatDate, formatList, formatNumber, perLanguage } from './formats.ts'
import { UNCATEGORIZED } from './labels.ts'
import './trackDecisions.css'

const playTexts = perLanguage(() => new Map<number, string>())
/** Kept, because the filter of the removed tracks draws every row again. */
function playsText(count: number) {
  const texts = playTexts()
  const text = texts.get(count) ?? plural(count, { one: '# play', other: '# plays' })
  texts.set(count, text)
  return text
}

export function SourcesList({ sources }: { sources: LibrarySources }) {
  return <ul className="library-sources">
    {sources.localFile && <li><Trans>Local audio file</Trans></li>}
    {sources.savedTrack && <li><Trans>Individually saved in Spotify</Trans></li>}
    {sources.savedAlbums.map((album, index) => <li key={`${album}:${index}`}><Trans>Saved Spotify album</Trans> · {album}</li>)}
    {(sources.retained || (sources.membershipKnown && !sources.savedTrack && !sources.savedAlbums.length && !sources.localFile)) && <li><Trans>Kept in Retune</Trans></li>}
    {!sources.membershipKnown && !sources.localFile && <li><Trans>Spotify membership incomplete · sync to check all sources</Trans></li>}
  </ul>
}

function TrackSummary({ track, noAlbum }: { track: Pick<DecisionTrack, 'name' | 'artist' | 'album' | 'durationSecs' | 'playCount'>; noAlbum: string }) {
  return <><strong>{track.name}</strong><span>{track.artist} · {track.album || noAlbum}</span><small>{formatTime(track.durationSecs)} · {playsText(track.playCount)}</small></>
}

function MergeRecordingSummary({ track, mostPlays }: { track: DecisionTrack; mostPlays: number }) {
  const { t } = useLingui()
  return <><span className="merge-recording-copy"><span className="merge-recording-title"><strong>{track.name}</strong>
    {track.sources.savedAlbums.length > 0 && <span className="merge-badge"><Trans>Saved album</Trans></span>}
    {track.sources.savedTrack && <span className="merge-badge"><Trans>Saved individually</Trans></span>}
    {track.sources.localFile && <span className="merge-badge"><Trans>Local file</Trans></span>}
    {track.sources.retained && <span className="merge-badge"><Trans>Kept in Retune</Trans></span>}
    {!track.sources.membershipKnown && !track.sources.localFile && <span className="merge-badge"><Trans>Membership unknown</Trans></span>}
    {track.playCount > 0 && track.playCount === mostPlays && <span className="merge-badge"><Trans>Most plays</Trans></span>}
  </span><span>{track.artist} · {track.album || t`No album`} · {formatTime(track.durationSecs)}</span></span><span className="merge-recording-plays">{playsText(track.playCount)}</span></>
}

const starsText = (stars: number) => plural(stars, { one: '# star', other: '# stars' })

type Draft = Omit<TrackMergeEdit, 'rating' | 'playCount'> & { rating: string }
function contributors(preview: TrackMergePreview): DecisionTrack[] {
  return preview.target?.id !== null && preview.target && !preview.tracks.some((track) => track.uri === preview.target?.uri)
    ? [...preview.tracks, preview.target] : preview.tracks
}
function choices(preview: TrackMergePreview) {
  const tracks = contributors(preview)
  return { genres: [...new Set(tracks.map((track) => track.genre).filter((genre) => genre && genre !== UNCATEGORIZED))], ratings: [...new Set(tracks.map((track) => track.rating).filter((rating) => rating !== null))] }
}
function initialDraft(preview: TrackMergePreview): Draft {
  const target = preview.target ?? preview.tracks[0]
  const { genres, ratings } = choices(preview)
  return { name: target.name, artist: target.artist, album: target.album, genre: genres.length > 1 ? '' : genres[0] ?? UNCATEGORIZED, rating: ratings.length > 1 ? '' : ratings[0]?.toString() ?? 'none' }
}

export function TrackMergeDialog({ ids, onClose, onChanged }: { ids: number[]; onClose: () => void; onChanged: (id?: number) => void }) {
  const { t } = useLingui()
  const [preview, setPreview] = useState<TrackMergePreview>()
  const [draft, setDraft] = useState<Draft>()
  const [busy, setBusy] = useState(true)
  const [error, setError] = useState('')
  const [mode, setMode] = useState<MergePlayCount['mode']>('sum')
  const [custom, setCustom] = useState('')
  const [query, setQuery] = useState('')
  const [results, setResults] = useState<SearchTrack[]>([])
  const [nextOffset, setNextOffset] = useState<number | null>(null)
  const [searching, setSearching] = useState(false)
  const [searchError, setSearchError] = useState('')
  const [merged, setMerged] = useState<number>()
  const generation = useRef(0)
  const searchGeneration = useRef(0)
  const reportLoadError = useEffectEvent(() => setError(t`Couldn’t load the selected tracks. Your library is unchanged. Try Reload preview.`))
  useEffect(() => {
    const request = ++generation.current
    libraryGateway.mergePreview(ids).then((value) => {
      if (request !== generation.current) return
      setPreview(value); setDraft(initialDraft(value)); setBusy(false)
    }).catch(() => { if (request === generation.current) { reportLoadError(); setBusy(false) } })
    return () => { beginRequestGeneration(generation); beginRequestGeneration(searchGeneration) }
  }, [ids])
  const reload = async (targetUri?: string) => {
    const request = ++generation.current
    setBusy(true); setError('')
    try {
      const value = await libraryGateway.mergePreview(ids, targetUri)
      if (request !== generation.current) return
      setPreview(value); setDraft(initialDraft(value))
    } catch { if (request === generation.current) setError(t`Couldn’t reload the merge preview. Your library is unchanged. Try again.`) }
    finally { if (request === generation.current) setBusy(false) }
  }
  const search = async (offset = 0) => {
    if (!query.trim()) return
    const request = ++searchGeneration.current
    setSearching(true); setSearchError('')
    try {
      const result = await spotifyGateway.search(query.trim(), offset)
      if (request !== searchGeneration.current) return
      setResults((previous) => offset ? [...previous, ...result.tracks.items.filter((track) => !previous.some((known) => known.uri === track.uri))] : result.tracks.items)
      setNextOffset(result.tracks.nextOffset)
    } catch { if (request === searchGeneration.current) setSearchError(t`Couldn’t search Spotify recordings. Existing matches are unchanged. Try again.`) }
    finally { if (request === searchGeneration.current) setSearching(false) }
  }
  const all = preview ? contributors(preview) : []
  const total = mode === 'highest' ? Math.max(0, ...all.map((track) => track.playCount)) : mode === 'sum' ? Math.min(4_294_967_295, all.reduce((sum, track) => sum + track.playCount, 0)) : Number(custom)
  const validCount = mode !== 'custom' || (custom.trim() !== '' && Number.isInteger(total) && total >= 0 && total <= 4_294_967_295)
  const validMetadata = Boolean(draft?.name.trim() && draft.artist.trim() && draft.genre.trim() && draft.rating)
  const commit = async () => {
    if (!preview?.target || !draft || !validMetadata || !validCount || busy) return
    setBusy(true); setError('')
    try {
      const id = await libraryGateway.mergeTracks(ids, preview.target.uri, { ...draft, rating: draft.rating === 'none' ? null : Number(draft.rating), playCount: mode === 'custom' ? { mode, value: total } : { mode } }, preview.revision)
      setMerged(id); onChanged(id)
    } catch { setError(t`Couldn’t merge these tracks. Your library is unchanged. Try again.`) }
    finally { setBusy(false) }
  }
  const undo = async () => {
    if (merged === undefined) return
    setBusy(true); setError('')
    try { await libraryGateway.undoMerge(merged); onChanged(); onClose() }
    catch { setError(t`Couldn’t undo this merge. Your library is unchanged. Try again.`); setBusy(false) }
  }
  const { genres, ratings } = preview ? choices(preview) : { genres: [], ratings: [] }
  const added = all.flatMap((track) => track.addedAt === null ? [] : [track.addedAt])
  const played = all.flatMap((track) => track.lastPlayedAt === null ? [] : [track.lastPlayedAt])
  const mostPlays = Math.max(0, ...all.map((track) => track.playCount))
  const firstAdded = added.length > 0 && formatDate(Math.min(...added))
  const lastPlayed = played.length > 0 && formatDate(Math.max(...played))
  const counts = all.map((track) => formatNumber(track.playCount)).join(' + ')
  const uncategorized = t`Uncategorized`
  const genreText = draft?.genre === UNCATEGORIZED ? uncategorized : draft?.genre
  const trackName = preview?.target?.name ?? preview?.tracks[0].name
  const duration = preview?.target && formatTime(preview.target.durationSecs)
  const differingGenres = formatList(genres)
  const differingRatings = formatList(ratings.map(formatNumber))
  const countExplanation = mode === 'sum' ? t`${counts} summed` : mode === 'highest' ? t`Highest count kept` : t`Custom total`
  const ratingDescription = !draft?.rating ? t`Choose a rating` : draft.rating === 'none' ? t`No track rating override` : starsText(Number(draft.rating))
  return <ModalDialog className="get-info track-merge" labelledBy="track-merge-title" onCancel={busy ? undefined : onClose} onSubmit={busy ? undefined : merged !== undefined ? onClose : commit}>
    <header className="merge-header"><h2 id="track-merge-title">{merged === undefined ? plural(ids.length, { one: 'Merge # track', other: 'Merge # tracks' }) : t`Tracks merged`}</h2>{merged === undefined && <p><Trans>Combine library entries into one recording.</Trans></p>}</header>
    <div className="decision-body" aria-busy={busy}>
      {merged !== undefined ? <><p><Trans>The selected entries now share one Retune recording. Your Spotify library and local files are unchanged.</Trans></p><p><Trans>You can also undo this merge later from Get Info.</Trans></p></> : !preview || !draft ? <p role="status">{busy ? t`Loading selected tracks…` : t`The selected tracks could not be loaded.`}</p> : <fieldset className="merge-editor" disabled={busy}>
        <section className="merge-section" aria-labelledby="merge-recordings-title">
          <div className="merge-section-heading"><h3 id="merge-recordings-title"><Trans>Recording Retune plays</Trans></h3><p><Trans>A saved album first, then the entry with the most plays.</Trans></p></div>
          <div className="merge-recordings">{preview.tracks.map((track) => { const { name, album } = track; return <label key={track.uri} className={`merge-recording ${preview.target?.uri === track.uri ? 'chosen' : ''}`}>
            <input type="radio" name="merge-recording" checked={preview.target?.uri === track.uri} onChange={() => void reload(track.uri)} aria-label={t`Use ${name} from ${album}`} />
            <MergeRecordingSummary track={track} mostPlays={mostPlays} />
          </label> })}</div>
          {preview.target && !preview.tracks.some((track) => track.uri === preview.target?.uri) && <div className="merge-external-recording"><p><Trans>Different recording selected</Trans></p><div className="merge-recording chosen"><MergeRecordingSummary track={preview.target} mostPlays={mostPlays} /></div></div>}
          <details><summary><Trans>Choose a different Spotify recording</Trans></summary><div className="merge-search"><input aria-label={t`Search recordings`} value={query} placeholder={t`Track and artist`} onChange={(event) => { searchGeneration.current++; setQuery(event.target.value); setResults([]); setNextOffset(null); setSearching(false); setSearchError('') }} onKeyDown={(event) => { if (event.key === 'Enter' && !event.nativeEvent.isComposing) { event.preventDefault(); void search() } }} /><button type="button" disabled={searching || !query.trim()} onClick={() => void search()}>{searching ? t`Searching…` : t`Search`}</button></div>
            {searchError && <p role="alert">{searchError}</p>}
            <div className="merge-search-results">{results.map((track) => <button type="button" key={track.uri} onClick={() => void reload(track.uri)}><strong>{track.name}</strong><span>{track.artist} · {track.album} · {formatTime(track.durationSecs)}</span></button>)}</div>
            {nextOffset !== null && <button type="button" disabled={searching} onClick={() => void search(nextOffset)}><Trans>More results</Trans></button>}
          </details>
        </section>
        <section className="merge-section" aria-labelledby="merge-details-title">
          <div className="merge-section-heading"><h3 id="merge-details-title"><Trans>Surviving details</Trans></h3><p><Trans>Seeded from “{trackName}”. Edit anything here.</Trans></p></div>
          <div className="merge-fields">{(['name', 'artist', 'album', 'genre'] as const).map((key) => <label key={key} className={key === 'name' ? 'merge-title-field' : undefined}>{({ name: t({ message: 'Title', comment: 'The name of a track' }), artist: t`Artist`, album: t`Album`, genre: t`Genre` })[key]}<input maxLength={1024} required={key !== 'album'} value={key === 'genre' ? genreText : draft[key]} list={key === 'genre' ? 'merge-genres' : undefined} onChange={(event) => setDraft({ ...draft, [key]: key === 'genre' && event.target.value === uncategorized ? UNCATEGORIZED : event.target.value })} /></label>)}
            <label><Trans>Rating</Trans><select value={draft.rating} onChange={(event) => setDraft({ ...draft, rating: event.target.value })}><option value="" disabled>{t`Choose a rating`}</option><option value="none">{t`No track override`}</option>{[1, 2, 3, 4, 5].map((stars) => <option key={stars} value={stars}>{starsText(stars)}</option>)}</select></label>
          </div>
          <datalist id="merge-genres">{genres.map((genre) => <option key={genre}>{genre}</option>)}</datalist>
          {genres.length > 1 && !draft.genre.trim() && <p className="merge-conflict"><Trans>Genres differ: {differingGenres}. Choose one or enter your own.</Trans></p>}
          {ratings.length > 1 && !draft.rating && <p className="merge-conflict"><Trans>Ratings differ: {differingRatings} stars. Choose the resulting rating.</Trans></p>}
        </section>
        <fieldset className="merge-count"><legend><Trans>Play count</Trans></legend><p><Trans>Retune can’t tell whether these histories overlap.</Trans></p>
          <div className="merge-count-options">{(['sum', 'highest', 'custom'] as const).map((option) => <label key={option}><input type="radio" name="play-count" checked={mode === option} onChange={() => setMode(option)} />{{ highest: t`Keep highest`, sum: t`Sum (recommended)`, custom: t`Set a custom total` }[option]}</label>)}</div>
          {mode === 'custom' && <label className="merge-custom-count"><Trans>Custom total</Trans><input aria-label={t`Custom play count`} type="number" min={0} max={4_294_967_295} step={1} required value={custom} onChange={(event) => setCustom(event.target.value)} /></label>}
        </fieldset>
        <section className="merge-preview" aria-label={t`Merge preview`}>
          <div className="merge-review-sources">{all.map((track) => <div key={track.uri}><span title={`${track.name} · ${track.album}`}>{track.name}</span><strong>{formatNumber(track.playCount)}</strong></div>)}</div>
          <span className="merge-flow-arrow" aria-hidden="true">→</span>
          <div className="merge-result"><h3><Trans>One Retune entry</Trans></h3><strong>{draft.name || t`Enter a title`}</strong><span title={`${draft.artist} · ${draft.album}`}>{draft.artist} · {draft.album}</span><div className="merge-total"><output aria-live="polite">{validCount ? plural(total, { one: '# play', other: '# plays' }) : t({ message: '— plays', comment: 'The number is not known yet' })}</output><small>{countExplanation}</small></div><small>{genreText || t`Choose a genre`} · {ratingDescription} · {firstAdded ? t`first added ${firstAdded}` : t`first added Unknown`} · {lastPlayed ? t`last played ${lastPlayed}` : t`last played Unknown`}</small></div>
        </section>
        {preview.target && !preview.tracks.some((track) => track.uri === preview.target?.uri) && <p className="merge-conflict"><Trans>You chose a different recording. Playback will use “{trackName}” ({duration}).</Trans>{preview.target.id !== null && <> <Trans>Its existing history is included above.</Trans></>}</p>}
      </fieldset>}
      {error && <div className="decision-error" role="alert">{error}{merged === undefined && <button type="button" disabled={busy} onClick={() => void reload(preview?.target?.uri)}><Trans>Reload preview</Trans></button>}</div>}
    </div>
    <footer className="modal-actions">{merged !== undefined ? <><button type="button" disabled={busy} onClick={() => void undo()}><Trans>Undo merge</Trans></button><button type="submit" className="primary" disabled={busy}><Trans>Done</Trans></button></> : <><p><Trans>Merge changes only Retune. Undo restores the originals and keeps later edits and plays.</Trans></p><button type="button" disabled={busy} onClick={onClose}><Trans>Cancel</Trans></button><button type="submit" className="primary" disabled={busy || !preview?.target || !validMetadata || !validCount}>{busy ? t`Working…` : t`Merge tracks`}</button></>}</footer>
  </ModalDialog>
}

export function RemoveTrackDialog({ tracks, spotify, onClose, onChanged }: { tracks: Pick<Track, 'id' | 'name' | 'uri'>[]; spotify: boolean; onClose: () => void; onChanged: () => void }) {
  const { t } = useLingui()
  const [info, setInfo] = useState<TrackInfo>()
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const reportCheckError = useEffectEvent(() => setError(t`Couldn’t check Spotify membership. Your track is unchanged. Try again.`))
  useEffect(() => {
    if (!spotify) return
    let active = true
    libraryGateway.getTrack(tracks[0].id).then((value) => { if (active) setInfo(value) }).catch(() => { if (active) reportCheckError() })
    return () => { active = false }
  }, [spotify, tracks])
  const canRemove = !spotify || Boolean(info?.sources.savedTrack && info.sources.membershipKnown)
  const remove = async () => {
    if (!canRemove || busy) return
    setBusy(true); setError('')
    try {
      if (spotify) await spotifyGateway.removeTrack(tracks[0].uri)
      else await libraryGateway.removeTracks(tracks.map((track) => track.id))
      onChanged(); onClose()
    } catch {
      setError(spotify
        ? t`Couldn’t confirm removing this track from Spotify. Refresh Spotify and try again.`
        : plural(tracks.length, { one: 'Couldn’t remove this track from Retune. Your library is unchanged. Try again.', other: 'Couldn’t remove these tracks from Retune. Your library is unchanged. Try again.' }))
      setBusy(false)
    }
  }
  const exclude = async () => {
    setBusy(true); setError('')
    try { await libraryGateway.setTrackEnabled(tracks[0].id, false); onChanged(); onClose() }
    catch { setError(t`Couldn’t exclude this track from playback. Your library is unchanged. Try again.`); setBusy(false) }
  }
  const referenced = info && (info.sources.savedAlbums.length > 0 || info.mergedSources.some((track) => track.uri !== info.uri && (track.sources.savedTrack || track.sources.savedAlbums.length > 0)))
  return <ModalDialog className="get-info track-removal" labelledBy="track-removal-title" onCancel={busy ? undefined : onClose} onSubmit={remove}>
    <h2 id="track-removal-title">{spotify ? t`Remove from Spotify?` : plural(tracks.length, { one: 'Remove track from Retune?', other: 'Remove # tracks from Retune?' })}</h2>
    <p>{tracks.length === 1 ? tracks[0].name : plural(tracks.length, { one: '# selected track', other: '# selected tracks' })}</p>
    {spotify ? info ? <><SourcesList sources={info.sources} />{!info.sources.membershipKnown ? <p><Trans>Sync Spotify to check membership before removing this track.</Trans></p> : !info.sources.savedTrack ? <p><Trans>This recording is not individually saved in Spotify.</Trans>{info.sources.savedAlbums.length > 0 && <> <Trans>It comes from a saved album. You can exclude it from sequential playback without removing the album.</Trans></>}</p> : <p>{referenced ? t`Unsave this individual recording in Spotify. Other saved sources still supply the Retune entry, so it will remain in the library and be excluded from sequential playback.` : t`Unsave this individual recording in Spotify and move its Retune entry to Removed tracks. Its metadata and history are preserved.`}</p>}{info.mergedSources.length > 0 && <p><Trans>This action applies to the chosen recording only. Other merged Spotify recordings keep their current saved status.</Trans></p>}</> : <p role="status"><Trans>Checking library sources…</Trans></p> : <p>{plural(tracks.length, {
      one: 'Hide this entry from Retune and keep metadata and play history. Sync will keep them hidden. Restore them from Removed tracks. Spotify and local files stay unchanged.',
      other: 'Hide these entries from Retune and keep metadata and play history. Sync will keep them hidden. Restore them from Removed tracks. Spotify and local files stay unchanged.',
    })}</p>}
    {error && <p role="alert" className="decision-error">{error}</p>}
    <div className="modal-actions"><button type="button" disabled={busy} onClick={onClose}><Trans>Cancel</Trans></button>{spotify && info && !canRemove && info.enabled && <button type="button" disabled={busy} onClick={() => void exclude()}><Trans>Exclude from playback</Trans></button>}<button type="submit" className={spotify ? 'danger' : 'primary'} disabled={busy || !canRemove}>{busy ? t`Removing…` : spotify ? t`Remove from Spotify` : t`Remove from Retune`}</button></div>
  </ModalDialog>
}

/** Outside the component, so that loading does not depend on the language. */
const removedTracksError = () => t`Couldn’t load removed tracks. Your library is unchanged. Try again.`

export function RemovedTracksManager({ onBack, onChanged }: { onBack: () => void; onChanged: () => void }) {
  const { t } = useLingui()
  const [tracks, setTracks] = useState<DecisionTrack[]>()
  const [busy, setBusy] = useState<string>()
  const [error, setError] = useState('')
  const [query, setQuery] = useState('')
  const load = useCallback(async () => {
    setTracks(undefined)
    setError('')
    try { setTracks(await libraryGateway.removedTracks()) }
    catch { setError(removedTracksError()) }
  }, [])
  useEffect(() => { void load() }, [load])
  const restore = async (uri: string) => {
    setBusy(uri); setError('')
    try { await libraryGateway.restoreTrack(uri); setTracks((tracks) => tracks?.filter((track) => track.uri !== uri)); onChanged() }
    catch { setError(t`Couldn’t restore this track. Your library is unchanged. Try again.`) }
    finally { setBusy(undefined) }
  }
  const noAlbum = t`No album`
  const restoring = t`Restoring…`
  const add = t`Add to Retune`
  const filtered = tracks?.filter((track) => `${track.name} ${track.artist} ${track.album}`.toLowerCase().includes(query.toLowerCase()))
  return <section className="removed-tracks-manager" aria-labelledby="removed-tracks-title">
    <header><button type="button" disabled={busy !== undefined} onClick={onBack}><Trans>‹ Library preferences</Trans></button><h3 id="removed-tracks-title"><Trans>Removed tracks</Trans></h3></header>
    <p><Trans>Restore entries with their metadata and history. Restoring here does not save anything in Spotify.</Trans></p>
    <input aria-label={t`Filter removed tracks`} placeholder={t`Filter by track, artist or album`} value={query} onChange={(event) => setQuery(event.target.value)} />
    <div className="decision-body">{tracks ? filtered?.length ? filtered.map((track) => <div key={track.uri} className="removed-track"><span className="decision-track"><TrackSummary track={track} noAlbum={noAlbum} /></span><button type="button" disabled={busy !== undefined} onClick={() => void restore(track.uri)}>{busy === track.uri ? restoring : add}</button></div>) : <p><Trans>No removed tracks.</Trans></p> : <div role="status">{error ? <><p><Trans>Could not load removed tracks.</Trans></p><button type="button" disabled={busy !== undefined} onClick={() => void load()}><Trans>Try again</Trans></button></> : <p><Trans>Loading removed tracks…</Trans></p>}</div>}{error && tracks && <p role="alert" className="decision-error">{error}</p>}</div>
  </section>
}
