import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { replaceRow, replacementIndex } from '../src/rowPatch.ts'
import { createOrderCache, createOrderedView, displayPositions, prepareOrder } from '../src/orderedView.ts'
import { formatDiagnosticReport, reportWindow, type DiagnosticEntry } from '../src/diagnostics.ts'
import { initialState, reducer, type Action } from '../src/appState.ts'
import type { BrowseView, PlaybackTrack, PlayOutcome, Settings, SpotifyResults } from '../src/types.ts'
import { createSpotifySearchState, expandSpotifySearchGroup, failSpotifySearchGroup, moreSpotifySearchLabel, receiveSpotifySearchPage, replaceSpotifySearchResults, resetSpotifySearchQuery, retrySpotifySearchGroup, setSpotifySearchTab, spotifyMembership, spotifySearchGroupHeader, spotifySearchPendingPageKey } from '../src/spotifySearch.ts'
import { reviewSelection, activeImportQueue, applyCurrentImportRefresh, beginImportRefresh, canHandleImportShortcut, collectionAlbumActionLabel, collectionAlbumTrackStatuses, collectionAmbiguousChoices, collectionCoverageStatus, collectionDialogInitialState, collectionDialogScreen, collectionDialogTransition, collectionImportBranch, collectionPreviewCoverageCopy, collectionSuggestion, downloadAction, filterImportQueue, handleImportQueueTab, importAlbumActionAdvances, importApplyErrorCode, importCountMergePresentation, importDownloadCopy, importDownloadPercent, importDownloadProgressLabel, importEmptyPageMessage, importHistoryBreadcrumb, importQueueHighlightIndex, importQueueTabTarget, importQueueVisibleRange, importStatusText, isCurrentImportPageResponse, loadSelectedImportPage, mergeReviewBatchDraft, moveImportNavigationRow, moveImportQueueIndex, nextRemainingImportQueue, parseImportApplyResult, pickerCandidates, pickerSelectedUri, projectAcknowledgedImportApply, resolveImportCount, runCheckedImportMutation, selectImportRows, selectedCollectionAlbumUris, selectedImportTrackConfidence, shouldRefreshImportEvent, showsImportRemaining, sortImportQueue, sortImportRows, spotifyLimitCountdown, stablePartitionImportRows, strongImportAlbumMatch, trackPickerQuery, validImportIntent, type ImportQueueItem, type ImportSourceRow, type ReviewState } from '../src/lastfmImportState.ts'
import { appliedZoom, beginPendingEntity, beginRequestGeneration, browseFacetValues, browseRequestKey, browseViewForRequest, cancelTrackInfoLoad, clearedTrackRating, compareBrowseTracks, compareMusicText, compareTracks, createTrackOrder, prepareTrackOrders, contiguousRange, currentPlaybackAuthorization, currentPlaylistRows, dialogTabTarget, entityRequestGeneration, facetLabel, failedPlaylistRows, insertionIndexAtY, isCurrentTrack, LIBRARY_DEFAULT_COLUMN_ORDER, LIBRARY_DEFAULT_HIDDEN_COLUMNS, loadArtwork, loadCurrentGeneration, loadingPlaylistRows, menuPosition, mergeByUri, moveBefore, moveToIndex, normalizeZoom, overlayEditTargets, pendingEntities, pendingPlaybackTarget, playbackAuthorizationPrompt, playbackOriginAction, playbackQueue, playbackRetryReady, playbackStartAction, playlistLayoutFor, playlistOverride, playlistRows, playlistRowsReady, PLAYLIST_DEFAULT_COLUMN_ORDER, PLAYLIST_DEFAULT_HIDDEN_COLUMNS, rememberSelection, resolvedPlaylistRows, restoreSelection, resizedColumnWidth, resizedPaneHeight, selectionAfterFacet, SYNTHETIC_BASE, visibleColumnOrder } from '../src/ui.ts'

test('revisiting an order reuses only positions from the exact immutable input and rule', () => {
  const cache = createOrderCache()
  const rows = Array.from({ length: 1024 }, (_, id) => ({ id }))
  let comparisons = 0
  const project = (desc: boolean) => createOrderedView<{ id: number }>((a, b) => {
    comparisons++
    return desc ? b.id - a.id : a.id - b.id
  }, undefined, { cache, rule: String(desc) })
  const first = project(true)(rows)
  assert.equal(first[0], rows[1023])
  assert.equal(project(false)(rows)[0], rows[0])
  comparisons = 0
  const again = project(true)(rows)
  assert.equal(comparisons, 0)
  assert.deepEqual(again, first)
  assert.deepEqual(displayPositions(rows, again), rows.map((_, i) => 1023 - i))
  const edited = replaceRow(rows, 0, { id: 2048 })
  assert.equal(project(true)(edited)[0], edited[0])
  assert.ok(comparisons > 0)
})

test('recent orders retain wide offsets and evict the least recently used rule within the byte budget', () => {
  const cache = createOrderCache()
  const rows = Array.from({ length: 65537 }, (_, i) => i)
  let builds = 0
  const read = (rule: string) => cache(rows, rule, () => {
    builds++
    return rows.slice().reverse()
  })
  read('a')
  read('b')
  read('c')
  assert.equal(read('a')[0], 65536)
  assert.equal(builds, 3)
  read('d')
  read('a')
  assert.equal(builds, 4)
  read('b')
  assert.equal(builds, 5)
})

const searchPage = (overrides: Partial<SpotifyResults> = {}): SpotifyResults => ({
  artists: { items: Array.from({ length: 10 }, (_, index) => ({ id: `artist-${index}`, name: `Artist ${index}`, descriptor: '', imageUrl: null })), total: 21, nextOffset: 10 },
  albums: { items: Array.from({ length: 10 }, (_, index) => ({ uri: `spotify:album:${index}`, name: `Album ${index}`, artist: 'Artist', year: null, imageUrl: null, albumType: null, trackCount: 1, inLibrary: false })), total: 21, nextOffset: 10 },
  tracks: { items: Array.from({ length: 10 }, (_, index) => ({ uri: `spotify:track:${index}`, name: `Track ${index}`, artist: 'Artist', alb: 'Album', durationSecs: 1, imageUrl: null, albumUri: null, inLibrary: false })), total: 21, nextOffset: 10 },
  ...overrides,
})

const importRows = (): ImportSourceRow[] => [
  { stableId: 'a', artist: 'Beta', album: 'Album', track: 'One', playCount: 3, earliest: 10, latest: 30, variants: [{ artist: 'Beta', album: 'Album', track: 'One', playCount: 2, earliest: 10, latest: 20 }, { artist: 'beta', album: 'album', track: 'one', playCount: 1, earliest: 30, latest: 30 }] },
  { stableId: 'b', artist: 'Alpha', album: 'Album', track: 'Two', playCount: 2, earliest: 20, latest: 40, variants: [{ artist: 'Alpha', album: 'Album', track: 'Two', playCount: 2, earliest: 20, latest: 40 }] },
]

const reviewState = (rows: ImportSourceRow[]): ReviewState => ({
  rows,
  decisions: Object.fromEntries(rows.map((row) => [row.stableId, { status: 'pending' as const }])),
  importContent: true,
  includeHistoricalPlayCounts: true,
  wholeAlbum: false,
  genre: '',
  rating: null,
})

const importQueue = (): ImportQueueItem[] => [
  { page: 1, artist: 'Beta', album: 'Album', playCount: 3, importedPlayCount: 0, remainingPlayCount: 3, latest: 30, sourceCount: 1, remaining: true, albumEntities: 1, trackEntities: 0 },
  { page: 2, artist: 'Alpha', album: 'Album', playCount: 2, importedPlayCount: 0, remainingPlayCount: 2, latest: 40, sourceCount: 2, remaining: true, albumEntities: 0, trackEntities: 2 },
]

const deferred = <T>() => {
  let resolve!: (value: T) => void
  let reject!: (reason: unknown) => void
  const promise = new Promise<T>((next, fail) => { resolve = next; reject = fail })
  return { promise, resolve, reject }
}

test('Spotify limit countdown is stable and stops at zero', () => {
  assert.equal(spotifyLimitCountdown(7261, 3600), '1h 1m 1s')
  assert.equal(spotifyLimitCountdown(65, 0), '1m 5s')
  assert.equal(spotifyLimitCountdown(1, 10), '0s')
})

test('Last.fm apply result parser accepts only the closed backend contract', () => {
  const fixture = JSON.parse(readFileSync(new URL('./fixtures/ipc-contracts.json', import.meta.url), 'utf8')) as {
    importApplyFinished: { succeeded: unknown; failed: unknown }
  }
  assert.deepEqual(parseImportApplyResult(fixture.importApplyFinished.succeeded), fixture.importApplyFinished.succeeded)
  assert.deepEqual(parseImportApplyResult(fixture.importApplyFinished.failed), fixture.importApplyFinished.failed)
  for (const code of ['spotify-rate-limited', 'spotify-quota-exhausted', 'apply-failed'] as const) {
    assert.deepEqual(
      parseImportApplyResult({ status: 'failed', batchId: 7, code, message: 'Localized prose', retryAt: code === 'apply-failed' ? null : 123 }),
      { status: 'failed', batchId: 7, code, message: 'Localized prose', retryAt: code === 'apply-failed' ? null : 123 },
    )
  }
  const malformed = [
    null,
    [],
    { status: 'succeeded', batchId: 1, message: 'extra' },
    { batchId: 1 },
    { status: true, batchId: 1 },
    { status: 'succeeded', batchId: 0 },
    { status: 'succeeded', batchId: -1 },
    { status: 'succeeded', batchId: 1.5 },
    { status: 'succeeded', batchId: Number.POSITIVE_INFINITY },
    { status: 'succeeded', batchId: 0x1_0000_0000 },
    { status: 'failed', batchId: 1, code: 'unknown', message: 'Failure', retryAt: null },
    { status: 'failed', batchId: 1, code: 'apply-failed', retryAt: null },
    { status: 'failed', batchId: 1, code: 'apply-failed', message: 5, retryAt: null },
    { status: 'failed', batchId: 1, code: 'apply-failed', message: 'Failure' },
    { status: 'failed', batchId: 1, code: 'apply-failed', message: 'Failure', retryAt: -1 },
    { status: 'failed', batchId: 1, code: 'apply-failed', message: 'Failure', retryAt: 1.5 },
    { status: 'failed', batchId: 1, code: 'apply-failed', message: 'Failure', retryAt: Number.NaN },
  ]
  for (const value of malformed) assert.equal(parseImportApplyResult(value), null)
})

test('legacy and unknown queue error codes safely project to apply-failed', () => {
  assert.equal(importApplyErrorCode(undefined), 'apply-failed')
  assert.equal(importApplyErrorCode(null), 'apply-failed')
  assert.equal(importApplyErrorCode('renamed-backend-code'), 'apply-failed')
  assert.equal(importApplyErrorCode('spotify-rate-limited'), 'spotify-rate-limited')
  assert.equal(importApplyErrorCode('spotify-quota-exhausted'), 'spotify-quota-exhausted')
})

test('diagnostic reports include session context through the last problem only', () => {
  const entry = (level: DiagnosticEntry['level'], message: string): DiagnosticEntry => ({ date: '2026-08-16', time: '12:00:00', level, target: 'retune', message })
  const entries = [entry('INFO', 'start'), entry('WARN', 'retry'), entry('INFO', 'context'), entry('ERROR', 'failed'), entry('INFO', 'trailing')]
  const report = reportWindow(entries)
  assert.deepEqual(report.map(({ message }) => message), ['start', 'retry', 'context', 'failed'])
  assert.match(formatDiagnosticReport(report), /^\[2026-08-16\]\[12:00:00\]\[INFO\]\[retune\] start/)
  assert.deepEqual(reportWindow([entry('INFO', 'healthy')]), [])
})

test('Last.fm row selection supports plain, Shift, Cmd, and Ctrl gestures', () => {
  const visible = ['required', 'ordinary', 'other', 'rejected']
  let selection = selectImportRows(visible, [], null, 'ordinary', {})
  assert.deepEqual([...selection.ids], ['ordinary'])
  assert.equal(selection.anchor, 'ordinary')
  selection = selectImportRows(visible, selection.ids, selection.anchor, 'required', { shiftKey: true })
  assert.deepEqual([...selection.ids], ['required', 'ordinary'])
  assert.equal(selection.anchor, 'ordinary')
  selection = selectImportRows(visible, selection.ids, selection.anchor, 'rejected', { metaKey: true })
  assert.deepEqual([...selection.ids], ['required', 'ordinary', 'rejected'])
  assert.equal(selection.anchor, 'rejected')
  selection = selectImportRows(visible, selection.ids, selection.anchor, 'rejected', { ctrlKey: true })
  assert.deepEqual([...selection.ids], ['required', 'ordinary'])
})

