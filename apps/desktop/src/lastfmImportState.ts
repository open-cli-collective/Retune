import { plural, t } from '@lingui/core/macro'
import { formatCountdown, formatMonth, formatNumber, formatPercent, formatSigned, perLanguage } from './formats.ts'
import { isUserMessage, messageText, type UserMessage } from './messages.ts'

export type ImportSort = 'plays' | 'artist' | 'batch' | 'lastPlayed'
export type ImportRowSort = 'plays' | 'track' | 'lastPlayed' | 'source'
export type ImportPhase = 'downloading' | 'aggregating' | 'review' | 'done' | 'suspended'
export type CountMode = 'sum' | 'overwrite' | 'zero'
export type ImportPickerKind = 'album' | 'track'
export type ImportConfidence = 'exact' | 'likely' | 'low' | null
export type ImportMatchRelation = 'best-match' | 'same-songs' | 'superset' | null
export type ImportNavigationTarget = 'queue' | 'source' | 'match'
export type ReviewStatus = 'pending' | 'done' | 'skipped' | 'ignored-album' | 'ignored-artist'
export type QueueStatus = ReviewStatus | 'failed'

export type ImportApplyResult =
  | { status: 'succeeded'; batchId: number }
  | { status: 'failed'; batchId: number; problem: UserMessage }

export function parseImportApplyResult(value: unknown): ImportApplyResult | null {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return null
  const result = value as Record<string, unknown>
  if (!Number.isSafeInteger(result.batchId) || (result.batchId as number) <= 0 || (result.batchId as number) > 0xffff_ffff || (result.status !== 'succeeded' && result.status !== 'failed')) return null
  if (result.status === 'succeeded') {
    return Object.keys(result).length === 2 && Object.hasOwn(result, 'batchId') && Object.hasOwn(result, 'status')
      ? { status: 'succeeded', batchId: result.batchId as number }
      : null
  }
  return isUserMessage(result.problem) ? { status: 'failed', batchId: result.batchId as number, problem: result.problem } : null
}

export type ImportShortcutContext = {
  key: string
  navigationTarget: ImportNavigationTarget | null
  control: boolean
  modal: boolean
  altKey: boolean
  ctrlKey: boolean
  metaKey: boolean
  shiftKey: boolean
}

export function canHandleImportShortcut(context: ImportShortcutContext): boolean {
  if (!context.navigationTarget || context.control || context.modal || context.altKey || context.ctrlKey || context.metaKey) return false
  if (!['Tab', 'ArrowUp', 'ArrowDown', 'Enter', 'Escape', ' ', 'e', 'E', 's', 'S', 'a', 'A', '?'].includes(context.key)) return false
  return context.key === 'Tab' || context.key === '?' || !context.shiftKey
}

export function moveImportQueueIndex(current: number, itemCount: number, direction: -1 | 1): number {
  return Math.min(Math.max(0, current + direction), Math.max(0, itemCount - 1))
}

export function moveImportNavigationRow(current: number, rowCount: number, direction: -1 | 1): number {
  return Math.min(Math.max(0, current + direction), Math.max(0, rowCount - 1))
}

function normalizeImportMatch(value: string): string {
  return value.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '')
}

export type ImportVariant = {
  artist: string
  album: string
  track: string
  playCount: number
  earliest: number
  latest: number
}

/** What the list shows for the states of a batch, so that the backend finds a batch by it. One object per language. */
export type StateWords = Record<Exclude<QueueStatus, 'pending'> | 'archived', string>

export type QueueRequest =
  | { kind: 'open'; base?: number; sort: ImportSort; query: string; states: StateWords; archived: boolean; selected?: number }
  | { kind: 'focus'; selected: number; sort: ImportSort; query: string; states: StateWords; archived: boolean; revision: number }
  | { kind: 'sort'; sort: ImportSort; revision: number }
  | { kind: 'filter'; selected?: number; sort: ImportSort; revision: number; query: string; states: StateWords; archived: boolean }
  | { kind: 'rows'; revision: number; pages: number[] }

