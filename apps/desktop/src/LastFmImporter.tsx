import { LastFmSync } from './LastFmSync.tsx'
import { listen } from '@tauri-apps/api/event'
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type MouseEvent as ReactMouseEvent, type PointerEvent as ReactPointerEvent, type RefObject, type ReactNode } from 'react'
import { flushSync } from 'react-dom'
import { AutocompleteInput } from './dialogViews.tsx'
import { SpotifyAlbumPresentation, type SpotifyAlbumPresentationData } from './spotifyViews.tsx'
import { ErrorNotice, ModalDialog } from './viewShared.tsx'
import type { Appearance, LastFmImportDefaults, LastFmImportState } from './types.ts'
import { libraryGateway } from './libraryGateway.ts'
import { lastfmEvents, lastfmGateway, type AlbumCandidate, type CollectionMatchView, type ImportPageOptions, type ImporterPlayback, type LibraryMatchInfo, type MatchResult, type PageItem, type PageView, type ReviewAction } from './lastfmGateway.ts'
import { openExternalDestination, subscribeThenSnapshot, subscriptionsThenSnapshot } from './ipc.ts'
import { appGateway } from './appGateway.ts'
import { reviewCursor, activeImportQueue, archivedImportQueue, applyCurrentImportPageResponse, applyCurrentImportRefresh, beginImportRefresh, canHandleImportShortcut, collectionAlbumActionLabel, collectionAlbumTrackStatuses, collectionAmbiguousChoices, collectionCoverageStatus, collectionDialogInitialState, collectionDialogScreen, collectionDialogTransition, collectionPreviewCoverageCopy, collectionSuggestion, downloadAction, filterImportQueue, handleImportQueueTab, importAlbumActionAdvances, importApplyErrorCode, importCountMergePresentation, importDownloadCopy, importDownloadPercent, importEmptyPageMessage, importQueueHighlightIndex, importQueueTabTarget, importQueueVisibleRange, importStatusText, isCurrentImportPageResponse, isCurrentImportRefresh, loadSelectedImportPage, mergeReviewBatchDraft, moveImportNavigationRow, moveImportQueueIndex, nextArchivedImportQueue, nextRemainingImportQueue, parseImportApplyResult, pickerCandidates, pickerSelectedUri, projectAcknowledgedImportApply, runCheckedImportMutation, selectImportRows, selectedCollectionAlbumUris, selectedImportTrackConfidence, shouldRefreshImportEvent, showsImportRemaining, sortImportQueue, sortImportRows, spotifyLimitCountdown, strongImportAlbumMatch, trackPickerQuery, validImportIntent, type CollectionAmbiguousChoice, type CollectionTrackStatusProjection, type CountMode, type ImportApplyErrorCode, type ImportConfidence, type ImportNavigationTarget, type ImportPickerKind, type ImportQueueItem, type ImportQueueTabTarget, type ImportRowSelection, type ImportRowSort, type ImportSourceRow, type ReviewBatchKey, type ReviewState } from './lastfmImportState.ts'
import { formatTime } from './ui.ts'
import './lastfmImporter.css'
import { archiveNeighbor, cacheQueueRows, displayQueueRow, loadImportQueue, queueMatches, readQueueWindow, resolveQueueRow } from './loadImportQueue.ts'

type ImportStateView = LastFmImportState
type PickerKind = ImportPickerKind
type PickerState = { kind: PickerKind; sourceId: string; sourceIds: string[]; query: string }
type ShortcutStatus = (message: string) => void
type BatchNameSurface = 'detail' | 'queue'
type BatchNameEdit = { batchId: number; surface: BatchNameSurface; draft: string; selectAll: boolean }
type BatchNameTarget = { batchId: number; artist: string; album: string; name?: string; customBatch?: boolean }

const IMPORT_BATCH_NAME_MAX_LENGTH = 120

const IMPORT_NAV_KEYS = 'ArrowUp ArrowDown Tab Shift+Tab Enter E Space S A Escape ?'

const emptyDefaults: LastFmImportDefaults = { importContent: true, includeHistoricalPlayCounts: true, wholeAlbum: false }
const emptyState: ImportStateView = { phase: null, username: null, spotifyAccountId: null, historyTo: null, downloadedThrough: null, nextPage: 1, totalPages: null, downloadedPages: 0, totalScrobbles: 0, includedScrobbles: 0, processedScrobbles: 0, matchedScrobbles: 0, defaults: emptyDefaults, remaining: 0, retryableError: null, searchTerms: true, syncing: false, lastSyncedAt: null, pendingReview: 0, syncProblem: 'Retune is still loading Last.fm import state.', applyingAll: false, spotifyLimit: null }
const invalidApplyResultMessage = 'Retune received an invalid Last.fm import result.'
type DisplayError = { message: string; code: ImportApplyErrorCode; retryAt: number | null }

function lastfmOperationError() {
  return 'Couldn’t complete that Last.fm operation. Your import queue is unchanged. Try again.'
}

function SpotifyLimitNotice({ code, retryAt }: { code: ImportApplyErrorCode; retryAt?: number | null }) {
  const limited = code === 'spotify-rate-limited' || code === 'spotify-quota-exhausted'
  const [now, setNow] = useState(() => Date.now() / 1000)
  useEffect(() => {
    if (!limited || !retryAt) return
    const timer = window.setInterval(() => {
      const next = Date.now() / 1000
      setNow(next)
      if (next >= retryAt) window.clearInterval(timer)
    }, 1000)
    return () => window.clearInterval(timer)
  }, [limited, retryAt])
  if (!limited) return null
  if (!retryAt) return <span className="import-limit-reset">Spotify did not provide a reset time for this limit.</span>
  const date = new Date(retryAt * 1000)
  return <span className="import-limit-reset">{now >= retryAt ? 'Spotify’s reported wait has ended; retry now.' : <>Available again <time dateTime={date.toISOString()}>{date.toLocaleString()}</time> · {spotifyLimitCountdown(retryAt, now)} remaining</>}</span>
}


function reviewForPage(page: PageView): ReviewState {
  const rows = page.rows.map((item) => item.source)
  const decisions = Object.fromEntries(page.rows.map((item) => [item.source.stableId, item.decision]))
  const review = {
    rows,
    decisions,
    importContent: page.options.importContent,
    includeHistoricalPlayCounts: page.options.includeHistoricalPlayCounts,
    wholeAlbum: page.options.wholeAlbum && Boolean(selectedAlbumRow(page)),
    genre: page.options.genre ?? page.suggestedGenre ?? '',
    rating: page.options.rating,
  }
  return review
}

const reviewBatchKey = (page: PageView): ReviewBatchKey => ({ batchId: page.batchId, artist: page.artist, album: page.album })

function importPageTitle(page: Pick<PageView, 'name' | 'customBatch' | 'album'>): string {
  return page.name?.trim() || (page.customBatch ? 'Custom batch' : page.album || 'Singles')
}

function pageOptions(review: ReviewState, page: PageView, selectedIds?: ReadonlySet<string>): ImportPageOptions {
  return {
    importContent: review.importContent,
    includeHistoricalPlayCounts: review.includeHistoricalPlayCounts,
    wholeAlbum: review.wholeAlbum,
    genre: review.genre || null,
    rating: review.rating,
    selectedTrackIds: page.rows.filter((item) => {
      const decision = review.decisions[item.source.stableId] ?? item.decision
      return (decision.status === 'done'
        ? page.options.selectedTrackIds.includes(item.source.stableId)
        : ['pending', 'skipped'].includes(decision.status) && Boolean(matchedTrack(item)) && (!selectedIds || selectedIds.has(item.source.stableId)))
    }).map((item) => item.source.stableId),
  }
}

