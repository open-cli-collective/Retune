import { plural, t } from '@lingui/core/macro'
import { Plural, Trans, useLingui } from '@lingui/react/macro'
import { LastFmSync } from './LastFmSync.tsx'
import { listen } from '@tauri-apps/api/event'
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type MouseEvent as ReactMouseEvent, type PointerEvent as ReactPointerEvent, type RefObject, type ReactNode } from 'react'
import { flushSync } from 'react-dom'
import { AutocompleteInput } from './AutocompleteInput.tsx'
import { SpotifyAlbumPresentation, type SpotifyAlbumPresentationData } from './spotifyAlbum.tsx'
import { ErrorNotice, ModalDialog } from './viewShared.tsx'
import type { Appearance, LastFmImportDefaults, LastFmImportState, SearchAlbum } from './types.ts'
import { libraryGateway } from './libraryGateway.ts'
import { createDraftWrites, lastfmEvents, lastfmGateway, type AlbumCandidate, type CollectionMatchView, type ImporterPlayback, type LibraryMatchInfo, type MatchResult, type PageItem, type PageView, type ReviewAction, type ReviewEdits, type ReviewReceipt } from './lastfmGateway.ts'
import { openExternalDestination, subscribeThenSnapshot, subscriptionsThenSnapshot } from './ipc.ts'
import { appGateway } from './appGateway.ts'
import { queueSnapshotOf, bindQueue, reviewSelection, reviewCursor, activeImportQueue, archivedImportQueue, batchState, applyCurrentImportPageResponse, applyCurrentImportRefresh, beginImportRefresh, canHandleImportShortcut, collectionAlbumActionLabel, collectionAlbumTrackStatuses, collectionCoverageStatus, collectionDialogInitialState, collectionDialogScreen, collectionDialogTransition, collectionPreviewCoverageCopy, downloadAction, filterImportQueue, handleImportQueueTab, importAlbumActionAdvances, importCountMergePresentation, importDownloadCopy, importDownloadPercent, importEmptyPageMessage, importQueueHighlightIndex, importQueueTabTarget, importQueueVisibleRange, importStatusText, isCurrentImportPageResponse, isCurrentImportRefresh, loadSelectedImportPage, moveImportNavigationRow, moveImportQueueIndex, nextArchivedImportQueue, nextRemainingImportQueue, parseImportApplyResult, pickerCandidates, pickerPool, pickerSelectedUri, projectAcknowledgedImportApply, queueSearchTexts, runCheckedImportMutation, selectImportRows, selectedCollectionAlbumUris, shouldRefreshImportEvent, showsImportRemaining, sortImportQueue, sortImportRows, spotifyLimitCountdown, stateWords, trackPickerQuery, validImportIntent, type CollectionAmbiguousChoice, type CollectionTrackStatusProjection, type CountMode, type ImportNavigationTarget, type ImportPickerKind, type ImportQueueItem, type ImportQueueTabTarget, type ImportRowSelection, type ImportRowSort, type ImportSourceRow, type ReviewState } from './lastfmImportState.ts'
import { filledIn, formatDate, formatMoment, formatNumber, formatSigned, perLanguage } from './formats.ts'
import { albumTypeName } from './labels.ts'
import { showLanguage } from './language.ts'
import { CommandError, hasCode, messageText, QUEUE_EXPIRED, spotifyLimitOf, type UserMessage } from './messages.ts'
import { formatTime } from './ui.ts'
import './lastfmImporter.css'
import { reconcileReview, loadReviewCursor, cacheQueueRows, displayQueueRow, loadImportQueue, queueMatches, readQueueWindow, resolveQueueRow } from './loadImportQueue.ts'

type ImportStateView = LastFmImportState
type PickerKind = ImportPickerKind
type PickerState = { kind: PickerKind; sourceId: string; sourceIds: string[]; query: string }
/** Takes a function, because the status stays on screen and has to follow the language. */
type ShortcutStatus = (text: () => string) => void
type BatchNameSurface = 'detail' | 'queue'
type BatchNameEdit = { batchId: number; surface: BatchNameSurface; draft: string; selectAll: boolean }
type BatchNameTarget = { batchId: number; artist: string; album: string; name?: string; customBatch?: boolean }

const IMPORT_BATCH_NAME_MAX_LENGTH = 120

const IMPORT_NAV_KEYS = 'ArrowUp ArrowDown Tab Shift+Tab Enter E Space S A Escape ?'

const emptyDefaults: LastFmImportDefaults = { importContent: true, includeHistoricalPlayCounts: true, wholeAlbum: false }
const emptyState: ImportStateView = { phase: null, username: null, spotifyAccountId: null, historyTo: null, downloadedThrough: null, nextPage: 1, totalPages: null, downloadedPages: 0, totalScrobbles: 0, includedScrobbles: 0, processedScrobbles: 0, matchedScrobbles: 0, defaults: emptyDefaults, remaining: 0, retryableError: null, searchTerms: true, syncing: false, lastSyncedAt: null, pendingReview: 0, pendingSpotifySaves: 0, syncProblem: { code: 'lastfm-loading', message: 'Retune is still loading Last.fm import state.' }, applyingAll: false, spotifyLimit: null }
/** Text as a function, so that it follows the language. */
type DisplayError = { text: () => string; problem?: UserMessage }

/** Keeps what `make` returns for each count, because rows draw again often and most counts are small. */
function counted<Kept>(make: (count: number) => Kept) {
  const kept = new Map<number, Kept>()
  return (count: number) => {
    if (!kept.has(count)) kept.set(count, make(count))
    return kept.get(count)!
  }
}

/** `80 plays to import`, with everything but the number in small print. */
function smallAround(count: number, text: string) {
  const number = formatNumber(count)
  const at = text.indexOf(number)
  if (at < 0) return text
  return <>{at > 0 && <small>{text.slice(0, at)}</small>}{number}<small>{text.slice(at + number.length)}</small></>
}

/** What the rows of the queue say, besides their data. */
const queueTexts = perLanguage(() => {
  const plays = counted((count) => plural(count, { one: '# play', other: '# plays' }))
  const playsToImport = counted((count) => plural(count, { one: '# play to import', other: '# plays to import' }))
  return {
    customBatch: t`Custom batch`,
    singles: t({ message: 'Singles', comment: 'Name of a batch of tracks without an album' }),
    select: filledIn((title, artist) => t`Select ${title} by ${artist}`),
    batch: filledIn((position, total, title, artist) => t`Batch ${position} of ${total}: ${title} by ${artist}`),
    openBatch: filledIn((position, total, title, artist) => t`Open batch ${position} of ${total}: ${title} by ${artist}`),
    open: t({ message: 'Open', comment: 'Button: show this batch' }),
    applyFailed: filledIn((error) => t`Apply failed: ${error}`),
    tracks: counted((count) => plural(count, { one: '# track', other: '# tracks' })),
    playsToImport,
    archivedPlays: counted((count) => plural(count, { one: '# archived play', other: '# archived plays' })),
    playsAlreadyImported: counted((count) => plural(count, { one: '# play already imported', other: '# plays already imported' })),
    playsColumn: counted((count) => smallAround(count, plays(count))),
    playsToImportColumn: counted((count) => smallAround(count, playsToImport(count))),
    playsImportedColumn: counted((count) => smallAround(count, plural(count, { one: '# play imported', other: '# plays imported' }))),
  }
})

/** What the rows of a batch say, besides their data. */
const reviewTexts = perLanguage(() => ({
  source: filledIn((track) => t`Last.fm source ${track}`),
  select: filledIn((track) => t`Select ${track}`),
  plays: counted((count) => plural(count, { one: '# play', other: '# plays' })),
  last: filledIn((date) => t({ message: `last ${date}`, comment: 'The day a track was last played' })),
  imported: t`✓ Imported`,
  match: filledIn((track) => t`Spotify match for ${track}`),
  play: t({ message: 'Play', comment: 'Button: start playback' }),
  pause: t({ message: 'Pause', comment: 'Button: pause playback' }),
  playTrack: filledIn((track) => t`Play ${track} on Spotify`),
  pauseTrack: filledIn((track) => t`Pause ${track} on Spotify`),
  artist: filledIn((artist) => t`Artist: ${artist}`),
  album: filledIn((album) => t`Album: ${album}`),
  length: filledIn((duration) => t`Length: ${duration}`),
  confidence: {
    exact: t`EXACT TRACK MATCH`,
    likely: t({ message: 'Likely', comment: 'How sure a match is' }),
    low: t({ message: 'Low', comment: 'How sure a match is' }),
    none: t({ message: 'Unmatched', comment: 'How sure a match is' }),
  },
  strongMatch: t`STRONG MATCH`,
  alreadyImported: t`ALREADY IMPORTED`,
  multipleMatches: t`Multiple matches`,
  chooseForRow: t`Choose the Spotify track for this Last.fm row.`,
  chooseMatch: filledIn((track) => t`Choose track match for ${track}`),
  chooseTrack: t`Choose a track…`,
  recommended: t({ message: 'recommended', comment: 'After the name of a track in a list of matches' }),
  trackResult: t({ message: 'Track result', comment: 'In place of the album of a suggested track' }),
  suggested: t({ message: 'SUGGESTED', comment: 'A match that is only a suggestion' }),
  useTrack: t`Use This Track`,
  unmapped: t({ message: 'Unmapped', comment: 'A track without a match' }),
  leftForLater: t`Left for later when you accept`,
  noMatch: t`No supported match`,
  changeTrack: t`Change Track…`,
  numbered: filledIn((number) => t({ message: `Track ${number}`, comment: 'In place of the name of a track' })),
  libraryMetadata: { Track: t`Track library metadata`, Album: t`Album library metadata` },
  albumInLibrary: t`Album in library`,
  trackAndAlbumInLibrary: t`Track + album in library`,
  trackInLibrary: t`Track in library`,
  genre: filledIn((genres) => t`Genre: ${genres}`),
  playCount: filledIn((count) => t({ message: `Plays: ${count}`, comment: 'How often a track was played' })),
  trackPlayCount: filledIn((count) => t({ message: `Track plays: ${count}`, comment: 'How often the tracks of an album were played' })),
  rating: filledIn((stars) => t`Rating: ${stars}`),
  ratingLabel: filledIn((rating) => t`${rating} out of 5 stars`),
  countMerge: t`COUNT MERGE`,
  sourceNames: counted((count) => plural(count, { one: '# Last.fm name → 1 Spotify track', other: '# Last.fm names → 1 Spotify track' })),
  lockedAfterImport: t`Locked after import`,
  showFlow: t({ message: 'Show flow', comment: 'Button: show which Last.fm names go into a Spotify track' }),
  hideFlow: t({ message: 'Hide flow', comment: 'Button: hide which Last.fm names go into a Spotify track' }),
  unmergeAll: t`Unmerge all`,
  unmergeAllHint: t`Reveal original rows for individual editing; keep their matches`,
  unmerge: filledIn((track) => t`Unmerge ${track}`),
  unmergeHint: t`Reveal this source row for individual editing; keep its match`,
  namesAndCounts: t`Last.fm names and play counts`,
  strategy: filledIn((target) => t`Play count strategy for ${target}`),
  strategyHint: t`This choice applies to all unlocked count merges`,
  playCounts: t`Play counts`,
  countModes: {
    sum: t({ message: 'Sum', comment: 'Play counts are added up' }),
    overwrite: t({ message: 'Use highest', comment: 'The highest play count is used' }),
    zero: t({ message: 'Zero', comment: 'Play counts are ignored' }),
  } satisfies Record<CountMode, string>,
}))

const matchesText = (matched: number) => plural(matched, { one: '# match', other: '# matches' })
const uniqueText = (uniqueCoverage: number) => t({ message: plural(uniqueCoverage, { one: '# unique', other: '# unique' }), comment: 'How many Last.fm tracks only this album matches' })
const signedMatchesText = (count: number) => {
  const signed = formatSigned(count)
  return plural(count, { one: `${signed} match`, other: `${signed} matches` })
}

// A refused command says why. The queue is untouched either way.
function refusal(what: string, reason: unknown) {
  return `${what} ${reason instanceof CommandError ? reason.message : t`Your import queue is unchanged. Try again.`}`
}

// Made here and not in the component, whose subscriptions must not depend on the language.
const importErrors = {
  operation: () => t`Couldn’t complete that Last.fm operation. Your import queue is unchanged. Try again.`,
  invalidResult: () => t`Retune received an invalid Last.fm import result.`,
  nameEmpty: () => t`Batch name cannot be empty.`,
  nameTooLong: () => plural(IMPORT_BATCH_NAME_MAX_LENGTH, { one: 'Batch name must be # character or fewer.', other: 'Batch name must be # characters or fewer.' }),
  notRenamed: () => t`Couldn’t rename this batch. The current name is unchanged. Try again.`,
}

function SpotifyLimitNotice({ retryAt }: { retryAt: number | null }) {
  const [now, setNow] = useState(() => Date.now() / 1000)
  useEffect(() => {
    if (!retryAt) return
    const timer = window.setInterval(() => {
      const next = Date.now() / 1000
      setNow(next)
      if (next >= retryAt) window.clearInterval(timer)
    }, 1000)
    return () => window.clearInterval(timer)
  }, [retryAt])
  if (!retryAt) return <span className="import-limit-reset"><Trans>Spotify did not provide a reset time for this limit.</Trans></span>
  const dateTime = new Date(retryAt * 1000).toISOString()
  const moment = formatMoment(retryAt)
  const countdown = spotifyLimitCountdown(retryAt, now)
  return <span className="import-limit-reset">{now >= retryAt ? <Trans>Spotify’s reported wait has ended; retry now.</Trans> : <><Trans>Available again <time dateTime={dateTime}>{moment}</time></Trans> · <Trans>{countdown} remaining</Trans></>}</span>
}


function importPageTitle(page: Pick<PageView, 'name' | 'customBatch' | 'album'>): string {
  return page.name?.trim() || (page.customBatch ? queueTexts().customBatch : page.album || queueTexts().singles)
}

function pageWithQueuePosition(page: PageView | null, orderedQueue: ImportQueueItem[]): PageView | null {
  if (!page) return null
  const index = orderedQueue.findIndex((item) => item.page === page.batchId)
  if (index < 0 || (page.pageNumber === index + 1 && page.pageCount === orderedQueue.length)) return page
  return { ...page, pageNumber: index + 1, pageCount: orderedQueue.length }
}

function matchedTrack(item: PageItem) {
  const match = item.matchResult
  if (!match) return null
  const targetUri = match.trackMatches[item.source.stableId] ?? (match.selectedUri?.startsWith('spotify:track:') ? match.selectedUri : null)
  if (!targetUri) return null
  const candidate = match.candidates.find((entry) => entry.trackUris.includes(targetUri))
  if (!candidate) return null
  const index = candidate.trackUris.indexOf(targetUri)
  return {
    uri: targetUri,
    name: candidate.trackNames[index] || candidate.name,
    artist: candidate.trackArtists[index] || candidate.artist,
    album: candidate.trackAlbums[index] || '',
    durationSecs: candidate.trackDurations?.[index] ?? 0,
  }
}

function suggestedCandidate(item: PageItem) {
  return item.suggestion === undefined ? null : item.matchResult?.candidates[item.suggestion] ?? null
}

function collectionSummary(page: PageView) {
  let imported = 0
  let automatic = 0
  let suggested = 0
  let needsReview = 0
  for (const item of page.rows) {
    const track = matchedTrack(item)
    if (item.decision.status === 'done') imported += 1
    else if (track && !item.matchResult?.selectedUri && item.matchResult?.confidence === 'exact') automatic += 1
    else if (suggestedCandidate(item)) suggested += 1
    else if (!track) needsReview += 1
  }
  return { imported, automatic, suggested, needsReview }
}

function confidenceLabel(confidence: MatchResult['confidence']) {
  return reviewTexts().confidence[confidence ?? 'none']
}

function relationLabel(relation: AlbumCandidate['relation']) {
  return relation === 'best-match' ? t`Best match`
    : relation === 'same-songs' ? t({ message: 'Same songs', comment: 'A release with the same songs as the one on Last.fm' })
      : relation === 'superset' ? t({ message: 'Superset', comment: 'A release with all songs of the one on Last.fm, and more' })
        : t({ message: 'Unclassified', comment: 'How a release compares to the one on Last.fm is not known' })
}

function collectionAlbumPresentation(candidate: AlbumCandidate, trackStatuses: CollectionTrackStatusProjection[] = []): SpotifyAlbumPresentationData {
  const statuses = collectionAlbumTrackStatuses(candidate.trackUris, trackStatuses)
  return {
    uri: candidate.uri,
    name: candidate.name,
    artist: candidate.artist,
    albumType: candidate.albumType,
    year: candidate.releaseDate?.slice(0, 4) ?? null,
    imageUrl: candidate.imageUrl,
    tracks: candidate.trackUris.map((uri, index) => ({
      uri,
      name: candidate.trackNames[index] ?? candidate.name,
      trackNo: candidate.trackNumbers?.[index] ?? index + 1,
      durationSecs: candidate.trackDurations?.[index] ?? 0,
      matchState: statuses[index],
    })),
  }
}

function importNavigationTarget(element: EventTarget | null): HTMLElement | null {
  return element instanceof Element ? element.closest<HTMLElement>('[data-import-nav]') : null
}