test('Last.fm fuzzy count modes and all queue sorts are deterministic', () => {
  const rows = importRows()
  assert.equal(resolveImportCount(rows, 'sum'), 5)
  assert.equal(resolveImportCount(rows, 'overwrite'), 2)
  assert.equal(resolveImportCount(rows, 'zero'), 0)
  assert.deepEqual(importCountMergePresentation(rows, 'sum', 12), { sourceNameCount: 3, resultCount: 12, resultCopy: 'summed onto the match' })
  assert.deepEqual(importCountMergePresentation(rows, 'overwrite', 10), { sourceNameCount: 3, resultCount: 10, resultCopy: 'highest count applied to the match' })
  assert.deepEqual(importCountMergePresentation(rows, 'zero', 0), { sourceNameCount: 3, resultCount: 0, resultCopy: 'historical plays ignored' })
  assert.deepEqual(sortImportQueue(importQueue(), 'plays').map((item) => item.artist), ['Beta', 'Alpha'])
  assert.deepEqual(sortImportQueue(importQueue(), 'artist').map((item) => item.artist), ['Alpha', 'Beta'])
  assert.deepEqual(sortImportQueue(importQueue(), 'batch').map((item) => item.artist), ['Alpha', 'Beta'])
  assert.deepEqual(sortImportQueue(importQueue(), 'lastPlayed').map((item) => item.artist), ['Alpha', 'Beta'])
})

test('Last.fm play sorting prioritizes remaining work then source track count', () => {
  const queue = importQueue()
  queue[0] = { ...queue[0], playCount: 4_000, remainingPlayCount: 92, sourceCount: 55 }
  queue[1] = { ...queue[1], playCount: 760, remainingPlayCount: 122, sourceCount: 45 }
  assert.deepEqual(sortImportQueue(queue, 'plays').map((item) => item.artist), ['Alpha', 'Beta'])

  queue[0] = { ...queue[0], remainingPlayCount: 122, sourceCount: 55 }
  assert.deepEqual(sortImportQueue(queue, 'plays').map((item) => item.artist), ['Beta', 'Alpha'])
})

test('Last.fm navigation guards stay on importer targets and preserve mapping rows', () => {
  const base = { navigationTarget: 'source' as const, control: false, modal: false, altKey: false, ctrlKey: false, metaKey: false, shiftKey: false }
  assert.equal(canHandleImportShortcut({ ...base, key: 'ArrowDown' }), true)
  assert.equal(canHandleImportShortcut({ ...base, key: 'Tab', shiftKey: true }), true)
  assert.equal(canHandleImportShortcut({ ...base, key: 'e', shiftKey: true }), false)
  assert.equal(canHandleImportShortcut({ ...base, key: ' ', control: true }), false)
  assert.equal(canHandleImportShortcut({ ...base, key: '?', shiftKey: true }), true)
  assert.equal(canHandleImportShortcut({ ...base, key: 'a', modal: true }), false)
  assert.equal(canHandleImportShortcut({ ...base, key: 'x', ctrlKey: true }), false)
  assert.equal(moveImportQueueIndex(0, 3, -1), 0)
  assert.equal(moveImportQueueIndex(1, 3, 1), 2)
  assert.equal(moveImportNavigationRow(0, 3, -1), 0)
  assert.equal(moveImportNavigationRow(1, 3, 1), 2)
})

test('Last.fm queue-only review preserves focus and skip/resume page semantics', () => {
  const queue = importQueue()
  assert.equal(importQueueHighlightIndex(queue, 2, 1, 0), 1)
  assert.equal(importQueueHighlightIndex([queue[0]], 2, 1, 1), 0)
  assert.equal(shouldRefreshImportEvent(false, false), true)
  assert.equal(shouldRefreshImportEvent(true, false), false)
  assert.equal(shouldRefreshImportEvent(false, true), false)
  assert.equal(importAlbumActionAdvances('skip-album'), true)
  assert.equal(importAlbumActionAdvances('restore'), false)
  assert.deepEqual(importQueueTabTarget(false), { kind: 'source', row: 0 })
  assert.deepEqual(importQueueTabTarget(true), { kind: 'match', row: 0 })
  assert.deepEqual(activeImportQueue([{ ...queue[0], remaining: false, status: 'done' }, queue[1]]), [queue[1]])
  assert.deepEqual(activeImportQueue([{ ...queue[0], remaining: false, status: 'failed' }]), [{ ...queue[0], remaining: false, status: 'failed' }])
})

test('Last.fm queue Tab wiring cancels native focus before moving to the mapping pane', () => {
  const events: string[] = []
  const event = { preventDefault: () => events.push('prevent'), stopPropagation: () => events.push('stop') }
  const target = { focus: () => events.push('focus'), scrollIntoView: () => events.push('scroll') }
  assert.equal(handleImportQueueTab(event, target), true)
  assert.deepEqual(events, ['prevent', 'stop', 'focus', 'scroll'])
  assert.equal(handleImportQueueTab(event, null), false)
})

test('Last.fm acknowledged apply projects the next queue choice before authoritative refresh', () => {
  const projection = projectAcknowledgedImportApply(importQueue(), 1, 'batch')
  assert.equal(projection.queue[0].remaining, false)
  assert.equal(projection.queue[0].status, 'done')
  assert.deepEqual(projection.next, projection.queue[1])
  assert.deepEqual(activeImportQueue(projection.queue).map((item) => item.page), [2])

  const archived = projectAcknowledgedImportApply(importQueue(), 1, 'batch', true)
  assert.equal(archived.queue[0].archived, true)
})

test('Last.fm next batch retains a removed current batch as its sorted position', () => {
  const queue = ['Alpha', 'Bravo', 'Charlie', 'Delta'].map((artist, index) => ({
    ...importQueue()[0], page: index + 1, artist, remainingPlayCount: 4 - index, sourceCount: 4 - index, latest: 4 - index,
  }))
  for (const sort of ['plays', 'artist', 'batch', 'lastPlayed'] as const) {
    const remaining = queue.filter((item) => item.page !== 2)
    assert.equal(nextRemainingImportQueue(remaining, queue[1], sort)?.page, 3)
    assert.equal(nextRemainingImportQueue(remaining.filter((item) => item.page !== 3), queue[1], sort)?.page, 4)
    assert.equal(nextRemainingImportQueue(queue.slice(0, 3), queue[3], sort)?.page, 1)
    assert.equal(nextRemainingImportQueue([], queue[1], sort), null)
    assert.equal(nextRemainingImportQueue(remaining, null, sort)?.page, 1)
  }
})

test('Last.fm strong album match advisory accepts exact and supersets but rejects unsafe mappings', () => {
  const exact = { artist: 'The Artist', relation: 'best-match' as const, trackUris: ['spotify:track:one', 'spotify:track:two'] }
  assert.deepEqual(strongImportAlbumMatch('the-artist', exact, [
    { targetUri: 'spotify:track:one' },
    { targetUri: 'spotify:track:two' },
  ]), { strong: true, extraTrackCount: 0 })
  const superset = { artist: 'The Artist', relation: 'superset' as const, trackUris: [...exact.trackUris, 'spotify:track:bonus'] }
  assert.deepEqual(strongImportAlbumMatch('THE ARTIST', superset, [
    { targetUri: 'spotify:track:one' },
    { targetUri: 'spotify:track:two' },
  ]), { strong: true, extraTrackCount: 1 })
  assert.equal(strongImportAlbumMatch('The Artist', exact, [
    { targetUri: 'spotify:track:one' },
    { targetUri: 'spotify:track:one' },
  ]).strong, false)
  assert.equal(strongImportAlbumMatch('The Artist', exact, [
    { targetUri: 'spotify:track:standalone', standaloneLowConfidence: true },
    { targetUri: null },
  ]).strong, false)
  assert.equal(strongImportAlbumMatch('The Other Artist', exact, [
    { targetUri: 'spotify:track:one' },
    { targetUri: 'spotify:track:two' },
  ]).strong, false)
})

test('Last.fm collection suggestions require one eligible same-artist candidate', () => {
  const source = { stableId: 'source', artist: 'Artist', variants: [] }
  const suggest = (candidates: Array<{ uri: string; artist: string; inLibrary: boolean; relation: 'best-match' | 'same-songs' | 'superset' | null }>, selectedTrackUris: string[] = []) => collectionSuggestion(source, { selectedUri: null, trackMatches: {}, candidates }, selectedTrackUris)
  const exactOne = { uri: 'spotify:track:one', artist: 'Artist', inLibrary: true, relation: 'best-match' as const }
  const exactTwo = { uri: 'spotify:track:two', artist: 'Artist', inLibrary: true, relation: 'best-match' as const }
  assert.equal(suggest([exactOne, exactTwo]), null)
  const ownedNear = { uri: 'spotify:track:near', artist: 'Artist', inLibrary: true, relation: 'same-songs' as const }
  assert.deepEqual(suggest([ownedNear]), ownedNear)
  assert.equal(suggest([exactOne, exactTwo, ownedNear]), null)
  assert.deepEqual(suggest([{ ...ownedNear, inLibrary: false }], [ownedNear.uri]), { ...ownedNear, inLibrary: false })
  assert.equal(suggest([{ ...ownedNear, inLibrary: false }]), null)
  assert.equal(suggest([{ ...ownedNear, artist: 'Other Artist' }]), null)
  assert.equal(suggest([{ ...ownedNear, relation: null }]), null)
  assert.equal(suggest([ownedNear, { ...ownedNear, uri: 'spotify:track:other' }]), null)
  assert.deepEqual(suggest([ownedNear, { ...ownedNear }]), ownedNear)
})

test('Last.fm visible rows keep required work first with stable source order', () => {
  const rows = importRows()
  assert.deepEqual(stablePartitionImportRows(rows, ['b'], (row) => row.stableId).map((row) => row.stableId), ['b', 'a'])
  assert.deepEqual(stablePartitionImportRows(rows, [], (row) => row.stableId).map((row) => row.stableId), ['a', 'b'])
})

test('Last.fm row sorts keep unmapped work first', () => {
  const rows = importRows().map((source) => ({ source }))
  assert.deepEqual(sortImportRows(rows, ['b'], 'plays').map((row) => row.source.stableId), ['b', 'a'])
  assert.deepEqual(sortImportRows(rows, [], 'plays').map((row) => row.source.stableId), ['a', 'b'])
  assert.deepEqual(sortImportRows(rows, [], 'lastPlayed').map((row) => row.source.stableId), ['b', 'a'])
  assert.deepEqual(sortImportRows(rows, [], 'track').map((row) => row.source.stableId), ['a', 'b'])
  assert.deepEqual(sortImportRows(rows, [], 'source').map((row) => row.source.stableId), ['a', 'b'])
})

test('Last.fm queue filter matches all scalar batch data across search terms', () => {
  const queue = [
    { page: 1, artist: 'Linkin Park', album: 'Hybrid Theory', name: 'Night at the Opera', playCount: 724, importedPlayCount: 0, remainingPlayCount: 724, latest: 30, sourceCount: 14, remaining: true, albumEntities: 1, trackEntities: 0, status: 'failed' as const, error: 'Spotify quota' },
    { page: 2, artist: 'Creed', album: 'Human Clay', playCount: 165, importedPlayCount: 0, remainingPlayCount: 165, latest: 20, sourceCount: 24, remaining: true, albumEntities: 1, trackEntities: 0 },
  ]
  assert.equal(filterImportQueue(queue, 'linkin theory')[0]?.page, 1)
  assert.equal(filterImportQueue(queue, 'night opera')[0]?.page, 1)
  assert.equal(filterImportQueue(queue, 'QUOTA')[0]?.page, 1)
  assert.equal(filterImportQueue(queue, '165')[0]?.page, 2)
  assert.equal(filterImportQueue([{ ...queue[0], artist: 'Ashley Tisdale', album: 'Still into You' }], 'alesti').length, 0)
  assert.equal(filterImportQueue(queue, 'missing').length, 0)
  assert.equal(filterImportQueue(queue, '   '), queue)
  const cache = new WeakMap<ImportQueueItem, string>()
  assert.deepEqual(filterImportQueue(queue, 'night opera', cache), [queue[0]])
  const renamed = { ...queue[0], name: 'New title' }
  assert.deepEqual(filterImportQueue([renamed, queue[1]], 'opera', cache), [])
  assert.deepEqual(filterImportQueue([renamed, queue[1]], 'new quota', cache), [renamed])
  assert.deepEqual(filterImportQueue(queue, 'parkhybrid', cache), [])
  const projected = { ...queue[1], sourceSearch: 'creed humanclay higher myownprison' }
  assert.deepEqual(filterImportQueue([projected], 'CRÉÉD my-own prison'), [projected])
  assert.deepEqual(filterImportQueue([projected], 'clayhigh'), [])
  const greek = { ...queue[1], sourceSearch: 'οσ' }
  for (const spelling of ['ΟΣ', 'ος', 'οσ']) {
    assert.deepEqual(filterImportQueue([greek], spelling), [greek])
  }
  assert.deepEqual(filterImportQueue([projected], 'higher 165'), [projected])
  assert.deepEqual(filterImportQueue([{ ...projected, name: 'Björk' }], 'bjork higher'), [{ ...projected, name: 'Björk' }])
})