export type QueueEntry = [page: number, plays: number, imported?: number, remainingPlays?: number, status?: QueueStatus | null, archived?: boolean, remaining?: boolean]
type QueuePatch = { base: number; removed: number[]; entries: [rank: number, entry: QueueEntry, matches: boolean][] }
export type ReviewCursor = { selected: number | null; next: number | null; previous: number | null }
export type QueueWindow = { revision: number; cursor?: ReviewCursor; patch?: QueuePatch; index?: QueueEntry[]; order?: number[]; matches?: number[]; items: ImportQueueItem[] }
export type QueueSnapshot = {
  focus?: { anchor: number | null; archived: boolean; sort: ImportSort; query: string; cursor: ReviewCursor }
  revision: number
  sort: ImportSort
  query: string
  /** The words that `matches` and `focus` are based on. */
  states: StateWords
  matches?: Pick<Set<number>, 'has'>
  rows: Map<number, ImportQueueItem>
}

// A revision owns its labels and cursor. Row records can be shared by
// multiple revisions without keeping earlier snapshots alive.
const snapshots = new WeakMap<ImportQueueItem[], QueueSnapshot>()
export const queueSnapshotOf = (rows: ImportQueueItem[]) => snapshots.get(rows)
export function bindQueue(rows: ImportQueueItem[], source: ImportQueueItem[] | QueueSnapshot) {
  const snapshot = Array.isArray(source) ? queueSnapshotOf(source) : source
  if (snapshot) snapshots.set(rows, snapshot)
  return rows
}

export type ImportQueueItem = {
  rank?: number
  sourceSearch?: string
  page: number
  name?: string
  artist: string
  album: string
  customBatch?: boolean
  collectionShaped?: boolean
  albumLabelCount?: number
  playCount: number
  importedPlayCount: number
  remainingPlayCount: number
  latest: number
  sourceCount: number
  remaining: boolean
  archived?: boolean
  albumEntities: number
  trackEntities: number
  status?: QueueStatus | null
  problem?: UserMessage | null
  retryAt?: number | null
}

export function spotifyLimitCountdown(retryAt: number, now: number): string {
  return formatCountdown(Math.max(0, Math.ceil(retryAt - now)))
}

export type ImportQueuePage = {
  items: ImportQueueItem[]
  cursor: number
  nextCursor: number | null
  total: number
}

export function shouldRefreshImportEvent(acceptAllRunning: boolean, queueMutationRunning: boolean): boolean {
  return !acceptAllRunning && !queueMutationRunning
}

export function importQueueHighlightIndex(items: Pick<ImportQueueItem, 'page'>[], highlightedPage: number | null, selectedPage: number | null, currentIndex: number): number {
  const highlightedIndex = highlightedPage === null ? -1 : items.findIndex((item) => item.page === highlightedPage)
  if (highlightedIndex >= 0) return highlightedIndex
  const selectedIndex = selectedPage === null ? -1 : items.findIndex((item) => item.page === selectedPage)
  return selectedIndex >= 0 ? selectedIndex : Math.min(Math.max(currentIndex, 0), Math.max(0, items.length - 1))
}

export function activeImportQueue(items: ImportQueueItem[], pendingIgnores?: ReadonlySet<number>): ImportQueueItem[] {
  return bindQueue(items.filter((item) => !item.archived && !pendingIgnores?.has(item.page) && (item.remaining || item.status === 'failed')), items)
}

export function archivedImportQueue(items: ImportQueueItem[]): ImportQueueItem[] {
  return bindQueue(items.filter((item) => item.archived), items)
}

export const stateWords = perLanguage((): StateWords => ({
  archived: t({ message: 'archived', comment: 'State of a batch' }),
  done: t({ message: 'done', comment: 'State of a batch' }),
  failed: t({ message: 'failed', comment: 'State of a batch' }),
  skipped: t({ message: 'skipped', comment: 'State of a batch' }),
  'ignored-album': t({ message: 'ignored album', comment: 'State of a batch' }),
  'ignored-artist': t({ message: 'ignored artist', comment: 'State of a batch' }),
}))

/** The word that the list shows for the state of a batch, if any. */
export const batchState = ({ archived, status }: Pick<ImportQueueItem, 'archived' | 'status'>) =>
  archived ? stateWords().archived : status && status !== 'pending' ? stateWords()[status] : ''