function pageWithQueuePosition(page: PageView | null, orderedQueue: ImportQueueItem[]): PageView | null {
  if (!page) return null
  const index = orderedQueue.findIndex((item) => item.page === page.batchId)
  if (index < 0) return page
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

function collectionSummary(page: PageView, selectedTrackUris: Iterable<string> = []) {
  let imported = 0
  let automatic = 0
  let suggested = 0
  let needsReview = 0
  for (const item of page.rows) {
    const track = matchedTrack(item)
    if (item.decision.status === 'done') imported += 1
    else if (track && !item.matchResult?.selectedUri && item.matchResult?.confidence === 'exact') automatic += 1
    else if (collectionSuggestion(item.source, item.matchResult, selectedTrackUris)) suggested += 1
    else if (!track) needsReview += 1
  }
  return { imported, automatic, suggested, needsReview }
}

function confidenceLabel(confidence: MatchResult['confidence']) {
  return confidence === 'exact' ? 'EXACT TRACK MATCH' : confidence === 'likely' ? 'Likely' : confidence === 'low' ? 'Low' : 'Unmatched'
}

function relationLabel(relation: AlbumCandidate['relation']) {
  return relation === 'best-match' ? 'Best match' : relation === 'same-songs' ? 'Same songs' : relation === 'superset' ? 'Superset' : 'Unclassified'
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
  const control = document.querySelector<HTMLElement>('input[aria-label="Import whole album"]:not(:disabled)')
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

const selectedAlbumRow = (page: PageView) => page.rows.find((item) => item.matchResult?.selectedUri?.startsWith('spotify:album:'))

function selectedAlbumAdvisory(page: PageView) {
  const selectedItem = selectedAlbumRow(page)
  const selectedUri = selectedItem?.matchResult?.selectedUri
  const candidate = selectedItem?.matchResult?.candidates.find((entry) => entry.uri === selectedUri)
  if (!candidate) return { strong: false, extraTrackCount: 0 }
  return strongImportAlbumMatch(page.artist, candidate, page.rows.map((item) => {
    const match = item.matchResult
    const targetUri = match?.trackMatches[item.source.stableId] ?? (match?.selectedUri?.startsWith('spotify:track:') ? match.selectedUri : null)
    const confidence = selectedImportTrackConfidence(item.source.stableId, match?.selectedUri ?? null, match?.trackMatches ?? {}, match?.confidence ?? null, match?.candidates ?? [])
    const standaloneLowConfidence = Boolean(targetUri && confidence === 'low' && match?.candidates.some((entry) => entry.uri === targetUri && entry.uri.startsWith('spotify:track:') && entry.relation === null))
    return { targetUri, standaloneLowConfidence }
  }))
}

function ImportIntentChecks({ defaults, disabled = false, onChange }: { defaults: LastFmImportDefaults; disabled?: boolean; onChange: (next: LastFmImportDefaults) => void }) {
  const set = (key: 'importContent' | 'includeHistoricalPlayCounts', value: boolean) => {
    const next = { ...defaults, [key]: value }
    if (validImportIntent(next.importContent, next.includeHistoricalPlayCounts)) onChange(next)
  }
  return <fieldset className="import-intent-checks" disabled={disabled}>
    <legend>Choose what Retune should import</legend>
    <label><input type="checkbox" checked={defaults.importContent} disabled={disabled || (!defaults.includeHistoricalPlayCounts && defaults.importContent)} onChange={(event) => set('importContent', event.target.checked)} /><span><strong>Import tracks and albums found in history</strong><small>Add scrobbled Spotify content to Retune.</small></span></label>
    <label><input type="checkbox" checked={defaults.includeHistoricalPlayCounts} disabled={disabled || (!defaults.importContent && defaults.includeHistoricalPlayCounts)} onChange={(event) => set('includeHistoricalPlayCounts', event.target.checked)} /><span><strong>Include historical play counts</strong><small>Apply Last.fm history to matched Retune tracks.</small></span></label>
  </fieldset>
}

function ImportLoadingPane({ title = 'Loading Last.fm tracks and preparing batches…', detail = 'This may take a few moments.' }: { title?: string; detail?: string }) {
  return <section className="import-loading-pane" role="status"><span className="import-spinner" aria-hidden="true" /><h2>{title}</h2><p>{detail}</p></section>
}

function DownloadPane({ state, defaults, busy, onDefaults, onStart }: { state: ImportStateView; defaults: LastFmImportDefaults; busy: boolean; onDefaults: (defaults: LastFmImportDefaults) => void; onStart: () => void }) {
  const isSetup = state.phase === null
  const isSuspended = state.phase === 'suspended'
  const isAggregating = state.phase === 'aggregating'
  const action = downloadAction(state.phase, state.retryableError)
  const copy = importDownloadCopy(state)
  if (busy || (!state.retryableError && (state.phase === 'downloading' || isAggregating))) {
    return <ImportLoadingPane title={isAggregating ? 'Preparing Last.fm review batches…' : busy ? 'Starting Last.fm import…' : 'Importing Last.fm tracks…'} detail={isAggregating || busy ? 'This may take a few moments.' : `${copy.progress}. Your review batches will appear when they’re ready.`} />
  }
  if (isSetup && !state.username) return <section className="import-empty"><strong>Last.fm isn’t connected</strong><span>Connect Last.fm below to import your listening history.</span></section>
  return <section className="import-progress-pane" aria-labelledby="import-progress-title">
    <div className="import-progress-copy">
      <p className="eyebrow">LAST.FM HISTORY</p>
      <h2 id="import-progress-title">{isSetup ? 'Import your complete Last.fm history' : isSuspended ? 'Import suspended for account safety' : isAggregating ? 'Preparing your review queue' : 'Downloading your Last.fm history'}</h2>
      <p>{copy.detail}</p>
      <p className="import-history-breadcrumb">{copy.breadcrumb}</p>
      {!isSetup && !isSuspended && <><progress max={100} value={importDownloadPercent(state.downloadedPages, state.totalPages)} aria-label="Last.fm download progress" /><span className="import-progress-label">{copy.progress}</span></>}
      {isSetup && <ImportIntentChecks defaults={defaults} disabled={busy} onChange={onDefaults} />}
      <p className="import-leave-running">You can leave this running — Retune keeps playing, and Spotify is contacted only when you open a review batch.</p>
      {state.retryableError && <p className="import-error" role="alert">{state.retryableError.message} {state.retryableError.retryable ? `Attempt ${state.retryableError.attempt}. Retrying automatically while Retune is running.` : ''}</p>}
      {!action.disabled && <button type="button" className="primary" disabled={busy} onClick={onStart}>{action.label}</button>}
    </div>
  </section>
}

function MatchPickerDialog({ kind, targetCount, query: initialQuery, candidates, selectedAlbums, selectedUri, selectedConfidence, busy, onCancel, onSearch, onChoose }: { kind: PickerKind; targetCount: number; query: string; candidates: AlbumCandidate[]; selectedAlbums: AlbumCandidate[]; selectedUri: string | null; selectedConfidence: MatchResult['confidence']; busy: boolean; onCancel: () => void; onSearch: (query: string) => void; onChoose: (uri: string) => void }) {
  const [query, setQuery] = useState(initialQuery)
  const [choice, setChoice] = useState(selectedUri ?? '')
  useEffect(() => { setQuery(initialQuery) }, [initialQuery])
  useEffect(() => { setChoice(selectedUri ?? '') }, [selectedUri])
  return <ModalDialog className="import-picker-dialog" labelledBy="import-picker-title" onCancel={onCancel} onSubmit={() => { if (choice) void onChoose(choice) }}>
    <header><p className="eyebrow">{kind === 'album' ? 'CHANGE ALBUM' : targetCount > 1 ? 'MAP SELECTED ROWS' : 'CHANGE TRACK'}</p><h2 id="import-picker-title">{kind === 'album' ? 'Choose a Spotify release' : targetCount > 1 ? `Choose one Spotify track for ${targetCount} Last.fm rows` : 'Choose a Spotify track'}</h2></header>
    {kind === 'track' && selectedAlbums.length > 0 && <label className="import-picker-album-tracks">Tracks from selected album matches<select autoFocus value={selectedAlbums.some((album) => album.trackUris.includes(choice)) ? choice : ''} disabled={busy} onChange={(event) => setChoice(event.target.value)}><option value="">Choose a track…</option>{selectedAlbums.map((album) => <optgroup key={album.uri} label={`${album.name} — ${album.artist}`}>{album.trackUris.map((uri, index) => <option key={`${album.uri}:${uri}`} value={uri}>{index + 1}. {album.trackNames[index] || `Track ${index + 1}`}</option>)}</optgroup>)}</select></label>}
    <div className="import-picker-search"><label htmlFor="import-picker-query">{kind === 'track' ? 'Search all Spotify' : 'Search Spotify or paste a share link'}</label><div><input id="import-picker-query" autoFocus={kind === 'album' || selectedAlbums.length === 0} value={query} onChange={(event) => setQuery(event.target.value)} onKeyDown={(event) => { if (event.key === 'Enter' && !busy && query.trim()) { event.preventDefault(); onSearch(query) } }} /><button type="button" disabled={busy || !query.trim()} onClick={() => onSearch(query)}>Search</button></div></div>
    <div className="import-picker-results" aria-live="polite">{candidates.length ? candidates.slice(0, 10).map((candidate) => <label className={`import-picker-option${kind === 'track' ? ' import-picker-track' : ''}`} key={candidate.uri}><input type="radio" name="import-picker-choice" checked={choice === candidate.uri} onChange={() => setChoice(candidate.uri)} /><span><strong>{candidate.name}</strong><small>{candidate.artist}{kind === 'album' ? ` · ${candidate.trackUris.length} tracks` : candidate.trackAlbums[0] ? ` · ${candidate.trackAlbums[0]}` : ''}</small></span><em>{kind === 'album' ? relationLabel(candidate.relation) : confidenceLabel(candidate.uri === selectedUri && selectedConfidence ? selectedConfidence : candidate.relation === 'best-match' ? 'exact' : candidate.relation ? 'likely' : 'low')}</em>{kind === 'track' && <time aria-label={candidate.trackDurations?.[0] ? `Duration ${formatTime(candidate.trackDurations[0])}` : 'Duration unavailable'}>{candidate.trackDurations?.[0] ? formatTime(candidate.trackDurations[0]) : '—'}</time>}</label>) : <p className="muted">Search to load up to 10 real Spotify candidates.</p>}</div>
    {kind === 'album' && <p className="import-picker-note">Counts follow the tracks you keep. Choosing a release remaps this page together.</p>}
    <footer><button type="button" onClick={onCancel}>Cancel</button><button type="submit" className="primary" disabled={busy || !choice}>Use This {kind === 'album' ? 'Album' : 'Track'}</button></footer>
  </ModalDialog>
}

function CollectionAlbumDialog({ page, collection, initialPreviewUri, busy, onCancel, onPage, onError }: { page: PageView; collection: CollectionMatchView; initialPreviewUri?: string; busy: boolean; onCancel: () => void; onPage: (page: PageView) => void; onError: (error: unknown) => void }) {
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
    <header className="import-dialog-drag-handle" title="Drag to move" onPointerDown={dragDialog} onPointerMove={dragDialog} onPointerUp={dragDialog} onPointerCancel={dragDialog}><p className="eyebrow">COLLECTION ALBUM MATCHES</p><h2 id="collection-dialog-title">Add albums from Spotify</h2><p className="muted">Search one album at a time, preview it, and build the match set without changing library membership.</p></header>
    {preview && previewScreen === 'preview' ? <>
      <button type="button" className="spotify-page-back" onClick={() => closePreview()}>‹ Back to results</button>
      <SpotifyAlbumPresentation album={collectionAlbumPresentation(preview, previewCoverage?.trackStatuses)} compact />
      <p className="import-collection-coverage">{collectionCoverageStatus(collection.coverage)} · {previewCoverage ? collectionPreviewCoverageCopy(previewCoverage) : 'Preview coverage will update after adding'} · {preview.totalTracks ?? preview.trackUris.length} Spotify tracks</p>
      <p className="import-collection-attribution"><a href={`https://open.spotify.com/album/${preview.uri.split(':').pop()}`} onClick={(event) => { event.preventDefault(); void openExternalDestination({ kind: 'spotifyAlbum', id: preview.uri.split(':').pop() ?? '' }).catch(onError) }}>Open in Spotify ↗</a> · Track match state is shown above.</p>
      <footer><button type="button" onClick={() => closePreview()}>Back to results</button><button type="button" className="primary" disabled={busy || loading} onClick={() => void toggleMatch()}>{collectionAlbumActionLabel(selectedUris.includes(preview.uri))}</button></footer>
    </> : <>
      <div className="import-picker-search"><label htmlFor="collection-album-query">Search Spotify albums or paste a share link</label><div><input id="collection-album-query" autoFocus value={dialogState.query} onChange={(event) => setDialogState((state) => collectionDialogTransition(state, { type: 'set-query', query: event.target.value }))} /><button type="submit" disabled={busy || loading || !dialogState.query.trim()}>Search</button></div></div>
      <div className="import-collection-coverage" role="status">{collectionCoverageStatus(collection.coverage)}{selectedUris.length ? ` · ${selectedUris.length} selected` : ''}</div>
      <div ref={resultList} className="import-picker-results" aria-live="polite">{dialogState.results.length ? dialogState.results.map((candidate) => { const coverage = collection.coverage.previews.find((entry) => entry.uri === candidate.uri); const selected = selectedUris.includes(candidate.uri); return <article className="import-picker-option" key={candidate.uri} tabIndex={0} aria-label={`${candidate.name} by ${candidate.artist}`} onDoubleClick={() => void openPreview(candidate)} onKeyDown={(event) => { if (event.target !== event.currentTarget || (event.key !== 'Enter' && event.key !== ' ')) return; event.preventDefault(); void openPreview(candidate) }}><span><strong>{candidate.name}</strong><small>{candidate.artist}{candidate.releaseDate ? ` · ${candidate.releaseDate.slice(0, 4)}` : ''} · {candidate.totalTracks ?? candidate.trackUris.length} tracks{coverage ? ` · ${coverage.marginalMatches >= 0 ? '+' : ''}${coverage.marginalMatches} matches` : ''}</small></span><div className="import-picker-actions"><button type="button" disabled={busy || loading} onClick={(event) => { event.stopPropagation(); void openPreview(candidate) }} onDoubleClick={(event) => event.stopPropagation()}>Preview</button><button type="button" disabled={busy || loading} onClick={(event) => { event.stopPropagation(); void toggleResultMatch(candidate) }} onDoubleClick={(event) => event.stopPropagation()}>{collectionAlbumActionLabel(selected)}</button></div></article> }) : <p className="muted">Search to load up to 10 Spotify album summaries.</p>}</div>
      <VerticalResizeHandle target={resultList} label="Resize Spotify search results" minHeight={42} />
      {collection.cachedAlbums.length > 0 && <section className="import-selected-albums"><h3>Selected albums</h3>{selectedUris.map((uri) => { const candidate = collection.cachedAlbums.find((entry) => entry.uri === uri); if (!candidate) return null; const matched = collection.coverage.selectedAlbums.find((entry) => entry.uri === uri); return <article key={uri} className="import-selected-album"><strong>{candidate.name}</strong><small>{candidate.artist} · {matched?.matched ?? 0} matches · {matched?.uniqueCoverage ?? 0} unique</small><button type="button" onClick={() => void openPreview(candidate)}>Preview</button><button type="button" disabled={busy || loading} onClick={() => removeMatch(uri)}>Remove</button></article> })}</section>}
      <footer><button type="button" onClick={onCancel}>Close</button></footer>
    </>}
  </ModalDialog>
}

function AcceptAllDialog({ albumEntities, trackEntities, busy, onCancel, onConfirm }: { albumEntities: number; trackEntities: number; busy: boolean; onCancel: () => void; onConfirm: () => void }) {
  return <ModalDialog className="import-confirm-dialog" labelledBy="import-confirm-title" onCancel={onCancel} onSubmit={onConfirm}>
    <h2 id="import-confirm-title">Accept All Imports…</h2>
    <p>This will save <strong>{trackEntities.toLocaleString()} track {trackEntities === 1 ? 'entity' : 'entities'}</strong> and <strong>{albumEntities.toLocaleString()} album {albumEntities === 1 ? 'entity' : 'entities'}</strong> using the current choices.</p>
    <p className="muted">Undecided rows use their best match. Sum is the default for each fuzzy target unless you chose another strategy. Retune applies this page by page and keeps partial progress if you leave or stop.</p>
    <footer><button type="button" disabled={busy} onClick={onCancel}>Cancel</button><button type="submit" className="primary" disabled={busy}>Accept All Imports</button></footer>
  </ModalDialog>
}

function KeyboardShortcutsDialog({ onCancel }: { onCancel: () => void }) {
  return <ModalDialog className="import-shortcuts-dialog" labelledBy="import-shortcuts-title" onCancel={onCancel}>
    <header><p className="eyebrow">KEYBOARD SHORTCUTS</p><h2 id="import-shortcuts-title">Last.fm importer controls</h2></header>
    <dl className="import-shortcuts-list"><dt>↑ / ↓</dt><dd>Move through the queue or mapping rows</dd><dt>Tab / Shift+Tab</dt><dd>Queue ↔ Last.fm source ↔ Spotify match</dd><dt>Enter</dt><dd>Open a queue batch or enter native controls</dd><dt>E</dt><dd>Open album matches or change a track match</dd><dt>Space</dt><dd>Toggle whole-album import or select a source row</dd><dt>S</dt><dd>Skip or resume the focused album</dd><dt>A</dt><dd>Accept mapped tracks</dd><dt>⌘ / Ctrl + Enter</dt><dd>Accept and archive the remainder</dd><dt>Esc</dt><dd>Exit control mode or close a dialog</dd><dt>?</dt><dd>Open this legend</dd></dl>
    <footer><button type="button" onClick={onCancel}>Close</button></footer>
  </ModalDialog>
}

function FuzzyPanel({ rows, targetUri, resultCount, mode, expanded, locked, children, onMode, onToggle, onSeparate }: { rows: ImportSourceRow[]; targetUri: string; resultCount: number; mode: CountMode; expanded: boolean; locked: boolean; children: ReactNode; onMode: (mode: CountMode) => void; onToggle: () => void; onSeparate: (ids: string[]) => void }) {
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
      <h3 id={headingId}>COUNT MERGE</h3>
      <span>{sourceNameCount} Last.fm names → 1 Spotify track</span>
      <strong>{resultCount.toLocaleString()} plays</strong>
      {locked && <small className="muted">Locked after import</small>}
      <div className="import-fuzzy-actions"><button type="button" className="text-button" aria-expanded={expanded} aria-controls={mergeId} onClick={onToggle}>{expanded ? 'Hide flow' : 'Show flow'}</button>
      {rows.length > 1 && <button type="button" className="text-button" title="Reveal original rows for individual editing; keep their matches" onClick={() => { const firstId = rows[0].stableId; onSeparate(rows.map((row) => row.stableId)); focusSeparatedRow(firstId) }}>Unmerge all</button>}</div>
    </div>
    {children}
    <div id={mergeId} className="import-fuzzy-merge" hidden={!expanded}>
      <ul className="import-fuzzy-sources" aria-label="Last.fm names and play counts">{rows.flatMap((row, rowIndex) => row.variants.map((variant, index) => {
        const name = variant.artist + ' · ' + variant.album + ' · ' + variant.track
        return <li key={row.stableId + '-' + index}><span title={name} aria-label={name}>{variant.track}</span><strong>{variant.playCount.toLocaleString()}</strong>{rows.length > 1 && index === 0 ? <button type="button" data-import-unmerge-id={row.stableId} aria-label={'Unmerge ' + row.track} title="Reveal this source row for individual editing; keep its match" onClick={() => separateOne(row.stableId, rowIndex)}>↶</button> : <span />}</li>
      }))}</ul>
      <div className="import-fuzzy-connector" aria-hidden="true" />
      <output className="import-fuzzy-result" aria-live="polite"><strong>{resultCount.toLocaleString()} plays</strong><small>{resultCopy}</small></output>
    </div>
    <fieldset disabled={locked} className="import-fuzzy-strategies" aria-label={'Play count strategy for ' + targetUri} title="This choice applies to all unlocked count merges"><legend>Play counts</legend>{(['sum', 'overwrite', 'zero'] as CountMode[]).map((value) => <label key={value}><input type="radio" name={'fuzzy-' + rows[0].stableId} checked={mode === value} onChange={() => onMode(value)} />{value === 'sum' ? 'Sum' : value === 'overwrite' ? 'Use highest' : 'Zero'}</label>)}</fieldset>
  </section>
}

function LibraryMatchDetails({ info, kind }: { info?: LibraryMatchInfo; kind: 'Track' | 'Album' }) {
  if (!info || (!info.inLibrary && !info.albumInLibrary && !info.genres.length && info.playCount === null && info.rating === null)) return null
  const membership = kind === 'Album' ? info.inLibrary ? 'Album in library' : null : info.albumInLibrary ? 'Track + album in library' : info.inLibrary ? 'Track in library' : null
  return <small className="import-library-metadata" role="group" aria-label={`${kind} library metadata`}>
    {membership && <span className="import-library-badge">{membership}</span>}
    {info.genres.length > 0 && <span>Genre: {info.genres.join(' / ')}</span>}
    {info.playCount !== null && <span>{kind === 'Album' ? 'Track plays' : 'Plays'}: {info.playCount.toLocaleString()}</span>}
    {info.rating !== null && <span aria-label={`${info.rating} out of 5 stars`}>Rating: {'★'.repeat(info.rating)}</span>}
  </small>
}

function ImporterRow({ playback, item, rowNumber, selected, highlighted, needsMatch, collection, selectedTrackUris, ambiguousChoices, libraryMatches, onSelect, onToggle, onChangeTrack, onUseTrack, onError, showQuery, locked }: { playback: ImporterPlayback | null; item: PageItem; rowNumber: number; selected: boolean; highlighted: boolean; needsMatch: boolean; collection: boolean; selectedTrackUris: Iterable<string>; ambiguousChoices: CollectionAmbiguousChoice[]; libraryMatches?: Record<string, LibraryMatchInfo>; onSelect: (event: ReactMouseEvent<HTMLDivElement>) => void; onToggle: () => void; onChangeTrack: () => void; onUseTrack: (uri: string) => void; onError: (error: unknown) => void; showQuery: boolean; locked: boolean }) {
  const match = item.matchResult
  const track = matchedTrack(item)
  const isPlaying = Boolean(track && playback?.uri === track.uri && playback.isPlaying)
  const displayedSearchTerm = collection && !track ? trackPickerQuery(item.source) : match?.searchTerm
  const suggestion = collectionSuggestion(item.source, item.matchResult, selectedTrackUris)
  const trackConfidence: ImportConfidence = selectedImportTrackConfidence(item.source.stableId, match?.selectedUri ?? null, match?.trackMatches ?? {}, match?.confidence ?? null, match?.candidates ?? [])
  const imported = item.decision.status === 'done'
  const reviewable = ['pending', 'skipped'].includes(item.decision.status)
  const disabled = locked || !reviewable
  return <article className={`import-track-row${highlighted ? ' selected' : ''}`} data-review-status={item.decision.status} data-import-source-id={item.source.stableId}>
    <div className="import-source-cell import-nav-target" data-import-nav="source" data-import-row={rowNumber} tabIndex={0} aria-label={`Last.fm source ${item.source.track}`} aria-keyshortcuts={IMPORT_NAV_KEYS} onClick={(event) => { if (!(event.target as Element).closest('button,input,select,textarea,a,label,[contenteditable="true"]')) onSelect(event) }}><span className="import-mapped-status"><input type="checkbox" checked={selected} disabled={disabled} onChange={onToggle} aria-label={`Select ${item.source.track}`} /></span><div className="import-track-copy"><strong>{item.source.track}</strong><small>{item.source.playCount.toLocaleString()} plays · last {new Date(item.source.latest * 1000).toLocaleDateString()}</small>{imported && <small className="import-completed-copy">✓ Imported</small>}</div></div>
    <div className={`import-match-cell import-nav-target${track ? ' has-play-button' : ''}${needsMatch ? ' needs-action' : ''}`} data-import-nav="match" data-import-row={rowNumber} tabIndex={0} aria-label={`Spotify match for ${item.source.track}`} aria-keyshortcuts={IMPORT_NAV_KEYS}>{track && <button type="button" className="import-play-button" aria-label={`${isPlaying ? 'Pause' : 'Play'} ${track.name} on Spotify`} title={`${isPlaying ? 'Pause' : 'Play'} ${track.name} on Spotify`} onClick={() => { void lastfmGateway.playTrack(track).catch(onError) }}><span aria-hidden="true">{isPlaying ? '⏸' : '▶'}</span>{isPlaying ? 'Pause' : 'Play'}</button>}{track ? <><strong>{track.name}</strong><small>Artist: {track.artist}{track.album && <> · Album: {track.album}</>}{track.durationSecs > 0 && <> · Length: {formatTime(track.durationSecs)}</>}</small><span className={`confidence ${trackConfidence ?? 'low'}`}>{confidenceLabel(trackConfidence ?? 'low')}</span>{collection && trackConfidence === 'exact' && !imported && <span className="import-strong-match">STRONG MATCH</span>}{imported && <span className="import-completed-badge">ALREADY IMPORTED</span>}<LibraryMatchDetails info={libraryMatches?.[track.uri]} kind="Track" /></> : ambiguousChoices.length ? <><strong className="import-action-required">Multiple matches</strong><small>Choose the Spotify track for this Last.fm row.</small><select className="import-ambiguity-select" aria-label={`Choose track match for ${item.source.track}`} value="" disabled={disabled} onChange={(event) => { if (event.target.value) onUseTrack(event.target.value) }}><option value="" disabled>Choose a track…</option>{ambiguousChoices.map((choice) => <option key={choice.uri} value={choice.uri}>{choice.track} · {choice.durationSecs ? formatTime(choice.durationSecs) : '—'}{choice.artist ? ` — ${choice.artist}` : ''} — {choice.album}{choice.recommended ? ' — recommended' : ''}</option>)}</select></> : suggestion ? <><strong>{suggestion.name}</strong><small>{suggestion.artist} · {suggestion.trackAlbums[0] || 'Track result'}</small><span className="import-suggestion-label">SUGGESTED</span><button type="button" className="import-match-action" disabled={disabled} onClick={() => onUseTrack(suggestion.uri)}>Use This Track</button></> : needsMatch ? <><strong className="import-action-required">Unmapped</strong><small>Left for later when you accept</small></> : <small className="muted">No supported match</small>}{showQuery && displayedSearchTerm && <code>q={displayedSearchTerm}</code>}<button type="button" className="text-button" disabled={disabled} onClick={onChangeTrack}>Change Track…</button></div>
  </article>
}

function ImportGenreInput({ value, suggestions, disabled, onDraft, onCommit }: { value: string; suggestions: string[]; disabled: boolean; onDraft: (value: string) => void; onCommit: (value: string) => void }) {
  const [draft, setDraft] = useState(value)
  useEffect(() => {
    setDraft(value)
  }, [value])
  return <AutocompleteInput ariaLabel="Import genre" disabled={disabled} suggestions={suggestions} value={draft} onValue={(next) => {
    setDraft(next)
    onDraft(next)
  }} onBlur={() => onCommit(draft)} onKeyDown={(event) => {
    if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
      event.preventDefault()
      event.currentTarget.blur()
    }
  }} placeholder="No change" />
}

function BatchNameEditor({ value, target, surface, editing, error, disabled, onBegin, onChange, onCommit, onCancel }: { value: string; target: BatchNameTarget; surface: BatchNameSurface; editing: BatchNameEdit | null; error?: string | null; disabled?: boolean; onBegin: () => void; onChange: (value: string) => void; onCommit: (value: string) => void; onCancel: () => void }) {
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
    return <span className="import-batch-name-editor"><textarea ref={textarea} rows={1} maxLength={IMPORT_BATCH_NAME_MAX_LENGTH} aria-label="Batch name" aria-invalid={Boolean(error)} aria-describedby={error ? errorId : undefined} value={editing.draft} disabled={disabled} onChange={(event) => { blurHandled.current = false; cancelled.current = false; onChange(event.currentTarget.value) }} onKeyDown={(event) => { if (event.key === 'Enter' && !event.nativeEvent.isComposing) { event.preventDefault(); blurHandled.current = true; onCommit(editing.draft) } else if (event.key === 'Escape') { event.preventDefault(); cancelled.current = true; onCancel() } }} onBlur={() => { if (blurHandled.current || cancelled.current) return; blurHandled.current = true; onCommit(editing.draft) }} /><small id={errorId} className="import-batch-name-error" role={error ? 'alert' : undefined}>{error}</small></span>
  }
  return <span className="import-batch-name-display"><span>{value}</span><button type="button" className="import-batch-name-pencil" aria-label={`Rename ${value}`} title="Rename batch" disabled={disabled} onClick={(event) => { event.stopPropagation(); onBegin() }}>✎</button></span>
}