test('Last.fm collection ambiguities rank exact selected-album choices by existing coverage', () => {
  const candidates = [
    { uri: 'spotify:track:album-a', artist: 'Artist', inLibrary: false, relation: 'best-match' as const },
    { uri: 'spotify:track:album-b', artist: 'Artist', inLibrary: false, relation: 'best-match' as const },
    { uri: 'spotify:track:near', artist: 'Artist', inLibrary: true, relation: 'same-songs' as const },
  ]
  const match = { selectedUri: null, trackMatches: {}, candidates }
  const albums = [
    { uri: 'spotify:album:a', name: 'Album A', trackUris: ['spotify:track:album-a', ...Array.from({ length: 15 }, (_, index) => `spotify:track:a-${index}`)], trackNames: ['Track A'] },
    { uri: 'spotify:album:b', name: 'Album B', trackUris: ['spotify:track:album-b', ...Array.from({ length: 11 }, (_, index) => `spotify:track:b-${index}`)], trackNames: ['Track B'] },
  ]
  assert.deepEqual(collectionAmbiguousChoices('source', match, albums, albums.map((album) => album.uri), [
    { uri: 'spotify:album:a', matched: 14, uniqueCoverage: 14 },
    { uri: 'spotify:album:b', matched: 9, uniqueCoverage: 9 },
  ]), [
    { uri: 'spotify:track:album-a', track: 'Track A', artist: '', durationSecs: null, album: 'Album A', projectedMatches: 15, totalTracks: 16, recommended: true },
    { uri: 'spotify:track:album-b', track: 'Track B', artist: '', durationSecs: null, album: 'Album B', projectedMatches: 10, totalTracks: 12, recommended: false },
  ])
  assert.equal(collectionAmbiguousChoices('source', { ...match, trackMatches: { source: 'spotify:track:album-a' } }, albums, albums.map((album) => album.uri), []).length, 0)
  assert.equal(collectionAmbiguousChoices('source', match, albums, ['spotify:album:a'], []).length, 0)
  assert.equal(collectionAmbiguousChoices('source', match, albums, albums.map((album) => album.uri), [
    { uri: 'spotify:album:a', matched: 1, uniqueCoverage: 1 },
    { uri: 'spotify:album:b', matched: 1, uniqueCoverage: 1 },
  ]).some((choice) => choice.recommended), false)
  assert.equal(collectionAmbiguousChoices('source', {
    ...match,
    candidates: candidates.map((candidate) => ({ ...candidate, relation: 'same-songs' as const })),
  }, albums, albums.map((album) => album.uri), []).length, 2)
})

test('Last.fm collection album projections preserve match-set order and branch labels', () => {
  const cached = [{ uri: 'spotify:album:a' }, { uri: 'spotify:album:b' }, { uri: 'spotify:album:c' }]
  assert.deepEqual(selectedCollectionAlbumUris(cached, ['spotify:album:c', 'spotify:album:a', 'spotify:album:c']), ['spotify:album:c', 'spotify:album:a'])
  assert.equal(collectionImportBranch(''), 'collection')
  assert.equal(collectionImportBranch('Singles'), 'release')
  assert.equal(collectionAlbumActionLabel(false), 'Add to album matches')
  assert.equal(collectionAlbumActionLabel(true), 'Remove from album matches')
  assert.equal(collectionCoverageStatus({ matched: 2, ambiguous: 1, unresolved: 3 }), '2 matched · 1 ambiguous · 3 unresolved')
})

test('Last.fm collection dialog preserves results after preview Add and on failures', () => {
  const cached = [{ uri: 'spotify:album:a' }, { uri: 'spotify:album:b' }]
  assert.equal(collectionDialogScreen(undefined, cached), 'results')
  assert.equal(collectionDialogScreen('spotify:album:a', cached), 'preview')
  assert.deepEqual(collectionAlbumTrackStatuses(
    ['spotify:track:a', 'spotify:track:b', 'spotify:track:c'],
    [{ uri: 'spotify:track:a', status: 'matched' }, { uri: 'spotify:track:b', status: 'ambiguous' }],
  ), ['matched', 'ambiguous', 'unmatched'])
  assert.equal(collectionPreviewCoverageCopy({ selected: true, matched: 3, uniqueCoverage: 2, marginalMatches: 0, ambiguityChanges: 0 }), '3 matches · 2 unique')
  assert.equal(collectionPreviewCoverageCopy({ selected: false, matched: 0, uniqueCoverage: 0, marginalMatches: 2, ambiguityChanges: -1 }), '+2 marginal matches · -1 ambiguity change')

  const results = [{ uri: 'spotify:album:a' }, { uri: 'spotify:album:b' }]
  const cachedSelected = ['spotify:album:b']
  const selected = () => selectedCollectionAlbumUris(cached, cachedSelected)
  let state = collectionDialogInitialState<{ uri: string }>()
  state = collectionDialogTransition(state, { type: 'set-query', query: 'Artist album' })
  state = collectionDialogTransition(state, { type: 'search-succeeded', results })
  const beforePreview = state
  state = collectionDialogTransition(state, { type: 'preview-started', uri: 'spotify:album:a', resultsScrollTop: 240 })
  state = collectionDialogTransition(state, { type: 'preview-succeeded', uri: 'spotify:album:a' })
  state = collectionDialogTransition(state, { type: 'preview-add-succeeded' })
  assert.equal(state.query, 'Artist album')
  assert.deepEqual(state.results, beforePreview.results)
  assert.equal(state.previewUri, undefined)
  assert.equal(state.resultsScrollTop, 240)

  let firstPreviewState = collectionDialogInitialState<{ uri: string }>()
  firstPreviewState = collectionDialogTransition(firstPreviewState, { type: 'set-query', query: 'Artist album' })
  firstPreviewState = collectionDialogTransition(firstPreviewState, { type: 'search-succeeded', results })
  firstPreviewState = collectionDialogTransition(firstPreviewState, { type: 'preview-started', uri: 'spotify:album:a', resultsScrollTop: 240 })
  firstPreviewState = collectionDialogTransition(firstPreviewState, { type: 'preview-failed' })
  assert.equal(firstPreviewState.query, 'Artist album')
  assert.deepEqual(firstPreviewState.results, results)
  assert.equal(firstPreviewState.previewUri, undefined)
  assert.equal(firstPreviewState.resultsScrollTop, 240)

  assert.deepEqual(collectionDialogTransition(state, { type: 'search-failed' }), state)
  const failedPreview = collectionDialogTransition(
    collectionDialogTransition(state, { type: 'preview-started', uri: 'spotify:album:b', resultsScrollTop: 320 }),
    { type: 'preview-failed' },
  )
  assert.equal(failedPreview.query, state.query)
  assert.deepEqual(failedPreview.results, state.results)
  assert.equal(failedPreview.previewUri, state.previewUri)
  assert.equal(failedPreview.resultsScrollTop, 320)
  assert.deepEqual(selected(), ['spotify:album:b'])
})

test('Last.fm content and history intents remain independent and require one choice', () => {
  const state = reviewState(importRows())
  assert.equal(state.importContent, true)
  assert.equal(state.includeHistoricalPlayCounts, true)
  assert.equal(state.wholeAlbum, false)
  assert.equal(validImportIntent(true, false), true)
  assert.equal(validImportIntent(false, true), true)
  assert.equal(validImportIntent(false, false), false)
})

test('Last.fm per-target fuzzy strategies and stale-free queue advancement are deterministic', () => {
  const countModes: Record<string, 'sum' | 'overwrite' | 'zero'> = { target: 'overwrite' }
  assert.equal(countModes.target, 'overwrite')
  const done = { ...importQueue()[0], remaining: false, status: 'done' as const }
  assert.equal(nextRemainingImportQueue([done, importQueue()[1]], done, 'plays')?.artist, 'Alpha')
  assert.equal(isCurrentImportPageResponse(1, 2), false)
  assert.equal(isCurrentImportPageResponse(2, 2), true)
})

test('Last.fm A-to-B queue selection keeps the newer page when A resolves last', async () => {
  let resolveA!: (page: string) => void
  let resolveB!: (page: string) => void
  const responseA = new Promise<string>((resolve) => { resolveA = resolve })
  const responseB = new Promise<string>((resolve) => { resolveB = resolve })
  const generation = { current: 0 }
  const queue = importQueue()
  const selected: string[] = []
  const applied: string[] = []
  let visible: string | null = 'A'
  let loading = false
  loading = true
  const requestA = loadSelectedImportPage(generation, queue[0], () => responseA, (item) => selected.push(item.artist), (page) => { visible = page; applied.push(page) }, () => { visible = null }, () => { loading = false })
  loading = true
  const requestB = loadSelectedImportPage(generation, queue[1], () => responseB, (item) => selected.push(item.artist), (page) => { visible = page; applied.push(page) }, () => { visible = null }, () => { loading = false })
  assert.equal(visible, null)
  resolveA('A')
  await requestA
  assert.equal(loading, true)
  assert.equal(visible, null)
  resolveB('B')
  await requestB
  assert.equal(loading, false)
  assert.equal(visible, 'B')
  assert.deepEqual(selected, ['Beta', 'Alpha'])
  assert.deepEqual(applied, ['B'])
  assert.equal(visible, 'B')
})

test('Last.fm review mutations report failure without success status or navigation', async () => {
  for (const action of ['skip-album', 'ignore-album', 'ignore-artist']) {
    const mutation = deferred<void>()
    let refreshStarted = false
    const successes: string[] = []
    const errors: string[] = []
    const pending = runCheckedImportMutation(
      () => mutation.promise,
      async () => { refreshStarted = true; return importQueue() },
      () => successes.push(action),
      (error) => errors.push(String(error)),
    )
    mutation.reject(new Error(`${action} rejected`))
    assert.equal(await pending, false)
    assert.equal(refreshStarted, false)
    assert.deepEqual(successes, [])
    assert.deepEqual(errors, [`Error: ${action} rejected`])
  }

  const mutation = deferred<void>()
  const refresh = deferred<ImportQueueItem[]>()
  const completions: ImportQueueItem[][] = []
  const pending = runCheckedImportMutation(() => mutation.promise, () => refresh.promise, (queue) => completions.push(queue), assert.fail)
  mutation.resolve(undefined)
  await Promise.resolve()
  assert.deepEqual(completions, [])
  refresh.resolve(importQueue())
  assert.equal(await pending, true)
  assert.equal(completions.length, 1)

  const generation = { current: 0 }
  const staleRefresh = deferred<ImportQueueItem[]>()
  const staleCompletions: ImportQueueItem[][] = []
  const staleErrors: string[] = []
  const staleMutation = deferred<void>()
  const stalePending = runCheckedImportMutation(
    () => staleMutation.promise,
    async () => {
      const requestGeneration = beginImportRefresh(generation)
      return (await applyCurrentImportRefresh(requestGeneration, generation, staleRefresh.promise, () => {}, true)).value
    },
    (queue) => staleCompletions.push(queue),
    (error) => staleErrors.push(String(error)),
  )
  staleMutation.resolve(undefined)
  await Promise.resolve()
  beginImportRefresh(generation)
  staleRefresh.resolve(importQueue())
  assert.equal(await stalePending, false)
  assert.deepEqual(staleCompletions, [])
  assert.deepEqual(staleErrors, ['Error: Last.fm import refresh was superseded.'])
})