// Match the folded, independent source fields projected by retune-app.
// Keep provider matching rules separate from this local substring search.
function queueTerm(value: string): string {
  return normalizeImportMatch(value.normalize('NFD')).replaceAll('ς', 'σ')
}

/** What `filterImportQueue` has found out about each batch. The words of the list are part of it. */
export const queueSearchTexts = perLanguage(() => new WeakMap<ImportQueueItem, string>())

export function filterImportQueue(items: ImportQueueItem[], query: string, cache?: WeakMap<ImportQueueItem, string>): ImportQueueItem[] {
  const snapshot = queueSnapshotOf(items)
  if (snapshot) {
    const matches = query.trim() && snapshot.matches
    return matches ? bindQueue(items.filter(item => matches.has(item.page)), items) : items
  }
  const terms = query.split(/\s+/u).map(queueTerm).filter(Boolean)
  if (!terms.length) return items
  const numbers = terms.some(term => /^[0-9]+$/.test(term))
  const flags = terms.some(term => 'true'.includes(term) || 'false'.includes(term))
  return items.filter(item => {
    let searchable = item.sourceSearch
    if (searchable === undefined || (item.name && item.name !== item.album) || item.archived || item.status || item.problem) {
      searchable = cache?.get(item)
      if (searchable === undefined) {
        const labels = item.sourceSearch ?? `${queueTerm(item.artist)} ${queueTerm(item.album)}`
        searchable = [labels, queueTerm(item.name ?? ''), queueTerm(batchState(item)), queueTerm(item.problem ? messageText(item.problem) : '')].join(' ')
        cache?.set(item, searchable)
      }
    }
    for (const term of terms) {
      if (searchable.includes(term)) continue
      if (flags && [item.customBatch ?? false, item.collectionShaped ?? false, item.remaining, item.archived ?? false].some(flag => String(flag).includes(term))) continue
      if (numbers && [item.page, item.albumLabelCount, item.playCount, item.importedPlayCount, item.remainingPlayCount, item.latest, item.sourceCount, item.albumEntities, item.trackEntities, item.retryAt].some(n => n != null && String(n).includes(term))) continue
      return false
    }
    return true
  })
}

export function importQueueTabTarget(shiftKey: boolean): { kind: 'source' | 'match'; row: 0 } {
  return { kind: shiftKey ? 'match' : 'source', row: 0 }
}

export type ImportQueueTabTarget = Pick<HTMLElement, 'focus' | 'scrollIntoView'>

export function handleImportQueueTab(event: Pick<KeyboardEvent, 'preventDefault' | 'stopPropagation'>, target: ImportQueueTabTarget | null): boolean {
  if (!target) return false
  event.preventDefault()
  event.stopPropagation()
  target.focus()
  target.scrollIntoView({ block: 'nearest' })
  return true
}

export function importAlbumActionAdvances(action: 'skip-album' | 'restore'): boolean {
  return action === 'skip-album'
}

export type ImportSourceRow = {
  stableId: string
  artist: string
  album: string
  track: string
  playCount: number
  earliest: number
  latest: number
  variants: ImportVariant[]
}

export type CollectionAmbiguousChoice = {
  uri: string
  track: string
  artist: string
  durationSecs: number | null
  album: string
  projectedMatches: number
  totalTracks: number
  recommended: boolean
}

export type ImportRowSelection = { ids: Set<string>; anchor: string | null }

export function selectImportRows(
  visibleIds: string[],
  selectedIds: Iterable<string>,
  anchor: string | null,
  id: string,
  modifiers: Partial<Pick<ImportShortcutContext, 'shiftKey' | 'metaKey' | 'ctrlKey'>> = {},
): ImportRowSelection {
  const visible = new Set(visibleIds)
  const selected = new Set([...selectedIds].filter((selectedId) => visible.has(selectedId)))
  const clicked = visibleIds.indexOf(id)
  const anchorIndex = anchor === null ? -1 : visibleIds.indexOf(anchor)
  if (clicked < 0) return { ids: selected, anchor }
  if (modifiers.shiftKey && anchorIndex >= 0) {
    for (const rangeId of visibleIds.slice(Math.min(anchorIndex, clicked), Math.max(anchorIndex, clicked) + 1)) selected.add(rangeId)
  } else if (modifiers.metaKey || modifiers.ctrlKey) {
    if (!selected.delete(id)) selected.add(id)
    anchor = id
  } else {
    selected.clear()
    selected.add(id)
    anchor = id
  }
  return { ids: new Set(visibleIds.filter((visibleId) => selected.has(visibleId))), anchor: anchorIndex >= 0 && modifiers.shiftKey ? anchor : id }
}

