import { createProgressChannel, tauriInvoker, type Invoker, type SpotifyPlayRequest } from './ipc.ts'
import type { ReviewState, CountMode, ImportConfidence, ImportQueuePage, ImportQueueItem, QueueSnapshot, ImportSourceRow, QueueRequest, QueueWindow } from './lastfmImportState.ts'
import type { LastFmImportDefaults, LastFmImportState, LastFmState, SearchAlbum } from './types.ts'

export type AlbumCandidate = { uri: string; name: string; artist: string; inLibrary: boolean; relation: 'best-match' | 'same-songs' | 'superset' | null; trackUris: string[]; trackNames: string[]; trackArtists: string[]; trackAlbums: string[]; imageUrl?: string | null; releaseDate?: string | null; albumType?: string | null; totalTracks?: number; trackNumbers?: (number | null)[]; trackDurations?: number[] }
export type CollectionAlbumCoverage = { uri: string; matched: number; uniqueCoverage: number }
export type CollectionAlbumPreviewCoverage = { uri: string; selected: boolean; matched: number; uniqueCoverage: number; marginalMatches: number; ambiguityChanges: number; trackStatuses: Array<{ uri: string; status: 'matched' | 'ambiguous' | 'unmatched' }> }
export type CollectionMatchView = { cachedAlbums: AlbumCandidate[]; selectedAlbumUris: string[]; fullAlbumUris: string[]; wholeAlbumReady: boolean; coverage: { matched: number; ambiguous: number; unresolved: number; selectedAlbums: CollectionAlbumCoverage[]; previews: CollectionAlbumPreviewCoverage[] } }
export type MatchResult = { sourceId: string; searchTerm: string; confidence: 'exact' | 'likely' | 'low' | null; selectedUri: string | null; candidates: AlbumCandidate[]; trackMatches: Record<string, string> }
export type PageItem = { source: ImportSourceRow; decision: { status: 'pending' | 'done' | 'skipped' | 'ignored-album' | 'ignored-artist' }; matchResult: MatchResult | null; confidence?: ImportConfidence; suggestion?: number; ambiguousChoices?: Array<{ album: number; track: number; projectedMatches: number; recommended: boolean }> }
export type LibraryMatchInfo = { inLibrary: boolean; albumInLibrary: boolean; genres: string[]; playCount: number | null; rating: number | null }
export type ReviewEdits = { controls: ReviewState; genreEdited: boolean; selectedIds?: string[] }
export type ReviewDraft = {
  selected?: number[]
  mapped: number[]
  missing: number[]
  albumRow: number | null
  toggle: 'skip-album' | 'restore' | null
}
export type PageView = { draft: ReviewDraft; albumMatch?: { strong: boolean; extraTrackCount: number }; batchId: number; name?: string; artist: string; album: string; customBatch?: boolean; archived?: boolean; collectionShaped?: boolean; albumLabelCount?: number; pageNumber: number; pageCount: number; rows: PageItem[]; controls: ReviewState; fuzzyGroups: Record<string, string[]>; countModes: Record<string, CountMode>; resolvedCounts: Record<string, number>; lockedCountModes: string[]; collection: CollectionMatchView | null; libraryMatches?: Record<string, LibraryMatchInfo> }
export type ReviewStep = 'stay' | 'advance' | 'archive-remainder'
export type ReviewAction = 'archive-batch' | 'unarchive-batch' | 'skip-album' | 'restore' | 'ignore-album' | 'ignore-artist'

type ReviewView = Pick<QueueSnapshot, 'revision' | 'sort' | 'query' | 'states'>
type ReviewAdvance = { revision: number; applied: number; next: ImportQueueItem | null }
export type ReviewReceipt = { step: ReviewStep; advance?: ReviewAdvance; prepared: PageView | null }

type Batch = { batchId: number; artist: string; album: string }

export type ImporterPlayback = { uri: string | null; isPlaying: boolean }

export const lastfmEvents = {
  playback: 'lastfm-import-playback',
  changed: 'lastfm-import-changed',
  applyFinished: 'lastfm-import-apply-finished',
} as const