test('Last.fm full and queue-only refreshes share one latest-response generation', async () => {
  const exercise = async (olderLabel: string, newerLabel: string) => {
    const generation = { current: 0 }
    const older = deferred<string>()
    const newer = deferred<string>()
    const applied: string[] = []
    const olderRequest = applyCurrentImportRefresh(beginImportRefresh(generation), generation, older.promise, (value) => applied.push(value))
    const newerRequest = applyCurrentImportRefresh(beginImportRefresh(generation), generation, newer.promise, (value) => applied.push(value))
    newer.resolve(newerLabel)
    assert.deepEqual(await newerRequest, { value: newerLabel, applied: true })
    older.resolve(olderLabel)
    assert.deepEqual(await olderRequest, { value: olderLabel, applied: false })
    assert.deepEqual(applied, [newerLabel])
  }

  await exercise('older full', 'newer queue-only')
  await exercise('older queue-only', 'newer full')
})

test('Last.fm setup and download status reflect connected and active states', () => {
  assert.equal(
    importStatusText(null, null, 'Retune is still loading Last.fm import state.'),
    'Retune is still loading Last.fm import state.',
  )
  assert.equal(importStatusText(null, 'rianjs'), 'Ready to import')
  assert.equal(importStatusText(null, null), 'Connect Last.fm to begin')
  assert.equal(importStatusText('downloading', 'rianjs'), 'Downloading Last.fm plays')
  assert.equal(importStatusText('aggregating', 'rianjs'), 'Preparing Last.fm review')
  assert.equal(showsImportRemaining('downloading'), false)
  assert.equal(showsImportRemaining('aggregating'), false)
  assert.equal(showsImportRemaining('review'), true)
  assert.deepEqual(downloadAction(null, null), { label: 'Start import', disabled: false })
  assert.deepEqual(downloadAction('downloading', null), { label: 'Downloading…', disabled: true })
  assert.deepEqual(downloadAction('downloading', { retryable: true }), { label: 'Retrying automatically…', disabled: true })
  assert.deepEqual(downloadAction('downloading', { retryable: false }), { label: 'Resume download', disabled: false })
  assert.deepEqual(downloadAction('suspended', null), { label: 'Check accounts and resume', disabled: false })
  assert.deepEqual(downloadAction('aggregating', null), { label: 'Preparing review…', disabled: true })
  assert.deepEqual(downloadAction('aggregating', { retryable: false }), { label: 'Resume download', disabled: false })
  assert.deepEqual(importEmptyPageMessage('review', true), { title: 'Matching this review batch…', detail: 'Loading and ranking likely matches.' })
  assert.deepEqual(importEmptyPageMessage('review', false), { title: 'No review page selected', detail: 'Select an album from the queue.' })
  assert.deepEqual(importEmptyPageMessage('done', false), { title: 'Import complete', detail: 'All review batches are complete.' })
})

test('Last.fm download copy uses persisted plays, percentage, and truthful dates', () => {
  const oldest = Math.floor(Date.UTC(2025, 6, 1) / 1000)
  const historyEnd = Math.floor(Date.UTC(2026, 7, 1) / 1000)
  assert.equal(importDownloadPercent(3, 4), 75)
  assert.equal(importDownloadProgressLabel(234341, 245892, 75), '234,341 of 245,892 plays downloaded · 75%')
  assert.equal(importHistoryBreadcrumb(null, null), 'Oldest → newest · starting with the oldest plays')
  assert.equal(importHistoryBreadcrumb(oldest, historyEnd), 'Oldest → newest · reached July 2025 · history ends August 2026')

  const resumed = importDownloadCopy({
    phase: 'downloading',
    processedScrobbles: 234341,
    totalScrobbles: 245892,
    downloadedPages: 3,
    totalPages: 4,
    downloadedThrough: oldest,
    historyTo: historyEnd,
  })
  assert.match(resumed.progress, /plays downloaded · 75%/)
  assert.match(resumed.breadcrumb, /reached July 2025/)
  assert.doesNotMatch(`${resumed.detail} ${resumed.progress} ${resumed.breadcrumb}`, /pages?/i)
})

test('Last.fm download copy handles initial dates, missing dates, aggregation, and resumed status', () => {
  const initial = importDownloadCopy({
    phase: null,
    processedScrobbles: 0,
    totalScrobbles: 0,
    downloadedPages: 0,
    totalPages: null,
    downloadedThrough: null,
    historyTo: null,
  })
  assert.match(initial.detail, /fixed snapshot.*plays/i)
  assert.equal(initial.breadcrumb, 'Oldest → newest · starting with the oldest plays')
  assert.equal(importHistoryBreadcrumb(null, Math.floor(Date.UTC(2026, 7, 1) / 1000)), 'Oldest → newest · starting with the oldest plays · history ends August 2026')

  const aggregating = importDownloadCopy({
    phase: 'aggregating',
    processedScrobbles: 245892,
    totalScrobbles: 245892,
    downloadedPages: 4,
    totalPages: 4,
    downloadedThrough: Math.floor(Date.UTC(2026, 7, 1) / 1000),
    historyTo: Math.floor(Date.UTC(2026, 7, 1) / 1000),
  })
  assert.equal(aggregating.detail, 'All plays are downloaded. Retune is sorting and grouping them before review.')
  for (const phase of ['downloading', 'aggregating', 'review', 'done', 'suspended'] as const) {
    assert.doesNotMatch(importStatusText(phase, 'rianjs'), /pages?/i)
  }
})

test('Last.fm queue virtualization clamps visible ranges with overscan', () => {
  assert.deepEqual(importQueueVisibleRange(23132, 0, 300), {
    start: 0,
    end: 10,
    offsetTop: 0,
    contentHeight: 1318524,
  })
  assert.deepEqual(importQueueVisibleRange(23132, 57 * 1000, 300), {
    start: 996,
    end: 1010,
    offsetTop: 56772,
    contentHeight: 1318524,
  })
  const end = importQueueVisibleRange(23132, Number.MAX_SAFE_INTEGER, 300)
  assert.equal(end.start, 23122)
  assert.equal(end.end, 23132)
  assert.equal(end.offsetTop, 23122 * 57)
  assert.deepEqual(importQueueVisibleRange(0, 0, 300), { start: 0, end: 0, offsetTop: 0, contentHeight: 0 })
})

test('Last.fm track picker starts from the source row and cancel preserves album and row matches', () => {
  const albumUri = 'spotify:album:gladiator'
  const now = { ...importRows()[0], artist: 'The Lyndhurst Orchestra', album: 'Gladiator - Music from the Motion Picture', track: 'Now We Are Free' }
  const albumCandidates = [{ uri: albumUri }, { uri: 'spotify:album:other-release' }]
  const pageMatches = {
    album: albumUri,
    tracks: { now: 'spotify:track:now-we-are-free', honor: 'spotify:track:honor-him' },
  }
  const beforeCancel = structuredClone(pageMatches)

  assert.equal(trackPickerQuery(now), 'track:"Now We Are Free" artist:"The Lyndhurst Orchestra"')
  assert.equal(trackPickerQuery({ ...now, track: 'Last Rose of Summer (intro)/Walking in the Air' }), 'track:"Last Rose of Summer Walking in the Air" artist:"The Lyndhurst Orchestra"')
  assert.deepEqual(pickerCandidates('track', albumCandidates), [])
  assert.equal(pickerSelectedUri('track', 'now', albumUri, pageMatches.tracks), pageMatches.tracks.now)
  assert.deepEqual(pageMatches, beforeCancel)
})

test('Last.fm row confidence uses a standalone track candidate without changing album confidence', () => {
  const albumUri = 'spotify:album:gladiator'
  const rematchedUri = 'spotify:track:rematched'
  const honorUri = 'spotify:track:honor-him'
  const candidates = [
    { uri: albumUri, relation: 'best-match' as const },
    { uri: rematchedUri, relation: null },
  ]

  assert.equal(selectedImportTrackConfidence('now', albumUri, { now: rematchedUri, honor: honorUri }, 'likely', candidates), 'likely')
  assert.equal(selectedImportTrackConfidence('honor', albumUri, { honor: honorUri }, 'likely', candidates), 'likely')
})

test('Spotify search uses 5 rows in All and 10 in filtered tabs', () => {
  const all = createSpotifySearchState('jazz')
  assert.deepEqual(all.visible, { artists: 5, albums: 5, tracks: 5 })
  const filtered = setSpotifySearchTab(all, 'albums')
  assert.deepEqual(filtered.visible, { artists: 5, albums: 10, tracks: 5 })
})

test('pending membership mutations override stale track and album pages', () => {
  const track = 'spotify:track:one'
  const album = 'spotify:album:one'
  assert.equal(spotifyMembership(false, track, { [track]: true }), true)
  assert.equal(spotifyMembership(true, track, { [track]: false }), false)
  assert.equal(spotifyMembership(false, album, { [album]: true }), true)
  assert.equal(spotifyMembership(true, album, { [album]: false }), false)
})

test('Spotify search expands one group, merges cached sibling pages, and labels remaining rows', () => {
  let state = replaceSpotifySearchResults(createSpotifySearchState('jazz'), searchPage())
  const expansion = expandSpotifySearchGroup(state, 'artists')
  assert.equal(expansion.request?.offset, 10)
  state = receiveSpotifySearchPage(expansion.state, 'artists', 10, searchPage({
    artists: { items: [{ id: 'artist-9', name: 'Duplicate', descriptor: '', imageUrl: null }, { id: 'artist-10', name: 'Artist 10', descriptor: '', imageUrl: null }], total: 21, nextOffset: 20 },
    albums: { items: [{ uri: 'spotify:album:9', name: 'Duplicate', artist: 'Artist', year: null, imageUrl: null, albumType: null, trackCount: 1, inLibrary: false }, { uri: 'spotify:album:10', name: 'Album 10', artist: 'Artist', year: null, imageUrl: null, albumType: null, trackCount: 1, inLibrary: false }], total: 21, nextOffset: 20 },
    tracks: { items: [{ uri: 'spotify:track:9', name: 'Duplicate', artist: 'Artist', alb: 'Album', durationSecs: 1, imageUrl: null, albumUri: null, inLibrary: false }, { uri: 'spotify:track:10', name: 'Track 10', artist: 'Artist', alb: 'Album', durationSecs: 1, imageUrl: null, albumUri: null, inLibrary: false }], total: 21, nextOffset: 20 },
  }), expansion.request!.generation)
  assert.equal(state.groups.artists.items.length, 11)
  assert.equal(state.groups.albums.items.length, 11)
  assert.equal(state.groups.tracks.items.length, 11)
  assert.equal(moreSpotifySearchLabel(state, 'artists'), 'View 6 more artists')
  assert.equal(spotifySearchGroupHeader(state, 'artists'), 'Artists · 15 of 21')
  const albumExpansion = expandSpotifySearchGroup(state, 'albums')
  assert.equal(albumExpansion.state.visible.artists, 15)
  assert.equal(albumExpansion.state.visible.albums, 15)
  assert.equal(albumExpansion.request?.offset, 20)
})

test('Spotify search uses the smaller remaining label and exhausts cleanly', () => {
  let state = replaceSpotifySearchResults(createSpotifySearchState('jazz'), searchPage({
    artists: { items: Array.from({ length: 10 }, (_, index) => ({ id: `artist-${index}`, name: `Artist ${index}`, descriptor: '', imageUrl: null })), total: 13, nextOffset: 10 },
  }))
  const expansion = expandSpotifySearchGroup(state, 'artists')
  state = receiveSpotifySearchPage(expansion.state, 'artists', 10, searchPage({
    artists: { items: [{ id: 'artist-10', name: 'Artist 10', descriptor: '', imageUrl: null }, { id: 'artist-11', name: 'Artist 11', descriptor: '', imageUrl: null }, { id: 'artist-12', name: 'Artist 12', descriptor: '', imageUrl: null }], total: 13, nextOffset: null },
  }), expansion.request!.generation)
  assert.equal(state.groups.artists.items.length, 13)
  assert.equal(moreSpotifySearchLabel(state, 'artists'), undefined)
})

test('Spotify search query and filter resets preserve only safe cached pages', () => {
  let state = replaceSpotifySearchResults(createSpotifySearchState('jazz'), searchPage())
  const expansion = expandSpotifySearchGroup(state, 'artists')
  state = receiveSpotifySearchPage(expansion.state, 'artists', 10, searchPage({
    artists: { items: Array.from({ length: 10 }, (_, index) => ({ id: `artist-${index + 10}`, name: `Artist ${index + 10}`, descriptor: '', imageUrl: null })), total: 21, nextOffset: 20 },
  }), expansion.request!.generation)
  const filtered = setSpotifySearchTab(state, 'tracks')
  assert.equal(filtered.groups.artists.items.length, 20)
  assert.deepEqual(filtered.visible, { artists: 5, albums: 5, tracks: 10 })
  const reset = replaceSpotifySearchResults(resetSpotifySearchQuery(filtered, 'rock'), searchPage({ artists: { items: [], total: 0, nextOffset: null } }))
  assert.equal(reset.groups.artists.items.length, 0)
  assert.equal(reset.generation > filtered.generation, true)
})