export function stablePartitionImportRows<T>(rows: T[], requiredIds: Iterable<string>, id: (row: T) => string): T[] {
  const required = new Set(requiredIds)
  return [
    ...rows.filter((row) => required.has(id(row))),
    ...rows.filter((row) => !required.has(id(row))),
  ]
}

export function sortImportRows<T extends { source: Pick<ImportSourceRow, 'stableId' | 'track' | 'playCount' | 'latest'> }>(rows: T[], requiredIds: Iterable<string>, sort: ImportRowSort): T[] {
  const ordered = rows.map((row, index) => ({ row, index })).sort((left, right) => {
    const compared = sort === 'plays' ? right.row.source.playCount - left.row.source.playCount
      : sort === 'lastPlayed' ? right.row.source.latest - left.row.source.latest
        : sort === 'track' ? left.row.source.track.localeCompare(right.row.source.track, undefined, { numeric: true, sensitivity: 'base' })
          : 0
    return compared || left.index - right.index
  }).map(({ row }) => row)
  return stablePartitionImportRows(ordered, requiredIds, (row) => row.source.stableId)
}

export type CollectionAlbumProjection = { uri: string }

export type CollectionTrackMatchStatus = 'matched' | 'ambiguous' | 'unmatched'

export type CollectionTrackStatusProjection = { uri: string; status: CollectionTrackMatchStatus }

export function collectionImportBranch(album: string): 'collection' | 'release' {
  return album === '' ? 'collection' : 'release'
}

export function selectedCollectionAlbumUris(cached: CollectionAlbumProjection[], selectedUris: Iterable<string>): string[] {
  const cachedUris = new Set(cached.map((candidate) => candidate.uri))
  const seen = new Set<string>()
  const result: string[] = []
  for (const uri of selectedUris) {
    if (cachedUris.has(uri) && !seen.has(uri)) {
      seen.add(uri)
      result.push(uri)
    }
  }
  return result
}

export function collectionDialogScreen(previewUri: string | undefined, cached: CollectionAlbumProjection[]): 'results' | 'preview' {
  return previewUri && cached.some((candidate) => candidate.uri === previewUri) ? 'preview' : 'results'
}

export type CollectionDialogState<T extends CollectionAlbumProjection = CollectionAlbumProjection> = {
  query: string
  results: T[]
  previewUri?: string
  resultsScrollTop: number
  pendingPreview: { previousPreviewUri?: string; previousResultsScrollTop: number } | null
}

export type CollectionDialogAction<T extends CollectionAlbumProjection = CollectionAlbumProjection> =
  | { type: 'set-query'; query: string }
  | { type: 'search-succeeded'; results: T[] }
  | { type: 'search-failed' }
  | { type: 'preview-started'; uri: string; resultsScrollTop: number }
  | { type: 'preview-succeeded'; uri: string }
  | { type: 'preview-add-succeeded' }
  | { type: 'preview-failed' }
  | { type: 'back-to-results' }

export function collectionDialogInitialState<T extends CollectionAlbumProjection = CollectionAlbumProjection>(previewUri?: string): CollectionDialogState<T> {
  return { query: '', results: [], previewUri, resultsScrollTop: 0, pendingPreview: null }
}

export function collectionDialogTransition<T extends CollectionAlbumProjection>(state: CollectionDialogState<T>, action: CollectionDialogAction<T>): CollectionDialogState<T> {
  switch (action.type) {
    case 'set-query': return { ...state, query: action.query }
    case 'search-succeeded': return { ...state, results: action.results }
    case 'search-failed': return state
    case 'preview-started': return {
      ...state,
      previewUri: action.uri,
      resultsScrollTop: action.resultsScrollTop,
      pendingPreview: { previousPreviewUri: state.previewUri, previousResultsScrollTop: action.resultsScrollTop },
    }
    case 'preview-succeeded': return { ...state, previewUri: action.uri, pendingPreview: null }
    case 'preview-add-succeeded': return { ...state, previewUri: undefined, pendingPreview: null }
    case 'preview-failed': return state.pendingPreview ? {
      ...state,
      previewUri: state.pendingPreview.previousPreviewUri,
      resultsScrollTop: state.pendingPreview.previousResultsScrollTop,
      pendingPreview: null,
    } : state
    case 'back-to-results': return { ...state, previewUri: undefined, pendingPreview: null }
  }
}