type WirePage = Omit<PageView, 'rows'> & { rows: (PageItem & { candidatesFrom?: number })[] }

// Resolve page-relative references before any view can sort or filter rows.
// Each match keeps its own selection, confidence and track overrides.
function resolvePage(page: WirePage | null): PageView | null {
  if (!page?.rows.some(row => row.candidatesFrom !== undefined)) return page
  const rows = page.rows.map((row, index) => {
    if (row.candidatesFrom === undefined) return row
    const { candidatesFrom, ...item } = row
    const owner = page.rows[candidatesFrom]
    if (candidatesFrom >= index || owner?.candidatesFrom !== undefined || !owner?.matchResult?.candidates.length || !item.matchResult) {
      throw new Error('Invalid Last.fm candidate reference.')
    }
    return { ...item, matchResult: { ...item.matchResult, candidates: owner.matchResult.candidates } }
  })
  return { ...page, rows }
}

export function createLastFmGateway(invoke: Invoker) {
  const requestPage = (command: string, args: Record<string, unknown>) => invoke<WirePage | null>(command, args).then(resolvePage)
  return {
    playback: () => invoke<ImporterPlayback>('lastfm_import_playback'),
    playTrack: (track: SpotifyPlayRequest) => invoke<void>('lastfm_import_play_track', { track }),
    state: () => invoke<LastFmImportState>('lastfm_import_state'),
    queueView: (view: QueueRequest) => invoke<QueueWindow | ImportQueuePage>('lastfm_import_queue', { cursor: 0, view }),
    queue: (cursor: number, limit: number) => invoke<ImportQueuePage>('lastfm_import_queue', { cursor, limit }),
    page: ({ batchId, artist, album }: Batch, edits?: ReviewEdits) => requestPage('lastfm_import_page', { batchId, artist, album, ...(edits && { edits }) }),
    preparePage: ({ batchId, artist, album }: Batch) => invoke<null>('lastfm_import_page', { batchId, artist, album, prepareOnly: true }),
    combineBatches: (batchIds: number[]) => requestPage('lastfm_import_combine_batches', { batchIds }),
    renameBatch: ({ batchId, artist, album }: Batch, name: string) => invoke<void>('lastfm_import_rename_batch', { batchId, artist, album, name }),
    commitReview: (batch: Batch, action: ReviewAction, view: Extract<QueueRequest, { kind: 'open' }>) =>
      invoke<{ revision: number; state: LastFmImportState; queue: QueueWindow | null }>('lastfm_import_review', { ...batch, action, view }),
    review: ({ batchId, action, artist, album }: Batch & { action: ReviewAction }) => invoke<LastFmImportState>('lastfm_import_review', { batchId, action, artist, album }),
    saveOptions: ({ batchId, artist, album }: Batch, options: ReviewState) => invoke<void>('lastfm_import_options', { batchId, artist, album, options }),
    apply: ({ batchId, artist, album }: Batch, selectedIds: string[], archiveBatch: boolean, archiveRemainder: boolean, options: ReviewState, next?: Batch | ReviewView) => invoke<{ step: ReviewStep; advance?: ReviewAdvance; prepared: WirePage | null }>('lastfm_import_apply', { batchId, artist, album, selectedIds, archiveBatch, archiveRemainder, options, ...(next && { next }) })
      .then(receipt => receipt?.prepared ? { ...receipt, prepared: resolvePage(receipt.prepared) } : receipt),
    retryApply: (batchId: number) => invoke<void>('lastfm_import_retry_apply', { batchId }),
    countMode: (targetUri: string, mode: CountMode) => invoke<void>('lastfm_import_count_mode', { targetUri, mode }),
    activateCollection: ({ batchId, artist, album }: Batch) => requestPage('lastfm_import_activate_collection', { batchId, artist, album }),
    collectionSearchAlbums: (batchId: number, artist: string, query: string) => invoke<AlbumCandidate[]>('lastfm_import_collection_search_albums', { batchId, artist, query }),
    collectionPreviewAlbum: (batchId: number, artist: string, uri: string) => requestPage('lastfm_import_collection_preview_album', { batchId, artist, uri }),
    collectionAddAlbum: (batchId: number, artist: string, uri: string) => requestPage('lastfm_import_collection_add_album', { batchId, artist, uri }),
    collectionRemoveAlbum: (batchId: number, artist: string, uri: string) => requestPage('lastfm_import_collection_remove_album', { batchId, artist, uri }),
    collectionSetAlbumImport: (batchId: number, artist: string, uri: string, enabled: boolean) => requestPage('lastfm_import_collection_set_album_import', { batchId, artist, uri, enabled }),
    changeTrack: (batchId: number, id: string, query: string) => requestPage('lastfm_import_change_track', { batchId, id, query }),
    changeAlbum: (batchId: number, id: string, query: string, preview?: (albums: SearchAlbum[]) => void) =>
      requestPage('lastfm_import_change_album', { batchId, id, query, ...(preview && { preview: createProgressChannel(preview) }) }),
    selectMatch: (batchId: number, id: string, uri: string) => requestPage('lastfm_import_select_match', { batchId, id, uri }),
    selectMatches: (batchId: number, selections: Array<{ id: string; uri: string }>) => requestPage('lastfm_import_select_matches', { batchId, selections }),
    start: (defaults: LastFmImportDefaults) => invoke<LastFmImportState>('start_lastfm_import', { defaults }),
    acceptAll: () => invoke<LastFmImportState>('lastfm_import_accept_all'),
    prepareAcceptAll: () => invoke<{ albumEntities: number; trackEntities: number }>('lastfm_import_prepare_accept_all'),
    setSearchTerms: (show: boolean) => invoke<void>('lastfm_import_search_terms', { show }),
    accountState: () => invoke<LastFmState>('lastfm_state'),
    connectAccount: () => invoke<LastFmState>('connect_lastfm'),
    finishAccount: () => invoke<LastFmState>('finish_lastfm'),
    disconnectAccount: () => invoke<LastFmState>('disconnect_lastfm'),
    syncStatus: () => invoke<Pick<LastFmImportState, 'syncing' | 'syncProgress' | 'syncProblem' | 'lastSyncedAt' | 'pendingReview'>>('lastfm_sync_status'),
    syncPlays: () => invoke<LastFmImportState>('sync_lastfm_plays'),
  }
}