test('Spotify search failure preserves rows, retry targets the same offset, and stale responses are ignored', () => {
  let state = replaceSpotifySearchResults(createSpotifySearchState('jazz'), searchPage())
  const expansion = expandSpotifySearchGroup(state, 'artists')
  state = failSpotifySearchGroup(expansion.state, 'artists', 'offline', expansion.request!.generation)
  assert.equal(state.groups.artists.items.length, 10)
  assert.equal(state.errors.artists, 'offline')
  assert.equal(state.visible.artists, 5)
  const retry = retrySpotifySearchGroup(state, 'artists')
  assert.equal(retry.request?.offset, 10)
  assert.equal(retry.state.visible.artists, 15)
  const reset = setSpotifySearchTab(retry.state, 'albums')
  assert.equal(reset.loading.size, 0)
  assert.equal(receiveSpotifySearchPage(reset, 'artists', 10, searchPage(), retry.request!.generation).groups.artists.items.length, 10)
  const queryReset = resetSpotifySearchQuery(state, 'rock')
  assert.equal(receiveSpotifySearchPage(queryReset, 'artists', 10, searchPage(), expansion.request!.generation).groups.artists.items.length, 0)
})

test('Spotify search pending pages are not reused after returning to the same query', () => {
  const jazz = replaceSpotifySearchResults(createSpotifySearchState('jazz'), searchPage())
  const pending = expandSpotifySearchGroup(jazz, 'artists').request!
  const rock = resetSpotifySearchQuery(jazz, 'rock')
  const jazzAgain = resetSpotifySearchQuery(rock, 'jazz')

  assert.notEqual(
    spotifySearchPendingPageKey(jazzAgain.query, pending.offset, jazzAgain.generation),
    spotifySearchPendingPageKey(jazz.query, pending.offset, pending.generation),
  )
})

test('pending browse retains only compatible rows and facet candidates', () => {
  const broadQueue: PlaybackTrack[] = [
    { id: 1, uri: 'spotify:track:1', name: 'Welcome', art: 'Artist', alb: 'Broad Album', durationSecs: 180, enabled: true },
    { id: 2, uri: 'file:///music/americana.mp3', name: 'Americana', art: 'Artist', alb: 'Broad Album', durationSecs: 200, enabled: true },
  ]
  const baseSelection = {}
  const resolvedKey = browseRequestKey('music', baseSelection, '', 'library')
  const refreshKey = browseRequestKey('music', baseSelection, '', 'library')
  const pendingKey = browseRequestKey('music', { alb: ['America, The Dream Goes On'] }, '', 'library')

  assert.deepEqual(playbackQueue(browseViewForRequest(broadQueue, resolvedKey, resolvedKey) ?? [], 1).map((track) => track.id), [1, 2])
  assert.deepEqual(browseViewForRequest(broadQueue, resolvedKey, pendingKey) ?? [], [])
  assert.deepEqual(browseViewForRequest(broadQueue, resolvedKey, refreshKey), broadQueue)
  const queryKey = browseRequestKey('music', baseSelection, 'America', 'library')
  assert.deepEqual(browseViewForRequest(broadQueue, resolvedKey, queryKey), broadQueue)

  const view = { facets: { cats: ['Rock'], arts: ['Artist'], albs: ['Album'] } } as BrowseView
  assert.deepEqual(browseFacetValues(view, resolvedKey, browseRequestKey('music', { cat: ['Rock'] }, '', 'library'), 'cat'), ['Rock'])
  assert.deepEqual(browseFacetValues(view, resolvedKey, browseRequestKey('music', { cat: ['Rock'] }, '', 'library'), 'art'), [])
  assert.deepEqual(browseFacetValues(view, resolvedKey, browseRequestKey('podcasts', {}, '', 'library'), 'cat'), [])

  // Category, artist, and album selections are browser-pane selection changes.
  const changedKeys = [
    browseRequestKey('podcasts', baseSelection, '', 'library'),
    browseRequestKey('music', { cat: ['Rock'] }, '', 'library'),
    browseRequestKey('music', { art: ['Artist'] }, '', 'library'),
    pendingKey,
    queryKey,
  ]
  assert.equal(new Set([resolvedKey, ...changedKeys]).size, changedKeys.length + 1)
  assert.equal(browseRequestKey('music', baseSelection, 'ignored by local browse', 'spotify'), resolvedKey)
})

test('facet selection preserves broader columns and clears narrower columns', () => {
  const selection = { cat: ['Soundtrack'], art: ['Howard Shore'], alb: ['The Lord of the Rings'] }

  assert.deepEqual(selectionAfterFacet(selection, 'cat', ['Punk']), { cat: ['Punk'] })
  assert.deepEqual(selectionAfterFacet(selection, 'art', ['Hans Zimmer']), { cat: ['Soundtrack'], art: ['Hans Zimmer'] })
  assert.deepEqual(selectionAfterFacet(selection, 'alb', ['The Hobbit']), { ...selection, alb: ['The Hobbit'] })
})

test('facet selections are remembered independently for each library source', () => {
  let saved = { music: {}, podcasts: {}, audiobooks: {} }
  saved = rememberSelection(saved, 'music', { cat: ['Rock'], art: ['Artist'] })
  saved = rememberSelection(saved, 'podcasts', { cat: ['News'] })

  assert.deepEqual(restoreSelection(saved, 'music'), { cat: ['Rock'], art: ['Artist'] })
  assert.deepEqual(restoreSelection(saved, 'podcasts'), { cat: ['News'] })
  assert.deepEqual(restoreSelection(saved, 'audiobooks'), {})
})

test('navigation preserves the native session without retaining a track array', () => {
  const origin = { kind: 'playlist', id: 'playlist-a' } as const
  const view: BrowseView = {
    facets: { cats: [], arts: [], albs: [] },
    tracks: [],
    albumRating: null,
    albumRatingArtist: null,
    albumRatingAmbiguous: false,
    counts: { tracks: 0, totalSecs: 0, perSource: { music: 0, podcasts: 0, audiobooks: 0 } },
  }
  const transitions: Action[] = [
    { type: 'view', view, key: 'library-view' },
    { type: 'source', source: 'podcasts' },
    { type: 'select', facet: 'cat', values: ['The Hobbit'] },
    { type: 'playlist', id: 'playlist-a' },
    { type: 'spotifyNavigate', entry: { kind: 'artist', id: 'artist-a' } },
    { type: 'playlist' },
  ]
  let state = reducer(initialState, {
    type: 'playerState',
    player: { trackId: 2, uri: 'spotify:track:two', queueIndex: 1, queueLength: 2, elapsed: 0, isPlaying: true, external: false, name: 'Two', art: null, alb: null, durationSecs: 180, shuffle: false },
    origin,
  })

  for (const transition of transitions) {
    state = reducer(state, transition)
    assert.equal(state.playing?.name, 'Two')
    assert.equal(state.playing?.queueIndex, 1)
    assert.equal(state.playing?.queueLength, 2)
    assert.equal('queue' in state.playing!, false)
    assert.deepEqual(state.playing?.origin, origin)
  }
})

test('connection UI stays initializing until the authoritative snapshot arrives', () => {
  assert.equal(initialState.connectionHydrated, false)
  const next = reducer(initialState, {
    type: 'connection',
    connection: { connected: false, needs_reauth: false, playback_authorized: false },
  })
  assert.equal(next.connectionHydrated, true)
})

test('source, pane, and playlist transitions restore and retain the intended selection', () => {
  let state = reducer(initialState, { type: 'select', facet: 'cat', values: ['Rock'] })
  state = reducer(state, { type: 'select', facet: 'art', values: ['Artist'] })
  state = reducer(state, { type: 'select', facet: 'alb', values: ['Album'] })
  state = reducer(state, { type: 'playingOrigin', origin: { kind: 'library', source: 'podcasts' } })
  state = reducer(state, { type: 'select', facet: 'cat', values: ['The Hobbit'] })
  state = reducer(state, { type: 'source', source: 'music' })

  assert.deepEqual(state.sel, { cat: ['Rock'], art: ['Artist'], alb: ['Album'] })
  state = reducer(state, { type: 'browserPanes', browserPanes: { cat: false, art: true, alb: true } })
  assert.deepEqual(state.sel, { art: ['Artist'], alb: ['Album'] })
  assert.deepEqual(state.savedSelections.music, state.sel)

  state = reducer(state, { type: 'playlist', id: 'playlist-a' })
  state = reducer(state, { type: 'playlist' })
  assert.equal(state.selectedPlaylist, undefined)
  assert.deepEqual(state.sel, { art: ['Artist'], alb: ['Album'] })
})

test('library and playlist defaults expose the approved visible column orders', () => {
  assert.deepEqual(visibleColumnOrder(LIBRARY_DEFAULT_COLUMN_ORDER, LIBRARY_DEFAULT_HIDDEN_COLUMNS), ['track', 'name', 'artist', 'album', 'time', 'plays', 'rating', 'genre'])
  assert.deepEqual(visibleColumnOrder(PLAYLIST_DEFAULT_COLUMN_ORDER, PLAYLIST_DEFAULT_HIDDEN_COLUMNS), ['name', 'artist', 'album', 'time', 'rating', 'plays', 'genre'])
  assert.equal(PLAYLIST_DEFAULT_COLUMN_ORDER.at(-1), 'track')
  assert.equal(PLAYLIST_DEFAULT_HIDDEN_COLUMNS.at(-1), 'track')
})

test('playlist layout resolution uses its keyed override instead of Library defaults', () => {
  const customOrder = [...PLAYLIST_DEFAULT_COLUMN_ORDER].reverse()
  const settings: Pick<Settings, 'playlistHiddenColumns' | 'playlistColumnOrders' | 'playlistColumnWidths'> = {
    playlistHiddenColumns: { 'playlist-a': ['genre'] },
    playlistColumnOrders: { 'playlist-a': customOrder },
    playlistColumnWidths: { 'playlist-a': { name: 220 } },
  }

  assert.deepEqual(playlistLayoutFor('playlist-a', settings), {
    hiddenColumns: ['genre'],
    columnOrder: customOrder,
    columnWidths: { name: 220 },
  })
  assert.deepEqual(playlistLayoutFor('playlist-b', settings), {
    hiddenColumns: PLAYLIST_DEFAULT_HIDDEN_COLUMNS,
    columnOrder: PLAYLIST_DEFAULT_COLUMN_ORDER,
    columnWidths: {},
  })
})