function ImportPage({ playback, page, onApply, failed, showQueries, onRefresh, onNext, onApplied, onPrevious, onArchiveBatch, onIgnoreBatch, onError, onCollectionPage, onTabToQueue, onShortcuts, onStatus, onMutation, batchNameEdit, batchNameError, onBeginBatchRename, onChangeBatchName, onCommitBatchName, onCancelBatchRename }: { playback: ImporterPlayback | null; page: PageView; onApply: (page: PageView, ids: string[], options: ImportPageOptions, archiveRemainder: boolean) => Promise<void>; failed: boolean; showQueries: boolean; onRefresh: (strict?: boolean) => Promise<ImportQueueItem[]>; onNext: (queue?: ImportQueueItem[], focusQueue?: boolean) => void; onApplied: (archiveRemainder: boolean, keepCurrentBatch: boolean) => Promise<void>; onPrevious: () => void; onArchiveBatch: () => void; onIgnoreBatch: () => void; onError: (error: unknown) => void; onCollectionPage: (page: PageView) => void; onTabToQueue: () => boolean; onShortcuts: () => void; onStatus: ShortcutStatus; onMutation: (running: boolean) => void; batchNameEdit: BatchNameEdit | null; batchNameError: string | null; onBeginBatchRename: (target: BatchNameTarget, surface: BatchNameSurface) => void; onChangeBatchName: (value: string) => void; onCommitBatchName: (target: BatchNameTarget, value: string) => void; onCancelBatchRename: () => void }) {
  const selectedAlbumItem = selectedAlbumRow(page)
  const selectedAlbumUri = selectedAlbumItem?.matchResult?.selectedUri
  const [reviewDraft, setReview] = useState<ReviewState>(() => reviewForPage(page))
  const review = reviewDraft.wholeAlbum && !selectedAlbumUri ? { ...reviewDraft, wholeAlbum: false } : reviewDraft
  const optionSaves = useRef<Promise<unknown>>(Promise.resolve())
  const optionWrites = useRef({ pending: new Map<number, { page: PageView; options: ImportPageOptions }>(), running: false, generation: 0, accepting: false })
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
  const [genreSuggestions, setGenreSuggestions] = useState<string[]>([])
  const selectedAlbums = useRef<HTMLDetailsElement>(null)
  const [separateSourceIds, setSeparateSourceIds] = useState<Set<string>>(new Set())
  const [collapsedFuzzy, setCollapsedFuzzy] = useState<Set<string>>(new Set())
  const [pageError, setPageError] = useState<string>()
  const [rowSelection, setRowSelection] = useState<ImportRowSelection>({ ids: new Set(), anchor: null })
  const [selectionTouched, setSelectionTouched] = useState(false)
  const [rowSort, setRowSort] = useState<ImportRowSort>('plays')
  const reviewKey = useRef(reviewBatchKey(page))
  useEffect(() => {
    const nextKey = reviewBatchKey(page)
    const previousKey = reviewKey.current
    const changed = reviewKey.current.batchId !== nextKey.batchId || reviewKey.current.artist !== nextKey.artist || reviewKey.current.album !== nextKey.album
    if (changed) genreEdited.current = false
    const incoming = reviewForPage(page)
    const useLibraryGenre = !genreEdited.current
    setReview((current) => {
      const next = mergeReviewBatchDraft(current, previousKey, incoming, nextKey)
      return { ...next, wholeAlbum: next.wholeAlbum && Boolean(selectedAlbumUri), genre: useLibraryGenre ? incoming.genre : next.genre }
    })
    reviewKey.current = nextKey
    setApplyState('ready')
    if (changed) { setSeparateSourceIds(new Set()); setCollapsedFuzzy(new Set()); setPageError(undefined) }
    if (!page.collection) { setCollectionDialogOpen(false); setCollectionPreviewUri(undefined) }
  }, [page, selectedAlbumUri])
  useEffect(() => { setRowSelection({ ids: new Set(), anchor: null }); setSelectionTouched(false) }, [page.batchId])
  useEffect(() => {
    let active = true
    libraryGateway.genreValues().then((values) => { if (active) setGenreSuggestions(values) }).catch((error) => { if (active) onError(error) })
    return () => { active = false }
  }, [onError])
  const withGenreDraft = (next: ReviewState): ReviewState => next.genre === genreDraft.current ? next : { ...next, genre: genreDraft.current }
  const saveOptions = (next: ReviewState) => {
    const options = pageOptions(withGenreDraft(next), page)
    const writes = optionWrites.current
    const generation = ++writes.generation
    writes.pending.set(page.batchId, { page, options })
    if (!writes.running) {
      writes.running = true
      optionSaves.current = (async () => {
        let failure: unknown
        try {
          while (writes.pending.size) {
            const [batchId, next] = writes.pending.entries().next().value!
            writes.pending.delete(batchId)
            try { await lastfmGateway.saveOptions(next.page, next.options) } catch (error) { failure = error }
          }
          if (failure !== undefined) throw failure
        } finally { writes.running = false }
      })()
    }
    return optionSaves.current.then(() => generation === writes.generation && !writes.accepting)
  }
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
  const projectedRows = page.rows.map((item) => ({ ...item, decision: review.decisions[item.source.stableId] ?? item.decision }))
  const projectedPage = { ...page, rows: projectedRows }
  const reviewableAlbumRows = page.archived ? [] : projectedRows.filter((item) => item.decision.status === 'pending' || item.decision.status === 'skipped')
  const canResumeAlbum = reviewableAlbumRows.length > 0 && reviewableAlbumRows.every((item) => item.decision.status === 'skipped')
  const toggleAlbumSkip = async () => {
    const action = canResumeAlbum ? 'restore' : 'skip-album'
    await run(() => lastfmGateway.review({ batchId: page.batchId, action, artist: page.artist, album: page.album }), (nextQueue) => {
      onStatus(action === 'restore' ? `${page.customBatch ? 'Batch' : 'Album'} resumed.` : `${page.customBatch ? 'Batch' : 'Album'} skipped. Press S again to resume it.`)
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
      onStatus(page.archived ? 'Batch returned to the import queue.' : 'Batch archived.')
      onNext(nextQueue, true)
    })
  }
  const apply = async (shouldArchiveRemainder = false) => {
    if (!selectedMappedIds.length) {
      onStatus('Map at least one source track before accepting.')
      return
    }
    setBusy(true)
    onMutation(true)
    let accepted = false
    try {
      const currentReview = withGenreDraft(review)
      setArchiveRemainder(shouldArchiveRemainder)
      setReview(currentReview)
      setPageError(undefined)
      setApplyState('enqueueing')
      optionWrites.current.accepting = true
      // Apply carries the complete latest options; only an already-started save must finish.
      optionWrites.current.pending.delete(page.batchId)
      await optionSaves.current.catch(() => {})
      await onApply(page, selectedMappedIds, pageOptions(currentReview, page, new Set(selectedMappedIds)), shouldArchiveRemainder)
      accepted = true
      setApplyState('loading')
    } catch (error) { setApplyState('error'); setPageError('Couldn’t apply this batch. Your library is unchanged. Try again.'); onError(error) } finally { optionWrites.current.accepting = false; onMutation(false); setBusy(false) }
    if (accepted) {
      const hasRemainder = selectedMappedIds.length < reviewableAlbumRows.length
      await onApplied(shouldArchiveRemainder && hasRemainder, !shouldArchiveRemainder && hasRemainder)
    }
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
      setPageError('Couldn’t retry this batch. Its choices are unchanged. Try again.')
      onError(error)
    } finally {
      onMutation(false)
      setBusy(false)
    }
  }
  const pickerItem = picker ? page.rows.find((item) => item.source.stableId === picker.sourceId) : undefined
  const pickerMatch = pickerItem?.matchResult
  const pickerCandidatePool = picker ? [...new Map(picker.sourceIds.flatMap((sourceId) => page.rows.find((item) => item.source.stableId === sourceId)?.matchResult?.candidates ?? []).map((candidate) => [candidate.uri, candidate])).values()] : []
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
  const searchPicker = async (query: string) => {
    if (!picker) return
    const activePicker = picker
    if (activePicker.kind === 'track') await runPageMutation(() => lastfmGateway.changeTrack(page.batchId, activePicker.sourceId, query))
    else await run(() => lastfmGateway.changeAlbum(page.batchId, activePicker.sourceId, query))
    setPicker((current) => current && current.kind === activePicker.kind && current.sourceId === activePicker.sourceId ? { ...current, query } : current)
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
      onStatus('Control mode ended.')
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
      if (!focusFirstImportControl(nav) && !(row === 0 && kind === 'source' && focusWholeAlbumControl())) onStatus('No native control in this mapping target.')
      return
    }
    if (event.key === '?') {
      onShortcuts()
      return
    }
    if (failed) {
      if (event.key.toLowerCase() === 'a') void retry()
      else onStatus('Retry this failed batch before editing it.')
      return
    }
    if (event.key.toLowerCase() === 'e') {
      const item = row === 0 ? undefined : visibleRows[row - 1]
      if (row === 0) {
        if (collection) openCollectionAlbums()
        else openAlbumPicker()
      }
      else if (item && ['pending', 'skipped'].includes(item.decision.status)) openTrackPicker(item.source.stableId)
      else onStatus('This source track is already done or ignored.')
      return
    }
    if (event.key === ' ') {
      if (row === 0) {
        if (collection) onStatus('Use Import full album on each match to choose full albums.')
        else if (!selectedAlbumUri) onStatus('Choose a Spotify album before importing the whole album.')
        else if (!review.importContent) onStatus('Enable content import before selecting the whole album.')
        else void persist({ ...review, wholeAlbum: !review.wholeAlbum }, true)
        return
      }
      const item = visibleRows[row - 1]
      if (!['pending', 'skipped'].includes(item.decision.status)) onStatus('This source track cannot be selected.')
      else toggleRow(item.source.stableId)
      return
    }
    if (event.key.toLowerCase() === 's') {
      if (!reviewableAlbumRows.length) onStatus('This album is done or ignored; nothing changed.')
      else void toggleAlbumSkip()
      return
    }
    if (event.key.toLowerCase() === 'a') void apply()
  }
  const selectedAlbumCandidate = selectedAlbumItem?.matchResult?.candidates.find((candidate) => candidate.uri === selectedAlbumUri)
  const albumAdvisory = selectedAlbumAdvisory(projectedPage)
  const selectedAlbumName = selectedAlbumCandidate?.name ?? 'Choose a release'
  const mappedIds = reviewableAlbumRows.filter((item) => matchedTrack(item)).map((item) => item.source.stableId)
  const selectedMappedIds = selectionTouched ? mappedIds.filter((id) => rowSelection.ids.has(id)) : mappedIds
  const requiredMatchIds = reviewableAlbumRows.filter((item) => !matchedTrack(item)).map((item) => item.source.stableId)
  const requiredMatches = new Set(requiredMatchIds)
  const collection = page.collection !== null
  const collectionMatches = page.collection
  const selectedCollectionUris = collectionMatches ? selectedCollectionAlbumUris(collectionMatches.cachedAlbums, collectionMatches.selectedAlbumUris) : []
  const addedCollectionAlbums = collectionMatches?.cachedAlbums.filter((candidate) => selectedCollectionUris.includes(candidate.uri)) ?? []
  const selectedCollectionAlbumSummary = `${selectedCollectionUris.length} ${selectedCollectionUris.length === 1 ? 'album' : 'albums'} added`
  const wholeAlbumDisabled = busy || failed || !review.importContent || !selectedAlbumUri
  const selectedCollectionTrackUris = collectionMatches
    ? new Set(collectionMatches.cachedAlbums.filter((candidate) => selectedCollectionUris.includes(candidate.uri)).flatMap((candidate) => candidate.trackUris))
    : new Set<string>()
  for (const item of page.rows) {
    const chosen = item.matchResult?.selectedUri
    const uri = chosen?.startsWith('spotify:track:') ? chosen : chosen ? item.matchResult?.trackMatches[item.source.stableId] : null
    if (uri) selectedCollectionTrackUris.add(uri)
  }
  const orderedRows = sortImportRows(projectedRows, requiredMatchIds, rowSort)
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
  const mergedIds = (id: string) => mergedRows.get(id)?.map((item) => item.source.stableId) ?? [id]
  const visibleRows = orderedRows.filter((item) => !mergedRows.has(item.source.stableId) || mergedRows.get(item.source.stableId)![0] === item)
  const selectableIds = orderedRows.filter((item) => ['pending', 'skipped'].includes(item.decision.status)).map((item) => item.source.stableId)
  const acceptedRowIds = (selectionTouched ? [...rowSelection.ids] : mappedIds).filter((id) => selectableIds.includes(id))
  const selectedRowIds = selectionTouched ? acceptedRowIds : []
  const allRowsSelected = selectableIds.length > 0 && acceptedRowIds.length === selectableIds.length
  const selectRow = (id: string, event: ReactMouseEvent<HTMLDivElement>) => {
    if (busy || failed) return
    const visibleIds = visibleRows.filter((item) => selectableIds.includes(item.source.stableId)).map((item) => item.source.stableId)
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
    onStatus('Original source rows shown. Spotify matches and play counts are unchanged.')
  }
  const toggleAllRows = () => { setSelectionTouched(true); setRowSelection(allRowsSelected ? { ids: new Set(), anchor: null } : { ids: new Set(selectableIds), anchor: selectableIds[0] ?? null }) }
  const mapSelectedRows = () => {
    const sourceId = selectedRowIds[0]
    const item = page.rows.find((entry) => entry.source.stableId === sourceId)
    if (sourceId && item) setPicker({ kind: 'track', sourceId, sourceIds: selectedRowIds, query: trackPickerQuery(item.source) })
  }
  const summary = collection ? collectionSummary(projectedPage, selectedCollectionTrackUris) : null
  const suggestedMatches = collection ? orderedRows.flatMap((item) => {
    if (!['pending', 'skipped'].includes(item.decision.status)) return []
    const suggestion = collectionSuggestion(item.source, item.matchResult, selectedCollectionTrackUris)
    return suggestion ? [{ id: item.source.stableId, uri: suggestion.uri }] : []
  }) : []
  const applySuggestedMatches = async () => {
    const next = await runPageMutation(() => lastfmGateway.selectMatches(page.batchId, suggestedMatches))
    if (next) {
      if (selectionTouched) setRowSelection((current) => ({ ids: new Set([...current.ids, ...suggestedMatches.map(({ id }) => id)]), anchor: current.anchor }))
      onStatus(`${suggestedMatches.length} suggested ${suggestedMatches.length === 1 ? 'match' : 'matches'} selected.`)
    }
  }
  // Release-shaped batches can opt into the same collection workflow used by
  // batches without Last.fm album metadata.
  return <section className="import-review" aria-labelledby="import-review-title" aria-busy={applyState === 'enqueueing' || applyState === 'loading'} onKeyDown={handleNavigationKeyDown}>
    <header className="import-review-header"><div><p className="eyebrow">{page.artist}</p><h2 id="import-review-title"><BatchNameEditor value={importPageTitle(page)} target={page} surface="detail" editing={batchNameEdit} error={batchNameError} disabled={busy || failed || page.archived} onBegin={() => onBeginBatchRename(page, 'detail')} onChange={onChangeBatchName} onCommit={(name) => onCommitBatchName(page, name)} onCancel={onCancelBatchRename} /></h2><p className="import-page-meta">{page.rows.length} source tracks · {page.rows.reduce((total, item) => total + item.source.playCount, 0).toLocaleString()} plays</p>{collection && <><p className="import-collection-note">{page.customBatch ? 'You combined these Last.fm batches. Added Spotify albums constrain and rerank all of their track choices together.' : page.album ? 'This Last.fm release started with one Spotify match. Added Spotify albums can narrow and rerank its track choices.' : 'Last.fm supplied no album metadata. Tracks are matched individually. Added Spotify albums can narrow the choices.'}</p>{summary && <div className="import-collection-summary">{summary.imported > 0 && <span className="is-imported">{summary.imported} tracks imported</span>}<span className="is-automatic">{summary.automatic} automatically selected</span><span className="is-suggested">{summary.suggested} suggested</span><span className="needs-review">{summary.needsReview} need review</span></div>}</>}</div><div className="import-page-actions"><button type="button" disabled={busy || failed || page.pageNumber <= 1} aria-label="Previous batch" onClick={onPrevious}>‹</button><span>Batch {page.pageNumber} of {page.pageCount}</span><button type="button" disabled={busy || failed || page.pageNumber >= page.pageCount} aria-label="Next batch" onClick={() => onNext()}>›</button>{page.archived ? <button type="button" disabled={busy || failed} onClick={() => void toggleBatchArchive()}>Unarchive Batch</button> : <>{!collection && <><button type="button" disabled={busy || failed} onClick={openAlbumPicker}>Change Album…</button><button type="button" disabled={busy || failed} onClick={() => void activateCollection()}>Add Album…</button></>}<button type="button" disabled={busy || failed} onClick={() => void toggleAlbumSkip()}>{canResumeAlbum ? `Resume ${page.customBatch ? 'Batch' : 'Album'}` : `Skip ${page.customBatch ? 'Batch' : 'Album'}`}</button>{!page.customBatch && <><button type="button" disabled={busy || failed} onClick={onIgnoreBatch}>Ignore batch</button><button type="button" disabled={busy || failed} onClick={() => void run(() => lastfmGateway.review({ batchId: page.batchId, action: 'ignore-artist', artist: page.artist, album: page.album }), onNext)}>Ignore Artist</button></>}</>}</div></header>
    {page.archived ? <section className="import-archived"><strong>Archived batch</strong><span>This batch is out of the import queue and excluded from Accept All. Unarchive it to keep matching or import it.</span></section> : <><div className="import-album-strip"><div className="import-nav-target" data-import-nav="source" data-import-row="0" tabIndex={0} aria-label="Last.fm album source" aria-keyshortcuts={IMPORT_NAV_KEYS}><p>{collection && !page.album && !page.customBatch ? 'WHAT LAST.FM SUPPLIED' : 'WHAT I’M IMPORTING'}</p><strong>{importPageTitle(page)}</strong><small>{page.customBatch ? `${page.artist} · ${page.albumLabelCount ?? 0} source albums · ${page.rows.length} source tracks` : collection && !page.album ? `${page.artist} · no album metadata · ${page.rows.length} source tracks matched individually` : `${page.artist} · ${page.rows.length} source tracks${collection ? ' · matched across Spotify albums' : ''}`}</small></div>{collection ? <div className="import-nav-target" data-import-nav="match" data-import-row="0" tabIndex={0} aria-label="Spotify album matches" aria-keyshortcuts={IMPORT_NAV_KEYS}><p>SPOTIFY ALBUM MATCHES</p><strong>{selectedCollectionUris.length ? selectedCollectionAlbumSummary : 'No album matches yet'}</strong><small>{collectionMatches ? collectionCoverageStatus(collectionMatches.coverage) : 'Search Spotify to build a match set'}</small><button type="button" disabled={busy || failed} onClick={() => openCollectionAlbums()}>{page.album ? 'Manage Albums…' : 'Add albums…'}</button></div> : <div className="import-nav-target" data-import-nav="match" data-import-row="0" tabIndex={0} aria-label="Spotify album match" aria-keyshortcuts={IMPORT_NAV_KEYS}><p>SPOTIFY MATCH</p><strong>{selectedAlbumName}</strong><small>{selectedAlbumCandidate ? relationLabel(selectedAlbumCandidate.relation) : 'No release selected'}</small>{albumAdvisory.strong && <span className="import-strong-match" role="status">STRONG MATCH{albumAdvisory.extraTrackCount ? ` · ${albumAdvisory.extraTrackCount} extra Spotify track${albumAdvisory.extraTrackCount === 1 ? '' : 's'}` : ''}</span>}{selectedAlbumUri && <LibraryMatchDetails info={page.libraryMatches?.[selectedAlbumUri]} kind="Album" />}<button type="button" disabled={busy || failed} onClick={openAlbumPicker}>Change Album…</button></div>}</div>
    {collection && collectionMatches && selectedCollectionUris.length > 0 && <><details ref={selectedAlbums} className="import-selected-album-cards" open={selectedAlbumsExpanded} onToggle={(event) => setSelectedAlbumsExpanded(event.currentTarget.open)}><summary><strong>{selectedCollectionAlbumSummary}</strong><small>{collectionCoverageStatus(collectionMatches.coverage)}</small></summary>{selectedCollectionUris.map((uri) => { const candidate = collectionMatches.cachedAlbums.find((entry) => entry.uri === uri); const coverage = collectionMatches.coverage.selectedAlbums.find((entry) => entry.uri === uri); if (!candidate) return null; const metadata = [candidate.artist, candidate.releaseDate?.slice(0, 4), candidate.albumType].filter(Boolean).join(' · '); const importAlbum = collectionMatches.fullAlbumUris.includes(uri); return <article className="import-selected-album-card" key={uri}><div className="import-selected-album-art">{candidate.imageUrl ? <img src={candidate.imageUrl} alt="" /> : <span aria-hidden="true">♪</span>}</div><div className="import-selected-album-copy"><strong>{candidate.name}</strong><small>{metadata} · {coverage?.matched ?? 0} matches · {coverage?.uniqueCoverage ?? 0} unique</small><LibraryMatchDetails info={page.libraryMatches?.[uri]} kind="Album" /></div><span className="import-album-source">MATCH SET</span><label className="import-album-import-option"><input type="checkbox" aria-label={`Import full album: ${candidate.name}`} checked={importAlbum} disabled={busy || failed || !review.importContent} onChange={(event) => { const enabled = event.currentTarget.checked; void runPageMutation(() => lastfmGateway.collectionSetAlbumImport(page.batchId, page.artist, uri, enabled)) }} /><span><span>Import full album</span><small>{importAlbum ? 'Full album' : 'Matched tracks only'}</small></span></label><button type="button" disabled={busy || failed} onClick={() => openCollectionAlbums(uri)}>Preview</button><button type="button" disabled={busy || failed} onClick={() => void removeCollectionAlbum(uri)}>Remove</button></article> })}</details>{selectedAlbumsExpanded && <VerticalResizeHandle target={selectedAlbums} label="Resize album matches" minHeight={58} />}</>}
    <div className="import-options" role="group" aria-label="Import options"><label><input type="checkbox" aria-label="Import tracks and albums found in history" checked={review.importContent} disabled={busy || failed || (!review.includeHistoricalPlayCounts && review.importContent)} onChange={(event) => intentChange('importContent', event.target.checked)} /> Import tracks and albums found in history</label><label><input type="checkbox" aria-label="Include historical play counts" checked={review.includeHistoricalPlayCounts} disabled={busy || failed || (!review.importContent && review.includeHistoricalPlayCounts)} onChange={(event) => intentChange('includeHistoricalPlayCounts', event.target.checked)} /> Include historical play counts</label>{!collection && <label><input type="checkbox" aria-label="Import whole album" checked={review.wholeAlbum} disabled={wholeAlbumDisabled} onChange={(event) => void persist({ ...review, wholeAlbum: event.target.checked }, true)} /> Import whole album</label>}<label>Genre <ImportGenreInput key={`${page.batchId}:${page.artist}:${page.album}`} value={review.genre} suggestions={genreSuggestions} disabled={busy || failed} onDraft={updateGenreDraft} onCommit={persistGenre} /></label><label>Rating <select aria-label="Import rating" disabled={busy || failed} value={review.rating ?? ''} onChange={(event) => void persist({ ...review, rating: event.target.value ? Number(event.target.value) : null })}><option value="">No change</option>{[1, 2, 3, 4, 5].map((rating) => <option key={rating} value={rating}>{'★'.repeat(rating)}</option>)}</select></label></div>
    <div className="import-track-actions"><button type="button" disabled={busy || failed || !selectableIds.length} onClick={toggleAllRows}>{allRowsSelected ? 'Clear selection' : 'Select all rows'}</button><select aria-label="Track order" disabled={busy || failed} value={rowSort} onChange={(event) => setRowSort(event.currentTarget.value as ImportRowSort)}><option value="plays">Most plays to import</option><option value="lastPlayed">Last played</option><option value="track">Track A–Z</option><option value="source">Original order</option></select><button type="button" disabled={busy || failed || selectedRowIds.length < 2} onClick={mapSelectedRows}>Map selected ({selectedRowIds.length})…</button>{separateSourceIds.size > 0 && <button type="button" onClick={() => { flushSync(() => setSeparateSourceIds(new Set())); focusImporterTarget('source', 1) }}>Merge matching rows</button>}<span>Checked mapped rows are accepted; the remainder stays queued or is archived.</span></div>
    <div className="import-track-list">{visibleRows.map((item, index) => {
      const group = mergedRows.get(item.source.stableId)
      const target = matchedTrack(item)?.uri
      const source = group ? { ...item.source, playCount: group.reduce((total, entry) => total + entry.source.playCount, 0), latest: group.reduce((latest, entry) => Math.max(latest, entry.source.latest), 0) } : item.source
      const ambiguousChoices = collectionMatches ? collectionAmbiguousChoices(item.source.stableId, item.matchResult, collectionMatches.cachedAlbums, selectedCollectionUris, collectionMatches.coverage.selectedAlbums) : []
      const rowSelected = mergedIds(item.source.stableId).some((id) => acceptedRowIds.includes(id))
      const row = <ImporterRow playback={playback} key={item.source.stableId} item={{ ...item, source }} rowNumber={index + 1} selected={rowSelected} highlighted={selectionTouched && rowSelected} needsMatch={requiredMatches.has(item.source.stableId)} collection={collection} selectedTrackUris={selectedCollectionTrackUris} ambiguousChoices={ambiguousChoices} libraryMatches={page.libraryMatches} onError={onError} showQuery={showQueries} onSelect={(event) => selectRow(item.source.stableId, event)} onToggle={() => toggleRow(item.source.stableId)} onChangeTrack={() => openTrackPicker(item.source.stableId)} onUseTrack={(uri) => void runPageMutation(() => lastfmGateway.selectMatch(page.batchId, item.source.stableId, uri)).then((next) => { if (next && selectionTouched) setRowSelection((current) => ({ ids: new Set([...current.ids, ...mergedIds(item.source.stableId)]), anchor: current.anchor })) })} locked={failed || busy} />
      return group && target ? <FuzzyPanel key={item.source.stableId} rows={group.map((entry) => entry.source)} targetUri={target} resultCount={page.resolvedCounts[target]} mode={page.countModes[target] ?? 'sum'} locked={failed || busy || page.lockedCountModes.includes(target)} expanded={!collapsedFuzzy.has(target)} onMode={(mode) => void run(() => lastfmGateway.countMode(target, mode))} onToggle={() => setCollapsedFuzzy((current) => { const next = new Set(current); if (next.has(target)) next.delete(target); else next.add(target); return next })} onSeparate={separateRows}>{row}</FuzzyPanel> : row
    })}</div>
    {pageError && <ErrorNotice className="import-page-error" onDismiss={() => setPageError(undefined)}><span>{pageError}</span></ErrorNotice>}
    <footer className="import-review-footer"><span role="status">{applyState === 'enqueueing' ? 'Saving accepted batch…' : applyState === 'loading' ? 'Loading accepted changes…' : failed ? 'This batch failed and its choices are frozen.' : `${selectedMappedIds.length} selected · ${mappedIds.length} mapped · ${requiredMatchIds.length} unmapped`}</span><div>{failed ? <button type="button" className="primary" disabled={busy} onClick={() => void retry()}>Retry Apply</button> : <>{suggestedMatches.length > 0 && <button type="button" disabled={busy} onClick={() => void applySuggestedMatches()}>Use {suggestedMatches.length} Suggestions</button>}<button type="button" disabled={busy} onClick={() => void toggleBatchArchive()}>Archive Batch</button><button type="button" disabled={busy || !selectedMappedIds.length} onClick={() => void apply()}>{!archiveRemainder && applyState === 'enqueueing' ? 'Saving…' : !archiveRemainder && applyState === 'loading' ? 'Loading…' : 'Accept'}</button><button type="button" className="primary" data-import-accept-archive aria-keyshortcuts="Meta+Enter Control+Enter" disabled={busy || !selectedMappedIds.length} onClick={() => void apply(true)}>{archiveRemainder && applyState === 'enqueueing' ? 'Saving…' : archiveRemainder && applyState === 'loading' ? 'Loading…' : 'Accept & Archive remainder'}</button></>}</div></footer>
    {collectionDialogOpen && collectionMatches && <CollectionAlbumDialog page={page} collection={collectionMatches} initialPreviewUri={collectionPreviewUri} busy={busy || failed} onCancel={() => { setCollectionDialogOpen(false); setCollectionPreviewUri(undefined) }} onPage={onCollectionPage} onError={onError} />}
    {picker && pickerItem && <MatchPickerDialog kind={picker.kind} targetCount={picker.sourceIds.length} query={picker.query} candidates={pickerCandidates(picker.kind, pickerCandidatePool)} selectedAlbums={collection ? addedCollectionAlbums : selectedAlbumCandidate ? [selectedAlbumCandidate] : []} selectedUri={pickerSelectedUri(picker.kind, picker.sourceId, pickerMatch?.selectedUri ?? null, pickerMatch?.trackMatches ?? {})} selectedConfidence={pickerMatch?.confidence ?? null} busy={busy || failed} onCancel={() => setPicker(null)} onSearch={searchPicker} onChoose={choosePicker} />}</>}
  </section>
}