function VerticalResizeHandle<T extends HTMLElement>({ target, label, minHeight }: { target: RefObject<T | null>; label: string; minHeight: number }) {
  const resize = (clientY: number) => {
    const element = target.current
    if (!element) return
    const height = Math.min(window.innerHeight * .55, Math.max(minHeight, clientY - element.getBoundingClientRect().top))
    element.style.height = `${height}px`
  }
  return <div className="import-resize-handle" role="separator" aria-label={label} aria-orientation="horizontal" tabIndex={0} onPointerDown={(event) => { event.preventDefault(); event.currentTarget.setPointerCapture(event.pointerId); resize(event.clientY) }} onPointerMove={(event) => { if (event.currentTarget.hasPointerCapture(event.pointerId)) resize(event.clientY) }} onPointerUp={(event) => event.currentTarget.releasePointerCapture(event.pointerId)} onPointerCancel={(event) => { if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId) }} onKeyDown={(event) => { if (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') return; event.preventDefault(); const element = target.current; if (element) resize(element.getBoundingClientRect().bottom + (event.key === 'ArrowUp' ? -24 : 24)) }}><span aria-hidden="true">↕</span></div>
}

function importNavigationKind(element: HTMLElement): ImportNavigationTarget | null {
  const value = element.dataset.importNav
  return value === 'queue' || value === 'source' || value === 'match' ? value : null
}

function importControl(element: EventTarget | null): HTMLElement | null {
  return element instanceof Element ? element.closest<HTMLElement>('button, input, select, textarea, [contenteditable], [role="textbox"]') : null
}

function focusFirstImportControl(target: HTMLElement): boolean {
  const control = target.querySelector<HTMLElement>('button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [contenteditable="true"]')
  if (!control) return false
  control.focus()
  return true
}

function focusWholeAlbumControl(): boolean {
  const control = document.querySelector<HTMLElement>('[data-import-whole-album]:not(:disabled)')
  if (!control) return false
  control.focus()
  return true
}

function focusImporterTarget(kind: Exclude<ImportNavigationTarget, 'queue'>, row: number): boolean {
  const target = importerTargetElement(kind, row)
  if (!target) return false
  target.focus()
  target.scrollIntoView({ block: 'nearest' })
  return true
}

function importerTargetElement(kind: Exclude<ImportNavigationTarget, 'queue'>, row: number): HTMLElement | null {
  return document.querySelector<HTMLElement>(`[data-import-nav="${kind}"][data-import-row="${row}"]`)
}

const selectedAlbumRow = (page: PageView) => page.draft.albumRow === null ? undefined : page.rows[page.draft.albumRow]

function ImportIntentChecks({ defaults, disabled = false, onChange }: { defaults: LastFmImportDefaults; disabled?: boolean; onChange: (next: LastFmImportDefaults) => void }) {
  const set = (key: 'importContent' | 'includeHistoricalPlayCounts', value: boolean) => {
    const next = { ...defaults, [key]: value }
    if (validImportIntent(next.importContent, next.includeHistoricalPlayCounts)) onChange(next)
  }
  return <fieldset className="import-intent-checks" disabled={disabled}>
    <legend><Trans>Choose what Retune should import</Trans></legend>
    <label><input type="checkbox" checked={defaults.importContent} disabled={disabled || (!defaults.includeHistoricalPlayCounts && defaults.importContent)} onChange={(event) => set('importContent', event.target.checked)} /><span><strong><Trans>Import tracks and albums found in history</Trans></strong><small><Trans>Add scrobbled Spotify content to Retune.</Trans></small></span></label>
    <label><input type="checkbox" checked={defaults.includeHistoricalPlayCounts} disabled={disabled || (!defaults.importContent && defaults.includeHistoricalPlayCounts)} onChange={(event) => set('includeHistoricalPlayCounts', event.target.checked)} /><span><strong><Trans>Include historical play counts</Trans></strong><small><Trans>Apply Last.fm history to matched Retune tracks.</Trans></small></span></label>
  </fieldset>
}

function ImportLoadingPane({ title, detail }: { title?: string; detail?: ReactNode }) {
  const { t } = useLingui()
  return <section className="import-loading-pane" role="status"><span className="import-spinner" aria-hidden="true" /><h2>{title ?? t`Loading Last.fm tracks and preparing batches…`}</h2><p>{detail ?? t`This may take a few moments.`}</p></section>
}

function DownloadPane({ state, defaults, busy, onDefaults, onStart }: { state: ImportStateView; defaults: LastFmImportDefaults; busy: boolean; onDefaults: (defaults: LastFmImportDefaults) => void; onStart: () => void }) {
  const { t } = useLingui()
  const isSetup = state.phase === null
  const isSuspended = state.phase === 'suspended'
  const isAggregating = state.phase === 'aggregating'
  const action = downloadAction(state.phase, state.retryableError)
  const copy = importDownloadCopy(state)
  if (busy || (!state.retryableError && (state.phase === 'downloading' || isAggregating))) {
    return <ImportLoadingPane title={isAggregating ? t`Preparing Last.fm review batches…` : busy ? t`Starting Last.fm import…` : t`Importing Last.fm tracks…`} detail={isAggregating || busy ? undefined : <>{copy.progress}<br /><Trans>Your review batches will appear when they’re ready.</Trans></>} />
  }
  const attempt = state.retryableError && formatNumber(state.retryableError.attempt)
  if (isSetup && !state.username) return <section className="import-empty"><strong><Trans>Last.fm isn’t connected</Trans></strong><span><Trans>Connect Last.fm below to import your listening history.</Trans></span></section>
  return <section className="import-progress-pane" aria-labelledby="import-progress-title">
    <div className="import-progress-copy">
      <p className="eyebrow"><Trans>LAST.FM HISTORY</Trans></p>
      <h2 id="import-progress-title">{isSetup ? t`Import your complete Last.fm history` : isSuspended ? t`Import paused: different account connected` : isAggregating ? t`Preparing your review queue` : t`Downloading your Last.fm history`}</h2>
      <p>{copy.detail}</p>
      <p className="import-history-breadcrumb">{copy.breadcrumb}</p>
      {!isSetup && !isSuspended && <><progress max={100} value={importDownloadPercent(state.downloadedPages, state.totalPages)} aria-label={t`Last.fm download progress`} /><span className="import-progress-label">{copy.progress}</span></>}
      {isSetup && <ImportIntentChecks defaults={defaults} disabled={busy} onChange={onDefaults} />}
      <p className="import-leave-running"><Trans>You can leave this running — Retune keeps playing, and Spotify is contacted only when you open a review batch.</Trans></p>
      {state.retryableError && <p className="import-error" role="alert">{messageText(state.retryableError)} {state.retryableError.retryable ? t`Attempt ${attempt}. Retrying automatically while Retune is running.` : ''}</p>}
      {!action.disabled && <button type="button" className="primary" disabled={busy} onClick={onStart}>{action.label}</button>}
    </div>
  </section>
}

function MatchPickerDialog({ kind, targetCount, query: initialQuery, candidates, selectedAlbums, selectedUri, selectedConfidence, busy, onCancel, onSearch, onChoose }: { kind: PickerKind; targetCount: number; query: string; candidates: AlbumCandidate[]; selectedAlbums: AlbumCandidate[]; selectedUri: string | null; selectedConfidence: MatchResult['confidence']; busy: boolean; onCancel: () => void; onSearch: (query: string, preview: (albums: SearchAlbum[]) => void) => Promise<void>; onChoose: (uri: string) => void }) {
  const { t } = useLingui()
  const [query, setQuery] = useState(initialQuery)
  const [choice, setChoice] = useState(selectedUri ?? '')
  const [preview, setPreview] = useState<SearchAlbum[] | null>(null)
  const search = async () => {
    let pending = true
    try {
      await onSearch(query, albums => { if (pending) setPreview(albums) })
    } finally {
      pending = false
      setPreview(null)
    }
  }
  useEffect(() => { setQuery(initialQuery) }, [initialQuery])
  useEffect(() => { setChoice(selectedUri ?? '') }, [selectedUri])
  const canChoose = !busy && !preview && !!choice && (kind === 'track' || candidates.slice(0, 10).some(candidate => candidate.uri === choice))
  return <ModalDialog className="import-picker-dialog" labelledBy="import-picker-title" onCancel={onCancel} onSubmit={() => { if (canChoose) void onChoose(choice) }}>
    <header><p className="eyebrow">{kind === 'album' ? t`CHANGE ALBUM` : targetCount > 1 ? t`MAP SELECTED ROWS` : t`CHANGE TRACK`}</p><h2 id="import-picker-title">{kind === 'album' ? t`Choose a Spotify release` : targetCount > 1 ? plural(targetCount, { one: 'Choose one Spotify track for # Last.fm row', other: 'Choose one Spotify track for # Last.fm rows' }) : t`Choose a Spotify track`}</h2></header>
    {kind === 'track' && selectedAlbums.length > 0 && <label className="import-picker-album-tracks"><Trans>Tracks from selected album matches</Trans><select autoFocus value={selectedAlbums.some((album) => album.trackUris.includes(choice)) ? choice : ''} disabled={busy} onChange={(event) => setChoice(event.target.value)}><option value="">{t`Choose a track…`}</option>{selectedAlbums.map((album) => <optgroup key={album.uri} label={`${album.name} — ${album.artist}`}>{album.trackUris.map((uri, index) => <option key={`${album.uri}:${uri}`} value={uri}>{index + 1}. {album.trackNames[index] || reviewTexts().numbered(formatNumber(index + 1))}</option>)}</optgroup>)}</select></label>}
    <div className="import-picker-search"><label htmlFor="import-picker-query">{kind === 'track' ? t`Search all Spotify` : t`Search Spotify or paste a share link`}</label><div><input id="import-picker-query" autoFocus={kind === 'album' || selectedAlbums.length === 0} value={query} onChange={(event) => setQuery(event.target.value)} onKeyDown={(event) => { if (event.key === 'Enter' && !busy && query.trim()) { event.preventDefault(); void search() } }} /><button type="button" disabled={busy || !query.trim()} onClick={() => void search()}><Trans comment="Button">Search</Trans></button></div></div>
    <div className="import-picker-results" aria-live="polite">{preview ? preview.map(album =>
      <div className="import-picker-option import-picker-preview" key={album.uri}>
        <span><strong>{album.name}</strong><small>{album.artist}{album.year && ' · ' + album.year} · {plural(album.trackCount, { one: '# track', other: '# tracks' })}</small></span>
        <em><Trans>Checking tracks…</Trans></em>
      </div>
    ) : candidates.length ? candidates.slice(0, 10).map((candidate) => { const duration = candidate.trackDurations?.[0] ? formatTime(candidate.trackDurations[0]) : null; return <label className={`import-picker-option${kind === 'track' ? ' import-picker-track' : ''}`} key={candidate.uri}><input type="radio" name="import-picker-choice" checked={choice === candidate.uri} onChange={() => setChoice(candidate.uri)} /><span><strong>{candidate.name}</strong><small>{candidate.artist}{kind === 'album' ? ` · ${plural(candidate.trackUris.length, { one: '# track', other: '# tracks' })}` : candidate.trackAlbums[0] ? ` · ${candidate.trackAlbums[0]}` : ''}</small></span><em>{kind === 'album' ? relationLabel(candidate.relation) : confidenceLabel(candidate.uri === selectedUri && selectedConfidence ? selectedConfidence : candidate.relation === 'best-match' ? 'exact' : candidate.relation ? 'likely' : 'low')}</em>{kind === 'track' && <time aria-label={duration ? t`Duration ${duration}` : t`Duration unavailable`}>{duration ?? '—'}</time>}</label> }) : <p className="muted"><Trans>Search to load up to 10 real Spotify candidates.</Trans></p>}</div>
    {kind === 'album' && <p className="import-picker-note"><Trans>Counts follow the tracks you keep. Choosing a release remaps this page together.</Trans></p>}
    <footer><button type="button" onClick={onCancel}><Trans>Cancel</Trans></button><button type="submit" className="primary" disabled={!canChoose}>{kind === 'album' ? t`Use This Album` : t`Use This Track`}</button></footer>
  </ModalDialog>
}

function CollectionAlbumDialog({ page, collection, initialPreviewUri, busy, onCancel, onPage, onError }: { page: PageView; collection: CollectionMatchView; initialPreviewUri?: string; busy: boolean; onCancel: () => void; onPage: (page: PageView) => void; onError: (error: unknown) => void }) {
  const { t } = useLingui()
  const [dialogState, setDialogState] = useState(() => collectionDialogInitialState<AlbumCandidate>(initialPreviewUri))
  const [loading, setLoading] = useState(false)
  const dialog = useRef<HTMLFormElement>(null)
  const resultList = useRef<HTMLDivElement>(null)
  const dialogOffset = useRef({ x: 0, y: 0 })
  const drag = useRef<{ pointerX: number; pointerY: number; offsetX: number; offsetY: number; bounds: DOMRect } | undefined>(undefined)
  const selectedUris = useMemo(() => selectedCollectionAlbumUris(collection.cachedAlbums, collection.selectedAlbumUris), [collection.cachedAlbums, collection.selectedAlbumUris])
  const previewScreen = collectionDialogScreen(dialogState.previewUri, collection.cachedAlbums)
  const preview = dialogState.previewUri ? collection.cachedAlbums.find((candidate) => candidate.uri === dialogState.previewUri) : undefined
  const previewCoverage = preview ? collection.coverage.previews.find((candidate) => candidate.uri === preview.uri) : undefined
  const run = async <T extends PageView | AlbumCandidate[] | null>(request: () => Promise<T>) => {
    setLoading(true)
    try {
      const next = await request()
      if (Array.isArray(next)) setDialogState((state) => collectionDialogTransition(state, { type: 'search-succeeded', results: next }))
      else if (next) onPage(next)
      return next
    } catch (error) {
      onError(error)
      return null
    } finally { setLoading(false) }
  }
  const search = () => {
    if (!dialogState.query.trim()) return
    void run(() => lastfmGateway.collectionSearchAlbums(page.batchId, page.artist, dialogState.query.trim())).then((next) => {
      if (next === null) setDialogState((state) => collectionDialogTransition(state, { type: 'search-failed' }))
    })
  }
  const openPreview = async (candidate: AlbumCandidate) => {
    setDialogState((state) => collectionDialogTransition(state, {
      type: 'preview-started',
      uri: candidate.uri,
      resultsScrollTop: resultList.current?.scrollTop ?? 0,
    }))
    const next = await run(() => lastfmGateway.collectionPreviewAlbum(page.batchId, page.artist, candidate.uri))
    setDialogState((state) => collectionDialogTransition(state, next ? { type: 'preview-succeeded', uri: candidate.uri } : { type: 'preview-failed' }))
  }
  const closePreview = (transition: 'back-to-results' | 'preview-add-succeeded' = 'back-to-results') => {
    setDialogState((state) => collectionDialogTransition(state, { type: transition }))
    requestAnimationFrame(() => { if (resultList.current) resultList.current.scrollTop = dialogState.resultsScrollTop })
  }
  const toggleMatch = async () => {
    if (!preview) return
    const selected = selectedUris.includes(preview.uri)
    const next = await run(() => selected
      ? lastfmGateway.collectionRemoveAlbum(page.batchId, page.artist, preview.uri)
      : lastfmGateway.collectionAddAlbum(page.batchId, page.artist, preview.uri))
    if (next && !selected) closePreview('preview-add-succeeded')
  }
  const toggleResultMatch = (candidate: AlbumCandidate) => {
    const selected = selectedUris.includes(candidate.uri)
    return run(() => selected
      ? lastfmGateway.collectionRemoveAlbum(page.batchId, page.artist, candidate.uri)
      : lastfmGateway.collectionAddAlbum(page.batchId, page.artist, candidate.uri))
  }
  const removeMatch = (uri: string) => void run(() => lastfmGateway.collectionRemoveAlbum(page.batchId, page.artist, uri))
  const dragDialog = (event: ReactPointerEvent<HTMLElement>) => {
    const element = dialog.current
    if (!element) return
    if (event.type === 'pointerdown') {
      if (event.button !== 0) return
      drag.current = { pointerX: event.clientX, pointerY: event.clientY, offsetX: dialogOffset.current.x, offsetY: dialogOffset.current.y, bounds: element.getBoundingClientRect() }
      event.currentTarget.setPointerCapture(event.pointerId)
      return
    }
    if (!event.currentTarget.hasPointerCapture(event.pointerId) || !drag.current) return
    if (event.type === 'pointerup' || event.type === 'pointercancel') {
      event.currentTarget.releasePointerCapture(event.pointerId)
      drag.current = undefined
      return
    }
    const x = drag.current.offsetX + Math.min(window.innerWidth - 80 - drag.current.bounds.left, Math.max(80 - drag.current.bounds.right, event.clientX - drag.current.pointerX))
    const y = drag.current.offsetY + Math.min(window.innerHeight - 50 - drag.current.bounds.top, Math.max(50 - drag.current.bounds.bottom, event.clientY - drag.current.pointerY))
    dialogOffset.current = { x, y }
    element.style.transform = `translate(${x}px, ${y}px)`
  }
  return <ModalDialog className="import-collection-dialog" labelledBy="collection-dialog-title" dialogRef={dialog} onCancel={onCancel} onSubmit={search}>
    <header className="import-dialog-drag-handle" title={t`Drag to move`} onPointerDown={dragDialog} onPointerMove={dragDialog} onPointerUp={dragDialog} onPointerCancel={dragDialog}><p className="eyebrow"><Trans>COLLECTION ALBUM MATCHES</Trans></p><h2 id="collection-dialog-title"><Trans>Add albums from Spotify</Trans></h2><p className="muted"><Trans>Search one album at a time, preview it, and build the match set without changing library membership.</Trans></p></header>
    {preview && previewScreen === 'preview' ? <>
      <button type="button" className="spotify-page-back" onClick={() => closePreview()}><Trans>‹ Back to results</Trans></button>
      <SpotifyAlbumPresentation album={collectionAlbumPresentation(preview, previewCoverage?.trackStatuses)} compact />
      <p className="import-collection-coverage">{collectionCoverageStatus(collection.coverage)} · {previewCoverage ? collectionPreviewCoverageCopy(previewCoverage) : t`Preview coverage will update after adding`} · {plural(preview.totalTracks ?? preview.trackUris.length, { one: '# Spotify track', other: '# Spotify tracks' })}</p>
      <p className="import-collection-attribution"><a href={`https://open.spotify.com/album/${preview.uri.split(':').pop()}`} onClick={(event) => { event.preventDefault(); void openExternalDestination({ kind: 'spotifyAlbum', id: preview.uri.split(':').pop() ?? '' }).catch(onError) }}><Trans>Open in Spotify ↗</Trans></a> · <Trans>Track match state is shown above.</Trans></p>
      <footer><button type="button" onClick={() => closePreview()}><Trans>Back to results</Trans></button><button type="button" className="primary" disabled={busy || loading} onClick={() => void toggleMatch()}>{collectionAlbumActionLabel(selectedUris.includes(preview.uri))}</button></footer>
    </> : <>
      <div className="import-picker-search"><label htmlFor="collection-album-query"><Trans>Search Spotify albums or paste a share link</Trans></label><div><input id="collection-album-query" autoFocus value={dialogState.query} onChange={(event) => setDialogState((state) => collectionDialogTransition(state, { type: 'set-query', query: event.target.value }))} /><button type="submit" disabled={busy || loading || !dialogState.query.trim()}><Trans comment="Button">Search</Trans></button></div></div>
      <div className="import-collection-coverage" role="status">{collectionCoverageStatus(collection.coverage)}{selectedUris.length ? ` · ${t({ message: plural(selectedUris.length, { one: '# selected', other: '# selected' }), comment: 'Albums', context: 'albums' })}` : ''}</div>
      <div ref={resultList} className="import-picker-results" aria-live="polite">{dialogState.results.length ? dialogState.results.map((candidate) => { const { name, artist } = candidate; const coverage = collection.coverage.previews.find((entry) => entry.uri === candidate.uri); const selected = selectedUris.includes(candidate.uri); return <article className="import-picker-option" key={candidate.uri} tabIndex={0} aria-label={t`${name} by ${artist}`} onDoubleClick={() => void openPreview(candidate)} onKeyDown={(event) => { if (event.target !== event.currentTarget || (event.key !== 'Enter' && event.key !== ' ')) return; event.preventDefault(); void openPreview(candidate) }}><span><strong>{candidate.name}</strong><small>{candidate.artist}{candidate.releaseDate ? ` · ${candidate.releaseDate.slice(0, 4)}` : ''} · {plural(candidate.totalTracks ?? candidate.trackUris.length, { one: '# track', other: '# tracks' })}{coverage ? ` · ${signedMatchesText(coverage.marginalMatches)}` : ''}</small></span><div className="import-picker-actions"><button type="button" disabled={busy || loading} onClick={(event) => { event.stopPropagation(); void openPreview(candidate) }} onDoubleClick={(event) => event.stopPropagation()}><Trans comment="Button: show the tracks of an album">Preview</Trans></button><button type="button" disabled={busy || loading} onClick={(event) => { event.stopPropagation(); void toggleResultMatch(candidate) }} onDoubleClick={(event) => event.stopPropagation()}>{collectionAlbumActionLabel(selected)}</button></div></article> }) : <p className="muted"><Trans>Search to load up to 10 Spotify album summaries.</Trans></p>}</div>
      <VerticalResizeHandle target={resultList} label={t`Resize Spotify search results`} minHeight={42} />
      {collection.cachedAlbums.length > 0 && <section className="import-selected-albums"><h3><Trans>Selected albums</Trans></h3>{selectedUris.map((uri) => { const candidate = collection.cachedAlbums.find((entry) => entry.uri === uri); if (!candidate) return null; const matched = collection.coverage.selectedAlbums.find((entry) => entry.uri === uri); return <article key={uri} className="import-selected-album"><strong>{candidate.name}</strong><small>{candidate.artist} · {matchesText(matched?.matched ?? 0)} · {uniqueText(matched?.uniqueCoverage ?? 0)}</small><button type="button" onClick={() => void openPreview(candidate)}><Trans comment="Button: show the tracks of an album">Preview</Trans></button><button type="button" disabled={busy || loading} onClick={() => removeMatch(uri)}><Trans comment="Button: take an album out of the matches">Remove</Trans></button></article> })}</section>}
      <footer><button type="button" onClick={onCancel}><Trans comment="Button: close this dialog">Close</Trans></button></footer>
    </>}
  </ModalDialog>
}

function AcceptAllDialog({ albumEntities, trackEntities, busy, onCancel, onConfirm }: { albumEntities: number; trackEntities: number; busy: boolean; onCancel: () => void; onConfirm: () => void }) {
  return <ModalDialog className="import-confirm-dialog" labelledBy="import-confirm-title" onCancel={onCancel} onSubmit={onConfirm}>
    <h2 id="import-confirm-title"><Trans>Accept All Imports…</Trans></h2>
    <p><Trans>This will save <strong><Plural value={trackEntities} one="# track entity" other="# track entities" /></strong> and <strong><Plural value={albumEntities} one="# album entity" other="# album entities" /></strong> using the current choices.</Trans></p>
    <p className="muted"><Trans>Undecided rows use their best match. Sum is the default for each fuzzy target unless you chose another strategy. Retune applies this page by page and keeps partial progress if you leave or stop.</Trans></p>
    <footer><button type="button" disabled={busy} onClick={onCancel}><Trans>Cancel</Trans></button><button type="submit" className="primary" disabled={busy}><Trans>Accept All Imports</Trans></button></footer>
  </ModalDialog>
}

function KeyboardShortcutsDialog({ onCancel }: { onCancel: () => void }) {
  return <ModalDialog className="import-shortcuts-dialog" labelledBy="import-shortcuts-title" onCancel={onCancel}>
    <header><p className="eyebrow"><Trans>KEYBOARD SHORTCUTS</Trans></p><h2 id="import-shortcuts-title"><Trans>Last.fm importer controls</Trans></h2></header>
    <dl className="import-shortcuts-list"><dt>↑ / ↓</dt><dd><Trans>Move through the queue or mapping rows</Trans></dd><dt>Tab / Shift+Tab</dt><dd><Trans>Queue ↔ Last.fm source ↔ Spotify match</Trans></dd><dt>Enter</dt><dd><Trans>Open a queue batch or enter native controls</Trans></dd><dt>E</dt><dd><Trans>Open album matches or change a track match</Trans></dd><dt>Space</dt><dd><Trans>Toggle whole-album import or select a source row</Trans></dd><dt>S</dt><dd><Trans>Skip or resume the focused album</Trans></dd><dt>A</dt><dd><Trans>Accept mapped tracks</Trans></dd><dt>⌘ / Ctrl + Enter</dt><dd><Trans>Accept and archive the remainder</Trans></dd><dt>Esc</dt><dd><Trans>Exit control mode or close a dialog</Trans></dd><dt>?</dt><dd><Trans>Open this legend</Trans></dd></dl>
    <footer><button type="button" onClick={onCancel}><Trans comment="Button: close this dialog">Close</Trans></button></footer>
  </ModalDialog>
}

function FuzzyPanel({ rows, targetUri, resultCount, mode, expanded, locked, children, onMode, onToggle, onSeparate }: { rows: ImportSourceRow[]; targetUri: string; resultCount: number; mode: CountMode; expanded: boolean; locked: boolean; children: ReactNode; onMode: (mode: CountMode) => void; onToggle: () => void; onSeparate: (ids: string[]) => void }) {
  const texts = reviewTexts()
  const { sourceNameCount, resultCopy } = importCountMergePresentation(rows, mode, resultCount)
  const headingId = 'import-fuzzy-heading-' + rows[0].stableId.replace(/[^a-zA-Z0-9_-]/g, '-')
  const mergeId = headingId + '-details'
  const focusSeparatedRow = (id: string) => document.querySelector<HTMLElement>(`[data-import-source-id="${CSS.escape(id)}"] .import-source-cell`)?.focus({ preventScroll: true })
  const separateOne = (id: string, index: number) => {
    const remaining = rows.filter((row) => row.stableId !== id)
    const nextId = remaining[Math.min(index, remaining.length - 1)]?.stableId
    onSeparate([id])
    const next = nextId ? document.querySelector<HTMLButtonElement>(`[data-import-unmerge-id="${CSS.escape(nextId)}"]`) : null
    if (next) next.focus({ preventScroll: true }); else focusSeparatedRow(id)
  }
  return <section className="import-fuzzy-panel" aria-labelledby={headingId}>
    <div className="import-fuzzy-heading">
      <h3 id={headingId}>{texts.countMerge}</h3>
      <span>{texts.sourceNames(sourceNameCount)}</span>
      <strong>{texts.plays(resultCount)}</strong>
      {locked && <small className="muted">{texts.lockedAfterImport}</small>}
      <div className="import-fuzzy-actions"><button type="button" className="text-button" aria-expanded={expanded} aria-controls={mergeId} onClick={onToggle}>{expanded ? texts.hideFlow : texts.showFlow}</button>
      {rows.length > 1 && <button type="button" className="text-button" title={texts.unmergeAllHint} onClick={() => { const firstId = rows[0].stableId; onSeparate(rows.map((row) => row.stableId)); focusSeparatedRow(firstId) }}>{texts.unmergeAll}</button>}</div>
    </div>
    {children}
    <div id={mergeId} className="import-fuzzy-merge" hidden={!expanded}>
      <ul className="import-fuzzy-sources" aria-label={texts.namesAndCounts}>{rows.flatMap((row, rowIndex) => row.variants.map((variant, index) => {
        const name = variant.artist + ' · ' + variant.album + ' · ' + variant.track
        return <li key={row.stableId + '-' + index}><span title={name} aria-label={name}>{variant.track}</span><strong>{formatNumber(variant.playCount)}</strong>{rows.length > 1 && index === 0 ? <button type="button" data-import-unmerge-id={row.stableId} aria-label={texts.unmerge(row.track)} title={texts.unmergeHint} onClick={() => separateOne(row.stableId, rowIndex)}>↶</button> : <span />}</li>
      }))}</ul>
      <div className="import-fuzzy-connector" aria-hidden="true" />
      <output className="import-fuzzy-result" aria-live="polite"><strong>{texts.plays(resultCount)}</strong><small>{resultCopy}</small></output>
    </div>
    <fieldset disabled={locked} className="import-fuzzy-strategies" aria-label={texts.strategy(targetUri)} title={texts.strategyHint}><legend>{texts.playCounts}</legend>{(['sum', 'overwrite', 'zero'] as CountMode[]).map((value) => <label key={value}><input type="radio" name={'fuzzy-' + rows[0].stableId} checked={mode === value} onChange={() => onMode(value)} />{texts.countModes[value]}</label>)}</fieldset>
  </section>
}

function LibraryMatchDetails({ info, kind }: { info?: LibraryMatchInfo; kind: 'Track' | 'Album' }) {
  if (!info || (!info.inLibrary && !info.albumInLibrary && !info.genres.length && info.playCount === null && info.rating === null)) return null
  const texts = reviewTexts()
  const membership = kind === 'Album' ? info.inLibrary ? texts.albumInLibrary : null : info.albumInLibrary ? texts.trackAndAlbumInLibrary : info.inLibrary ? texts.trackInLibrary : null
  return <small className="import-library-metadata" role="group" aria-label={texts.libraryMetadata[kind]}>
    {membership && <span className="import-library-badge">{membership}</span>}
    {info.genres.length > 0 && <span>{texts.genre(info.genres.join(' / '))}</span>}
    {info.playCount !== null && <span>{(kind === 'Album' ? texts.trackPlayCount : texts.playCount)(formatNumber(info.playCount))}</span>}
    {info.rating !== null && <span className="import-library-rating" aria-label={texts.ratingLabel(formatNumber(info.rating))}>{texts.rating('★'.repeat(info.rating))}</span>}
  </small>
}

function ImporterRow({ playback, item, rowNumber, selected, highlighted, needsMatch, collection, ambiguousChoices, libraryMatches, onSelect, onToggle, onChangeTrack, onUseTrack, onError, showQuery, locked }: { playback: ImporterPlayback | null; item: PageItem; rowNumber: number; selected: boolean; highlighted: boolean; needsMatch: boolean; collection: boolean; ambiguousChoices: CollectionAmbiguousChoice[]; libraryMatches?: Record<string, LibraryMatchInfo>; onSelect: (event: ReactMouseEvent<HTMLDivElement>) => void; onToggle: () => void; onChangeTrack: () => void; onUseTrack: (uri: string) => void; onError: (error: unknown) => void; showQuery: boolean; locked: boolean }) {
  const texts = reviewTexts()
  const match = item.matchResult
  const track = matchedTrack(item)
  const isPlaying = Boolean(track && playback?.uri === track.uri && playback.isPlaying)
  const playLabel = track ? (isPlaying ? texts.pauseTrack : texts.playTrack)(track.name) : undefined
  const displayedSearchTerm = collection && !track ? trackPickerQuery(item.source) : match?.searchTerm
  const suggestion = suggestedCandidate(item)
  const trackConfidence = item.confidence ?? 'low'
  const imported = item.decision.status === 'done'
  const reviewable = ['pending', 'skipped'].includes(item.decision.status)
  const disabled = locked || !reviewable
  return <article className={`import-track-row${highlighted ? ' selected' : ''}`} data-review-status={item.decision.status} data-import-source-id={item.source.stableId}>
    <div className="import-source-cell import-nav-target" data-import-nav="source" data-import-row={rowNumber} tabIndex={0} aria-label={texts.source(item.source.track)} aria-keyshortcuts={IMPORT_NAV_KEYS} onClick={(event) => { if (!(event.target as Element).closest('button,input,select,textarea,a,label,[contenteditable="true"]')) onSelect(event) }}><span className="import-mapped-status"><input type="checkbox" checked={selected} disabled={disabled} onChange={onToggle} aria-label={texts.select(item.source.track)} /></span><div className="import-track-copy"><strong>{item.source.track}</strong><small>{texts.plays(item.source.playCount)} · {texts.last(formatDate(item.source.latest))}</small>{imported && <small className="import-completed-copy">{texts.imported}</small>}</div></div>
    <div className={`import-match-cell import-nav-target${track ? ' has-play-button' : ''}${needsMatch ? ' needs-action' : ''}`} data-import-nav="match" data-import-row={rowNumber} tabIndex={0} aria-label={texts.match(item.source.track)} aria-keyshortcuts={IMPORT_NAV_KEYS}>{track && <button type="button" className="import-play-button" aria-label={playLabel} title={playLabel} onClick={() => { void lastfmGateway.playTrack(track).catch(onError) }}><span aria-hidden="true">{isPlaying ? '⏸' : '▶'}</span>{isPlaying ? texts.pause : texts.play}</button>}{track ? <><strong>{track.name}</strong><small>{texts.artist(track.artist)}{track.album && ` · ${texts.album(track.album)}`}{track.durationSecs > 0 && ` · ${texts.length(formatTime(track.durationSecs))}`}</small><span className={`confidence ${trackConfidence}`}>{confidenceLabel(trackConfidence)}</span>{collection && trackConfidence === 'exact' && !imported && <span className="import-strong-match">{texts.strongMatch}</span>}{imported && <span className="import-completed-badge">{texts.alreadyImported}</span>}<LibraryMatchDetails info={libraryMatches?.[track.uri]} kind="Track" /></> : ambiguousChoices.length ? <><strong className="import-action-required">{texts.multipleMatches}</strong><small>{texts.chooseForRow}</small><select className="import-ambiguity-select" aria-label={texts.chooseMatch(item.source.track)} value="" disabled={disabled} onChange={(event) => { if (event.target.value) onUseTrack(event.target.value) }}><option value="" disabled>{texts.chooseTrack}</option>{ambiguousChoices.map((choice) => <option key={choice.uri} value={choice.uri}>{choice.track} · {choice.durationSecs ? formatTime(choice.durationSecs) : '—'}{choice.artist ? ` — ${choice.artist}` : ''} — {choice.album}{choice.recommended ? ` — ${texts.recommended}` : ''}</option>)}</select></> : suggestion ? <><strong>{suggestion.name}</strong><small>{suggestion.artist} · {suggestion.trackAlbums[0] || texts.trackResult}</small><span className="import-suggestion-label">{texts.suggested}</span><button type="button" className="import-match-action" disabled={disabled} onClick={() => onUseTrack(suggestion.uri)}>{texts.useTrack}</button></> : needsMatch ? <><strong className="import-action-required">{texts.unmapped}</strong><small>{texts.leftForLater}</small></> : <small className="muted">{texts.noMatch}</small>}{showQuery && displayedSearchTerm && <code>q={displayedSearchTerm}</code>}<button type="button" className="text-button" disabled={disabled} onClick={onChangeTrack}>{texts.changeTrack}</button></div>
  </article>
}

function ImportGenreInput({ value, suggestions, disabled, onDraft, onCommit }: { value: string; suggestions: string[]; disabled: boolean; onDraft: (value: string) => void; onCommit: (value: string) => void }) {
  const { t } = useLingui()
  const [draft, setDraft] = useState(value)
  useEffect(() => {
    setDraft(value)
  }, [value])
  return <AutocompleteInput ariaLabel={t`Import genre`} disabled={disabled} suggestions={suggestions} value={draft} onValue={(next) => {
    setDraft(next)
    onDraft(next)
  }} onBlur={() => onCommit(draft)} onKeyDown={(event) => {
    if (event.key === 'Enter') {
      event.preventDefault()
      event.currentTarget.blur()
    }
  }} placeholder={t`No change`} />
}

function BatchNameEditor({ value, target, surface, editing, error, disabled, onBegin, onChange, onCommit, onCancel }: { value: string; target: BatchNameTarget; surface: BatchNameSurface; editing: BatchNameEdit | null; error?: string | null; disabled?: boolean; onBegin: () => void; onChange: (value: string) => void; onCommit: (value: string) => void; onCancel: () => void }) {
  const { t } = useLingui()
  const textarea = useRef<HTMLTextAreaElement>(null)
  const blurHandled = useRef(false)
  const cancelled = useRef(false)
  const active = editing?.batchId === target.batchId && editing.surface === surface
  useLayoutEffect(() => {
    if (!active) return
    blurHandled.current = false
    cancelled.current = false
    if (!textarea.current) return
    textarea.current.focus()
    if (editing?.selectAll) textarea.current.select()
  }, [active, editing?.selectAll])
  if (active) {
    const errorId = `import-batch-name-error-${target.batchId}`
    return <span className="import-batch-name-editor"><textarea ref={textarea} rows={1} maxLength={IMPORT_BATCH_NAME_MAX_LENGTH} aria-label={t`Batch name`} aria-invalid={Boolean(error)} aria-describedby={error ? errorId : undefined} value={editing.draft} disabled={disabled} onChange={(event) => { blurHandled.current = false; cancelled.current = false; onChange(event.currentTarget.value) }} onKeyDown={(event) => { if (event.key === 'Enter') { event.preventDefault(); blurHandled.current = true; onCommit(editing.draft) } else if (event.key === 'Escape') { event.preventDefault(); cancelled.current = true; onCancel() } }} onBlur={() => { if (blurHandled.current || cancelled.current) return; blurHandled.current = true; onCommit(editing.draft) }} /><small id={errorId} className="import-batch-name-error" role={error ? 'alert' : undefined}>{error}</small></span>
  }
  return <span className="import-batch-name-display"><span>{value}</span><button type="button" className="import-batch-name-pencil" aria-label={t`Rename ${value}`} title={t`Rename batch`} disabled={disabled} onClick={(event) => { event.stopPropagation(); onBegin() }}>✎</button></span>
}

type Editor = {
  scope: string
  batchId: number
  read: () => ReviewEdits
  resume: (page: PageView) => void
}

function ImportPage({ genreSuggestions, editor, playback, page, onApply, failed, showQueries, onRefresh, onNext, onApplied, onPrevious, onArchiveBatch, onIgnoreBatch, onError, onCollectionPage, onTabToQueue, onShortcuts, onStatus, onMutation, batchNameEdit, batchNameError, onBeginBatchRename, onChangeBatchName, onCommitBatchName, onCancelBatchRename }: { genreSuggestions: string[]; editor: RefObject<Editor | null>; playback: ImporterPlayback | null; page: PageView; onApply: (page: PageView, ids: string[], options: ReviewState, archiveRemainder: boolean) => Promise<ReviewReceipt | undefined>; failed: boolean; showQueries: boolean; onRefresh: (strict?: boolean) => Promise<ImportQueueItem[]>; onNext: (queue?: ImportQueueItem[], focusQueue?: boolean) => void; onApplied: (receipt: ReviewReceipt) => Promise<void>; onPrevious: () => void; onArchiveBatch: () => void; onIgnoreBatch: () => void; onError: (error: unknown) => void; onCollectionPage: (page: PageView) => void; onTabToQueue: () => boolean; onShortcuts: () => void; onStatus: ShortcutStatus; onMutation: (running: boolean) => void; batchNameEdit: BatchNameEdit | null; batchNameError: string | null; onBeginBatchRename: (target: BatchNameTarget, surface: BatchNameSurface) => void; onChangeBatchName: (value: string) => void; onCommitBatchName: (target: BatchNameTarget, value: string) => void; onCancelBatchRename: () => void }) {
  const { t } = useLingui()
  const selectedAlbumItem = selectedAlbumRow(page)
  const selectedAlbumUri = selectedAlbumItem?.matchResult?.selectedUri
  const [reviewDraft, setReview] = useState<ReviewState>(page.controls)
  const review = reviewDraft.wholeAlbum && !selectedAlbumUri ? { ...reviewDraft, wholeAlbum: false } : reviewDraft
  const [optionWrites] = useState(() => createDraftWrites(lastfmGateway.saveOptions))
  const genreDraft = useRef(review.genre)
  const genreEdited = useRef(false)
  const updateGenreDraft = useCallback((genre: string) => { genreDraft.current = genre; genreEdited.current = true }, [])
  useEffect(() => { genreDraft.current = review.genre }, [review.genre])
  const [applyState, setApplyState] = useState<'ready' | 'enqueueing' | 'loading' | 'error'>('ready')
  const [mutationBusy, setBusy] = useState(false)
  const busy = mutationBusy || applyState === 'loading'
  const [archiveRemainder, setArchiveRemainder] = useState(false)
  const [picker, setPicker] = useState<PickerState | null>(null)
  const [collectionDialogOpen, setCollectionDialogOpen] = useState(false)
  const [collectionPreviewUri, setCollectionPreviewUri] = useState<string>()
  const [selectedAlbumsExpanded, setSelectedAlbumsExpanded] = useState(true)
  const selectedAlbums = useRef<HTMLDetailsElement>(null)
  const [separateSourceIds, setSeparateSourceIds] = useState<Set<string>>(new Set())
  const [collapsedFuzzy, setCollapsedFuzzy] = useState<Set<string>>(new Set())
  const [pageError, setPageError] = useState<string>()
  const [rowSelection, setRowSelection] = useState<ImportRowSelection>({ ids: new Set(), anchor: null })
  const [selectionTouched, setSelectionTouched] = useState(false)
  const [rowSort, setRowSort] = useState<ImportRowSort>('plays')
  // Capture only when refreshing this detail. New gestures replace the
  // handle so a late read cannot restore an older selection or option.
  useLayoutEffect(() => {
    editor.current = {
      scope: reviewDraft.scope,
      batchId: page.batchId,
      read: () => ({
        controls: { ...reviewDraft, genre: genreDraft.current },
        genreEdited: genreEdited.current,
        selectedIds: selectionTouched ? [...rowSelection.ids] : undefined,
      }),
      resume: next => {
        if (next.controls.scope !== reviewDraft.scope) return
        setReview(genreEdited.current ? { ...next.controls, genre: genreDraft.current } : next.controls)
        if (next.draft.selected) {
          const ids = new Set(next.draft.selected.map(i => next.rows[i].source.stableId))
          setRowSelection(({ anchor }) => ({ ids, anchor: anchor && ids.has(anchor) ? anchor : null }))
        }
      },
    }
    return () => { editor.current = null }
  }, [editor, page.batchId, reviewDraft, selectionTouched, rowSelection])
  useEffect(() => {
    // A new scope remounts this editor. Command responses within the same
    // scope may change album availability or suggest an untouched genre.
    setReview(current => {
      const genre = genreEdited.current ? current.genre : page.controls.genre
      const wholeAlbum = current.wholeAlbum && Boolean(selectedAlbumUri)
      return genre === current.genre && wholeAlbum === current.wholeAlbum ? current : { ...current, genre, wholeAlbum }
    })
    setApplyState('ready')
    if (!page.collection) { setCollectionDialogOpen(false); setCollectionPreviewUri(undefined) }
  }, [page.controls, page.collection, selectedAlbumUri])
  const withGenreDraft = (next: ReviewState): ReviewState => next.genre === genreDraft.current ? next : { ...next, genre: genreDraft.current }
  const saveOptions = (next: ReviewState) => optionWrites.save(page, withGenreDraft(next))
  const persist = async (next: ReviewState, refreshQueue = false) => {
    next = withGenreDraft(next)
    setReview(next)
    try {
      const latest = await saveOptions(next)
      if (refreshQueue && latest) await onRefresh()
    } catch (error) { onError(error) }
  }
  const persistGenre = (genre: string) => {
    const next = { ...review, genre }
    if (genre !== review.genre) setReview(next)
    void saveOptions(next).catch(onError)
  }
  const run = async (request: () => Promise<unknown>, onSuccess: (queue: ImportQueueItem[]) => void = () => {}): Promise<boolean> => {
    setBusy(true)
    onMutation(true)
    try {
      return await runCheckedImportMutation(request, () => onRefresh(true), onSuccess, onError)
    } finally { onMutation(false); setBusy(false) }
  }
  const runPageMutation = async (request: () => Promise<PageView | null>): Promise<PageView | null> => {
    setBusy(true)
    onMutation(true)
    try {
      const next = await request()
      if (next) onCollectionPage(next)
      return next
    } catch (error) { onError(error); return null } finally { onMutation(false); setBusy(false) }
  }
  const canResumeAlbum = page.draft.toggle === 'restore'
  const toggleAlbumSkip = async () => {
    const action = page.draft.toggle
    if (!action) return
    await run(() => lastfmGateway.review({ batchId: page.batchId, action, artist: page.artist, album: page.album }), (nextQueue) => {
      onStatus(() => page.customBatch
        ? action === 'restore' ? t`Batch resumed.` : t`Batch skipped. Press S again to resume it.`
        : action === 'restore' ? t`Album resumed.` : t`Album skipped. Press S again to resume it.`)
      if (importAlbumActionAdvances(action)) onNext(nextQueue)
    })
  }
  const toggleBatchArchive = async () => {
    if (!page.archived) {
      onArchiveBatch()
      return
    }
    const action: ReviewAction = page.archived ? 'unarchive-batch' : 'archive-batch'
    await run(() => lastfmGateway.review({ batchId: page.batchId, action, artist: page.artist, album: page.album }), (nextQueue) => {
      onStatus(() => page.archived ? t`Batch returned to the import queue.` : t`Batch archived.`)
      onNext(nextQueue, true)
    })
  }
  const apply = async (shouldArchiveRemainder = false) => {
    if (!selectedMappedIds.length) {
      onStatus(() => t`Map at least one source track before accepting.`)
      return
    }
    setBusy(true)
    onMutation(true)
    let receipt: ReviewReceipt | undefined
    try {
      const currentReview = withGenreDraft(review)
      setArchiveRemainder(shouldArchiveRemainder)
      setReview(currentReview)
      setPageError(undefined)
      setApplyState('enqueueing')
      receipt = await optionWrites.accept(currentReview.scope, () => onApply(page, selectedMappedIds, currentReview, shouldArchiveRemainder))
      setApplyState(receipt ? 'loading' : 'ready')
    } catch (error) { setApplyState('error'); setPageError(refusal(t`Couldn’t accept this batch.`, error)) } finally { onMutation(false); setBusy(false) }
    if (receipt) await onApplied(receipt)
  }
  const retry = async () => {
    setBusy(true)
    onMutation(true)
    try {
      setPageError(undefined)
      setApplyState('enqueueing')
      await lastfmGateway.retryApply(page.batchId)
      setApplyState('ready')
    } catch (error) {
      setApplyState('error')
      setPageError(refusal(t`Couldn’t retry this batch.`, error))
    } finally {
      onMutation(false)
      setBusy(false)
    }
  }
  const pickerItem = picker ? page.rows.find((item) => item.source.stableId === picker.sourceId) : undefined
  const pickerMatch = pickerItem?.matchResult
  const pickerIds = picker?.sourceIds
  const pickerCandidatePool = useMemo(() => pickerIds ? pickerPool(page.rows, pickerIds) : [], [page.rows, pickerIds])
  const openTrackPicker = (sourceId: string) => {
    const item = page.rows.find((entry) => entry.source.stableId === sourceId)
    setPicker({ kind: 'track', sourceId, sourceIds: selectionTouched && selectedRowIds.length ? selectedRowIds : mergedIds(sourceId), query: item ? trackPickerQuery(item.source) : '' })
  }
  const openAlbumPicker = () => {
    const sourceId = page.rows[0]?.source.stableId ?? ''
    setPicker({ kind: 'album', sourceId, sourceIds: [sourceId], query: page.album })
  }
  const openCollectionAlbums = (uri?: string) => { setCollectionPreviewUri(uri); setCollectionDialogOpen(true) }
  const activateCollection = async () => {
    const next = await runPageMutation(() => lastfmGateway.activateCollection(page))
    if (next) openCollectionAlbums()
  }
  const removeCollectionAlbum = async (uri: string) => {
    setBusy(true)
    onMutation(true)
    try {
      const next = await lastfmGateway.collectionRemoveAlbum(page.batchId, page.artist, uri)
      if (next) onCollectionPage(next)
    } catch (error) { onError(error) } finally { onMutation(false); setBusy(false) }
  }
  const searchPicker = async (query: string, preview: (albums: SearchAlbum[]) => void) => {
    if (!picker) return
    const activePicker = picker
    if (activePicker.kind === 'track') await runPageMutation(() => lastfmGateway.changeTrack(page.batchId, activePicker.sourceId, query))
    else await runPageMutation(() => lastfmGateway.changeAlbum(page.batchId, activePicker.sourceId, query, preview))
    setPicker((current) => current === activePicker ? { ...current, query } : current)
  }
  const choosePicker = async (uri: string) => {
    if (!picker) return
    const activePicker = picker
    const next = await runPageMutation(() => activePicker.kind === 'track'
      ? lastfmGateway.selectMatches(page.batchId, activePicker.sourceIds.map((id) => ({ id, uri })))
      : lastfmGateway.selectMatch(page.batchId, activePicker.sourceId, uri))
    if (next) {
      if (activePicker.kind === 'track' && selectionTouched) setRowSelection((current) => ({ ids: new Set([...current.ids, ...activePicker.sourceIds]), anchor: current.anchor }))
      setPicker((current) => current && current.kind === activePicker.kind && current.sourceId === activePicker.sourceId ? null : current)
    }
  }
  const intentChange = (key: 'importContent' | 'includeHistoricalPlayCounts', checked: boolean) => {
    const next = { ...review, [key]: checked }
    if (!validImportIntent(next.importContent, next.includeHistoricalPlayCounts)) return
    if (!next.importContent) next.wholeAlbum = false
    void persist(next, true)
  }
  const handleNavigationKeyDown = (event: ReactKeyboardEvent<HTMLElement>) => {
    const nav = importNavigationTarget(event.target)
    if (!nav) return
    const kind = importNavigationKind(nav)
    if (!kind) return
    const control = importControl(event.target)
    const modal = Boolean((event.target as Element).closest('[role="dialog"]'))
    if (event.key === 'Escape' && control && control !== nav && !modal) {
      event.preventDefault()
      event.stopPropagation()
      nav.focus()
      onStatus(() => t`Control mode ended.`)
      return
    }
    if (!canHandleImportShortcut({ key: event.key, navigationTarget: kind, control: Boolean(control && control !== nav), modal, altKey: event.altKey, ctrlKey: event.ctrlKey, metaKey: event.metaKey, shiftKey: event.shiftKey })) return
    if (kind === 'queue') return
    const row = Number(nav.dataset.importRow)
    if (!Number.isInteger(row)) return
    const move = event.key === 'ArrowUp' ? -1 : event.key === 'ArrowDown' ? 1 : 0
    if (move) {
      event.preventDefault()
      event.stopPropagation()
      const next = moveImportNavigationRow(row, visibleRows.length + 1, move)
      if (next !== row) {
        focusImporterTarget(kind, next)
      }
      return
    }
    if (event.key === 'Tab') {
      const next = kind === 'source' ? (event.shiftKey ? null : 'match') : (event.shiftKey ? 'source' : null)
      const moved = next ? focusImporterTarget(next, row) : onTabToQueue()
      if (moved) {
        event.preventDefault()
        event.stopPropagation()
      }
      return
    }
    event.preventDefault()
    event.stopPropagation()
    if (event.key === 'Enter') {
      if (!focusFirstImportControl(nav) && !(row === 0 && kind === 'source' && focusWholeAlbumControl())) onStatus(() => t`No native control in this mapping target.`)
      return
    }
    if (event.key === '?') {
      onShortcuts()
      return
    }
    if (failed) {
      if (event.key.toLowerCase() === 'a') void retry()
      else onStatus(() => t`Retry this failed batch before editing it.`)
      return
    }
    if (event.key.toLowerCase() === 'e') {
      const item = row === 0 ? undefined : visibleRows[row - 1]
      if (row === 0) {
        if (collection) openCollectionAlbums()
        else openAlbumPicker()
      }
      else if (item && ['pending', 'skipped'].includes(item.decision.status)) openTrackPicker(item.source.stableId)
      else onStatus(() => t`This source track is already done or ignored.`)
      return
    }
    if (event.key === ' ') {
      if (row === 0) {
        if (collection) onStatus(() => t`Use Import full album on each match to choose full albums.`)
        else if (!selectedAlbumUri) onStatus(() => t`Choose a Spotify album before importing the whole album.`)
        else if (!review.importContent) onStatus(() => t`Enable content import before selecting the whole album.`)
        else void persist({ ...review, wholeAlbum: !review.wholeAlbum }, true)
        return
      }
      const item = visibleRows[row - 1]
      if (!['pending', 'skipped'].includes(item.decision.status)) onStatus(() => t`This source track cannot be selected.`)
      else toggleRow(item.source.stableId)
      return
    }
    if (event.key.toLowerCase() === 's') {
      if (!page.draft.toggle) onStatus(() => t`This album is done or ignored; nothing changed.`)
      else void toggleAlbumSkip()
      return
    }
    if (event.key.toLowerCase() === 'a') void apply()
  }
  const selectedAlbumCandidate = selectedAlbumItem?.matchResult?.candidates.find((candidate) => candidate.uri === selectedAlbumUri)
  const albumMatch = page.albumMatch
  const selectedAlbumName = selectedAlbumCandidate?.name ?? t`Choose a release`
  const mappedIds = useMemo(() => page.draft.mapped.map(i => page.rows[i].source.stableId), [page.draft, page.rows])
  const selectedMappedIds = selectionTouched ? mappedIds.filter((id) => rowSelection.ids.has(id)) : mappedIds
  const requiredMatchIds = useMemo(() => page.draft.missing.map(i => page.rows[i].source.stableId), [page.draft, page.rows])
  const requiredMatches = useMemo(() => new Set(requiredMatchIds), [requiredMatchIds])
  const collection = page.collection !== null
  const collectionMatches = page.collection
  const selectedCollectionUris = collectionMatches ? selectedCollectionAlbumUris(collectionMatches.cachedAlbums, collectionMatches.selectedAlbumUris) : []
  const addedCollectionAlbums = collectionMatches?.cachedAlbums.filter((candidate) => selectedCollectionUris.includes(candidate.uri)) ?? []
  const selectedCollectionAlbumSummary = plural(selectedCollectionUris.length, { one: '# album added', other: '# albums added' })
  const wholeAlbumDisabled = busy || failed || !review.importContent || !selectedAlbumUri
  const orderedRows = useMemo(() => sortImportRows(page.rows, requiredMatchIds, rowSort), [page.rows, requiredMatchIds, rowSort])
  const { mergedRows, visibleRows } = useMemo(() => {
    const mergeMembers = new Map(Object.entries(page.fuzzyGroups).map(([target, ids]) => [target, new Set(ids)]))
    const mergeGroups = new Map<string, PageItem[]>()
    for (const item of orderedRows) {
      const target = matchedTrack(item)?.uri
      if (!target || separateSourceIds.has(item.source.stableId) || !mergeMembers.get(target)?.has(item.source.stableId)) continue
      const key = `${target}:${item.decision.status}`
      const group = mergeGroups.get(key) ?? []
      group.push(item)
      mergeGroups.set(key, group)
    }
    const mergedRows = new Map<string, PageItem[]>()
    for (const group of mergeGroups.values()) {
      if (group.length > 1 || group.some((item) => item.source.variants.length > 1)) {
        for (const item of group) mergedRows.set(item.source.stableId, group)
      }
    }
    const visibleRows = orderedRows.filter((item) => !mergedRows.has(item.source.stableId) || mergedRows.get(item.source.stableId)![0] === item)
    return { mergedRows, visibleRows }
  }, [orderedRows, page.fuzzyGroups, separateSourceIds])
  const mergedIds = (id: string) => mergedRows.get(id)?.map((item) => item.source.stableId) ?? [id]
  // Rust partitions every actionable row. Keep display order for shift-selection.
  const selectableIds = useMemo(() => {
    const actionable = new Set([...mappedIds, ...requiredMatchIds])
    return orderedRows.map(item => item.source.stableId).filter(id => actionable.has(id))
  }, [orderedRows, mappedIds, requiredMatchIds])
  const { selectable, accepted } = useMemo(() =>
    reviewSelection(selectableIds, mappedIds, selectionTouched ? rowSelection.ids : undefined),
  [selectableIds, mappedIds, selectionTouched, rowSelection.ids])
  const selectedRowIds = selectionTouched ? [...accepted] : []
  const allRowsSelected = selectableIds.length > 0 && accepted.size === selectableIds.length
  const selectRow = (id: string, event: ReactMouseEvent<HTMLDivElement>) => {
    if (busy || failed) return
    const visibleIds = visibleRows.filter((item) => selectable.has(item.source.stableId)).map((item) => item.source.stableId)
    const selected = new Set(visibleIds.filter((sourceId) => mergedIds(sourceId).some((member) => rowSelection.ids.has(member))))
    const next = selectImportRows(visibleIds, selected, rowSelection.anchor, id, event)
    setSelectionTouched(true)
    setRowSelection({ ...next, ids: new Set([...next.ids].flatMap(mergedIds)) })
  }
  const toggleRow = (id: string) => {
    setSelectionTouched(true)
    setRowSelection((current) => {
      const ids = new Set(selectionTouched ? current.ids : mappedIds)
      const members = mergedIds(id)
      if (members.some((member) => ids.has(member))) members.forEach((member) => ids.delete(member))
      else members.forEach((member) => ids.add(member))
      return { ids, anchor: id }
    })
  }
  const separateRows = (ids: string[]) => {
    flushSync(() => setSeparateSourceIds((current) => new Set([...current, ...ids])))
    onStatus(() => t`Original source rows shown. Spotify matches and play counts are unchanged.`)
  }
  const toggleAllRows = () => { setSelectionTouched(true); setRowSelection(allRowsSelected ? { ids: new Set(), anchor: null } : { ids: new Set(selectableIds), anchor: selectableIds[0] ?? null }) }
  const mapSelectedRows = () => {
    const sourceId = selectedRowIds[0]
    const item = page.rows.find((entry) => entry.source.stableId === sourceId)
    if (sourceId && item) setPicker({ kind: 'track', sourceId, sourceIds: selectedRowIds, query: trackPickerQuery(item.source) })
  }
  const summary = collection ? collectionSummary(page) : null
  const suggestedMatches = collection ? orderedRows.flatMap((item) => {
    if (!['pending', 'skipped'].includes(item.decision.status)) return []
    const suggestion = suggestedCandidate(item)
    return suggestion ? [{ id: item.source.stableId, uri: suggestion.uri }] : []
  }) : []
  const applySuggestedMatches = async () => {
    const next = await runPageMutation(() => lastfmGateway.selectMatches(page.batchId, suggestedMatches))
    if (next) {
      if (selectionTouched) setRowSelection((current) => ({ ids: new Set([...current.ids, ...suggestedMatches.map(({ id }) => id)]), anchor: current.anchor }))
      onStatus(() => plural(suggestedMatches.length, { one: '# suggested match selected.', other: '# suggested matches selected.' }))
    }
  }
  const { artist } = page
  const [batchNumber, batchCount, selectedRowCount] = [page.pageNumber, page.pageCount, selectedRowIds.length].map(formatNumber)
  const sourceTracks = plural(page.rows.length, { one: '# source track', other: '# source tracks' })
  // Release-shaped batches can opt into the same collection workflow used by
  // batches without Last.fm album metadata.
  return <section className="import-review" aria-labelledby="import-review-title" aria-busy={applyState === 'enqueueing' || applyState === 'loading'} onKeyDown={handleNavigationKeyDown}>
    <header className="import-review-header"><div><p className="eyebrow">{page.artist}</p><h2 id="import-review-title"><BatchNameEditor value={importPageTitle(page)} target={page} surface="detail" editing={batchNameEdit} error={batchNameError} disabled={busy || failed || page.archived} onBegin={() => onBeginBatchRename(page, 'detail')} onChange={onChangeBatchName} onCommit={(name) => onCommitBatchName(page, name)} onCancel={onCancelBatchRename} /></h2><p className="import-page-meta">{sourceTracks} · {plural(page.rows.reduce((total, item) => total + item.source.playCount, 0), { one: '# play', other: '# plays' })}</p>{collection && <><p className="import-collection-note">{page.customBatch ? t`You combined these Last.fm batches. Added Spotify albums constrain and rerank all of their track choices together.` : page.album ? t`This Last.fm release started with one Spotify match. Added Spotify albums can narrow and rerank its track choices.` : t`Last.fm supplied no album metadata. Tracks are matched individually. Added Spotify albums can narrow the choices.`}</p>{summary && <div className="import-collection-summary">{summary.imported > 0 && <span className="is-imported">{plural(summary.imported, { one: '# track imported', other: '# tracks imported' })}</span>}<span className="is-automatic">{t({ message: plural(summary.automatic, { one: '# automatically selected', other: '# automatically selected' }), comment: 'Tracks whose match was sure enough' })}</span><span className="is-suggested">{t({ message: plural(summary.suggested, { one: '# suggested', other: '# suggested' }), comment: 'Tracks with a match that is only a suggestion' })}</span><span className="needs-review">{t({ message: plural(summary.needsReview, { one: '# needs review', other: '# need review' }), comment: 'Tracks' })}</span></div>}</>}</div><div className="import-page-actions"><button type="button" disabled={busy || failed || page.pageNumber <= 1} aria-label={t`Previous batch`} onClick={onPrevious}>‹</button><span><Trans>Batch {batchNumber} of {batchCount}</Trans></span><button type="button" disabled={busy || failed || page.pageNumber >= page.pageCount} aria-label={t`Next batch`} onClick={() => onNext()}>›</button>{page.archived ? <button type="button" disabled={busy || failed} onClick={() => void toggleBatchArchive()}><Trans>Unarchive Batch</Trans></button> : <>{!collection && <><button type="button" disabled={busy || failed} onClick={openAlbumPicker}><Trans>Change Album…</Trans></button><button type="button" disabled={busy || failed} onClick={() => void activateCollection()}><Trans>Add Album…</Trans></button></>}<button type="button" disabled={busy || failed} onClick={() => void toggleAlbumSkip()}>{page.customBatch ? canResumeAlbum ? t`Resume Batch` : t`Skip Batch` : canResumeAlbum ? t`Resume Album` : t`Skip Album`}</button>{!page.customBatch && <><button type="button" disabled={busy || failed} onClick={onIgnoreBatch}><Trans>Ignore batch</Trans></button><button type="button" disabled={busy || failed} onClick={() => void run(() => lastfmGateway.review({ batchId: page.batchId, action: 'ignore-artist', artist: page.artist, album: page.album }), onNext)}><Trans>Ignore Artist</Trans></button></>}</>}</div></header>
    {page.archived ? <section className="import-archived"><strong><Trans>Archived batch</Trans></strong><span><Trans>This batch is out of the import queue and excluded from Accept All. Unarchive it to keep matching or import it.</Trans></span></section> : <><div className="import-album-strip"><div className="import-nav-target" data-import-nav="source" data-import-row="0" tabIndex={0} aria-label={t`Last.fm album source`} aria-keyshortcuts={IMPORT_NAV_KEYS}><p>{collection && !page.album && !page.customBatch ? t`WHAT LAST.FM SUPPLIED` : t`WHAT I’M IMPORTING`}</p><strong>{importPageTitle(page)}</strong><small>{page.customBatch ? `${artist} · ${plural(page.albumLabelCount ?? 0, { one: '# source album', other: '# source albums' })} · ${sourceTracks}` : collection && !page.album ? `${artist} · ${t`no album metadata`} · ${plural(page.rows.length, { one: '# source track matched individually', other: '# source tracks matched individually' })}` : `${artist} · ${sourceTracks}${collection ? ` · ${t({ message: 'matched across Spotify albums', comment: 'After a number of tracks: “6 source tracks · matched across Spotify albums”' })}` : ''}`}</small></div>{collection ? <div className="import-nav-target" data-import-nav="match" data-import-row="0" tabIndex={0} aria-label={t`Spotify album matches`} aria-keyshortcuts={IMPORT_NAV_KEYS}><p><Trans>SPOTIFY ALBUM MATCHES</Trans></p><strong>{selectedCollectionUris.length ? selectedCollectionAlbumSummary : t`No album matches yet`}</strong><small>{collectionMatches ? collectionCoverageStatus(collectionMatches.coverage) : t`Search Spotify to build a match set`}</small><button type="button" disabled={busy || failed} onClick={() => openCollectionAlbums()}>{page.album ? t`Manage Albums…` : t`Add albums…`}</button></div> : <div className="import-nav-target" data-import-nav="match" data-import-row="0" tabIndex={0} aria-label={t`Spotify album match`} aria-keyshortcuts={IMPORT_NAV_KEYS}><p><Trans>SPOTIFY MATCH</Trans></p><strong>{selectedAlbumName}</strong><small>{selectedAlbumCandidate ? relationLabel(selectedAlbumCandidate.relation) : t`No release selected`}</small>{albumMatch?.strong && <span className="import-strong-match" role="status"><Trans>STRONG MATCH</Trans>{albumMatch.extraTrackCount ? ` · ${plural(albumMatch.extraTrackCount, { one: '# extra Spotify track', other: '# extra Spotify tracks' })}` : ''}</span>}{selectedAlbumUri && <LibraryMatchDetails info={page.libraryMatches?.[selectedAlbumUri]} kind="Album" />}<button type="button" disabled={busy || failed} onClick={openAlbumPicker}><Trans>Change Album…</Trans></button></div>}</div>
    {collection && collectionMatches && selectedCollectionUris.length > 0 && <><details ref={selectedAlbums} className="import-selected-album-cards" open={selectedAlbumsExpanded} onToggle={(event) => setSelectedAlbumsExpanded(event.currentTarget.open)}><summary><strong>{selectedCollectionAlbumSummary}</strong><small>{collectionCoverageStatus(collectionMatches.coverage)}</small></summary>{selectedCollectionUris.map((uri) => { const candidate = collectionMatches.cachedAlbums.find((entry) => entry.uri === uri); const coverage = collectionMatches.coverage.selectedAlbums.find((entry) => entry.uri === uri); if (!candidate) return null; const { name } = candidate; const metadata = [candidate.artist, candidate.releaseDate?.slice(0, 4), candidate.albumType && albumTypeName(candidate.albumType)].filter(Boolean).join(' · '); const importAlbum = collectionMatches.fullAlbumUris.includes(uri); return <article className="import-selected-album-card" key={uri}><div className="import-selected-album-art">{candidate.imageUrl ? <img src={candidate.imageUrl} alt="" /> : <span aria-hidden="true">♪</span>}</div><div className="import-selected-album-copy"><strong>{candidate.name}</strong><small>{metadata} · {matchesText(coverage?.matched ?? 0)} · {uniqueText(coverage?.uniqueCoverage ?? 0)}</small><LibraryMatchDetails info={page.libraryMatches?.[uri]} kind="Album" /></div><span className="import-album-source"><Trans>MATCH SET</Trans></span><label className="import-album-import-option"><input type="checkbox" aria-label={t`Import full album: ${name}`} checked={importAlbum} disabled={busy || failed || !review.importContent} onChange={(event) => { const enabled = event.currentTarget.checked; void runPageMutation(() => lastfmGateway.collectionSetAlbumImport(page.batchId, page.artist, uri, enabled)) }} /><span><span><Trans>Import full album</Trans></span><small>{importAlbum ? t`Full album` : t`Matched tracks only`}</small></span></label><button type="button" disabled={busy || failed} onClick={() => openCollectionAlbums(uri)}><Trans comment="Button: show the tracks of an album">Preview</Trans></button><button type="button" disabled={busy || failed} onClick={() => void removeCollectionAlbum(uri)}><Trans comment="Button: take an album out of the matches">Remove</Trans></button></article> })}</details>{selectedAlbumsExpanded && <VerticalResizeHandle target={selectedAlbums} label={t`Resize album matches`} minHeight={58} />}</>}
    <div className="import-options" role="group" aria-label={t`Import options`}><label><input type="checkbox" aria-label={t`Import tracks and albums found in history`} checked={review.importContent} disabled={busy || failed || (!review.includeHistoricalPlayCounts && review.importContent)} onChange={(event) => intentChange('importContent', event.target.checked)} /> <Trans>Import tracks and albums found in history</Trans></label><label><input type="checkbox" aria-label={t`Include historical play counts`} checked={review.includeHistoricalPlayCounts} disabled={busy || failed || (!review.importContent && review.includeHistoricalPlayCounts)} onChange={(event) => intentChange('includeHistoricalPlayCounts', event.target.checked)} /> <Trans>Include historical play counts</Trans></label>{!collection && <label><input type="checkbox" data-import-whole-album aria-label={t`Import whole album`} checked={review.wholeAlbum} disabled={wholeAlbumDisabled} onChange={(event) => void persist({ ...review, wholeAlbum: event.target.checked }, true)} /> <Trans>Import whole album</Trans></label>}<label><Trans>Genre</Trans> <ImportGenreInput key={page.controls.scope} value={review.genre} suggestions={genreSuggestions} disabled={busy || failed} onDraft={updateGenreDraft} onCommit={persistGenre} /></label><label><Trans>Rating</Trans> <select aria-label={t`Import rating`} disabled={busy || failed} value={review.rating ?? ''} onChange={(event) => void persist({ ...review, rating: event.target.value ? Number(event.target.value) : null })}><option value="">{t`No change`}</option>{[1, 2, 3, 4, 5].map((rating) => <option key={rating} value={rating}>{'★'.repeat(rating)}</option>)}</select></label></div>
    <div className="import-track-actions"><button type="button" disabled={busy || failed || !selectableIds.length} onClick={toggleAllRows}>{allRowsSelected ? t`Clear selection` : t`Select all rows`}</button><select aria-label={t`Track order`} disabled={busy || failed} value={rowSort} onChange={(event) => setRowSort(event.currentTarget.value as ImportRowSort)}><option value="plays">{t`Most plays to import`}</option><option value="lastPlayed">{t`Last played`}</option><option value="track">{t`Track A–Z`}</option><option value="source">{t`Original order`}</option></select><button type="button" disabled={busy || failed || selectedRowIds.length < 2} onClick={mapSelectedRows}><Trans>Map selected ({selectedRowCount})…</Trans></button>{separateSourceIds.size > 0 && <button type="button" onClick={() => { flushSync(() => setSeparateSourceIds(new Set())); focusImporterTarget('source', 1) }}><Trans>Merge matching rows</Trans></button>}<span><Trans>Checked mapped rows are accepted; the remainder stays queued or is archived.</Trans></span></div>
    <div className="import-track-list">{visibleRows.map((item, index) => {
      const group = mergedRows.get(item.source.stableId)
      const target = matchedTrack(item)?.uri
      const source = group ? { ...item.source, playCount: group.reduce((total, entry) => total + entry.source.playCount, 0), latest: group.reduce((latest, entry) => Math.max(latest, entry.source.latest), 0) } : item.source
      const ambiguousChoices = (item.ambiguousChoices ?? []).map((choice) => {
        const album = collectionMatches!.cachedAlbums[choice.album]
        const index = choice.track
        return {
          uri: album.trackUris[index], artist: album.trackArtists?.[index] || album.artist || '',
          track: album.trackNames[index] || reviewTexts().numbered(formatNumber(index + 1)), durationSecs: album.trackDurations?.[index] || null,
          album: album.name, totalTracks: album.trackUris.length, projectedMatches: choice.projectedMatches, recommended: choice.recommended,
        }
      })
      const rowSelected = mergedIds(item.source.stableId).some((id) => accepted.has(id))
      const row = <ImporterRow playback={playback} key={item.source.stableId} item={{ ...item, source }} rowNumber={index + 1} selected={rowSelected} highlighted={selectionTouched && rowSelected} needsMatch={requiredMatches.has(item.source.stableId)} collection={collection} ambiguousChoices={ambiguousChoices} libraryMatches={page.libraryMatches} onError={onError} showQuery={showQueries} onSelect={(event) => selectRow(item.source.stableId, event)} onToggle={() => toggleRow(item.source.stableId)} onChangeTrack={() => openTrackPicker(item.source.stableId)} onUseTrack={(uri) => void runPageMutation(() => lastfmGateway.selectMatch(page.batchId, item.source.stableId, uri)).then((next) => { if (next && selectionTouched) setRowSelection((current) => ({ ids: new Set([...current.ids, ...mergedIds(item.source.stableId)]), anchor: current.anchor })) })} locked={failed || busy} />
      return group && target ? <FuzzyPanel key={item.source.stableId} rows={group.map((entry) => entry.source)} targetUri={target} resultCount={page.resolvedCounts[target]} mode={page.countModes[target] ?? 'sum'} locked={failed || busy || page.lockedCountModes.includes(target)} expanded={!collapsedFuzzy.has(target)} onMode={(mode) => void run(() => lastfmGateway.countMode(target, mode))} onToggle={() => setCollapsedFuzzy((current) => { const next = new Set(current); if (next.has(target)) next.delete(target); else next.add(target); return next })} onSeparate={separateRows}>{row}</FuzzyPanel> : row
    })}</div>
    {pageError && <ErrorNotice className="import-page-error" onDismiss={() => setPageError(undefined)}><span>{pageError}</span></ErrorNotice>}
    <footer className="import-review-footer"><span role="status">{applyState === 'enqueueing' ? t`Saving accepted batch…` : applyState === 'loading' ? t`Loading accepted changes…` : failed ? t`This batch failed and its choices are frozen.` : [t({ message: plural(selectedMappedIds.length, { one: '# selected', other: '# selected' }), comment: 'Tracks' }), t({ message: plural(mappedIds.length, { one: '# mapped', other: '# mapped' }), comment: 'Tracks with a match' }), t({ message: plural(requiredMatchIds.length, { one: '# unmapped', other: '# unmapped' }), comment: 'Tracks without a match' })].join(' · ')}</span><div>{failed ? <button type="button" className="primary" disabled={busy} onClick={() => void retry()}><Trans>Retry Apply</Trans></button> : <>{suggestedMatches.length > 0 && <button type="button" disabled={busy} onClick={() => void applySuggestedMatches()}>{plural(suggestedMatches.length, { one: 'Use # Suggestion', other: 'Use # Suggestions' })}</button>}<button type="button" disabled={busy} onClick={() => void toggleBatchArchive()}><Trans>Archive Batch</Trans></button><button type="button" disabled={busy || !selectedMappedIds.length} onClick={() => void apply()}>{!archiveRemainder && applyState === 'enqueueing' ? t`Saving…` : !archiveRemainder && applyState === 'loading' ? t`Loading…` : t({ message: 'Accept', comment: 'Button: accept the matches of this batch' })}</button><button type="button" className="primary" data-import-accept-archive aria-keyshortcuts="Meta+Enter Control+Enter" disabled={busy || !selectedMappedIds.length} onClick={() => void apply(true)}>{archiveRemainder && applyState === 'enqueueing' ? t`Saving…` : archiveRemainder && applyState === 'loading' ? t`Loading…` : t`Accept & Archive remainder`}</button></>}</div></footer>
    {collectionDialogOpen && collectionMatches && <CollectionAlbumDialog page={page} collection={collectionMatches} initialPreviewUri={collectionPreviewUri} busy={busy || failed} onCancel={() => { setCollectionDialogOpen(false); setCollectionPreviewUri(undefined) }} onPage={onCollectionPage} onError={onError} />}
    {picker && pickerItem && <MatchPickerDialog kind={picker.kind} targetCount={picker.sourceIds.length} query={picker.query} candidates={pickerCandidates(picker.kind, pickerCandidatePool)} selectedAlbums={collection ? addedCollectionAlbums : selectedAlbumCandidate ? [selectedAlbumCandidate] : []} selectedUri={pickerSelectedUri(picker.kind, picker.sourceId, pickerMatch?.selectedUri ?? null, pickerMatch?.trackMatches ?? {})} selectedConfidence={pickerMatch?.confidence ?? null} busy={busy || failed} onCancel={() => setPicker(null)} onSearch={searchPicker} onChoose={choosePicker} />}</>}
  </section>
}

const IMPORT_QUEUE_ROW_HEIGHT = 57
const IMPORT_QUEUE_OVERSCAN = 4

function VirtualQueue({ items, onRowsReady, onQueueError, selectedPage, selectedBatchPages, selectable, disabled, batchNameEdit, batchNameError, onOpen, onSelect, onSkip, onTab, onShortcuts, onBeginBatchRename, onChangeBatchName, onCommitBatchName, onCancelBatchRename }: { items: ImportQueueItem[]; onRowsReady: () => void; onQueueError: (error: unknown) => void; selectedPage: number | null; selectedBatchPages: Set<number>; selectable: boolean; disabled: boolean; batchNameEdit: BatchNameEdit | null; batchNameError: string | null; onOpen: (item: ImportQueueItem) => void; onSelect: (page: number, selected: boolean) => void; onSkip: (item: ImportQueueItem) => void; onTab: (shiftKey: boolean) => ImportQueueTabTarget | null; onShortcuts: () => void; onBeginBatchRename: (target: BatchNameTarget, surface: BatchNameSurface) => void; onChangeBatchName: (value: string) => void; onCommitBatchName: (target: BatchNameTarget, value: string) => void; onCancelBatchRename: () => void }) {
  const { t } = useLingui()
  const texts = queueTexts()
  const list = useRef<HTMLDivElement>(null)
  const frame = useRef<number | null>(null)
  const focusPending = useRef(false)
  const highlightedPageRef = useRef<number | null>(null)
  const [highlightedIndex, setHighlightedIndex] = useState(0)
  const [viewport, setViewport] = useState({ height: 0, scrollTop: 0 })
  const measure = useCallback(() => {
    const element = list.current
    if (!element) return
    const next = { height: element.clientHeight, scrollTop: element.scrollTop }
    setViewport((current) => {
      const currentRange = importQueueVisibleRange(items.length, current.scrollTop, current.height, IMPORT_QUEUE_ROW_HEIGHT, IMPORT_QUEUE_OVERSCAN)
      const nextRange = importQueueVisibleRange(items.length, next.scrollTop, next.height, IMPORT_QUEUE_ROW_HEIGHT, IMPORT_QUEUE_OVERSCAN)
      return currentRange.start === nextRange.start && currentRange.end === nextRange.end && currentRange.contentHeight === nextRange.contentHeight ? current : next
    })
  }, [items.length])
  const scheduleMeasure = useCallback(() => {
    if (frame.current !== null) return
    frame.current = window.requestAnimationFrame(() => {
      frame.current = null
      measure()
    })
  }, [measure])
  useEffect(() => {
    const element = list.current
    if (!element) return
    const observer = new ResizeObserver(scheduleMeasure)
    observer.observe(element)
    element.addEventListener('scroll', scheduleMeasure, { passive: true })
    scheduleMeasure()
    return () => {
      observer.disconnect()
      element.removeEventListener('scroll', scheduleMeasure)
      if (frame.current !== null) {
        window.cancelAnimationFrame(frame.current)
        frame.current = null
      }
    }
  }, [scheduleMeasure])
  const range = useMemo(() => importQueueVisibleRange(items.length, viewport.scrollTop, viewport.height, IMPORT_QUEUE_ROW_HEIGHT, IMPORT_QUEUE_OVERSCAN), [items.length, viewport])
  const [windowVersion, setWindowVersion] = useState(0)
  useEffect(() => {
    const snapshot = queueSnapshotOf(items)
    if (!snapshot) return
    const visible = items.slice(range.start, range.end)
    if (visible.every(item => snapshot.rows.has(item.page))) return
    const start = Math.max(0, range.start - 24)
    const pages = items.slice(start, Math.max(start + 96, range.end)).map(item => item.page)
    let current = true
    void readQueueWindow({ kind: 'rows', revision: snapshot.revision, pages }).then(response => {
      if (!current) return
      cacheQueueRows(snapshot, response.items)
      setWindowVersion(version => version + 1)
    }).catch(error => { if (current) onQueueError(error) })
    return () => { current = false }
  }, [items, range, onQueueError])
  useEffect(() => {
    setHighlightedIndex((current) => {
      const next = importQueueHighlightIndex(items, highlightedPageRef.current, selectedPage, current)
      highlightedPageRef.current = items[next]?.page ?? null
      return next
    })
  }, [items, selectedPage])
  useLayoutEffect(() => {
    const element = list.current
    if (!element || selectedPage === null) return
    const index = items.findIndex((item) => item.page === selectedPage)
    if (index < 0) return
    const top = index * IMPORT_QUEUE_ROW_HEIGHT
    const bottom = top + IMPORT_QUEUE_ROW_HEIGHT
    const visibleBottom = element.scrollTop + element.clientHeight
    const nextScrollTop = top < element.scrollTop ? top : bottom > visibleBottom ? bottom - element.clientHeight : null
    if (nextScrollTop !== null && nextScrollTop !== element.scrollTop) {
      element.scrollTop = Math.max(0, nextScrollTop)
      scheduleMeasure()
    }
  }, [items, scheduleMeasure, selectedPage])
  useLayoutEffect(() => {
    if (!focusPending.current) return
    const element = list.current
    if (!element) return
    const top = highlightedIndex * IMPORT_QUEUE_ROW_HEIGHT
    const bottom = top + IMPORT_QUEUE_ROW_HEIGHT
    const visibleBottom = element.scrollTop + element.clientHeight
    if (top < element.scrollTop || bottom > visibleBottom) {
      element.scrollTop = top < element.scrollTop ? top : bottom - element.clientHeight
      scheduleMeasure()
    }
    const target = element.querySelector<HTMLElement>(`[data-queue-index="${highlightedIndex}"]`)
    if (target) {
      focusPending.current = false
      target.focus()
    }
  }, [highlightedIndex, range, scheduleMeasure, windowVersion])
  // The selected button can mount after its detail request completes.
  useLayoutEffect(onRowsReady, [onRowsReady, range, windowVersion, items])
  const handleKeyDown = (event: ReactKeyboardEvent<HTMLButtonElement>, item: ImportQueueItem, index: number) => {
    const nav = importNavigationTarget(event.target)
    if (!nav || importNavigationKind(nav) !== 'queue') return
    const control = importControl(event.target)
    const modal = Boolean((event.target as Element).closest('[role="dialog"]'))
    if (!canHandleImportShortcut({ key: event.key, navigationTarget: 'queue', control: Boolean(control && control !== nav), modal, altKey: event.altKey, ctrlKey: event.ctrlKey, metaKey: event.metaKey, shiftKey: event.shiftKey })) return
    if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
      event.preventDefault()
      event.stopPropagation()
      const next = moveImportQueueIndex(index, items.length, event.key === 'ArrowUp' ? -1 : 1)
      if (next !== index) {
        focusPending.current = true
        highlightedPageRef.current = items[next]?.page ?? null
        setHighlightedIndex(next)
      }
      return
    }
    if (event.key === 'Tab') {
      const target = onTab(event.shiftKey)
      handleImportQueueTab(event, target)
      return
    }
    event.preventDefault()
    event.stopPropagation()
    if (event.key === 'Enter') onOpen(item)
    else if (event.key.toLowerCase() === 's') onSkip(item)
    else if (event.key === '?') onShortcuts()
  }
  return <div ref={list} className="import-queue-list" aria-label={t`Import queue`}>
    <div className="import-queue-canvas" style={{ height: range.contentHeight }}>
      <div className="import-queue-window" style={{ transform: `translateY(${range.offsetTop}px)` }}>
        {items.slice(range.start, range.end).map((entry, index) => {
          const item = displayQueueRow(entry, items)
          if (!item) return <div key={entry.page} className="import-queue-entry" aria-hidden="true" style={{ height: IMPORT_QUEUE_ROW_HEIGHT }} />
          const absoluteIndex = range.start + index
          const title = importPageTitle(item)
          const state = batchState(item)
          const status = state ? ` · ${state}` : ''
          const place = [formatNumber(absoluteIndex + 1), formatNumber(items.length), title, item.artist]
          const editing = batchNameEdit?.batchId === item.page && batchNameEdit.surface === 'queue'
          const target = { batchId: item.page, artist: item.artist, album: item.album, name: title, customBatch: item.customBatch }
          return <div className={`import-queue-entry${selectable ? '' : ' unselectable'}`} key={item.page}>
            {selectable && <label className="import-queue-select"><input type="checkbox" aria-label={texts.select(title, item.artist)} checked={selectedBatchPages.has(item.page)} disabled={disabled || item.status === 'failed'} onChange={(event) => onSelect(item.page, event.currentTarget.checked)} /></label>}
            {editing ? <div className={`import-queue-row editing${selectedPage === item.page ? ' selected' : ''}`}><BatchNameEditor value={title} target={target} surface="queue" editing={batchNameEdit} error={batchNameError} disabled={disabled} onBegin={() => onBeginBatchRename(target, 'queue')} onChange={onChangeBatchName} onCommit={(name) => onCommitBatchName(target, name)} onCancel={onCancelBatchRename} /><button type="button" data-import-nav="queue" data-queue-index={absoluteIndex} data-highlighted={highlightedIndex === absoluteIndex ? 'true' : undefined} aria-current={selectedPage === item.page ? 'true' : undefined} aria-keyshortcuts="ArrowUp ArrowDown Tab Shift+Tab Enter S ?" tabIndex={highlightedIndex === absoluteIndex ? 0 : -1} aria-label={texts.openBatch(...place)} disabled={disabled} className="import-queue-open" onFocus={() => { highlightedPageRef.current = item.page; setHighlightedIndex((current) => current === absoluteIndex ? current : absoluteIndex) }} onKeyDown={(event) => handleKeyDown(event, item, absoluteIndex)} onClick={() => { highlightedPageRef.current = item.page; setHighlightedIndex(absoluteIndex); onOpen(item) }}>{texts.open}</button></div> : <button type="button" data-import-nav="queue" data-queue-index={absoluteIndex} data-highlighted={highlightedIndex === absoluteIndex ? 'true' : undefined} aria-current={selectedPage === item.page ? 'true' : undefined} aria-keyshortcuts="ArrowUp ArrowDown Tab Shift+Tab Enter S ?" tabIndex={highlightedIndex === absoluteIndex ? 0 : -1} aria-label={`${texts.batch(...place)}, ${item.archived ? texts.archivedPlays(item.playCount) : texts.playsToImport(item.remainingPlayCount)}${item.importedPlayCount ? `, ${texts.playsAlreadyImported(item.importedPlayCount)}` : ''}${status}`} disabled={disabled} className={`import-queue-row${selectedPage === item.page ? ' selected' : ''}${highlightedIndex === absoluteIndex ? ' highlighted' : ''}`} onFocus={() => { highlightedPageRef.current = item.page; setHighlightedIndex((current) => current === absoluteIndex ? current : absoluteIndex) }} onKeyDown={(event) => handleKeyDown(event, item, absoluteIndex)} onClick={() => { highlightedPageRef.current = item.page; setHighlightedIndex(absoluteIndex); onOpen(item) }}><span className="import-queue-copy"><strong>{title}</strong><small>{item.problem ? texts.applyFailed(messageText(item.problem)) : `${item.artist} · ${texts.tracks(item.sourceCount)}${status}`}</small></span><span className="import-queue-count"><span className="plays-to-import">{item.archived ? texts.playsColumn(item.playCount) : texts.playsToImportColumn(item.remainingPlayCount)}</span>{item.importedPlayCount > 0 && <span className="plays-imported">{texts.playsImportedColumn(item.importedPlayCount)}</span>}</span></button>}
          </div>
        })}
      </div>
    </div>
  </div>
}

export function ImportQueueFilter({ value, onValue }: { value: string; onValue: (value: string) => void }) {
  const { t } = useLingui()
  const [draft, setDraft] = useState(value)
  const timer = useRef(0)
  const lastEdit = useRef(-Infinity)
  // The applied filter can lag behind typing; it must not replace the edit buffer.
  useEffect(() => () => window.clearTimeout(timer.current), [])
  const commit = (next: string) => {
    window.clearTimeout(timer.current)
    onValue(next)
  }
  return <input type="search" aria-label={t`Filter import queue`} placeholder={t({ message: 'Filter', comment: 'Placeholder of a field that filters a list' })} value={draft} onChange={(event) => {
    const next = event.currentTarget.value
    setDraft(next)
    window.clearTimeout(timer.current)
    const now = performance.now()
    const rapidEdit = now - lastEdit.current < 16
    lastEdit.current = now
    timer.current = window.setTimeout(() => onValue(next), rapidEdit ? 12 : 0)
  }} onBlur={() => commit(draft)} onKeyDown={(event) => {
    if (event.key === 'Enter') {
      event.preventDefault()
      commit(draft)
    }
  }} />
}

export default function LastFmImporter() {
  const { t } = useLingui()
  const [state, setState] = useState(emptyState)
  const [initialLoad, setInitialLoad] = useState<'loading' | 'ready' | 'error'>('loading')
  const [savedQueue, renderQueue] = useState<ImportQueueItem[]>([])
  // A second decision can finish before React commits the first render.
  // Publish rows to asynchronous continuations and the UI together.
  const latestQueue = useRef(savedQueue)
  const setQueue = useCallback((change: ImportQueueItem[] | ((current: ImportQueueItem[]) => ImportQueueItem[])) => {
    const rows = typeof change === 'function' ? change(latestQueue.current) : change
    latestQueue.current = rows
    renderQueue(rows)
  }, [])
  const [queueView, setQueueView] = useState<'active' | 'archives'>('active')
  const [queueFilter, setQueueFilter] = useState('')
  const filterDraft = useRef('')
  const filterGeneration = useRef(0)
  const pendingFilter = useRef<Promise<void> | null>(null)
  const reconcilingAccept = useRef(false)
  const [queueFilterReset, setQueueFilterReset] = useState(0)
  const pendingIgnores = useRef(new Set<number>())
  const pendingArchives = useRef(new Set<number>())
  const [archiving, setArchiving] = useState(new Set<number>())
  const detailInvalidated = useRef(false)
  const reviewEvents = useRef<{ count: number; revision?: number }>({ count: 0 })
  const installedReview = useRef<number | undefined>(undefined)
  const queue = useMemo(() => archiving.size ? bindQueue(savedQueue.map(item =>
    archiving.has(item.page) ? { ...item, archived: true, remaining: false, error: null } : item), savedQueue) : savedQueue, [savedQueue, archiving])
  const [ignoringBatches, setIgnoringBatches] = useState(new Set<number>())
  const [selectedBatchPages, setSelectedBatchPages] = useState<Set<number>>(() => new Set())
  const [sort, setSort] = useState<'plays' | 'artist' | 'batch' | 'lastPlayed'>('plays')
  const [playback, setPlayback] = useState<ImporterPlayback | null>(null)
  const [showQueries, setShowQueries] = useState(true)
  const [selection, setSelected] = useState<ImportQueueItem | null>(null)
  // A hidden selection still anchors Next after sorting or refreshing.
  const selected = useMemo(() => {
    if (!selection || !queueSnapshotOf(queue) || queue[selection.rank ?? -1]?.page === selection.page) return selection
    const entry = queue.find(item => item.page === selection.page)
    return entry ? { ...selection, rank: entry.rank } : selection
  }, [selection, queue])
  const [page, setPage] = useState<PageView | null>(null)
  const editor = useRef<Editor | null>(null)
  const [busy, setBusy] = useState(false)
  const [pageLoading, setPageLoading] = useState(false)
  const [error, setError] = useState<DisplayError | null>(null)
  const [acceptAllOpen, setAcceptAllOpen] = useState(false)
  const [acceptAllSummary, setAcceptAllSummary] = useState<{ albumEntities: number; trackEntities: number } | null>(null)
  const [shortcutsOpen, setShortcutsOpen] = useState(false)
  const [shortcutStatus, setShortcutStatus] = useState<{ text: () => string }>()
  const showStatus: ShortcutStatus = (text) => setShortcutStatus({ text })
  const [pendingDefaults, setPendingDefaults] = useState<LastFmImportDefaults>(emptyDefaults)
  const [pageMutationRunning, setPageMutationRunning] = useState(false)
  const [batchNameEdit, setBatchNameEdit] = useState<BatchNameEdit | null>(null)
  const [batchNameError, setBatchNameError] = useState<string | null>(null)
  const reportError = useCallback((_reason: unknown) => setError({ text: importErrors.operation }), [])
  const [genreSuggestions, setGenreSuggestions] = useState<string[] | null>(null)
  const needsGenres = page !== null && genreSuggestions === null
  useEffect(() => {
    if (!needsGenres) return
    let active = true
    libraryGateway.genreValues().then((values) => { if (active) setGenreSuggestions(values) }).catch((error) => { if (active) reportError(error) })
    return () => { active = false }
  }, [needsGenres, reportError])
  useEffect(() => {
    let active = true
    const subscription = subscribeThenSnapshot(
      (install) => listen<ImporterPlayback>(lastfmEvents.playback, ({ payload }) => { if (active) install(payload) }),
      lastfmGateway.playback,
      setPlayback,
      () => active,
    ).catch((reason) => { if (active) reportError(reason) })
    return () => { active = false; void subscription.then((stop) => stop?.()).catch(() => {}) }
  }, [reportError])
  const refreshGeneration = useRef(0)
  const pageRequestGeneration = useRef(0)
  const acceptAllRunning = useRef(false)
  const queueMutationRunning = useRef(false)
  const focusQueueAfterOpen = useRef(false)
  const advancingApply = useRef(false)
  const prefetchedTransition = useRef('')
  const orderedQueue = useMemo(() => sortImportQueue(queue, sort), [queue, sort])
  const activeQueue = useMemo(() => activeImportQueue(orderedQueue, ignoringBatches), [orderedQueue, ignoringBatches])
  const archiveQueue = useMemo(() => archivedImportQueue(orderedQueue), [orderedQueue])
  const visibleQueue = queueView === 'archives' ? archiveQueue : activeQueue
  // Queue edits replace the affected item, so unchanged rows can reuse their search text.
  // Replaced together with the filter, after a change of language too.
  const [searchText, setSearchText] = useState(queueSearchTexts)
  const filteredQueue = useMemo(() => filterImportQueue(visibleQueue, queueFilter, searchText), [visibleQueue, queueFilter, searchText])
  const selectableFilteredQueue = useMemo(() => queueView === 'active' ? filteredQueue.filter((item) => item.status !== 'failed') : [], [filteredQueue, queueView])
  const selectAllBatches = useRef<HTMLInputElement>(null)
  const selectedBatchIds = useMemo(() => selectedBatchPages.size ? activeQueue.filter((item) => item.status !== 'failed' && selectedBatchPages.has(item.page)).map((item) => item.page) : [], [activeQueue, selectedBatchPages])
  const selectedFilteredCount = selectedBatchPages.size ? selectableFilteredQueue.filter((item) => selectedBatchPages.has(item.page)).length : 0
  const allFilteredSelected = selectableFilteredQueue.length > 0 && selectedFilteredCount === selectableFilteredQueue.length
  useEffect(() => {
    if (selectAllBatches.current) selectAllBatches.current.indeterminate = selectedFilteredCount > 0 && !allFilteredSelected
  }, [allFilteredSelected, selectedFilteredCount])
  const queueSummary = useMemo(() => {
    let importedPlays = 0
    let importedBatches = 0
    let remainingPlays = 0
    let remaining = 0
    for (const item of queue) {
      importedPlays += item.importedPlayCount
      if (item.status === 'done' && item.importedPlayCount === item.playCount) importedBatches += 1
      if (item.remaining && !ignoringBatches.has(item.page)) {
        remainingPlays += item.remainingPlayCount
        remaining += 1
      }
    }
    return { importedPlays, importedBatches, remainingPlays, remaining }
  }, [queue, ignoringBatches])
  const selectedPage = selected?.page
  const selectedPageRef = useRef<number | undefined>(undefined)
  selectedPageRef.current = selectedPage
  const sortRef = useRef<'plays' | 'artist' | 'batch' | 'lastPlayed'>('plays')
  sortRef.current = sort
  const queueFilterRef = useRef('')
  queueFilterRef.current = queueFilter
  const queueViewRef = useRef<'active' | 'archives'>('active')
  queueViewRef.current = queueView
  // Optimistic edits must never become the base of a server patch.
  const confirmedQueue = useRef<ImportQueueItem[]>([])
  const [applyProjections] = useState(() => new WeakSet<ImportQueueItem[]>())
  const loadQueue = useCallback((generation: number, anchor = selectedPageRef.current) => loadImportQueue(
    () => isCurrentImportRefresh(generation, refreshGeneration),
    // An expired filter may never publish its matches. Reopen against the
    // user's current query, including during recovery from an expired cursor.
    { kind: 'open', sort: sortRef.current, query: filterDraft.current, states: stateWords(), archived: queueViewRef.current === 'archives', selected: anchor },
    confirmedQueue.current,
  ), [])
  const refresh = useCallback(async (strict = false, afterAccept = false): Promise<ImportQueueItem[]> => {
    const requestGeneration = beginImportRefresh(refreshGeneration)
    const startingPageGeneration = pageRequestGeneration.current
    const currentSelectedPage = selectedPageRef.current
    const currentSort = sortRef.current
    const query = filterDraft.current
    try {
      const { value: [nextState, nextQueue], applied } = await applyCurrentImportRefresh(requestGeneration, refreshGeneration, Promise.all([lastfmGateway.state(), loadQueue(requestGeneration)]), ([currentState, currentQueue]) => {
        if (afterAccept && query !== filterDraft.current) return
        setState(currentState)
        setShowQueries(currentState.searchTerms)
        confirmedQueue.current = currentQueue
        setQueue(currentQueue)
        setPendingDefaults(currentState.defaults)
      }, strict)
      if (!applied || query !== filterDraft.current) return nextQueue
      const orderedNextQueue = sortImportQueue(nextQueue, currentSort)
      const nextViewQueue = queueViewRef.current === 'archives' ? archivedImportQueue(orderedNextQueue) : activeImportQueue(orderedNextQueue, pendingIgnores.current)
      const navigableNextQueue = filterImportQueue(nextViewQueue, query)
      const focus = reviewCursor(queueSnapshotOf(nextQueue), currentSelectedPage, queueViewRef.current === 'archives')
      const targetPage = focus ? focus.selected : currentSelectedPage
      const current = targetPage == null ? undefined : navigableNextQueue.find((item) => item.page === targetPage)
      const firstRemaining = navigableNextQueue[0]
      const target = current ?? ((nextState.phase === 'review' || nextState.phase === 'done') ? firstRemaining : undefined)
      if (startingPageGeneration !== pageRequestGeneration.current) return nextQueue
      if (target) {
        const row = displayQueueRow(target, nextQueue) ?? await resolveQueueRow(target, nextQueue)
        if (startingPageGeneration !== pageRequestGeneration.current || !isCurrentImportRefresh(requestGeneration, refreshGeneration)) return nextQueue
        const batch = { batchId: row.page, artist: row.artist, album: row.album }
        if (afterAccept) {
          // Publish the replacement and its detail together. A new search can
          // still supersede this read without taking a new page generation.
          if (query !== filterDraft.current) return nextQueue
          const detail = await lastfmGateway.page(batch)
          if (query !== filterDraft.current || startingPageGeneration !== pageRequestGeneration.current ||
              !isCurrentImportRefresh(requestGeneration, refreshGeneration)) return nextQueue
          pageRequestGeneration.current++
          setSelected(row)
          setPage(pageWithQueuePosition(detail, navigableNextQueue))
        } else {
          setSelected(row)
          const pageGeneration = ++pageRequestGeneration.current
          const active = editor.current?.batchId === row.page ? editor.current : null
          await applyCurrentImportPageResponse(pageGeneration, () => pageRequestGeneration.current, lastfmGateway.page(batch, active?.read()), nextPage => {
            if (nextPage && active && active === editor.current) active.resume(nextPage)
            setPage(pageWithQueuePosition(nextPage, navigableNextQueue))
          })
        }
      } else if (isCurrentImportRefresh(requestGeneration, refreshGeneration) && (afterAccept || (nextState.phase !== 'review' && nextState.phase !== 'done'))) {
        setSelected(null)
        setPage(null)
      }
      setInitialLoad('ready')
      return nextQueue
    } catch (reason) {
      if (isCurrentImportRefresh(requestGeneration, refreshGeneration)) {
        if (afterAccept && startingPageGeneration === pageRequestGeneration.current && query === filterDraft.current) {
          setSelected(null)
          setPage(null)
        }
        reportError(reason)
        setInitialLoad((current) => current === 'ready' ? current : 'error')
      }
      if (strict) throw reason
      return []
    }
  }, [loadQueue, reportError, setQueue])
  const focusQueueTarget = () => {
    const target = document.querySelector<HTMLElement>('[data-import-nav="queue"][data-highlighted="true"]')
    if (!target) return false
    target.focus()
    target.scrollIntoView({ block: 'nearest' })
    return true
  }
  const focusMappingFromQueue = (shiftKey: boolean): ImportQueueTabTarget | null => {
    const target = importQueueTabTarget(shiftKey)
    return importerTargetElement(target.kind, target.row)
  }
  const refreshQueueOnly = useCallback(async (strict = false, anchor?: number): Promise<ImportQueueItem[]> => {
    const requestGeneration = beginImportRefresh(refreshGeneration)
    try {
      const { value: [, nextQueue] } = await applyCurrentImportRefresh(requestGeneration, refreshGeneration, Promise.all([lastfmGateway.state(), loadQueue(requestGeneration, anchor)]), ([nextState, currentQueue]) => {
        setState(nextState)
        setShowQueries(nextState.searchTerms)
        confirmedQueue.current = currentQueue
        setQueue(currentQueue)
        setPendingDefaults(nextState.defaults)
        setInitialLoad('ready')
      }, strict)
      return nextQueue
    } catch (reason) {
      if (isCurrentImportRefresh(requestGeneration, refreshGeneration)) {
        reportError(reason)
        setInitialLoad((current) => current === 'ready' ? current : 'error')
      }
      if (strict) throw reason
      return []
    }
  }, [loadQueue, reportError, setQueue])
  const handleQueueError = useCallback((error: unknown) => {
    if (hasCode(error, QUEUE_EXPIRED)) void refreshQueueOnly()
    else reportError(error)
  }, [refreshQueueOnly, reportError])
  const snapshot = queueSnapshotOf(queue)
  useEffect(() => {
    if (!snapshot || snapshot.sort === sort) return
    let current = true
    void readQueueWindow({ kind: 'sort', revision: snapshot.revision, sort }).then(({ order }) => {
      if (!current || !order) return
      setQueue(entries => {
        if (queueSnapshotOf(entries) !== snapshot) return entries
        const reordered = { ...snapshot, sort }
        const byPage = new Map(entries.map(entry => [entry.page, entry]))
        return bindQueue(order.map((page, rank) => ({ ...byPage.get(page)!, rank })), reordered)
      })
    }).catch(error => {
      if (!current) return
      setSort(snapshot.sort)
      handleQueueError(error)
    })
    return () => { current = false }
  }, [snapshot, sort, handleQueueError, setQueue])
  useEffect(() => {
    const archived = queueView === 'archives'
    // Acknowledged projections still carry the previous revision. The
    // following queue refresh supplies the new selection's cursor.
    if (applyProjections.has(savedQueue)) return
    if (!snapshot?.focus || selectedPage === undefined || reviewCursor(snapshot, selectedPage, archived)) return
    let active = true
    const request = { sort: snapshot.sort, query: queueFilter, archived }
    void loadReviewCursor(snapshot, selectedPage, archived).then(cursor => {
      if (active && cursor && snapshot.query === request.query) snapshot.focus = { ...request, anchor: selectedPage, cursor }
    }).catch(error => { if (active) handleQueueError(error) })
    return () => { active = false }
  }, [applyProjections, savedQueue, snapshot, selectedPage, queueView, queueFilter, handleQueueError])
  const states = stateWords()
  const applyFilter = useCallback((query: string) => {
    const show = () => {
      queueFilterRef.current = query
      setQueueFilter(query)
      setSearchText(queueSearchTexts())
    }
    pendingFilter.current = null
    filterDraft.current = query
    const generation = ++filterGeneration.current
    if (snapshot && !query.trim()) {
      snapshot.query = query
      snapshot.states = states
      snapshot.matches = undefined
    }
    if (!snapshot || (snapshot.query === query && snapshot.states === states)) {
      show()
      return
    }
    const selected = selectedPageRef.current
    const archived = queueView === 'archives'
    pendingFilter.current = readQueueWindow({ kind: 'filter', selected, sort: snapshot.sort, revision: snapshot.revision, query, states, archived }).then(response => {
      if (generation !== filterGeneration.current) return
      cacheQueueRows(snapshot, response.items)
      snapshot.matches = queueMatches(response.matches)
      snapshot.query = query
      snapshot.states = states
      if (response.cursor && selected !== undefined) snapshot.focus = { anchor: selected, archived, sort: snapshot.sort, query, cursor: response.cursor }
      show()
    }).catch(error => {
      // Acceptance owns the replacement open while it waits for this search.
      if (generation !== filterGeneration.current || (reconcilingAccept.current && hasCode(error, QUEUE_EXPIRED))) return
      handleQueueError(error)
    })
      .finally(() => { if (generation === filterGeneration.current) pendingFilter.current = null })
  }, [snapshot, queueView, states, handleQueueError])
  useEffect(() => {
    applyFilter(filterDraft.current)
    return () => { filterGeneration.current += 1; pendingFilter.current = null }
  }, [applyFilter])
  const installReviewReply = (next: PageView) => {
    if (selectedPageRef.current !== next.batchId || editor.current?.scope !== next.controls.scope) return
    pageRequestGeneration.current++
    setPage(current => current?.controls.scope === next.controls.scope
      ? pageWithQueuePosition(next, filteredQueue) : current)
  }
  const submitApply = async (target: PageView, ids: string[], options: ReviewState, archiveRemainder: boolean) => {
    const generation = pageRequestGeneration.current
    const view = snapshot && queueView === 'active' && snapshot.sort === sort &&
      snapshot.query === queueFilter && snapshot.states === states && !pendingIgnores.current.size && !pendingArchives.current.size
      ? { revision: snapshot.revision, sort, query: queueFilter, states: snapshot.states }
      : undefined
    const neighbor = !view && nextRemainingImportQueue(filteredQueue, selected, sort)
    const row = neighbor && displayQueueRow(neighbor, filteredQueue)
    const receipt = await lastfmGateway.apply(target, ids, true, archiveRemainder, options,
      view ?? (row ? { batchId: row.page, artist: row.artist, album: row.album } : undefined))
    const current = () => generation === pageRequestGeneration.current && target.batchId === selectedPageRef.current
    // The frozen draft stays disabled until the worker publishes its new page.
    if (receipt.step === 'stay' && current()) return receipt
    reconcilingAccept.current = true
    try {
      while (pendingFilter.current && current()) await pendingFilter.current
      if (!current()) {
        void refreshQueueOnly()
        return undefined
      }
      if (queueViewRef.current === queueView && queueFilterRef.current === queueFilter &&
          filterDraft.current === queueFilter && sortRef.current === sort &&
          (!view || queueSnapshotOf(confirmedQueue.current)?.revision === view.revision)) return receipt

      // A search may supersede even the replacement open. Keep the accepted
      // controls frozen and never take selection back from newer navigation.
      let query: string
      do {
        query = filterDraft.current
        await refresh(false, true)
      } while (current() && query !== filterDraft.current)
      return undefined
    } finally {
      reconcilingAccept.current = false
    }
  }
  const beginBatchRename = useCallback((target: BatchNameTarget, surface: BatchNameSurface) => {
    const current = queue.find((item) => item.page === target.batchId)
    setBatchNameError(null)
    setBatchNameEdit({ batchId: target.batchId, surface, draft: current?.name?.trim() || importPageTitle(target), selectAll: false })
  }, [queue])
  const updateBatchName = useCallback((value: string) => {
    setBatchNameEdit((current) => current ? { ...current, draft: value } : current)
    setBatchNameError(null)
  }, [])
  const cancelBatchRename = useCallback(() => {
    setBatchNameEdit(null)
    setBatchNameError(null)
  }, [])
  const commitBatchRename = useCallback(async (target: BatchNameTarget, draft: string) => {
    if (batchNameEdit?.batchId !== target.batchId) return
    const name = draft.trim()
    if (!name) {
      setBatchNameError(importErrors.nameEmpty())
      return
    }
    if (name.length > IMPORT_BATCH_NAME_MAX_LENGTH) {
      setBatchNameError(importErrors.nameTooLong())
      return
    }
    try {
      await lastfmGateway.renameBatch(target, name)
      if (snapshot) await refreshQueueOnly()
      else setQueue((current) => bindQueue(current.map((item) => item.page === target.batchId ? { ...item, name } : item), current))
      setSelected((current) => current?.page === target.batchId ? { ...current, name } : current)
      setPage((current) => current?.batchId === target.batchId ? { ...current, name } : current)
      setBatchNameEdit(null)
      setBatchNameError(null)
    } catch {
      setBatchNameError(importErrors.notRenamed())
    }
  }, [batchNameEdit, snapshot, refreshQueueOnly, setQueue])
  const skipQueueItem = async (item: ImportQueueItem) => {
    if (pageMutationRunning) return
    if (!item.remaining) {
      showStatus(() => item.archived ? t`Unarchive that batch before resuming it.` : item.status === 'done' ? t`That batch is already done.` : t`That batch is already ignored.`)
      return
    }
    const action: ReviewAction = item.status === 'skipped' ? 'restore' : 'skip-album'
    queueMutationRunning.current = true
    setBusy(true)
    try {
      await lastfmGateway.review({ batchId: item.page, action, artist: item.artist, album: item.album })
      await refreshQueueOnly()
      showStatus(() => action === 'restore' ? t`Album resumed.` : t`Album skipped. Press S again to resume it.`)
    } catch (reason) {
      reportError(reason)
    } finally {
      queueMutationRunning.current = false
      setBusy(false)
    }
  }
  useEffect(() => {
    let active = true
    const refreshSafely = (request: () => Promise<unknown>) => {
      void request().catch((reason) => { if (active) reportError(reason) })
    }
    const subscription = listen<number | null | { revision: number }>(lastfmEvents.changed, ({ payload }) => {
      // Only the originating editor gets a batch number. Its reply already
      // contains the detail, but the sidebar totals can still change.
      const revision = payload && typeof payload === 'object' ? payload.revision : undefined
      if (revision !== undefined && revision === installedReview.current) return
      reviewEvents.current = { count: reviewEvents.current.count + 1, revision }
      const returned = typeof payload === 'number' && payload === selectedPageRef.current
      if (!active || !shouldRefreshImportEvent(acceptAllRunning.current, (!returned && queueMutationRunning.current) || pendingIgnores.current.size > 0 || pendingArchives.current.size > 0)) return
      refreshSafely(returned ? refreshQueueOnly : refresh)
    })
    const completions = listen<unknown>(lastfmEvents.applyFinished, (event) => {
      if (!active) return
      const result = parseImportApplyResult(event.payload)
      if (!result) {
        setError({ text: importErrors.invalidResult })
        refreshSafely(refreshQueueOnly)
      } else if (result.status === 'failed') {
        const { problem } = result
        // Without a code, the text can be anything a server has answered.
        setError({ text: () => problem.code === 'other' ? importErrors.operation() : messageText(problem), problem })
        if (result.batchId === selectedPageRef.current) refreshSafely(refresh)
        else refreshSafely(refreshQueueOnly)
      } else if (!advancingApply.current && result.batchId === selectedPageRef.current) {
        setError(null)
        refreshSafely(refresh)
      }
    })
    const installed = subscriptionsThenSnapshot([subscription, completions], refresh, () => active)
    void installed.catch((reason) => { if (active) reportError(reason) })
    return () => {
      active = false
      void installed.then((stop) => stop()).catch(() => {})
    }
  }, [refresh, refreshQueueOnly, reportError])
  useEffect(() => { setPage((current) => pageWithQueuePosition(current, filteredQueue)) }, [filteredQueue])
  useEffect(() => {
    if (!page || pageLoading || selected?.page !== page.batchId) return
    const next = nextRemainingImportQueue(filteredQueue, selected, sort)
    if (!next) return
    const transition = `${page.batchId}:${next.page}`
    if (prefetchedTransition.current === transition) return
    prefetchedTransition.current = transition
    // ponytail: one-batch lookahead; widen only if measured navigation still stalls.
    void resolveQueueRow(next, filteredQueue).then(row => lastfmGateway.preparePage({ batchId: row.page, artist: row.artist, album: row.album })).catch(() => {
      if (prefetchedTransition.current === transition) prefetchedTransition.current = ''
    })
  }, [filteredQueue, page, pageLoading, selected, sort])
  useEffect(() => {
    let active = true
    const media = window.matchMedia('(prefers-color-scheme: dark)')
    let theme: Appearance['theme'] = 'system'
    const apply = (next: Appearance['theme']) => { theme = next; document.documentElement.dataset.theme = next === 'system' ? media.matches ? 'dark' : 'light' : next }
    const onMediaChange = () => apply(theme)
    apply('system')
    media.addEventListener('change', onMediaChange)
    const subscription = subscribeThenSnapshot(
      (install) => listen<Appearance>('appearance-changed', ({ payload }) => { if (active) install(payload) }),
      appGateway.appearance,
      (appearance) => {
        apply(appearance.theme)
        showLanguage(appearance.language).catch(reportError)
      },
      () => active,
    ).catch((reason) => { if (active) reportError(reason) })
    return () => {
      active = false
      media.removeEventListener('change', onMediaChange)
      void subscription.then((stop) => stop?.()).catch(() => {})
    }
  }, [reportError])
  const start = async () => {
    if (!validImportIntent(pendingDefaults.importContent, pendingDefaults.includeHistoricalPlayCounts)) return
    setBusy(true); setError(null)
    try { await lastfmGateway.start(pendingDefaults); await refresh() } catch (reason) { reportError(reason) } finally { setBusy(false) }
  }
  const openQueueItem = async (item: ImportQueueItem, queueSnapshot = filteredQueue, focusQueue = false) => {
    setError(null)
    focusQueueAfterOpen.current = focusQueue
    const requestGeneration = pageRequestGeneration.current + 1
    setPageLoading(true)
    try {
      await loadSelectedImportPage(pageRequestGeneration, displayQueueRow(item, queueSnapshot) ?? item, async (entry) => {
        const target = displayQueueRow(entry, queueSnapshot) ?? await resolveQueueRow(entry, queueSnapshot)
        if (pageRequestGeneration.current !== requestGeneration) return null
        setSelected(target)
        return lastfmGateway.page({ batchId: target.page, artist: target.artist, album: target.album })
      }, setSelected, (nextPage) => setPage(pageWithQueuePosition(nextPage, queueSnapshot)), () => setPage(null), () => setPageLoading(false))
    } catch (reason) {
      if (isCurrentImportPageResponse(requestGeneration, pageRequestGeneration.current)) {
        focusQueueAfterOpen.current = false
        setPageLoading(false)
        handleQueueError(reason)
      }
    }
  }
  const showQueueView = (nextView: 'active' | 'archives') => {
    queueViewRef.current = nextView
    queueFilterRef.current = ''
    setQueueView(nextView)
    applyFilter('')
    setQueueFilterReset((current) => current + 1)
    setSelectedBatchPages(new Set())
    setBatchNameEdit(null)
    const nextQueue = nextView === 'archives' ? archiveQueue : activeQueue
    const target = nextQueue[0]
    if (target) void openQueueItem(target, nextQueue, true)
    else { setSelected(null); setPage(null); setPageLoading(false) }
  }
  const decideBatch = async (action: 'ignore-album' | 'archive-batch') => {
    const target = selected
    const ignores = pendingIgnores.current
    const archives = pendingArchives.current
    if (!target || !page || page.batchId !== target.page || ignores.has(target.page) || archives.has(target.page)) return
    const archive = action === 'archive-batch'
    const pending = archive ? archives : ignores
    const displayPending = archive ? setArchiving : setIgnoringBatches
    const previous = confirmedQueue.current
    const isolated = !archives.size && !ignores.size && previous === queue
    const generation = ++refreshGeneration.current
    const events = reviewEvents.current.count
    pending.add(target.page)
    displayPending(new Set(pending))
    pageRequestGeneration.current++
    setSelected(null)
    setPage(null)
    setSelectedBatchPages((current) => { const next = new Set(current); next.delete(target.page); return next })
    const navigable = bindQueue(filteredQueue.filter(item => item.page !== target.page), filteredQueue)
    const next = nextRemainingImportQueue(navigable, target, sort)
    if (next) void openQueueItem(next, navigable, true)
    else setPageLoading(false)

    const batch = { batchId: target.page, artist: target.artist, album: target.album }
    const view = isolated && snapshot && snapshot.sort === sort && snapshot.query === queueFilter &&
      snapshot.states === states && queueView === 'active' && filterDraft.current === queueFilter
      ? { kind: 'open' as const, base: snapshot.revision, selected: next?.page, sort, query: queueFilter, states, archived: false }
      : undefined
    let installed = false
    try {
      const reply = view ? await lastfmGateway.commitReview(batch, action, view)
        : { state: await lastfmGateway.review({ ...batch, action }), queue: null, revision: undefined }
      if (archive) showStatus(() => t`Batch archived.`)
      // A generic invalidation can belong to another editor. Only an
      // exact echo of the saved revision is covered by this reply.
      const observed = reviewEvents.current
      const covered = observed.count === events || (observed.count === events + 1 &&
        observed.revision !== undefined && observed.revision === reply.revision)
      if (!covered) detailInvalidated.current = true
      if (view && reply.queue && generation === refreshGeneration.current && previous === confirmedQueue.current &&
          covered && queueViewRef.current === queueView &&
          filterDraft.current === queueFilter && sortRef.current === sort && stateWords() === states) {
        try {
          const rows = reconcileReview(previous, view, reply.queue)
          confirmedQueue.current = rows
          setQueue(rows)
          setState(reply.state)
          setShowQueries(reply.state.searchTerms)
          setPendingDefaults(reply.state.defaults)
          installedReview.current = reply.revision
          installed = true
        } catch { /* The write succeeded. Reopen an expired projection below. */ }
      }
      if (!installed) {
        setQueue(current => bindQueue(current.map(item => item.page !== target.page ? item : archive
          ? { ...item, archived: true, remaining: false, error: null }
          : { ...item, remaining: false, remainingPlayCount: 0, status: 'ignored-album' as const, error: null }), current))
      }
    } catch (reason) {
      if (reviewEvents.current.count !== events) detailInvalidated.current = true
      reportError(reason)
    } finally {
      refreshGeneration.current++
      pending.delete(target.page)
      displayPending(new Set(pending))
      if (!ignores.size && !archives.size) {
        if (detailInvalidated.current) {
          detailInvalidated.current = false
          void refresh()
        } else if (!installed) void refreshQueueOnly()
      }
    }
  }
  const ignoreBatch = () => decideBatch('ignore-album')
  const archiveBatch = () => decideBatch('archive-batch')
  const combineSelectedBatches = async () => {
    if (selectedBatchIds.length < 2 || pageMutationRunning) return
    queueMutationRunning.current = true
    setBusy(true)
    setError(null)
    try {
      const combined = await lastfmGateway.combineBatches(selectedBatchIds)
      const nextQueue = await refreshQueueOnly(true)
      setSelectedBatchPages(new Set())
      applyFilter('')
      setQueueFilterReset((current) => current + 1)
      if (!combined) throw new Error('The combined Last.fm batch is no longer available.')
      const navigable = activeImportQueue(sortImportQueue(nextQueue, sort), pendingIgnores.current)
      const entry = navigable.find((item) => item.page === combined.batchId)
      setSelected(entry ? await resolveQueueRow(entry, navigable) : null)
      setPage(pageWithQueuePosition(combined, navigable))
      setBatchNameError(null)
      setBatchNameEdit({ batchId: combined.batchId, surface: 'queue', draft: importPageTitle(combined), selectAll: true })
      pageRequestGeneration.current += 1
    } catch (reason) {
      reportError(reason)
    } finally {
      queueMutationRunning.current = false
      setBusy(false)
    }
  }
  const focusOpenedRow = useCallback(() => {
    if (!focusQueueAfterOpen.current || pageLoading || !selected) return
    const target = document.querySelector<HTMLElement>(`[data-import-nav="queue"][aria-current="true"]`)
    if (!target) return
    focusQueueAfterOpen.current = false
    target.focus()
    target.scrollIntoView({ block: 'nearest' })
  }, [pageLoading, selected])
  const navigateReview = (items: ImportQueueItem[], direction: 'next' | 'previous', focusQueue = false) => {
    const current = queueSnapshotOf(items)
    if (!current || selectedPage === undefined) return false
    const archived = queueView === 'archives'
    // Optimistic removals may not yet exist in the session. Prefer the
    // immediately available cursor or visible local fallback for these.
    if (!archived && (!current.focus || reviewCursor(current, selectedPage, false) ||
      pendingIgnores.current.size || pendingArchives.current.size)) return false
    const generation = pageRequestGeneration.current
    const valid = () => generation === pageRequestGeneration.current && selectedPageRef.current === selectedPage &&
      queueViewRef.current === queueView && queueFilterRef.current === queueFilter && sortRef.current === sort &&
      queueSnapshotOf(confirmedQueue.current)?.revision === current.revision
    void loadReviewCursor(current, selectedPage, archived).then(cursor => {
      const page = cursor[direction]
      if (!valid() || page === null) return
      const target = items.find(item => item.page === page)
      if (target) void openQueueItem(target, items, focusQueue)
    }).catch(error => { if (valid()) handleQueueError(error) })
    return true
  }
  const nextQueueItem = (queueSnapshot = queue, focusQueue = false) => {
    const ordered = sortImportQueue(queueSnapshot, sort)
    const view = queueView === 'archives' ? archivedImportQueue(ordered) : activeImportQueue(ordered, pendingIgnores.current)
    const navigableSnapshot = filterImportQueue(view, queueFilter)
    if (navigateReview(navigableSnapshot, 'next', focusQueue)) return
    if (!navigableSnapshot.length && queueView === 'archives' && queueSnapshotOf(queueSnapshot)) return
    const next = queueView === 'archives' ? nextArchivedImportQueue(navigableSnapshot, selected) : nextRemainingImportQueue(navigableSnapshot, selected, sort)
    if (next) {
      void openQueueItem(next, navigableSnapshot, focusQueue)
    }
    else { setSelected(null); setPage(null); void refresh() }
  }
  const appliedAndAdvance = async ({ step, prepared, advance }: ReviewReceipt) => {
    const appliedPage = selected?.page
    if (appliedPage === undefined || step === 'stay') return
    focusQueueAfterOpen.current = true
    advancingApply.current = true
    // Apply to saved rows only. A different archive can still be rejected.
    const current = latestQueue.current
    const projection = projectAcknowledgedImportApply(current, appliedPage, step === 'archive-remainder')
    const hidden = new Set([...pendingIgnores.current, ...pendingArchives.current])
    const hint = current === queue && !hidden.size && snapshot && advance?.revision === snapshot.revision &&
      advance.applied === appliedPage ? advance : undefined
    const navigableProjection = hint
      ? bindQueue(filteredQueue.filter(item => item.page !== appliedPage), filteredQueue)
      : filterImportQueue(activeImportQueue(sortImportQueue(projection, sort), hidden), queueFilter)
    const next = hint
      ? navigableProjection.find(item => item.page === hint.next?.page)
      : nextRemainingImportQueue(navigableProjection, selected, sort)
    if (next && snapshot && hint?.next) cacheQueueRows(snapshot, [hint.next])
    applyProjections.add(projection)
    setQueue(projection)
    setSelectedBatchPages(current => {
      if (!current.has(appliedPage)) return current
      const pages = new Set(current)
      pages.delete(appliedPage)
      return pages
    })
    const row = next && displayQueueRow(next, navigableProjection)
    try {
      // Only consume the hint when it still matches the post-accept destination.
      if (prepared && row && prepared.batchId === row.page && prepared.artist === row.artist && prepared.album === row.album) {
        pageRequestGeneration.current++
        setPageLoading(false)
        setSelected(row)
        setPage(pageWithQueuePosition(prepared, navigableProjection))
      } else if (next) {
        await openQueueItem(next, navigableProjection, true)
      } else {
        focusQueueAfterOpen.current = false
        setSelected(null)
        setPage(null)
      }
    } finally {
      advancingApply.current = false
    }
    void refreshQueueOnly(true, next?.page).catch(() => {})
  }
  const previousQueueItem = () => {
    const cursor = reviewCursor(snapshot, selectedPage, false)
    if (navigateReview(filteredQueue, 'previous')) return
    if (cursor) {
      const neighbor = filteredQueue.find(item => item.page === cursor.previous)
      if (neighbor) { void openQueueItem(neighbor, filteredQueue); return }
      if (cursor.previous === null) return
    }
    const index = selected ? filteredQueue.findIndex((item) => item.page === selected.page) : filteredQueue.length
    const previous = queueView === 'archives' ? filteredQueue[index - 1] : filteredQueue.slice(0, index).reverse().find((item) => item.remaining) ?? filteredQueue.slice(index + 1).reverse().find((item) => item.remaining)
    if (previous) void openQueueItem(previous, filteredQueue)
  }
  const acceptAll = async () => {
    if (pageMutationRunning) return
    setBusy(true); setError(null); acceptAllRunning.current = true
    try {
      const nextState = await lastfmGateway.acceptAll()
      setState(nextState)
      setAcceptAllOpen(false)
      setAcceptAllSummary(null)
      void refreshQueueOnly()
    } catch (reason) { reportError(reason) } finally { acceptAllRunning.current = false; setBusy(false) }
  }
  const prepareAcceptAll = async () => {
    if (pageMutationRunning) return
    setBusy(true); setError(null); acceptAllRunning.current = true
    try {
      const summary = await lastfmGateway.prepareAcceptAll()
      await refresh()
      setAcceptAllSummary(summary)
      setAcceptAllOpen(true)
    } catch (reason) { reportError(reason) } finally { acceptAllRunning.current = false; setBusy(false) }
  }
  const setSearchTerms = async (show: boolean) => {
    if (pageMutationRunning) return
    setShowQueries(show)
    setBusy(true)
    try { await lastfmGateway.setSearchTerms(show) } catch (reason) { reportError(reason) } finally { setBusy(false) }
  }
  const reviewReady = state.phase === 'review' || state.phase === 'done'
  const interactionBusy = busy || pageMutationRunning
  const emptyPage = importEmptyPageMessage(state.phase, pageLoading)
  const errorLimit = spotifyLimitOf(error?.problem)
  const selectedLimit = spotifyLimitOf(selected?.problem)
  const setBatchSelection = (pages: number[], checked: boolean) => setSelectedBatchPages((current) => {
    const next = new Set(current)
    for (const batchPage of pages) {
      if (checked) next.add(batchPage)
      else next.delete(batchPage)
    }
    return next
  })
  const handleImporterShortcut = (event: ReactKeyboardEvent<HTMLElement>) => {
    if (event.key !== 'Enter' || (!event.metaKey && !event.ctrlKey) || event.altKey || event.shiftKey || (event.target as Element).closest('[role="dialog"]')) return
    const action = event.currentTarget.querySelector<HTMLButtonElement>('[data-import-accept-archive]')
    if (!action || action.disabled) return
    event.preventDefault()
    event.stopPropagation()
    action.click()
  }
  const { username } = state
  const [activeCount, archivedCount, selectedCount, importedPlays] = [activeQueue.length, archiveQueue.length, selectedBatchIds.length, queueSummary.importedPlays].map(formatNumber)
  return <main className="lastfm-importer" aria-label={t`Last.fm importer`} onKeyDownCapture={handleImporterShortcut}>
    <header className="import-toolbar"><div><p className="eyebrow"><Trans>LAST.FM HISTORY</Trans></p><h1><Trans>Last.fm importer</Trans></h1><p className="import-status" aria-live="polite">{state.applyingAll ? t`Applying confirmed Last.fm imports` : state.syncing ? t`Syncing new Last.fm plays` : importStatusText(state.phase, state.username, state.syncProblem)}{showsImportRemaining(state.phase) && state.remaining ? ` · ${t({ message: plural(state.remaining, { one: '# left', other: '# left' }), comment: 'Tracks of the Last.fm history that are not reviewed yet' })}` : ''}{state.pendingReview && !state.remaining ? ` · ${t({ message: plural(state.pendingReview, { one: '# pending review', other: '# pending review' }), comment: 'New Last.fm plays that need review' })}` : ''}{state.pendingSpotifySaves ? ` · ${t({ message: plural(state.pendingSpotifySaves, { one: '# waiting to save to Spotify', other: '# waiting to save to Spotify' }), comment: 'Tracks and albums' })}` : ''}</p></div><div className="import-toolbar-actions"><a href="https://www.last.fm/" onClick={(event) => { event.preventDefault(); void openExternalDestination({ kind: 'lastFm' }).catch(reportError) }}><Trans>Powered by Last.fm</Trans></a><button type="button" aria-keyshortcuts="?" disabled={acceptAllOpen} onClick={() => setShortcutsOpen(true)}><Trans>Keyboard shortcuts (?)</Trans></button>{reviewReady && <><span className="import-sort-label"><Trans comment="Label before the choices of an order">Sort</Trans></span><div className="import-sort-control" role="group" aria-label={t`Queue sort`}>{([['plays', t`Most to import`], ['artist', t`Artist A–Z`], ['batch', t`Batch size`], ['lastPlayed', t`Last played`]] as const).map(([value, label]) => <button type="button" key={value} disabled={interactionBusy} aria-pressed={sort === value} className={sort === value ? 'active' : ''} onClick={() => setSort(value)}>{label}</button>)}</div><label className="import-query-toggle"><input type="checkbox" aria-label={t`Show Spotify search terms`} checked={showQueries} disabled={interactionBusy} onChange={(event) => void setSearchTerms(event.target.checked)} /> <Trans>Show Spotify search terms</Trans></label><button type="button" disabled={interactionBusy || state.applyingAll || !state.remaining} onClick={() => void prepareAcceptAll()}><Trans>Accept All Imports…</Trans></button></>}</div></header>
    {error ? <ErrorNotice className="import-error" onDismiss={() => setError(null)}><span>{error.text()}</span>{errorLimit && <SpotifyLimitNotice retryAt={errorLimit.resumeAt} />}</ErrorNotice> : selected?.problem ? <div className="import-error import-durable-error" role="status"><span><Trans>You accepted this batch, but it hasn’t been saved yet. Retune will keep retrying it, or you can retry it now.</Trans></span>{selectedLimit && <SpotifyLimitNotice retryAt={state.spotifyLimit?.deadline ?? selectedLimit.resumeAt} />}</div> : state.spotifyLimit && <div className="import-limit" role="status"><span>{state.spotifyLimit.kind === 'quota' ? t`Spotify Development Mode quota is cooling down.` : t`Spotify is rate limited.`}</span><SpotifyLimitNotice retryAt={state.spotifyLimit.deadline} /></div>}
    {initialLoad === 'loading' ? <ImportLoadingPane /> : initialLoad === 'error' ? <section className="import-empty"><strong><Trans>Couldn’t load Last.fm batches</Trans></strong><button type="button" onClick={() => { setInitialLoad('loading'); setError(null); void refresh() }}><Trans>Try again</Trans></button></section> : state.phase === 'downloading' || state.phase === 'aggregating' || state.phase === null || state.phase === 'suspended' ? <DownloadPane state={state} defaults={pendingDefaults} busy={busy} onDefaults={setPendingDefaults} onStart={() => void start()} /> : <div className="import-workspace" aria-busy={pageLoading || state.applyingAll || pageMutationRunning}><aside className="import-queue" aria-label={queueView === 'archives' ? t`Archived batches` : t`Import queue`}><div className="import-queue-header"><select aria-label={t`Queue view`} value={queueView} disabled={interactionBusy} onChange={(event) => showQueueView(event.currentTarget.value as 'active' | 'archives')}><option value="active">{t`Import queue (${activeCount})`}</option><option value="archives">{t`Archives (${archivedCount})`}</option></select></div><div className="import-queue-filter"><ImportQueueFilter key={queueFilterReset} value={queueFilter} onValue={applyFilter} />{queueView === 'active' && <div className="import-queue-bulk-actions"><label><input ref={selectAllBatches} type="checkbox" aria-label={t`Select all filtered batches`} checked={allFilteredSelected} disabled={interactionBusy || !selectableFilteredQueue.length} onChange={(event) => setBatchSelection(selectableFilteredQueue.map((item) => item.page), event.currentTarget.checked)} /> {plural(selectableFilteredQueue.length, { one: 'Select # result', other: 'Select all # results' })}</label><button type="button" disabled={interactionBusy || selectedBatchIds.length < 2} onClick={() => void combineSelectedBatches()}><Trans>Combine selected ({selectedCount})</Trans></button></div>}</div>{filteredQueue.length || !queueFilter.trim() ? <VirtualQueue items={filteredQueue} onRowsReady={focusOpenedRow} onQueueError={handleQueueError} selectedPage={selected?.page ?? null} selectedBatchPages={selectedBatchPages} selectable={queueView === 'active'} disabled={interactionBusy || state.applyingAll} batchNameEdit={batchNameEdit} batchNameError={batchNameError} onOpen={(item) => void openQueueItem(item, filteredQueue, true)} onSelect={(batchPage, checked) => setBatchSelection([batchPage], checked)} onSkip={(item) => void skipQueueItem(item)} onTab={focusMappingFromQueue} onShortcuts={() => setShortcutsOpen(true)} onBeginBatchRename={beginBatchRename} onChangeBatchName={updateBatchName} onCommitBatchName={commitBatchRename} onCancelBatchRename={cancelBatchRename} /> : <p className="import-queue-empty" role="status">{queueView === 'archives' ? t`No archived batches.` : t`No matching batches.`}</p>}<div className="import-queue-progress"><progress max={queueSummary.importedPlays + queueSummary.remainingPlays || 1} value={queueSummary.importedPlays} aria-label={t`Imported play progress`} /><span>{plural(queueSummary.importedPlays + queueSummary.remainingPlays, { one: `${importedPlays} of # non-archived play imported`, other: `${importedPlays} of # non-archived plays imported` })}</span></div></aside>{state.applyingAll ? <section className="import-empty"><strong><Trans>Applying confirmed imports…</Trans></strong><span><Trans>You can close this window; Retune will resume the queue after a restart.</Trans></span></section> : page ? <ImportPage genreSuggestions={genreSuggestions ?? []} key={page.controls.scope} editor={editor} playback={playback} page={page} onApply={submitApply} failed={selected?.status === 'failed'} showQueries={showQueries} onRefresh={refresh} onNext={nextQueueItem} onApplied={appliedAndAdvance} onPrevious={previousQueueItem} onArchiveBatch={() => void archiveBatch()} onIgnoreBatch={() => void ignoreBatch()} onError={reportError} onCollectionPage={installReviewReply} onTabToQueue={focusQueueTarget} onShortcuts={() => setShortcutsOpen(true)} onStatus={showStatus} onMutation={(running) => { queueMutationRunning.current = running; setPageMutationRunning(running) }} batchNameEdit={batchNameEdit} batchNameError={batchNameError} onBeginBatchRename={beginBatchRename} onChangeBatchName={updateBatchName} onCommitBatchName={commitBatchRename} onCancelBatchRename={cancelBatchRename} /> : <section className="import-empty"><strong>{queueView === 'archives' ? t`No archived batches` : emptyPage.title}</strong><span>{queueView === 'archives' ? t`Archive a batch to move it out of the import queue.` : emptyPage.detail}</span></section>}</div>}
    <LastFmSync state={state} />
    <footer className="import-footer">{initialLoad === 'ready' && reviewReady && <span className="import-footer-counts" aria-live="polite">{plural(queueSummary.importedPlays, { one: '# play imported', other: '# plays imported' })} / {plural(queueSummary.remainingPlays, { one: '# play remaining', other: '# plays remaining' })} · {plural(queueSummary.importedBatches, { one: '# batch imported', other: '# batches imported' })} / {plural(queueSummary.remaining, { one: '# batch remains', other: '# batches remain' })}</span>}<span role="status" aria-live="polite">{ignoringBatches.size ? plural(ignoringBatches.size, { one: 'Saving # ignored batch…', other: 'Saving # ignored batches…' }) : shortcutStatus?.text() ?? (username ? t`Last.fm: ${username}` : t`Account not connected`)}</span></footer>
    {acceptAllOpen && acceptAllSummary && <AcceptAllDialog albumEntities={acceptAllSummary.albumEntities} trackEntities={acceptAllSummary.trackEntities} busy={interactionBusy} onCancel={() => { setAcceptAllOpen(false); setAcceptAllSummary(null) }} onConfirm={() => void acceptAll()} />}
    {shortcutsOpen && <KeyboardShortcutsDialog onCancel={() => setShortcutsOpen(false)} />}
  </main>
}