test('playlist layout overrides stay keyed and disappear when restored to defaults', () => {
  const customOrder = [...PLAYLIST_DEFAULT_COLUMN_ORDER].reverse()
  const orders = playlistOverride({}, 'playlist-a', customOrder, PLAYLIST_DEFAULT_COLUMN_ORDER)
  assert.deepEqual(orders['playlist-a'], customOrder)
  const otherOrder = [...PLAYLIST_DEFAULT_COLUMN_ORDER].slice(1).concat(PLAYLIST_DEFAULT_COLUMN_ORDER[0])
  const bothOrders = playlistOverride(orders, 'playlist-b', otherOrder, PLAYLIST_DEFAULT_COLUMN_ORDER)
  assert.deepEqual(bothOrders, { 'playlist-a': customOrder, 'playlist-b': otherOrder })
  const restoredOrders = playlistOverride(bothOrders, 'playlist-a', PLAYLIST_DEFAULT_COLUMN_ORDER, PLAYLIST_DEFAULT_COLUMN_ORDER)
  assert.deepEqual(restoredOrders, { 'playlist-b': otherOrder })

  const hidden = playlistOverride({}, 'playlist-a', ['genre'], PLAYLIST_DEFAULT_HIDDEN_COLUMNS)
  const bothHidden = playlistOverride(hidden, 'playlist-b', ['plays'], PLAYLIST_DEFAULT_HIDDEN_COLUMNS)
  assert.deepEqual(bothHidden, { 'playlist-a': ['genre'], 'playlist-b': ['plays'] })
  assert.deepEqual(playlistOverride(bothHidden, 'playlist-a', PLAYLIST_DEFAULT_HIDDEN_COLUMNS, PLAYLIST_DEFAULT_HIDDEN_COLUMNS), { 'playlist-b': ['plays'] })

  const widths = playlistOverride({}, 'playlist-a', { name: 220 }, {})
  const bothWidths = playlistOverride(widths, 'playlist-b', { artist: 180 }, {})
  assert.deepEqual(bothWidths, { 'playlist-a': { name: 220 }, 'playlist-b': { artist: 180 } })
  assert.deepEqual(playlistOverride(bothWidths, 'playlist-a', {}, {}), { 'playlist-b': { artist: 180 } })

  const customized: Pick<Settings, 'playlistHiddenColumns' | 'playlistColumnOrders' | 'playlistColumnWidths'> = {
    playlistHiddenColumns: bothHidden,
    playlistColumnOrders: bothOrders,
    playlistColumnWidths: bothWidths,
  }
  assert.deepEqual(playlistLayoutFor('playlist-a', customized), {
    hiddenColumns: ['genre'],
    columnOrder: customOrder,
    columnWidths: { name: 220 },
  })
  assert.deepEqual(playlistLayoutFor('playlist-b', customized), {
    hiddenColumns: ['plays'],
    columnOrder: otherOrder,
    columnWidths: { artist: 180 },
  })

  const restored: Pick<Settings, 'playlistHiddenColumns' | 'playlistColumnOrders' | 'playlistColumnWidths'> = {
    playlistHiddenColumns: playlistOverride(bothHidden, 'playlist-a', PLAYLIST_DEFAULT_HIDDEN_COLUMNS, PLAYLIST_DEFAULT_HIDDEN_COLUMNS),
    playlistColumnOrders: restoredOrders,
    playlistColumnWidths: playlistOverride(bothWidths, 'playlist-a', {}, {}),
  }
  assert.deepEqual(playlistLayoutFor('playlist-a', restored), {
    hiddenColumns: PLAYLIST_DEFAULT_HIDDEN_COLUMNS,
    columnOrder: PLAYLIST_DEFAULT_COLUMN_ORDER,
    columnWidths: {},
  })
  assert.deepEqual(playlistLayoutFor('playlist-b', restored), {
    hiddenColumns: ['plays'],
    columnOrder: otherOrder,
    columnWidths: { artist: 180 },
  })
})

test('the music catch-all has a user-facing genre label', () => {
  assert.equal(facetLabel('Genre', 'Uncategorized'), 'No Genre')
  assert.equal(facetLabel('Category', 'Uncategorized'), 'Uncategorized')
})

test('zoom maps logical 100% to the readable baseline and clamps limits', () => {
  assert.equal(appliedZoom(1, 1.15), 1.15)
  assert.equal(normalizeZoom(1.15, .7, 1.8), 1.15)
  assert.equal(normalizeZoom(.1, .7, 1.8), .7)
  assert.equal(normalizeZoom(2, .7, 1.8), 1.8)
})

test('menu coordinates stay under the pointer and inside a zoomed viewport', () => {
  assert.deepEqual(menuPosition(500, 300, 150, 200, 1120, 720, 1.2), { left: 500 / 1.2, top: 300 / 1.2 })
  assert.deepEqual(menuPosition(1085, 700, 150, 200, 1120, 720, 1.2), { left: 964 / 1.2, top: 500 / 1.2 })
})

test('playlist drags accept only contiguous selections', () => {
  assert.deepEqual(contiguousRange([4, 2, 3]), { start: 2, length: 3 })
  assert.equal(contiguousRange([2, 4]), undefined)
  assert.equal(contiguousRange([]), undefined)
})

test('columns move before the header under the pointer', () => {
  assert.deepEqual(moveBefore(['name', 'artist', 'track'], 'track', 'name'), ['track', 'name', 'artist'])
  assert.deepEqual(moveBefore(['name', 'artist', 'track'], 'name'), ['artist', 'track', 'name'])
})

test('column and browser resizing preserve usable minimums', () => {
  assert.equal(resizedColumnWidth(34, 100, 90), 28)
  assert.equal(resizedColumnWidth(230, 100, 100, 1.15), 200)
  assert.equal(resizedColumnWidth(230, 100, 111.5, 1.15), 210)
  assert.equal(resizedPaneHeight(200, 100, 600, 420, 1), 420)
  assert.equal(resizedPaneHeight(200, 100, -100, 420, 1), 90)
  assert.equal(resizedPaneHeight(200, 100, 300, 420, 2), 300)
})

test('playlist rows move to the indicated insertion point', () => {
  assert.deepEqual(moveToIndex(['a', 'b', 'c'], 'a', 3), ['b', 'c', 'a'])
  assert.deepEqual(moveToIndex(['a', 'b', 'c'], 'c', 1), ['a', 'c', 'b'])
})

test('playlist pointer drags target the nearest insertion gap', () => {
  assert.equal(insertionIndexAtY([11, 33, 55], 0), 0)
  assert.equal(insertionIndexAtY([11, 33, 55], 22), 1)
  assert.equal(insertionIndexAtY([11, 33, 55], 60), 3)
})

test('artist album pages append without duplicate releases', () => {
  assert.deepEqual(mergeByUri([{ uri: 'a' }], [{ uri: 'a' }, { uri: 'b' }]), [{ uri: 'a' }, { uri: 'b' }])
})

test('review selection drops vanished rows and keeps explicit selection order', () => {
  assert.deepEqual([...reviewSelection(['a', 'b'], ['b']).accepted], ['b'])
  assert.deepEqual([...reviewSelection(['a', 'b'], ['b'], new Set(['b', 'gone', 'a'])).accepted], ['b', 'a'])
  assert.equal(reviewSelection(['a'], ['a'], new Set()).accepted.size, 0)
})

test('same-batch importer refresh preserves draft options while accepting authoritative rows', () => {
  const rows = importRows()
  const current = { ...reviewState(rows), genre: 'Focused edit', rating: 4 }
  const incoming = { ...reviewState(rows), decisions: { a: { status: 'done' as const }, b: { status: 'pending' as const } } }
  const key = { batchId: 7, artist: 'Artist', album: 'Album' }
  const merged = mergeReviewBatchDraft(current, key, incoming, { ...key })
  assert.equal(merged.genre, 'Focused edit')
  assert.equal(merged.rating, 4)
  assert.equal(merged.decisions.a.status, 'done')
  assert.equal(mergeReviewBatchDraft(current, key, incoming, { ...key, batchId: 8 }).genre, '')
})

test('same-batch importer refresh reconciles removed, surviving, and new source rows', () => {
  const [rowA, rowB] = importRows()
  const rowC = { ...rowB, stableId: 'c', track: 'Three' }
  const current = { ...reviewState([rowA, rowB]) }
  const incoming = reviewState([rowB, rowC])
  const key = { batchId: 7, artist: 'Artist', album: 'Album' }
  const merged = mergeReviewBatchDraft(current, key, incoming, key)
  assert.deepEqual(merged.rows.map((row) => row.stableId), ['b', 'c'])
})

test('entity pending state is independent and blocks duplicate submission', () => {
  const pending = new Set<string>()
  assert.equal(beginPendingEntity(pending, 'playlist-a'), true)
  assert.equal(beginPendingEntity(pending, 'playlist-b'), true)
  assert.equal(beginPendingEntity(pending, 'playlist-a'), false)
  pending.delete('playlist-a')
  assert.deepEqual([...pendingEntities(pending)], ['playlist-b'])
})

test('out-of-order ratings apply only the latest intent for each entity', async () => {
  const generations = new Map<string, { current: number }>()
  const first = deferred<number>()
  const second = deferred<number>()
  const applied: number[] = []
  const generation = entityRequestGeneration(generations, 'track:7')
  const requestA = loadCurrentGeneration(generation, () => first.promise, (rating) => applied.push(rating), assert.fail)
  const requestB = loadCurrentGeneration(generation, () => second.promise, (rating) => applied.push(rating), assert.fail)
  second.resolve(5)
  await requestB
  first.resolve(2)
  await requestA
  assert.deepEqual(applied, [5])
})

test('late artist pagination cannot replace the current artist discography', async () => {
  const generation = { current: 0 }
  const artistA = deferred<string[]>()
  const artistB = deferred<string[]>()
  let albums: string[] = []
  const requestA = loadCurrentGeneration(generation, () => artistA.promise, (next) => { albums = next }, assert.fail)
  const requestB = loadCurrentGeneration(generation, () => artistB.promise, (next) => { albums = next }, assert.fail)
  artistB.resolve(['b'])
  await requestB
  artistA.resolve(['a'])
  await requestA
  assert.deepEqual(albums, ['b'])
})

test('track information loads are invalidated by replacement and close', async () => {
  const generation = { current: 0 }
  const trackA = deferred<string>()
  const trackB = deferred<string>()
  const opened: string[] = []
  const requestA = loadCurrentGeneration(generation, () => trackA.promise, (track) => opened.push(track), assert.fail)
  const requestB = loadCurrentGeneration(generation, () => trackB.promise, (track) => opened.push(track), assert.fail)
  trackB.resolve('b')
  await requestB
  trackA.resolve('a')
  await requestA
  assert.deepEqual(opened, ['b'])

  const trackC = deferred<string>()
  const requestC = loadCurrentGeneration(generation, () => trackC.promise, (track) => opened.push(track), assert.fail)
  cancelTrackInfoLoad(generation)
  trackC.resolve('c')
  await requestC
  assert.deepEqual(opened, ['b'])
})

test('artwork retries after a transient native failure', async () => {
  let attempts = 0
  const fetchArtwork = () => {
    attempts += 1
    return attempts === 1 ? Promise.reject(new Error('offline')) : Promise.resolve('artwork://cover')
  }
  assert.equal(await loadArtwork(fetchArtwork), null)
  assert.equal(await loadArtwork(fetchArtwork), 'artwork://cover')
  assert.equal(attempts, 2)
})

test('clearing a track rating reveals its inherited album rating', () => {
  assert.deepEqual(clearedTrackRating(4), { stars: 4, explicit: false })
  assert.equal(clearedTrackRating(null), null)
})

test('ordinary queues skip exclusions but an explicit start still plays one', () => {
  const tracks: PlaybackTrack[] = [
    { id: 1, uri: 'spotify:track:one', name: 'One', art: 'Artist', alb: 'Album', durationSecs: 1, enabled: true },
    { id: 2, uri: 'fixture:track:two', name: 'Two', art: 'Artist', alb: 'Album', durationSecs: 1, enabled: true },
    { id: 3, uri: 'file:///three.mp3', name: 'Three', art: 'Artist', alb: 'Album', durationSecs: 1, enabled: false },
  ]
  assert.deepEqual(playbackQueue(tracks).map((track) => track.id), [1])
  assert.deepEqual(playbackQueue(tracks.map((track) => ({ ...track, enabled: false }))).map((track) => track.id), [])
  assert.deepEqual(playbackQueue(tracks, 3).map((track) => track.id), [1, 3])
})

test('playlist highlights follow the URI when adding a playing track to the library', () => {
  const playing = { trackId: SYNTHETIC_BASE + 15, uri: 'spotify:track:better-days' }
  assert.equal(isCurrentTrack(playing, { id: SYNTHETIC_BASE + 15, uri: 'spotify:track:silent-thanks' }), false)
  assert.equal(isCurrentTrack(playing, { id: SYNTHETIC_BASE + 15, uri: 'spotify:track:better-days' }), true)
  assert.equal(isCurrentTrack(playing, { id: 42, uri: 'spotify:track:better-days' }), true)
  assert.equal(isCurrentTrack(null, { id: 42, uri: 'spotify:track:better-days' }), false)
  assert.equal(isCurrentTrack({ trackId: null, uri: null }, { id: 42, uri: 'spotify:track:better-days' }), false)
})

test('playback origins return to the launching library or playlist', () => {
  assert.deepEqual(playbackOriginAction({ kind: 'library', source: 'podcasts' }), { type: 'playingOrigin', origin: { kind: 'library', source: 'podcasts' } })
  assert.deepEqual(playbackOriginAction({ kind: 'playlist', id: 'road-trip' }), { type: 'playingOrigin', origin: { kind: 'playlist', id: 'road-trip' } })
})

test('returning to a library origin restores launch filters and query without changing playback', () => {
  const origin = { kind: 'library' as const, source: 'music' as const, selection: { cat: ['Rock'], art: ['Artist'], alb: ['Album'] }, query: 'song' }
  const away = { ...initialState, scope: 'spotify' as const, query: 'other', sel: { cat: ['Jazz'] }, selectedPlaylist: 'other' }
  const restored = reducer(away, playbackOriginAction(origin))
  assert.deepEqual(restored.sel, origin.selection)
  assert.deepEqual(restored.savedSelections.music, origin.selection)
  assert.equal(restored.query, 'song')
  assert.equal(restored.queryReset, away.queryReset + 1)
  assert.equal(restored.scope, 'library')
  assert.equal(restored.selectedPlaylist, undefined)
  assert.equal(restored.playing, away.playing)
})