const IMPORT_QUEUE_ROW_HEIGHT = 57
const IMPORT_QUEUE_OVERSCAN = 4

function importQueueItemTitle(item: ImportQueueItem): string {
  return item.name?.trim() || (item.customBatch ? 'Custom batch' : item.album || 'Singles')
}

function VirtualQueue({ items, onRowsReady, onQueueError, selectedPage, selectedBatchPages, selectable, disabled, batchNameEdit, batchNameError, onOpen, onSelect, onSkip, onTab, onShortcuts, onBeginBatchRename, onChangeBatchName, onCommitBatchName, onCancelBatchRename }: { items: ImportQueueItem[]; onRowsReady: () => void; onQueueError: (error: unknown) => void; selectedPage: number | null; selectedBatchPages: Set<number>; selectable: boolean; disabled: boolean; batchNameEdit: BatchNameEdit | null; batchNameError: string | null; onOpen: (item: ImportQueueItem) => void; onSelect: (page: number, selected: boolean) => void; onSkip: (item: ImportQueueItem) => void; onTab: (shiftKey: boolean) => ImportQueueTabTarget | null; onShortcuts: () => void; onBeginBatchRename: (target: BatchNameTarget, surface: BatchNameSurface) => void; onChangeBatchName: (value: string) => void; onCommitBatchName: (target: BatchNameTarget, value: string) => void; onCancelBatchRename: () => void }) {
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
    const snapshot = items[0]?.snapshot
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
  return <div ref={list} className="import-queue-list" aria-label="Import queue">
    <div className="import-queue-canvas" style={{ height: range.contentHeight }}>
      <div className="import-queue-window" style={{ transform: `translateY(${range.offsetTop}px)` }}>
        {items.slice(range.start, range.end).map((entry, index) => {
          const item = displayQueueRow(entry)
          if (!item) return <div key={entry.page} className="import-queue-entry" aria-hidden="true" style={{ height: IMPORT_QUEUE_ROW_HEIGHT }} />
          const absoluteIndex = range.start + index
          const title = importQueueItemTitle(item)
          const status = item.archived ? ' · archived' : item.status && item.status !== 'pending' ? ` · ${item.status.replaceAll('-', ' ')}` : ''
          const editing = batchNameEdit?.batchId === item.page && batchNameEdit.surface === 'queue'
          const target = { batchId: item.page, artist: item.artist, album: item.album, name: title, customBatch: item.customBatch }
          return <div className={`import-queue-entry${selectable ? '' : ' unselectable'}`} key={item.page}>
            {selectable && <label className="import-queue-select"><input type="checkbox" aria-label={`Select ${title} by ${item.artist}`} checked={selectedBatchPages.has(item.page)} disabled={disabled || item.status === 'failed'} onChange={(event) => onSelect(item.page, event.currentTarget.checked)} /></label>}
            {editing ? <div className={`import-queue-row editing${selectedPage === item.page ? ' selected' : ''}`}><BatchNameEditor value={title} target={target} surface="queue" editing={batchNameEdit} error={batchNameError} disabled={disabled} onBegin={() => onBeginBatchRename(target, 'queue')} onChange={onChangeBatchName} onCommit={(name) => onCommitBatchName(target, name)} onCancel={onCancelBatchRename} /><button type="button" data-import-nav="queue" data-queue-index={absoluteIndex} data-highlighted={highlightedIndex === absoluteIndex ? 'true' : undefined} aria-current={selectedPage === item.page ? 'true' : undefined} aria-keyshortcuts="ArrowUp ArrowDown Tab Shift+Tab Enter S ?" tabIndex={highlightedIndex === absoluteIndex ? 0 : -1} aria-label={`Open batch ${absoluteIndex + 1} of ${items.length}: ${title} by ${item.artist}`} disabled={disabled} className="import-queue-open" onFocus={() => { highlightedPageRef.current = item.page; setHighlightedIndex((current) => current === absoluteIndex ? current : absoluteIndex) }} onKeyDown={(event) => handleKeyDown(event, item, absoluteIndex)} onClick={() => { highlightedPageRef.current = item.page; setHighlightedIndex(absoluteIndex); onOpen(item) }}>Open</button></div> : <button type="button" data-import-nav="queue" data-queue-index={absoluteIndex} data-highlighted={highlightedIndex === absoluteIndex ? 'true' : undefined} aria-current={selectedPage === item.page ? 'true' : undefined} aria-keyshortcuts="ArrowUp ArrowDown Tab Shift+Tab Enter S ?" tabIndex={highlightedIndex === absoluteIndex ? 0 : -1} aria-label={`Batch ${absoluteIndex + 1} of ${items.length}: ${title} by ${item.artist}, ${item.archived ? `${item.playCount.toLocaleString()} archived plays` : `${item.remainingPlayCount.toLocaleString()} plays to import`}${item.importedPlayCount ? `, ${item.importedPlayCount.toLocaleString()} plays already imported` : ''}${status}`} disabled={disabled} className={`import-queue-row${selectedPage === item.page ? ' selected' : ''}${highlightedIndex === absoluteIndex ? ' highlighted' : ''}`} onFocus={() => { highlightedPageRef.current = item.page; setHighlightedIndex((current) => current === absoluteIndex ? current : absoluteIndex) }} onKeyDown={(event) => handleKeyDown(event, item, absoluteIndex)} onClick={() => { highlightedPageRef.current = item.page; setHighlightedIndex(absoluteIndex); onOpen(item) }}><span className="import-queue-copy"><strong>{title}</strong><small>{item.error ? `Apply failed: ${item.error}` : `${item.artist} · ${item.sourceCount} tracks${status}`}</small></span><span className="import-queue-count"><span className="plays-to-import">{(item.archived ? item.playCount : item.remainingPlayCount).toLocaleString()} <small>{item.archived ? 'plays' : 'plays to import'}</small></span>{item.importedPlayCount > 0 && <span className="plays-imported">{item.importedPlayCount.toLocaleString()} <small>plays imported</small></span>}</span></button>}
          </div>
        })}
      </div>
    </div>
  </div>
}