export const lastfmGateway = createLastFmGateway(tauriInvoker)

// One transport queue per mounted editor. Only the address and editable
// fields survive a slow invoke, even if the user opens another large page.
export function createDraftWrites(send: typeof lastfmGateway.saveOptions) {
  const pending = new Map<string, { target: Batch; options: ReviewState }>()
  let draining: Promise<void> | undefined
  let generation = 0
  let accepting: string | undefined

  // Normalize synchronous adapter failures into rejected promises so
  // draining is assigned before the cleanup runs.
  const dispatch = async (target: Batch, options: ReviewState) => send(target, options)
  async function drain() {
    let failure: unknown
    try {
      for (const [scope, { target, options }] of pending) {
        pending.delete(scope)
        try { await dispatch(target, options) } catch (error) { failure = error }
      }
      if (failure !== undefined) throw failure
    } finally { draining = undefined }
  }

  return {
    async save({ batchId, artist, album }: Batch, options: ReviewState) {
      if (accepting === options.scope) return false
      const current = ++generation
      pending.set(options.scope, { target: { batchId, artist, album }, options })
      draining ??= drain()
      await draining
      return current === generation && accepting === undefined
    },
    async accept<T>(scope: string, submit: () => Promise<T>) {
      if (accepting !== undefined) throw new Error('Already accepting a Last.fm batch.')
      accepting = scope
      // Accept supplies the latest controls, superseding unsent edits.
      pending.delete(scope)
      try {
        if (draining) await draining.catch(() => {})
        return await submit()
      } finally { accepting = undefined }
    },
  }
}