test('Spotify origin keeps search navigation rooted in results', () => {
  const origin = { kind: 'spotify' as const, query: 'Nightwish Nemo', navigation: [{ kind: 'album' as const, uri: 'spotify:album:once' }], search: createSpotifySearchState('Nightwish Nemo') }
  const restored = reducer(initialState, playbackOriginAction(origin))
  assert.equal(restored.scope, 'spotify')
  assert.equal(restored.query, origin.query)
  assert.equal(restored.spotifyNavigation, undefined)
  const direct = reducer(initialState, playbackOriginAction({ ...origin, query: '' }))
  assert.deepEqual(direct.spotifyNavigation, origin.navigation[0])
})

test('playback start and result decisions keep OAuth outside the controller', () => {
  assert.equal(playbackStartAction('spotify:track:one', false), 'connect')
  assert.equal(playbackStartAction('spotify:track:one', true), 'play')
  assert.equal(playbackStartAction('file:///tmp/one.mp3', false), 'play')
  const prompt = { reason: 'missing' as const, message: 'Authorize playback.', targetTrackId: 2, targetTrackUri: 'spotify:track:two' }
  assert.deepEqual(playbackAuthorizationPrompt({ playbackAuthorizationRequired: prompt }), prompt)
  assert.equal(playbackAuthorizationPrompt('started'), null)
  assert.equal(pendingPlaybackTarget(prompt, [{ id: 2, uri: 'spotify:track:two', enabled: true }]), 2)
  assert.equal(pendingPlaybackTarget(prompt, []), null)
  assert.equal(playbackRetryReady(false, false, true), false)
  assert.equal(playbackRetryReady(true, false, true), false)
  assert.equal(playbackRetryReady(true, true, true), true)
  assert.equal(playbackRetryReady(true, false, false), true)
})

test('play outcome UI handling matches the shared Rust wire fixture', () => {
  const fixture = JSON.parse(readFileSync(new URL('../../../crates/retune-app/tests/fixtures/play-outcomes.json', import.meta.url), 'utf8')) as {
    started: PlayOutcome
    playbackAuthorizationRequired: PlayOutcome
  }
  assert.equal(playbackAuthorizationPrompt(fixture.started), null)
  assert.deepEqual(playbackAuthorizationPrompt(fixture.playbackAuthorizationRequired), {
    reason: 'missing',
    message: 'Authorize playback.',
    targetTrackId: 2,
    targetTrackUri: 'spotify:track:two',
  })
})

test('only the latest play intent can populate playback authorization and retry state', async () => {
  const generation = { current: 0 }
  const responseA = deferred<PlayOutcome>()
  const responseB = deferred<PlayOutcome>()
  const tracksA: PlaybackTrack[] = [{ id: SYNTHETIC_BASE, uri: 'spotify:track:a', name: 'A', art: '', alb: '', durationSecs: 1, enabled: true }]
  const tracksB: PlaybackTrack[] = [{ id: SYNTHETIC_BASE, uri: 'spotify:track:b', name: 'B', art: '', alb: '', durationSecs: 1, enabled: true }]
  let pending: { id: number; tracks: readonly PlaybackTrack[]; origin: string } | null = null
  const start = (response: Promise<PlayOutcome>, tracks: readonly PlaybackTrack[], origin: string) => {
    const request = beginRequestGeneration(generation)
    return response.then((outcome) => {
      const authorization = currentPlaybackAuthorization(request, generation, outcome, tracks)
      if (authorization) pending = { id: authorization.id, tracks, origin }
    })
  }

  const requestA = start(responseA.promise, tracksA, 'A')
  const requestB = start(responseB.promise, tracksB, 'B')
  responseB.resolve({ playbackAuthorizationRequired: { reason: 'missing', message: 'Authorize B.', targetTrackId: SYNTHETIC_BASE, targetTrackUri: 'spotify:track:b' } })
  await requestB
  assert.deepEqual(pending, { id: SYNTHETIC_BASE, tracks: tracksB, origin: 'B' })

  responseA.resolve({ playbackAuthorizationRequired: { reason: 'missing', message: 'Authorize A.', targetTrackId: SYNTHETIC_BASE, targetTrackUri: 'spotify:track:a' } })
  await requestA
  assert.deepEqual(pending, { id: SYNTHETIC_BASE, tracks: tracksB, origin: 'B' })
  assert.equal(pendingPlaybackTarget({ reason: 'missing', message: 'Stale native event.', targetTrackId: SYNTHETIC_BASE, targetTrackUri: 'spotify:track:a' }, tracksB), null)
  assert.equal(pendingPlaybackTarget({ reason: 'missing', message: 'Current native event.', targetTrackId: SYNTHETIC_BASE, targetTrackUri: 'spotify:track:b' }, tracksB), SYNTHETIC_BASE)
})

test('library selection notifies only its session and survives a refresh but resets on navigation', () => {
  const state = reducer(initialState, { type: 'query', query: 'song' })
  const selection = state.trackSelection
  const rows = [{ id: 4 }, { id: 8 }, { id: 2 }]
  let changes = 0
  const unsubscribe = selection.subscribe(() => { changes++ })
  selection.single(2)
  const first = selection.getSnapshot()
  selection.single(2)
  assert.equal(changes, 1)
  assert.equal(selection.getSnapshot(), first)
  selection.select(rows, 4, true, false)
  assert.deepEqual([...selection.getSnapshot().ids], [4, 8, 2])
  assert.equal(selection.getSnapshot().anchor, 2)
  selection.select(rows, 8, false, true)
  assert.deepEqual([...selection.getSnapshot().ids], [4, 2])
  assert.deepEqual([...first.ids], [2])
  selection.all(rows)
  assert.equal(selection.getSnapshot().anchor, 8)
  selection.all([rows[0]])
  assert.equal(selection.getSnapshot().anchor, 4)
  assert.equal(reducer(state, { type: 'refresh' }).trackSelection, selection)
  const next = reducer(state, { type: 'query', query: 'songs' })
  unsubscribe()
  selection.reset()
  assert.equal(changes, 5)
  assert.notEqual(next.trackSelection, selection)
  assert.equal(next.trackSelection.getSnapshot().ids.size, 0)
})

test('ordered views replace changed rows and keep stable ties without comparing unchanged rows', () => {
  const rows = [{ id: 1, rank: 2 }, { id: 2, rank: 1 }, { id: 3, rank: 1 }]
  let comparisons = 0
  const order = createOrderedView<typeof rows[number]>((a, b) => {
    comparisons++
    return a.rank - b.rank
  })
  const original = order(rows)
  const edited = { ...rows[1], enabled: false }
  comparisons = 0
  const next = order([rows[0], edited, rows[2]])
  assert.equal(comparisons, 1)
  assert.equal(original[0], rows[1])
  assert.equal(next[0], edited)
  assert.deepEqual(next.map(row => row.id), [2, 3, 1])
  const changed = { ...edited, rank: 3 }
  assert.deepEqual(order([rows[0], changed, rows[2]]), [rows[2], rows[0], changed])
  assert.deepEqual(order([rows[2], rows[1], rows[0]]), [rows[2], rows[1], rows[0]])
  assert.deepEqual(order([]), [])
  assert.deepEqual(order(rows), original)
})

test('row patches only skip scans for the exact snapshots, including sorted positions', () => {
  const order = createOrderedView<{ rank: number; plays: number }>((a, b) => a.rank - b.rank)
  const rows = [{ rank: 2, plays: 0 }, { rank: 1, plays: 0 }]
  const before = order(rows)
  const edit = replaceRow(rows, 0, { rank: 2, plays: 1 })
  const after = order(edit)
  assert.equal(replacementIndex(before, after), 1)
  assert.equal(after[1], edit[0])
  const skipped = replaceRow(edit, 1, { rank: 3, plays: 1 })
  const latest = replaceRow(skipped, 0, { rank: 2, plays: 2 })
  assert.equal(replacementIndex(edit, latest), undefined)
  assert.deepEqual(order(latest), latest)
  const moved = replaceRow(latest, 1, { rank: 1, plays: 2 })
  assert.deepEqual(order(moved), [moved[1], moved[0]])
  assert.throws(() => replaceRow(rows, 2, rows[0]), RangeError)
})

test('stable ordered patches preserve older results and refresh every replacement in a batch', () => {
  const order = createOrderedView<{ rank: number; plays: number }>((a, b) => a.rank - b.rank)
  const first = { rank: 2, plays: 0 }
  const second = { rank: 1, plays: 0 }
  const before = order([first, second])
  const played = { ...first, plays: 1 }
  const single = order([played, second])
  const batch = order([{ ...played, plays: 2 }, { ...second, plays: 1 }])
  assert.deepEqual(before, [second, first])
  assert.deepEqual(single, [second, played])
  assert.deepEqual(batch.map(row => row.plays), [1, 2])
})

test('single-key moves match fresh stable sorts across ties, direction changes and batches', () => {
  for (const direction of [1, -1]) {
    let rows = Array.from({ length: 35 }, (_, id) => ({ id, key: id % 4 }))
    const compare = (a: typeof rows[number], b: typeof rows[number]) => direction * (a.key - b.key)
    const order = createOrderedView(compare)
    const original = order(rows)
    for (let i = 0; i < 100; i++) {
      const index = (i * 17) % rows.length
      rows = rows.map((row, j) => j === index ? { ...row, key: i % 6 - 1 } : row)
      assert.deepEqual(order(rows), [...rows].sort(compare))
    }
    rows = [...rows].reverse()
    assert.deepEqual(order(rows), [...rows].sort(compare))
    assert.deepEqual(order(original), original)
    assert.deepEqual(order([rows[0]]), [rows[0]])
    assert.deepEqual(order([rows[1]]), [rows[1]])
  }
})

test('equal primary keys break ties by disc, track, artist, album and genre', () => {
  const base = { name: 'Song', discNo: 1, trackNo: 1, art: 'A', alb: 'A', cat: 'A' }
  const tracks = [base, { ...base, cat: 'B' }, { ...base, alb: 'B' }, { ...base, art: 'B' },
    { ...base, trackNo: 2 }, { ...base, discNo: 2 }]
  const reversed = [...tracks].reverse()
  assert.deepEqual([...reversed].sort((a, b) => compareTracks(a as never, b as never, 'name', false)), tracks)
  assert.deepEqual([...tracks].sort((a, b) => compareTracks(a as never, b as never, 'name', true)), reversed)
})

test('track and disc sorts keep multi-disc albums in playback order', () => {
  const track = (discNo: number | null, trackNo: number) => ({ discNo, trackNo } as never)
  const tracks = [track(2, 1), track(1, 2), track(null, 1), track(1, 3)]
  const expected = [tracks[2], tracks[1], tracks[3], tracks[0]]
  assert.deepEqual([...tracks].sort((a, b) => compareTracks(a, b, 'track', false)), expected)
  assert.deepEqual([...tracks].sort((a, b) => compareTracks(a, b, 'disc', false)), expected)
  assert.deepEqual([...tracks].sort((a, b) => compareTracks(a, b, 'track', true)), [...expected].reverse())
})

test('playlist sorting is view-only and clearing it restores Spotify order', () => {
  const tracks = [{ name: 'Zulu' }, { name: 'Alpha' }, { name: 'Mike' }] as never
  assert.deepEqual(playlistRows(tracks, 'name', false).map((row) => row.upstreamIndex), [1, 2, 0])
  assert.deepEqual(playlistRows(tracks, null, false).map((row) => row.upstreamIndex), [0, 1, 2])
})

test('playlist rows stay bound to their playlist across delayed, failed, and late loads', async () => {
  type Row = { uri: string }
  let state = loadingPlaylistRows<Row>('playlist-a')
  const load = (playlistId: string, response: Promise<Row[]>) => response.then(
    (rows) => { state = resolvedPlaylistRows(state, playlistId, rows) },
    () => { state = failedPlaylistRows(state, playlistId) },
  )
  const responseA = deferred<Row[]>()
  const requestA = load('playlist-a', responseA.promise)

  state = loadingPlaylistRows('playlist-b')
  const responseB = deferred<Row[]>()
  const requestB = load('playlist-b', responseB.promise)
  assert.deepEqual(currentPlaylistRows(state, 'playlist-b'), [])
  assert.equal(playlistRowsReady(state, 'playlist-b'), false)

  const rowsB = [{ uri: 'spotify:track:b1' }, { uri: 'spotify:track:b2' }]
  responseB.resolve(rowsB)
  await requestB
  assert.deepEqual(currentPlaylistRows(state, 'playlist-b'), rowsB)
  assert.equal(playlistRowsReady(state, 'playlist-b'), true)

  responseA.resolve([{ uri: 'spotify:track:a1' }, { uri: 'spotify:track:a2' }])
  await requestA
  assert.deepEqual(currentPlaylistRows(state, 'playlist-b'), rowsB)
  assert.equal(currentPlaylistRows(state, 'playlist-a').length, 0)

  state = loadingPlaylistRows('playlist-b')
  const failedB = deferred<Row[]>()
  const failedRequest = load('playlist-b', failedB.promise)
  failedB.reject(new Error('offline'))
  await failedRequest
  assert.deepEqual(currentPlaylistRows(state, 'playlist-b'), [])
  assert.equal(playlistRowsReady(state, 'playlist-b'), false)
})