export function collectionAlbumActionLabel(selected: boolean): string {
  return selected ? t`Remove from album matches` : t`Add to album matches`
}

export function collectionCoverageStatus(coverage: { matched: number; ambiguous: number; unresolved: number }): string {
  const { matched, ambiguous, unresolved } = coverage
  return [
    t({ message: plural(matched, { one: '# matched', other: '# matched' }), comment: 'How many Last.fm tracks have a match on Spotify' }),
    t({ message: plural(ambiguous, { one: '# ambiguous', other: '# ambiguous' }), comment: 'How many Last.fm tracks have several possible matches on Spotify' }),
    t({ message: plural(unresolved, { one: '# unresolved', other: '# unresolved' }), comment: 'How many Last.fm tracks have no match on Spotify yet' }),
  ].join(' · ')
}

export function collectionAlbumTrackStatuses(trackUris: string[], statuses: CollectionTrackStatusProjection[]): CollectionTrackMatchStatus[] {
  const byUri = new Map(statuses.map((track) => [track.uri, track.status]))
  return trackUris.map((uri) => byUri.get(uri) ?? 'unmatched')
}

export function collectionPreviewCoverageCopy(coverage: { selected: boolean; matched: number; uniqueCoverage: number; marginalMatches: number; ambiguityChanges: number }): string {
  const { matched, uniqueCoverage, marginalMatches } = coverage
  if (coverage.selected) return [
    plural(matched, { one: '# match', other: '# matches' }),
    t({ message: plural(uniqueCoverage, { one: '# unique', other: '# unique' }), comment: 'How many Last.fm tracks only this album matches' }),
  ].join(' · ')
  const change = formatSigned(marginalMatches)
  const ambiguityChange = formatSigned(coverage.ambiguityChanges)
  return [
    t({ message: plural(marginalMatches, { one: `${change} additional match`, other: `${change} additional matches` }), comment: 'How many more Last.fm tracks match if this album is added, with a sign: +2' }),
    t({ message: `${ambiguityChange} ambiguity change`, comment: 'How many more or fewer Last.fm tracks are ambiguous if this album is added, with a sign: -1' }),
  ].join(' · ')
}

export function reviewSelection(selectableIds: string[], mappedIds: string[], selection?: ReadonlySet<string>) {
  const selectable = new Set(selectableIds)
  const accepted = new Set(selection ? [...selection].filter(id => selectable.has(id)) : mappedIds)
  return { selectable, accepted }
}

export type ReviewState = {
  scope: string
  importContent: boolean
  includeHistoricalPlayCounts: boolean
  wholeAlbum: boolean
  genre: string
  rating: number | null
}

export function validImportIntent(importContent: boolean, includeHistoricalPlayCounts: boolean): boolean {
  return importContent || includeHistoricalPlayCounts
}