export function ImportQueueFilter({ value, onValue }: { value: string; onValue: (value: string) => void }) {
  const [draft, setDraft] = useState(value)
  const timer = useRef(0)
  const lastEdit = useRef(-Infinity)
  // The applied filter can lag behind typing; it must not replace the edit buffer.
  useEffect(() => () => window.clearTimeout(timer.current), [])
  const commit = (next: string) => {
    window.clearTimeout(timer.current)
    onValue(next)
  }
  return <input type="search" aria-label="Filter import queue" placeholder="Filter" value={draft} onChange={(event) => {
    const next = event.currentTarget.value
    setDraft(next)
    window.clearTimeout(timer.current)
    const now = performance.now()
    const rapidEdit = now - lastEdit.current < 16
    lastEdit.current = now
    timer.current = window.setTimeout(() => onValue(next), rapidEdit ? 12 : 0)
  }} onBlur={() => commit(draft)} onKeyDown={(event) => {
    if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
      event.preventDefault()
      commit(draft)
    }
  }} />
}

export default function LastFmImporter() {
  const [state, setState] = useState(emptyState)
  const [initialLoad, setInitialLoad] = useState<'loading' | 'ready' | 'error'>('loading')
  const [queue, setQueue] = useState<ImportQueueItem[]>([])
  const [queueView, setQueueView] = useState<'active' | 'archives'>('active')
  const [queueFilter, setQueueFilter] = useState('')
  const filterDraft = useRef('')
  const filterGeneration = useRef(0)
  const [queueFilterReset, setQueueFilterReset] = useState(0)
  const pendingIgnores = useRef(new Set<number>())
  const pendingArchives = useRef(new Set<number>())
  const [ignoringBatches, setIgnoringBatches] = useState(new Set<number>())
  const [selectedBatchPages, setSelectedBatchPages] = useState<Set<number>>(() => new Set())
  const [sort, setSort] = useState<'plays' | 'artist' | 'batch' | 'lastPlayed'>('plays')
  const [playback, setPlayback] = useState<ImporterPlayback | null>(null)
  const [showQueries, setShowQueries] = useState(true)
  const [selection, setSelected] = useState<ImportQueueItem | null>(null)
  // A hidden selection still anchors Next after sorting or refreshing.
  const selected = useMemo(() => {
    if (!selection || !queue[0]?.snapshot || selection.snapshot === queue[0].snapshot) return selection
    const entry = queue.find(item => item.page === selection.page)
    return entry ? { ...selection, rank: entry.rank, snapshot: entry.snapshot } : selection
  }, [selection, queue])
  const [page, setPage] = useState<PageView | null>(null)
  const [busy, setBusy] = useState(false)
  const [pageLoading, setPageLoading] = useState(false)
  const [error, setError] = useState<DisplayError | null>(null)
  const [acceptAllOpen, setAcceptAllOpen] = useState(false)
  const [acceptAllSummary, setAcceptAllSummary] = useState<{ albumEntities: number; trackEntities: number } | null>(null)
  const [shortcutsOpen, setShortcutsOpen] = useState(false)
  const [shortcutStatus, setShortcutStatus] = useState('')
  const [pendingDefaults, setPendingDefaults] = useState<LastFmImportDefaults>(emptyDefaults)
  const [pageMutationRunning, setPageMutationRunning] = useState(false)
  const [batchNameEdit, setBatchNameEdit] = useState<BatchNameEdit | null>(null)
  const [batchNameError, setBatchNameError] = useState<string | null>(null)
  const reportError = useCallback((_reason: unknown) => setError({ message: lastfmOperationError(), code: 'apply-failed', retryAt: null }), [])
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
  const [searchText] = useState(() => new WeakMap<ImportQueueItem, string>())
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
  const loadQueue = useCallback((generation: number) => loadImportQueue(
    () => isCurrentImportRefresh(generation, refreshGeneration),
    { kind: 'open', sort: sortRef.current, query: queueFilterRef.current, archived: queueViewRef.current === 'archives', selected: selectedPageRef.current },
    confirmedQueue.current,
  ), [])
  const refresh = useCallback(async (strict = false): Promise<ImportQueueItem[]> => {
    const requestGeneration = beginImportRefresh(refreshGeneration)
    const startingPageGeneration = pageRequestGeneration.current
    const currentSelectedPage = selectedPageRef.current
    const currentSort = sortRef.current
    try {
      const { value: [nextState, nextQueue], applied } = await applyCurrentImportRefresh(requestGeneration, refreshGeneration, Promise.all([lastfmGateway.state(), loadQueue(requestGeneration)]), ([currentState, currentQueue]) => {
        setState(currentState)
        setShowQueries(currentState.searchTerms)
        confirmedQueue.current = currentQueue
        setQueue(currentQueue)
        setPendingDefaults(currentState.defaults)
      }, strict)
      if (!applied) return nextQueue
      const orderedNextQueue = sortImportQueue(nextQueue, currentSort)
      const nextViewQueue = queueViewRef.current === 'archives' ? archivedImportQueue(orderedNextQueue) : activeImportQueue(orderedNextQueue, pendingIgnores.current)
      const navigableNextQueue = filterImportQueue(nextViewQueue, queueFilterRef.current)
      const focus = reviewCursor(nextQueue[0]?.snapshot, currentSelectedPage, queueViewRef.current === 'archives')
      const targetPage = focus ? focus.selected : currentSelectedPage
      const current = targetPage == null ? undefined : navigableNextQueue.find((item) => item.page === targetPage)
      const firstRemaining = navigableNextQueue[0]
      const target = current ?? ((nextState.phase === 'review' || nextState.phase === 'done') ? firstRemaining : undefined)
      if (startingPageGeneration !== pageRequestGeneration.current) return nextQueue
      if (target) {
        const row = displayQueueRow(target) ?? await resolveQueueRow(target)
        if (startingPageGeneration !== pageRequestGeneration.current || !isCurrentImportRefresh(requestGeneration, refreshGeneration)) return nextQueue
        setSelected(row)
        const pageGeneration = ++pageRequestGeneration.current
        await applyCurrentImportPageResponse(pageGeneration, () => pageRequestGeneration.current, lastfmGateway.page({ batchId: row.page, artist: row.artist, album: row.album }), (nextPage) => setPage(pageWithQueuePosition(nextPage, navigableNextQueue)))
      } else if (isCurrentImportRefresh(requestGeneration, refreshGeneration) && nextState.phase !== 'review' && nextState.phase !== 'done') {
        setSelected(null)
        setPage(null)
      }
      setInitialLoad('ready')
      return nextQueue
    } catch (reason) {
      if (isCurrentImportRefresh(requestGeneration, refreshGeneration)) {
        reportError(reason)
        setInitialLoad((current) => current === 'ready' ? current : 'error')
      }
      if (strict) throw reason
      return []
    }
  }, [loadQueue, reportError])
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
  const refreshQueueOnly = useCallback(async (strict = false): Promise<ImportQueueItem[]> => {
    const requestGeneration = beginImportRefresh(refreshGeneration)
    try {
      const { value: [, nextQueue] } = await applyCurrentImportRefresh(requestGeneration, refreshGeneration, Promise.all([lastfmGateway.state(), loadQueue(requestGeneration)]), ([nextState, currentQueue]) => {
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
  }, [loadQueue, reportError])
  const handleQueueError = useCallback((error: unknown) => {
    if (String(error).includes('queue snapshot expired')) void refreshQueueOnly()
    else reportError(error)
  }, [refreshQueueOnly, reportError])
  const snapshot = queue[0]?.snapshot
  useEffect(() => {
    if (!snapshot || snapshot.sort === sort) return
    let current = true
    void readQueueWindow({ kind: 'sort', revision: snapshot.revision, sort }).then(({ order }) => {
      if (!current || !order) return
      setQueue(entries => {
        if (entries[0]?.snapshot !== snapshot) return entries
        const reordered = { ...snapshot, sort }
        const byPage = new Map(entries.map(entry => [entry.page, entry]))
        return order.map((page, rank) => ({ ...byPage.get(page)!, rank, snapshot: reordered }))
      })
    }).catch(error => {
      if (!current) return
      setSort(snapshot.sort)
      handleQueueError(error)
    })
    return () => { current = false }
  }, [snapshot, sort, handleQueueError])
  useEffect(() => {
    const archived = queueView === 'archives'
    if (!snapshot?.focus || selectedPage === undefined || reviewCursor(snapshot, selectedPage, archived)) return
    let active = true
    const request = { kind: 'focus', revision: snapshot.revision, selected: selectedPage, sort: snapshot.sort, query: queueFilter, archived } as const
    void readQueueWindow(request).then(({ cursor }) => {
      if (active && cursor && snapshot.query === request.query) snapshot.focus = { ...request, anchor: selectedPage, cursor }
    }).catch(error => { if (active) handleQueueError(error) })
    return () => { active = false }
  }, [snapshot, selectedPage, queueView, queueFilter, handleQueueError])
  const applyFilter = useCallback((query: string) => {
    filterDraft.current = query
    const generation = ++filterGeneration.current
    if (snapshot && !query.trim()) {
      snapshot.query = query
      snapshot.matches = undefined
    }
    if (!snapshot || snapshot.query === query) {
      setQueueFilter(query)
      return
    }
    void readQueueWindow({ kind: 'filter', sort: snapshot.sort, revision: snapshot.revision, query, archived: queueView === 'archives' }).then(response => {
      if (generation !== filterGeneration.current) return
      cacheQueueRows(snapshot, response.items)
      snapshot.matches = queueMatches(response.matches)
      snapshot.query = query
      setQueueFilter(query)
    }).catch(error => { if (generation === filterGeneration.current) handleQueueError(error) })
  }, [snapshot, queueView, handleQueueError])
  useEffect(() => {
    applyFilter(filterDraft.current)
    return () => { filterGeneration.current += 1 }
  }, [applyFilter])
  const submitApply = async (target: PageView, ids: string[], options: ImportPageOptions, archiveRemainder: boolean) => {
    await lastfmGateway.apply(target, ids, true, archiveRemainder, options)
  }
  const beginBatchRename = useCallback((target: BatchNameTarget, surface: BatchNameSurface) => {
    const current = queue.find((item) => item.page === target.batchId)
    setBatchNameError(null)
    setBatchNameEdit({ batchId: target.batchId, surface, draft: current?.name?.trim() || target.name?.trim() || (target.customBatch ? 'Custom batch' : target.album || 'Singles'), selectAll: false })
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
      setBatchNameError('Batch name cannot be empty.')
      return
    }
    if (name.length > IMPORT_BATCH_NAME_MAX_LENGTH) {
      setBatchNameError(`Batch name must be ${IMPORT_BATCH_NAME_MAX_LENGTH} characters or fewer.`)
      return
    }
    try {
      await lastfmGateway.renameBatch(target, name)
      if (snapshot) await refreshQueueOnly()
      else setQueue((current) => current.map((item) => item.page === target.batchId ? { ...item, name } : item))
      setSelected((current) => current?.page === target.batchId ? { ...current, name } : current)
      setPage((current) => current?.batchId === target.batchId ? { ...current, name } : current)
      setBatchNameEdit(null)
      setBatchNameError(null)
    } catch {
      setBatchNameError('Couldn’t rename this batch. The current name is unchanged. Try again.')
    }
  }, [batchNameEdit, snapshot, refreshQueueOnly])
  const skipQueueItem = async (item: ImportQueueItem) => {
    if (pageMutationRunning) return
    if (!item.remaining) {
      setShortcutStatus(item.archived ? 'Unarchive that batch before resuming it.' : item.status === 'done' ? 'That batch is already done.' : 'That batch is already ignored.')
      return
    }
    const action: ReviewAction = item.status === 'skipped' ? 'restore' : 'skip-album'
    queueMutationRunning.current = true
    setBusy(true)
    try {
      await lastfmGateway.review({ batchId: item.page, action, artist: item.artist, album: item.album })
      await refreshQueueOnly()
      setShortcutStatus(action === 'restore' ? 'Album resumed.' : 'Album skipped. Press S again to resume it.')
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
    const subscription = listen<ImportStateView>(lastfmEvents.changed, () => {
      if (!active || !shouldRefreshImportEvent(acceptAllRunning.current, queueMutationRunning.current || pendingIgnores.current.size > 0 || pendingArchives.current.size > 0)) return
      refreshSafely(refresh)
    })
    const completions = listen<unknown>(lastfmEvents.applyFinished, (event) => {
      if (!active) return
      const result = parseImportApplyResult(event.payload)
      if (!result) {
        setError({ message: invalidApplyResultMessage, code: 'apply-failed', retryAt: null })
        refreshSafely(refreshQueueOnly)
      } else if (result.status === 'failed') {
        setError(result.code === 'apply-failed' ? { ...result, message: lastfmOperationError() } : result)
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
    void resolveQueueRow(next).then(row => lastfmGateway.page({ batchId: row.page, artist: row.artist, album: row.album })).catch(() => {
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
      (appearance) => apply(appearance.theme),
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
      await loadSelectedImportPage(pageRequestGeneration, displayQueueRow(item) ?? item, async (entry) => {
        const target = displayQueueRow(entry) ?? await resolveQueueRow(entry)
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
  const ignoreBatch = async () => {
    const target = selected
    if (!target || !page || page.batchId !== target.page || pendingIgnores.current.has(target.page)) return
    pendingIgnores.current.add(target.page)
    setIgnoringBatches(new Set(pendingIgnores.current))
    refreshGeneration.current += 1
    pageRequestGeneration.current += 1
    setSelected(null)
    setPage(null)
    setSelectedBatchPages((current) => { const next = new Set(current); next.delete(target.page); return next })
    const navigable = filteredQueue.filter((item) => !pendingIgnores.current.has(item.page))
    const next = nextRemainingImportQueue(navigable, target, sort)
    if (next) void openQueueItem(next, navigable, true)
    else setPageLoading(false)
    try {
      const nextState = await lastfmGateway.review({ batchId: target.page, action: 'ignore-album', artist: target.artist, album: target.album })
      setQueue((current) => current.map((item) => item.page === target.page ? { ...item, remaining: false, remainingPlayCount: 0, status: 'ignored-album', error: null } : item))
      setState(nextState)
    } catch (reason) {
      reportError(`Could not ignore ${target.album || 'Singles'}: ${String(reason)}`)
    } finally {
      // Ignore acknowledgements invalidate snapshots started before the save completed.
      refreshGeneration.current += 1
      pendingIgnores.current.delete(target.page)
      setIgnoringBatches(new Set(pendingIgnores.current))
      if (!pendingIgnores.current.size) void refreshQueueOnly()
    }
  }
  const archiveBatch = async () => {
    const target = selected
    if (!target || !page || page.batchId !== target.page || pendingArchives.current.has(target.page)) return
    pendingArchives.current.add(target.page)
    refreshGeneration.current += 1
    pageRequestGeneration.current += 1
    const projection = queue.map((item) => item.page === target.page ? { ...item, archived: true, remaining: false, error: null } : item)
    const navigable = filterImportQueue(activeImportQueue(sortImportQueue(projection, sort), pendingIgnores.current), queueFilter)
    setQueue(projection)
    setSelected(null)
    setPage(null)
    setSelectedBatchPages((current) => { const next = new Set(current); next.delete(target.page); return next })
    const next = nextRemainingImportQueue(navigable, target, sort)
    if (next) void openQueueItem(next, navigable, true)
    else setPageLoading(false)
    try {
      const nextState = await lastfmGateway.review({ batchId: target.page, action: 'archive-batch', artist: target.artist, album: target.album })
      setState(nextState)
      setShortcutStatus('Batch archived.')
    } catch (reason) {
      reportError(`Could not archive ${target.album || 'Singles'}: ${String(reason)}`)
    } finally {
      refreshGeneration.current += 1
      pendingArchives.current.delete(target.page)
      if (!pendingArchives.current.size) void refreshQueueOnly()
    }
  }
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
      setSelected(entry ? await resolveQueueRow(entry) : null)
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
  const navigateArchive = (items: ImportQueueItem[], direction: 'next' | 'previous', focusQueue = false) => {
    const current = items[0]?.snapshot
    if (!current || selectedPage === undefined) return false
    const generation = pageRequestGeneration.current
    const valid = () => generation === pageRequestGeneration.current && selectedPageRef.current === selectedPage &&
      queueViewRef.current === 'archives' && queueFilterRef.current === queueFilter && sortRef.current === sort &&
      confirmedQueue.current[0]?.snapshot?.revision === current.revision
    void archiveNeighbor(current, selectedPage, direction).then(page => {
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
    if (queueView === 'archives' && queueSnapshot[0]?.snapshot && selectedPage !== undefined) {
      if (navigableSnapshot.length) navigateArchive(navigableSnapshot, 'next', focusQueue)
      return
    }
    const next = queueView === 'archives' ? nextArchivedImportQueue(navigableSnapshot, selected) : nextRemainingImportQueue(navigableSnapshot, selected, sort)
    if (next) {
      void openQueueItem(next, navigableSnapshot, focusQueue)
    }
    else { setSelected(null); setPage(null); void refresh() }
  }
  const appliedAndAdvance = async (archiveRemainder = false, keepCurrentBatch = false) => {
    const appliedPage = selected?.page
    if (appliedPage === undefined || keepCurrentBatch) return
    focusQueueAfterOpen.current = true
    advancingApply.current = true
    const projection = projectAcknowledgedImportApply(queue, appliedPage, sort, archiveRemainder)
    const navigableProjection = filterImportQueue(activeImportQueue(sortImportQueue(projection.queue, sort), pendingIgnores.current), queueFilter)
    const next = nextRemainingImportQueue(navigableProjection, selected, sort)
    setQueue(projection.queue)
    setSelectedBatchPages((current) => { const next = new Set(current); next.delete(appliedPage); return next })
    setSelected(null)
    setPage(null)
    try {
      if (next) {
        await openQueueItem(next, navigableProjection, true)
      } else {
        focusQueueAfterOpen.current = false
      }
    } finally {
      advancingApply.current = false
    }
    void refreshQueueOnly(true).catch(() => {})
  }
  const previousQueueItem = () => {
    if (queueView === 'archives' && navigateArchive(filteredQueue, 'previous')) return
    const cursor = reviewCursor(snapshot, selectedPage, false)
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
  const selectedError: DisplayError | null = selected?.error ? (() => {
    const code = importApplyErrorCode(selected.errorCode)
    const spotifyFailure = code === 'spotify-rate-limited' || code === 'spotify-quota-exhausted'
    return { message: selected.error, code, retryAt: spotifyFailure ? state.spotifyLimit?.deadline ?? null : selected.retryAt ?? null }
  })() : null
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
  return <main className="lastfm-importer" aria-label="Last.fm importer" onKeyDownCapture={handleImporterShortcut}>
    <header className="import-toolbar"><div><p className="eyebrow">LAST.FM HISTORY</p><h1>Last.fm importer</h1><p className="import-status" aria-live="polite">{state.applyingAll ? 'Applying confirmed Last.fm imports' : state.syncing ? 'Syncing new Last.fm plays' : importStatusText(state.phase, state.username, state.syncProblem)}{showsImportRemaining(state.phase) && state.remaining ? ` · ${state.remaining.toLocaleString()} left` : ''}{state.pendingReview && !state.remaining ? ` · ${state.pendingReview.toLocaleString()} pending review` : ''}</p></div><div className="import-toolbar-actions"><a href="https://www.last.fm/" onClick={(event) => { event.preventDefault(); void openExternalDestination({ kind: 'lastFm' }).catch(reportError) }}>Powered by Last.fm</a><button type="button" aria-keyshortcuts="?" disabled={acceptAllOpen} onClick={() => setShortcutsOpen(true)}>Keyboard shortcuts (?)</button>{reviewReady && <><span className="import-sort-label">Sort</span><div className="import-sort-control" role="group" aria-label="Queue sort">{([['plays', 'Most to import'], ['artist', 'Artist A–Z'], ['batch', 'Batch size'], ['lastPlayed', 'Last played']] as const).map(([value, label]) => <button type="button" key={value} disabled={interactionBusy} aria-pressed={sort === value} className={sort === value ? 'active' : ''} onClick={() => setSort(value)}>{label}</button>)}</div><label className="import-query-toggle"><input type="checkbox" aria-label="Show Spotify search terms" checked={showQueries} disabled={interactionBusy} onChange={(event) => void setSearchTerms(event.target.checked)} /> Show Spotify search terms</label><button type="button" disabled={interactionBusy || state.applyingAll || !state.remaining} onClick={() => void prepareAcceptAll()}>Accept All Imports…</button></>}</div></header>
    {error ? <ErrorNotice className="import-error" onDismiss={() => setError(null)}><span>{error.message}</span><SpotifyLimitNotice code={error.code} retryAt={error.retryAt} /></ErrorNotice> : selectedError ? <div className="import-error import-durable-error" role="status"><span>This batch remains in the import queue because its last apply failed. Retry it from the batch.</span><SpotifyLimitNotice code={selectedError.code} retryAt={selectedError.retryAt} /></div> : state.spotifyLimit && <div className="import-limit" role="status"><span>{state.spotifyLimit.kind === 'quota' ? 'Spotify Development Mode quota is cooling down.' : 'Spotify is rate limited.'}</span><SpotifyLimitNotice code={state.spotifyLimit.kind === 'quota' ? 'spotify-quota-exhausted' : 'spotify-rate-limited'} retryAt={state.spotifyLimit.deadline} /></div>}
    {initialLoad === 'loading' ? <ImportLoadingPane /> : initialLoad === 'error' ? <section className="import-empty"><strong>Couldn’t load Last.fm batches</strong><button type="button" onClick={() => { setInitialLoad('loading'); setError(null); void refresh() }}>Try again</button></section> : state.phase === 'downloading' || state.phase === 'aggregating' || state.phase === null || state.phase === 'suspended' ? <DownloadPane state={state} defaults={pendingDefaults} busy={busy} onDefaults={setPendingDefaults} onStart={() => void start()} /> : <div className="import-workspace" aria-busy={pageLoading || state.applyingAll || pageMutationRunning}><aside className="import-queue" aria-label={queueView === 'archives' ? 'Archived batches' : 'Import queue'}><div className="import-queue-header"><select aria-label="Queue view" value={queueView} disabled={interactionBusy} onChange={(event) => showQueueView(event.currentTarget.value as 'active' | 'archives')}><option value="active">Import queue ({activeQueue.length.toLocaleString()})</option><option value="archives">Archives ({archiveQueue.length.toLocaleString()})</option></select></div><div className="import-queue-filter"><ImportQueueFilter key={queueFilterReset} value={queueFilter} onValue={applyFilter} />{queueView === 'active' && <div className="import-queue-bulk-actions"><label><input ref={selectAllBatches} type="checkbox" aria-label="Select all filtered batches" checked={allFilteredSelected} disabled={interactionBusy || !selectableFilteredQueue.length} onChange={(event) => setBatchSelection(selectableFilteredQueue.map((item) => item.page), event.currentTarget.checked)} /> Select all {selectableFilteredQueue.length.toLocaleString()} results</label><button type="button" disabled={interactionBusy || selectedBatchIds.length < 2} onClick={() => void combineSelectedBatches()}>Combine selected ({selectedBatchIds.length})</button></div>}</div>{filteredQueue.length || !queueFilter.trim() ? <VirtualQueue items={filteredQueue} onRowsReady={focusOpenedRow} onQueueError={handleQueueError} selectedPage={selected?.page ?? null} selectedBatchPages={selectedBatchPages} selectable={queueView === 'active'} disabled={interactionBusy || state.applyingAll} batchNameEdit={batchNameEdit} batchNameError={batchNameError} onOpen={(item) => void openQueueItem(item, filteredQueue, true)} onSelect={(batchPage, checked) => setBatchSelection([batchPage], checked)} onSkip={(item) => void skipQueueItem(item)} onTab={focusMappingFromQueue} onShortcuts={() => setShortcutsOpen(true)} onBeginBatchRename={beginBatchRename} onChangeBatchName={updateBatchName} onCommitBatchName={commitBatchRename} onCancelBatchRename={cancelBatchRename} /> : <p className="import-queue-empty" role="status">{queueView === 'archives' ? 'No archived batches.' : 'No matching batches.'}</p>}<div className="import-queue-progress"><progress max={queueSummary.importedPlays + queueSummary.remainingPlays || 1} value={queueSummary.importedPlays} aria-label="Imported play progress" /><span>{queueSummary.importedPlays.toLocaleString()} of {(queueSummary.importedPlays + queueSummary.remainingPlays).toLocaleString()} non-archived plays imported</span></div></aside>{state.applyingAll ? <section className="import-empty"><strong>Applying confirmed imports…</strong><span>You can close this window; Retune will resume the queue after a restart.</span></section> : page ? <ImportPage playback={playback} page={page} onApply={submitApply} failed={selected?.status === 'failed'} showQueries={showQueries} onRefresh={refresh} onNext={nextQueueItem} onApplied={appliedAndAdvance} onPrevious={previousQueueItem} onArchiveBatch={() => void archiveBatch()} onIgnoreBatch={() => void ignoreBatch()} onError={reportError} onCollectionPage={(nextPage) => setPage(pageWithQueuePosition(nextPage, filteredQueue))} onTabToQueue={focusQueueTarget} onShortcuts={() => setShortcutsOpen(true)} onStatus={setShortcutStatus} onMutation={(running) => { queueMutationRunning.current = running; setPageMutationRunning(running) }} batchNameEdit={batchNameEdit} batchNameError={batchNameError} onBeginBatchRename={beginBatchRename} onChangeBatchName={updateBatchName} onCommitBatchName={commitBatchRename} onCancelBatchRename={cancelBatchRename} /> : <section className="import-empty"><strong>{queueView === 'archives' ? 'No archived batches' : emptyPage.title}</strong><span>{queueView === 'archives' ? 'Archive a batch to move it out of the import queue.' : emptyPage.detail}</span></section>}</div>}
    <LastFmSync state={state} />
    <footer className="import-footer">{initialLoad === 'ready' && reviewReady && <span className="import-footer-counts" aria-live="polite">{queueSummary.importedPlays.toLocaleString()} {queueSummary.importedPlays === 1 ? 'play' : 'plays'} imported / {queueSummary.remainingPlays.toLocaleString()} {queueSummary.remainingPlays === 1 ? 'play' : 'plays'} remaining · {queueSummary.importedBatches.toLocaleString()} {queueSummary.importedBatches === 1 ? 'batch' : 'batches'} imported / {queueSummary.remaining.toLocaleString()} {queueSummary.remaining === 1 ? 'batch remains' : 'batches remain'}</span>}<span role="status" aria-live="polite">{ignoringBatches.size ? `Saving ${ignoringBatches.size} ignored ${ignoringBatches.size === 1 ? 'batch' : 'batches'}…` : shortcutStatus || (state.username ? `Last.fm: ${state.username}` : 'Account not connected')}</span></footer>
    {acceptAllOpen && acceptAllSummary && <AcceptAllDialog albumEntities={acceptAllSummary.albumEntities} trackEntities={acceptAllSummary.trackEntities} busy={interactionBusy} onCancel={() => { setAcceptAllOpen(false); setAcceptAllSummary(null) }} onConfirm={() => void acceptAll()} />}
    {shortcutsOpen && <KeyboardShortcutsDialog onCancel={() => setShortcutsOpen(false)} />}
  </main>
}