test('dialog tabs wrap in both directions', () => {
  assert.equal(dialogTabTarget(2, 3, false), 0)
  assert.equal(dialogTabTarget(0, 3, true), 2)
  assert.equal(dialogTabTarget(1, 3, false), null)
})

test('overlay edits separate Library tracks from unique missing playlist tracks', () => {
  assert.deepEqual(overlayEditTargets([
    { id: 7, uri: 'spotify:track:in' },
    { id: null, uri: 'spotify:track:out' },
    { id: null, uri: 'spotify:track:out' },
  ]), { ids: [7], missingUris: ['spotify:track:out'] })
})

test('release dates sort chronologically with the standard tie-breakers and missing dates last', () => {
  const track = (releaseDate: string | null, trackNo: number) => ({ releaseDate, trackNo } as never)
  const tracks = [track(null, 1), track('2024-01-01', 2), track('2024-01-01', 1), track('2020', 1)]
  assert.deepEqual([...tracks].sort((a, b) => compareTracks(a, b, 'releaseDate', false)), [tracks[3], tracks[2], tracks[1], tracks[0]])
  assert.deepEqual([...tracks].sort((a, b) => compareTracks(a, b, 'releaseDate', true)), [tracks[1], tracks[2], tracks[3], tracks[0]])
})


test('ignoring leading The sorts music labels without changing names or playlist order', () => {
  const names = ['The Beatles', 'ABBA', 'Thelonious Monk', 'the Cure', 'Queen']
  assert.deepEqual([...names].sort((a, b) => compareMusicText(a, b, true)), ['ABBA', 'The Beatles', 'the Cure', 'Queen', 'Thelonious Monk'])
  assert.deepEqual([...names].sort((a, b) => compareMusicText(a, b, false)), ['ABBA', 'Queen', 'The Beatles', 'the Cure', 'Thelonious Monk'])
  assert.ok(compareMusicText('The', 'Them', true) < 0)
  assert.ok(compareMusicText('Breathe the Air', 'Cure', true) < 0)
  const tracks = names.map((name, index) => ({ name, art: name, alb: name, cat: 'Rock', discNo: 1, trackNo: 1, durationSecs: 180, rating: null, playCount: 0, kind: null, bitrateKbps: null, lastPlayedAt: null, addedAt: null, releaseDate: null, index }))
  for (const column of ['name', 'artist', 'album'] as const) {
    assert.deepEqual([...tracks].sort((a, b) => compareTracks(a, b, column, false, true)).map(track => track.index), [1, 0, 3, 4, 2])
    assert.deepEqual([...tracks].sort((a, b) => compareTracks(a, b, column, true, true)).map(track => track.index), [2, 4, 3, 0, 1])
  }
  assert.deepEqual(playlistRows(tracks, null, false, true).map(row => row.upstreamIndex), [0, 1, 2, 3, 4])
  assert.deepEqual([...tracks].sort((a, b) => compareBrowseTracks(a, b, {})).map(track => track.index), [1, 0, 3, 4, 2])
  assert.deepEqual([...tracks].sort((a, b) => compareBrowseTracks(a, b, { art: ['Queen', 'The Beatles'] })).filter(track => ['Queen', 'The Beatles'].includes(track.art)).map(track => track.index), [4, 0])
})

test('large range snapshots retain display order across reorders and sparse exceptions', () => {
  const selection = reducer(initialState, { type: 'query', query: 'test' }).trackSelection
  for (const stride of [1, 100_000_000]) {
    const rows = Array.from({ length: 500 }, (_, i) => ({ id: i * stride }))
    selection.single(rows[480].id)
    selection.select(rows, rows[10].id, true, false)
    const range = selection.getSnapshot()
    const expected = rows.slice(10, 481).map(row => row.id)
    assert.equal(range.ids.size, expected.length)
    const sorted = rows.toReversed()
    for (const i of [40, 11, 40, 0, 0]) selection.select(sorted, rows[i].id, false, true)
    const next = selection.getSnapshot()
    assert.equal(next.ids.has(rows[11].id), false)
    assert.equal(next.ids.size, expected.length - 1)
    assert.deepEqual([...next.ids], [...expected.filter(id => id !== rows[40].id && id !== rows[11].id), rows[40].id])
    assert.deepEqual([...range.ids], expected)
    selection.select(sorted, rows[2].id, true, false)
    assert.deepEqual([...selection.getSnapshot().ids], [2 * stride, stride, 0])
  }
})

test('refresh corrections cannot replace a newer gesture or expand large ranges for transport', () => {
  const selection = reducer(initialState, { type: 'query', query: 'refresh' }).trackSelection
  const rows = Array.from({ length: 500 }, (_, id) => ({ id }))
  selection.single(0)
  const stale = selection.refresh()!
  assert.deepEqual(stale.request, { ids: [0], anchor: 0 })
  selection.single(1)
  stale.apply(rows, { ids: [], anchor: null })
  assert.equal(selection.getSnapshot().anchor, 1)
  selection.refresh()!.apply([], { ids: [], anchor: null })
  assert.equal(selection.getSnapshot().ids.size, 0)
  selection.all(rows)
  const large = selection.refresh()!
  assert.equal(large.request, undefined)
  large.apply(rows.slice(1))
  assert.equal(selection.getSnapshot().ids.size, 499)
  assert.equal(selection.getSnapshot().anchor, undefined)
})

test('descending ties keep missing track numbers last and preserve equivalent source rows', () => {
  const base = { name: 'Same', discNo: null, trackNo: null, art: 'A', alb: 'A', cat: 'A' }
  const tracks = [base, { ...base, discNo: 1, trackNo: 1 }, { ...base, trackNo: 1 }, { ...base, trackNo: 2 }]
  for (const column of ['artist', 'name', 'track', 'disc'] as const) {
    assert.deepEqual(tracks.slice().sort((a, b) => compareTracks(a as never, b as never, column, true)),
      [tracks[3], tracks[1], tracks[2], tracks[0]])
  }
})

test('preparing canonical source order skips comparisons within already ordered merges', () => {
  const rows = Array.from({ length: 65536 }, (_, id) => id)
  let comparisons = 0
  const work = prepareOrder(rows, (a, b) => { comparisons++; return a - b })
  let result = work.next()
  while (!result.done) result = work.next()
  assert.equal(comparisons, rows.length - 1)
  assert.ok(result.value instanceof Uint16Array)
  assert.deepEqual(Array.from(result.value), rows)
})

test('idle permutations become visible only after a complete stable sort of the same snapshot', () => {
  const labels = ['Å', 'Å', 'A', 'The B', 'B', 'ß', '東京']
  const rows = Array.from({ length: 4103 }, (_, id) => ({
    id, name: labels[id % 7], art: labels[id % 5], alb: labels[id % 3], cat: 'Rock',
    discNo: null, trackNo: id % 4 || null,
  })) as BrowseView['tracks']
  const cache = createOrderCache()
  const columns = ['name', 'artist', 'album'] as const
  const work = prepareTrackOrders(rows, [...columns], true, cache)
  assert.equal(work.next().done, false)
  assert.equal(cache.has(rows, '["name",false,true]'), false)
  for (const column of columns) {
    const rule = JSON.stringify([column, false, true])
    while (!cache.has(rows, rule)) {
      if (work.next().done) break
    }
    assert.equal(cache.has(rows, rule), true)
    const sorted = createTrackOrder(column, false, true, cache)(rows)
    const expected = rows.slice().sort((a, b) => compareTracks(a, b, column, false, true))
    assert.deepEqual(sorted.map(row => row.id), expected.map(row => row.id))
    assert.equal(cache.has(rows.slice(), rule), false)
    assert.equal(cache.has(rows, JSON.stringify([column, false, false])), false)
  }
  assert.equal(prepareTrackOrders(rows, [...columns], true, cache).next().done, true)
})

test('large title sorts match locale order and preserve stable ties through a single edit', () => {
  const names = ['Å', 'Å', 'A', 'a', 'The B', 'B', 'the  B', 'Æ', 'Z', 'İ', 'ss', 'ß', '東京', '🤘', 'É', 'É', '名', '名a', 'Z'.repeat(40)]
  const rows = Array.from({ length: 2053 }, (_, id) => ({
    name: names[(id * 13) % names.length], id, discNo: null, trackNo: id % 3 || null,
    art: 'Artist', alb: 'Album', cat: 'Cat',
  })) as BrowseView['tracks']
  for (const desc of [false, true]) for (const ignore of [true, false]) {
    const sort = createTrackOrder('name', desc, ignore)
    const expected = (rows: BrowseView['tracks']) => rows.slice().sort((a, b) => compareTracks(a, b, 'name', desc, ignore)).map(row => row.id)
    const before = sort(rows)
    const edited = replaceRow(rows, 409, { ...rows[409], name: 'The C' })
    assert.deepEqual(sort(edited).map(row => row.id), expected(edited))
    assert.deepEqual(before.map(row => row.id), expected(rows))
  }
})

test('large playlist title sorts preserve the upstream position of every duplicate occurrence', () => {
  const shared = { name: 'The Same', art: 'Artist', alb: 'Album', cat: 'Genre', discNo: 1, trackNo: null }
  const tracks = Array.from({ length: 2071 }, (_, i) => i % 4 ? { ...shared, name: 'Track ' + (i * 17 % 89) } : shared) as BrowseView['tracks']
  const expected = tracks.map((_, i) => i).sort((a, b) => compareTracks(tracks[a], tracks[b], 'name', true, true))
  const result = playlistRows(tracks, 'name', true, true)
  assert.deepEqual(result.map(row => row.upstreamIndex), expected)
  assert.ok(result.every(row => row.track === tracks[row.upstreamIndex]))
})

test('ranked numeric sorts match the reference for missing values and collator-equivalent artists', () => {
  const artists = ['The Beatles', 'Björk', 'BJORK', 'Björk', 'А', 'A', 'Å', 'The Cure']
  const rows = Array.from({ length: 4207 }, (_, id) => ({
    id, art: artists[(id * 19) % artists.length], alb: 'Album ' + (id % 23), cat: 'Genre ' + (id % 3),
    rating: id % 3 ? { stars: id % 5 + 1, explicit: true } : null, playCount: id * 37 % 85,
    discNo: id % 3 || null, trackNo: id % 7 || null, durationSecs: id * 31 % 500,
    bitrateKbps: id % 3 ? 320 : null,
  })) as BrowseView['tracks']
  for (const column of ['rating', 'plays', 'track', 'disc', 'time', 'bitrate'] as const) {
    for (const desc of [false, true]) {
      const expected = rows.slice().sort((a, b) => compareTracks(a, b, column, desc, true))
      const result = createTrackOrder(column, desc, true)(rows)
      assert.deepEqual(result.map(row => row.id), expected.map(row => row.id))
    }
  }
})

test('sort confirmation preserves the live projection while real pane updates still reconcile', () => {
  const first = reducer(initialState, { type: 'hydrateSettings', settings: initialState.settings })
  assert.equal(first.settingsHydrated, true)
  const selected = reducer(first, { type: 'select', facet: 'art', values: ['Artist'] })
  const sorted = reducer(selected, { type: 'settings', settings: { sortColumn: 'name', sortDesc: true } })
  const settings = structuredClone(sorted.settings)
  assert.equal(reducer(sorted, { type: 'hydrateSettings', settings }), sorted)
  settings.browserPanes.art = false
  const hidden = reducer(sorted, { type: 'hydrateSettings', settings })
  assert.equal(hidden.sel.art, undefined)
  const origin = reducer(hidden, { type: 'select', facet: 'art', values: ['Artist'] })
  assert.equal(reducer(origin, { type: 'hydrateSettings', settings }).sel.art, undefined)
})