export function trackPickerQuery(source: Pick<ImportSourceRow, 'artist' | 'track'>): string {
  const quote = (value: string) => value.replace(/"/g, ' ')
  const simplified = source.track.replace(/\([^)]*\)/g, ' ').replace(/\//g, ' ').replace(/\s+/g, ' ').trim()
  return `track:"${quote(simplified || source.track)}" artist:"${quote(source.artist)}"`
}

export function pickerPool<T extends { uri: string }>(rows: Array<{ source: { stableId: string }; matchResult: { candidates: T[] } | null }>, ids: string[]): T[] {
  const index = new Map<string, typeof rows[number]>()
  if (ids.length > 1) {
    for (const row of rows) if (!index.has(row.source.stableId)) index.set(row.source.stableId, row)
  }
  const pool = new Map<string, T>()
  for (const id of ids) {
    const row = ids.length === 1 ? rows.find((item) => item.source.stableId === id) : index.get(id)
    for (const candidate of row?.matchResult?.candidates ?? []) pool.set(candidate.uri, candidate)
  }
  return [...pool.values()]
}

export function pickerCandidates<T extends { uri: string }>(kind: ImportPickerKind, candidates: T[]): T[] {
  const prefix = `spotify:${kind}:`
  return candidates.filter((candidate) => candidate.uri.startsWith(prefix))
}

export function pickerSelectedUri(kind: ImportPickerKind, sourceId: string, selectedUri: string | null, trackMatches: Record<string, string>): string | null {
  if (kind === 'track') return trackMatches[sourceId] ?? (selectedUri?.startsWith('spotify:track:') ? selectedUri : null)
  return selectedUri?.startsWith('spotify:album:') ? selectedUri : null
}

export function resolveImportCount(rows: ImportSourceRow[], mode: CountMode): number {
  if (mode === 'zero') return 0
  if (mode === 'overwrite') return Math.max(0, ...rows.flatMap((row) => row.variants.map((variant) => variant.playCount)))
  return rows.reduce((total, row) => total + row.playCount, 0)
}

export function importCountMergePresentation(rows: ImportSourceRow[], mode: CountMode, resultCount: number): { sourceNameCount: number; resultCount: number; resultCopy: string } {
  return {
    sourceNameCount: rows.reduce((total, row) => total + row.variants.length, 0),
    resultCount,
    resultCopy: mode === 'sum' ? t({ message: 'summed onto the match', comment: 'Below a number of plays: how it was made from the counts of several Last.fm names' })
      : mode === 'overwrite' ? t({ message: 'highest count applied to the match', comment: 'Below a number of plays: how it was made from the counts of several Last.fm names' })
        : t({ message: 'historical plays ignored', comment: 'Below a number of plays, which is 0' }),
  }
}

export function sortImportQueue(items: ImportQueueItem[], sort: ImportSort): ImportQueueItem[] {
  if (queueSnapshotOf(items)) return items
  return [...items].sort((left, right) => {
    const waiting = Number(right.status === 'failed') - Number(left.status === 'failed')
    if (waiting) return waiting
    if (sort === 'artist') return left.artist.localeCompare(right.artist) || left.album.localeCompare(right.album) || left.page - right.page
    if (sort === 'batch') return right.sourceCount - left.sourceCount || left.artist.localeCompare(right.artist) || left.page - right.page
    if (sort === 'lastPlayed') return right.latest - left.latest || left.artist.localeCompare(right.artist) || left.page - right.page
    return right.remainingPlayCount - left.remainingPlayCount || right.sourceCount - left.sourceCount || left.artist.localeCompare(right.artist) || left.page - right.page
  })
}

export function reviewCursor(snapshot: QueueSnapshot | undefined, page: number | undefined, archived: boolean) {
  const focus = snapshot?.focus
  return focus && focus.anchor === page && focus.archived === archived && focus.sort === snapshot?.sort && focus.query === snapshot.query ? focus.cursor : undefined
}

export function nextRemainingImportQueue(items: ImportQueueItem[], current: ImportQueueItem | null, sort: ImportSort): ImportQueueItem | null {
  if (queueSnapshotOf(items)) {
    const next = reviewCursor(queueSnapshotOf(items), current?.page, false)?.next
    if (next === null) return null
    if (next !== undefined) {
      const row = items.find(item => item.page === next && item.remaining)
      if (row) return row
    }
    // The optimistic list can already exclude the proposed neighbor.
    const rank = current ? items.find(item => item.page === current.page)?.rank ?? current.rank ?? -1 : -1
    return items.find(item => item.remaining && (item.rank ?? 0) > rank)
      ?? items.find(item => item.remaining && item.page !== current?.page) ?? null
  }
  // A completed or ignored batch may already be hidden; retain its position for advancement.
  const anchored = current && !items.some((item) => item.page === current.page) ? [...items, current] : items
  const ordered = sortImportQueue(anchored, sort)
  const currentIndex = current ? ordered.findIndex((item) => item.page === current.page) : -1
  return ordered.slice(currentIndex + 1).find((item) => item.remaining) ?? ordered.slice(0, Math.max(0, currentIndex)).find((item) => item.remaining) ?? null
}

export function nextArchivedImportQueue(items: ImportQueueItem[], current: ImportQueueItem | null): ImportQueueItem | null {
  const currentIndex = current ? items.findIndex((item) => item.page === current.page) : -1
  return items[currentIndex + 1] ?? (currentIndex < 0 ? items[0] : null) ?? null
}

export function projectAcknowledgedImportApply(items: ImportQueueItem[], appliedPage: number, archived = false): ImportQueueItem[] {
  return bindQueue(items.map((item) => item.page === appliedPage ? { ...item, remaining: false, archived, status: 'done', error: null } : item), items)
}

export type ImportQueueVisibleRange = { start: number; end: number; offsetTop: number; contentHeight: number }

export function importQueueVisibleRange(itemCount: number, scrollTop: number, viewportHeight: number, rowHeight = 57, overscan = 4): ImportQueueVisibleRange {
  const count = Math.max(0, Math.floor(Number.isFinite(itemCount) ? itemCount : 0))
  const height = Math.max(1, rowHeight)
  const viewport = Math.max(0, Number.isFinite(viewportHeight) ? viewportHeight : 0)
  const contentHeight = count * height
  const top = Math.min(Math.max(0, Number.isFinite(scrollTop) ? scrollTop : 0), Math.max(0, contentHeight - viewport))
  const first = Math.floor(top / height)
  const last = Math.min(count, Math.max(first + 1, Math.ceil((top + viewport) / height)))
  const extra = Math.max(0, Math.floor(overscan))
  const start = Math.max(0, first - extra)
  const end = Math.min(count, last + extra)
  return { start, end, offsetTop: start * height, contentHeight }
}

export type ImportDownloadState = {
  phase: ImportPhase | null
  processedScrobbles: number
  totalScrobbles: number
  downloadedPages: number
  totalPages: number | null
  downloadedThrough: number | null
  historyTo: number | null
  syncing?: boolean
  pendingReview?: number
  syncProblem?: UserMessage | null
}

export function importDownloadPercent(downloadedPages: number, totalPages: number | null): number {
  return totalPages ? Math.min(100, Math.round((downloadedPages / totalPages) * 100)) : 0
}

export function importDownloadProgressLabel(processedScrobbles: number, totalScrobbles: number, percent: number): string {
  const total = Math.max(0, totalScrobbles)
  const processed = formatNumber(Math.min(total, Math.max(0, processedScrobbles)))
  return `${plural(total, { one: `${processed} of # play downloaded`, other: `${processed} of # plays downloaded` })} · ${formatPercent(percent / 100)}`
}

export function formatImportDate(timestamp: number | null): string | null {
  if (!timestamp || !Number.isFinite(timestamp)) return null
  if (Number.isNaN(new Date(timestamp * 1000).getTime())) return null
  return formatMonth(timestamp)
}

export function importHistoryBreadcrumb(downloadedThrough: number | null, historyTo: number | null): string {
  const reached = formatImportDate(downloadedThrough)
  const historyEnd = formatImportDate(historyTo)
  return [
    t({ message: 'Oldest → newest', comment: 'The order in which Last.fm plays are downloaded' }),
    reached ? t({ message: `reached ${reached}`, comment: 'How far the download of Last.fm plays is, as a month: “reached July 2025”' }) : t`starting with the oldest plays`,
    historyEnd && t({ message: `history ends ${historyEnd}`, comment: 'The month of the newest play: “history ends August 2026”' }),
  ].filter(Boolean).join(' · ')
}

export function importDownloadCopy(state: ImportDownloadState): { detail: string; progress: string; breadcrumb: string } {
  const detail = state.syncing
    ? t`Retune is downloading only the new Last.fm plays. Retune-origin scrobbles are deduplicated locally, and the visible review queue stays available while this runs.`
    : state.syncProblem
      ? messageText(state.syncProblem)
      : state.phase === null
    ? t`Retune takes a fixed snapshot of your Last.fm plays and moves from oldest to newest. You can review every match before anything is applied.`
    : state.phase === 'suspended'
      ? t`Reconnect the original Last.fm and Spotify accounts and the import continues.`
      : state.phase === 'aggregating'
        ? t`All plays are downloaded. Retune is sorting and grouping them before review.`
        : t`Retune downloads your oldest plays first and moves toward your newest plays.`
  return {
    detail,
    progress: importDownloadProgressLabel(state.processedScrobbles, state.totalScrobbles, importDownloadPercent(state.downloadedPages, state.totalPages)),
    breadcrumb: importHistoryBreadcrumb(state.downloadedThrough, state.historyTo),
  }
}

export function importStatusText(phase: ImportPhase | null, username: string | null, problem: UserMessage | null = null): string {
  if (problem) return messageText(problem)
  if (phase === 'downloading') return t`Downloading Last.fm plays`
  if (phase === 'aggregating') return t`Preparing Last.fm review`
  if (phase === 'suspended') return t`Import paused: different account connected`
  if (phase === 'done') return t`Import complete`
  return username ? t`Ready to import` : t`Connect Last.fm to begin`
}

export function showsImportRemaining(phase: ImportPhase | null): boolean {
  return phase === 'review' || phase === 'done'
}

export function downloadAction(phase: ImportPhase | null, retryableError: { retryable: boolean } | null): { label: string; disabled: boolean } {
  if (phase === null) return { label: t`Start import`, disabled: false }
  if (phase === 'suspended') return { label: t`Check accounts and resume`, disabled: false }
  if (retryableError?.retryable && (phase === 'downloading' || phase === 'aggregating')) return { label: t`Retrying automatically…`, disabled: true }
  if (phase === 'aggregating' && !retryableError) return { label: t`Preparing review…`, disabled: true }
  if (phase === 'downloading' && !retryableError) return { label: t`Downloading…`, disabled: true }
  return { label: t`Resume download`, disabled: false }
}

export function importEmptyPageMessage(phase: ImportPhase | null, pageLoading: boolean): { title: string; detail: string } {
  if (pageLoading) return { title: t`Matching this review batch…`, detail: t`Loading and ranking likely matches.` }
  if (phase === 'done') return { title: t`Import complete`, detail: t`All review batches are complete.` }
  return { title: t`No review page selected`, detail: t`Select an album from the queue.` }
}

export function isCurrentImportPageResponse(requestGeneration: number, currentGeneration: number): boolean {
  return requestGeneration === currentGeneration
}

export function beginImportRefresh(generation: { current: number }): number {
  return ++generation.current
}

export function isCurrentImportRefresh(requestGeneration: number, generation: { current: number }): boolean {
  return requestGeneration === generation.current
}

export async function applyCurrentImportRefresh<T>(requestGeneration: number, generation: { current: number }, response: Promise<T>, apply: (value: T) => void, strict = false): Promise<{ value: T; applied: boolean }> {
  const value = await response
  const applied = isCurrentImportRefresh(requestGeneration, generation)
  if (!applied && strict) throw new Error('Last.fm import refresh was superseded.')
  if (applied) apply(value)
  return { value, applied }
}

export async function runCheckedImportMutation<T>(mutation: () => Promise<unknown>, refresh: () => Promise<T>, onSuccess: (value: T) => void, onError: (error: unknown) => void): Promise<boolean> {
  try {
    await mutation()
    onSuccess(await refresh())
    return true
  } catch (error) {
    onError(error)
    return false
  }
}

export async function applyCurrentImportPageResponse<T>(requestGeneration: number, currentGeneration: () => number, response: Promise<T>, apply: (value: T) => void): Promise<void> {
  const value = await response
  if (isCurrentImportPageResponse(requestGeneration, currentGeneration())) apply(value)
}

export async function loadSelectedImportPage<T>(generation: { current: number }, item: ImportQueueItem, load: (item: ImportQueueItem) => Promise<T>, select: (item: ImportQueueItem) => void, apply: (value: T) => void, invalidate: () => void = () => {}, complete: () => void = () => {}): Promise<void> {
  const requestGeneration = ++generation.current
  try {
    invalidate()
    select(item)
    await applyCurrentImportPageResponse(requestGeneration, () => generation.current, load(item), apply)
  } finally {
    if (isCurrentImportPageResponse(requestGeneration, generation.current)) complete()
  }
}
