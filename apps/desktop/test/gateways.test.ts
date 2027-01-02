import { commandError, hasCode, messageText, QUEUE_EXPIRED, queueExpired, type UserMessage } from '../src/messages.ts'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'vitest'
import { createAppGateway } from '../src/appGateway.ts'
import { createLibraryData, projectTracks } from '../src/libraryData.ts'
import { createLibraryGateway } from '../src/libraryGateway.ts'
import { createDraftWrites, createLastFmGateway } from '../src/lastfmGateway.ts'
import { createPlaybackGateway } from '../src/playbackGateway.ts'
import { createSpotifyGateway } from '../src/spotifyGateway.ts'
import { createMainEventSubscription, dispatchMainEvent, subscribeInvalidationThenSnapshot, subscribeThenSnapshot, subscriptionsThenSnapshot, type Invoker, type MainEvent } from '../src/ipc.ts'
import { replacementIndex } from '../src/rowPatch.ts'
import type { ColumnKey, SettingsPatch } from '../src/types.ts'

test('subscribe-then-snapshot keeps an event that arrives during hydration', async () => {
  let emit!: (value: string) => void
  let resolveSnapshot!: (value: string) => void
  const installed: string[] = []
  const subscription = subscribeThenSnapshot(
    async (handler) => { emit = handler; return () => {} },
    () => new Promise<string>((resolve) => { resolveSnapshot = resolve }),
    (value) => installed.push(value),
    () => true,
  )
  await Promise.resolve()
  emit('new')
  resolveSnapshot('stale')
  await subscription
  assert.deepEqual(installed, ['new'])
})

test('subscribe-then-snapshot unregisters after an early unmount', async () => {
  let resolveSubscription!: (unlisten: () => void) => void
  let unlistened = false
  let active = true
  const subscription = subscribeThenSnapshot(
    () => new Promise((resolve) => { resolveSubscription = resolve }),
    async () => 'snapshot',
    () => assert.fail('an inactive subscription must not install a snapshot'),
    () => active,
  )
  active = false
  resolveSubscription(() => { unlistened = true })
  const unlisten = await subscription
  unlisten()
  assert.equal(unlistened, true)
})

test('subscribe-then-snapshot unregisters when hydration fails', async () => {
  let unlistened = false
  await assert.rejects(subscribeThenSnapshot(
    async () => () => { unlistened = true },
    async () => { throw new Error('Snapshot failed') },
    () => assert.fail('failed hydration must not install a snapshot'),
    () => true,
  ), /Snapshot failed/)
  assert.equal(unlistened, true)
})

test('invalidation snapshot ignores stale hydration after an event', async () => {
  let invalidate!: () => void
  const resolvers: Array<(value: string) => void> = []
  const installed: string[] = []
  const subscription = subscribeInvalidationThenSnapshot(
    async (handler) => { invalidate = handler; return () => {} },
    () => new Promise<string>((resolve) => resolvers.push(resolve)),
    (value) => installed.push(value),
    () => true,
  )
  await Promise.resolve()
  invalidate()
  resolvers[0]('stale')
  resolvers[1]('current')
  await subscription
  await Promise.resolve()
  assert.deepEqual(installed, ['current'])
})

test('invalidation arriving while registration resolves still installs the initial snapshot', async () => {
  let invalidate!: () => void
  let resolveSubscription!: (unlisten: () => void) => void
  const resolvers: Array<(value: string) => void> = []
  const installed: string[] = []
  const subscription = subscribeInvalidationThenSnapshot(
    (handler) => {
      invalidate = handler
      return new Promise((resolve) => { resolveSubscription = resolve })
    },
    () => new Promise<string>((resolve) => resolvers.push(resolve)),
    (value) => installed.push(value),
    () => true,
  )
  invalidate()
  resolveSubscription(() => {})
  await Promise.resolve()
  resolvers[1]('current')
  resolvers[0]('stale')
  await subscription
  assert.deepEqual(installed, ['current'])
})

test('invalidation snapshot reports event failures and ignores them after cleanup', async () => {
  let invalidate!: () => void
  const resolvers: Array<(value: string) => void> = []
  const rejecters: Array<(reason: unknown) => void> = []
  let unlistened = false
  const errors: unknown[] = []
  const subscription = subscribeInvalidationThenSnapshot(
    async (handler) => { invalidate = handler; return () => { unlistened = true } },
    () => new Promise<string>((resolve, reject) => { resolvers.push(resolve); rejecters.push(reject) }),
    () => assert.fail('failed snapshot must not install'),
    () => true,
    (error) => errors.push(error),
  )
  await Promise.resolve()
  invalidate()
  rejecters[1](new Error('event failed'))
  await Promise.resolve()
  await Promise.resolve()
  assert.equal(errors.length, 1)
  resolvers[0]('initial')
  const stop = await subscription
  stop()
  assert.equal(unlistened, true)
  invalidate()
  await Promise.resolve()
  assert.equal(errors.length, 1)
  assert.equal(rejecters.length, 2)
})

test('invalidation snapshot unregisters when initial hydration fails', async () => {
  let unlistened = false
  await assert.rejects(subscribeInvalidationThenSnapshot(
    async () => () => { unlistened = true },
    async () => { throw new Error('initial snapshot failed') },
    () => assert.fail('failed hydration must not install'),
    () => true,
  ), /initial snapshot failed/)
  assert.equal(unlistened, true)
})

test('main event dispatch is exhaustive over the tagged contract', () => {
  const received: string[] = []
  const handlers = {
    spotifyChanged: () => received.push('spotifyChanged'),
    spotifyPlayRequested: () => received.push('spotifyPlayRequested'),
    playerState: () => received.push('playerState'),
    playbackAuthorizationRequired: () => received.push('playbackAuthorizationRequired'),
    operationError: (payload: UserMessage) => received.push(payload.code),
    spotifySyncError: () => received.push('spotifySyncError'),
    operationRecovered: () => received.push('operationRecovered'),
    localImportComplete: () => received.push('localImportComplete'),
    startupNotice: (payload: UserMessage) => received.push(messageText(payload)),
  }
  dispatchMainEvent({ type: 'operationError', payload: { code: 'spotify-sync-failed', message: 'error' } }, handlers)
  dispatchMainEvent({ type: 'spotifyChanged', payload: { sessionRevision: 1, update: { kind: 'artist', id: 'a', following: true } } }, handlers)
  dispatchMainEvent({ type: 'spotifySyncError' }, handlers)
  dispatchMainEvent({ type: 'operationRecovered' }, handlers)
  dispatchMainEvent({ type: 'startupNotice', payload: { code: 'other', message: 'notice' } }, handlers)
  assert.deepEqual(received, ['spotify-sync-failed', 'spotifyChanged', 'spotifySyncError', 'operationRecovered', 'notice'])
})

test('main progress visibility follows the current subscription and stops on teardown', async () => {
  const calls: unknown[] = []
  let notify: (() => void) | undefined
  let visible = false
  const invoke: Invoker = async <T>(command: string, args?: Record<string, unknown>) => {
    if (command === 'set_main_progress_visible') calls.push(args)
    return 7 as T
  }
  const subscribe = createMainEventSubscription(invoke, onmessage => ({ onmessage }), {
    current: () => visible,
    subscribe: listener => { notify = listener; return () => { notify = undefined } },
  })
  const stop = subscribe(() => {}, assert.fail)
  await new Promise(resolve => setTimeout(resolve, 0))
  visible = true
  notify?.()
  await new Promise(resolve => setTimeout(resolve, 0))
  stop()
  assert.equal(notify, undefined)
  assert.deepEqual(calls, [{ generation: 7, visible: false }, { generation: 7, visible: true }])
})

test('main event registration serializes StrictMode cleanup before replacement', async () => {
  const calls: string[] = []
  let generation = 0
  let finishFirst!: (generation: number) => void
  let markFirstStarted!: () => void
  const firstStarted = new Promise<void>((resolve) => { markFirstStarted = resolve })
  const invoke: Invoker = async <T>(command: string, args?: Record<string, unknown>) => {
    calls.push(command === 'unsubscribe_main_events' ? `${command}:${args?.generation}` : command)
    if (command !== 'subscribe_main_events') return undefined as T
    generation++
    if (generation === 1) {
      markFirstStarted()
      return new Promise<number>((resolve) => { finishFirst = resolve }) as Promise<T>
    }
    return generation as T
  }
  const subscribe = createMainEventSubscription(invoke, (onmessage) => ({ onmessage }))
  const stopFirst = subscribe((_event: MainEvent) => {}, assert.fail)
  await firstStarted
  stopFirst()
  subscribe((_event: MainEvent) => {}, assert.fail)
  assert.deepEqual(calls, ['subscribe_main_events'])
  finishFirst(1)
  await new Promise((resolve) => setTimeout(resolve, 0))

  assert.deepEqual(calls, [
    'subscribe_main_events',
    'unsubscribe_main_events:1',
    'subscribe_main_events',
  ])
})

test('main event channel can dispatch through the latest render handler without resubscribing', async () => {
  let channel!: { onmessage: (event: MainEvent) => void }
  let current = (_event: MainEvent) => assert.fail('stale handler ran')
  const subscribe = createMainEventSubscription(
    async <T>() => 1 as T,
    (onmessage) => (channel = { onmessage }),
  )
  subscribe((event) => current(event), assert.fail)
  await Promise.resolve()
  let received = ''
  current = (event) => { received = event.type }

  channel.onmessage({ type: 'startupNotice', payload: { code: 'other', message: 'ready' } })

  assert.equal(received, 'startupNotice')
})

test('all importer listeners are installed before hydration starts', async () => {
  let resolveState!: (stop: () => void) => void
  let resolveCompletion!: (stop: () => void) => void
  let resolveHydration!: () => void
  let hydrationStarted = false
  let completionSeen = false
  const onCompletion = () => { completionSeen = true }
  const installed = subscriptionsThenSnapshot(
    [
      new Promise((resolve) => { resolveState = resolve }),
      new Promise((resolve) => { resolveCompletion = resolve }),
    ],
    () => new Promise<void>((resolve) => {
      hydrationStarted = true
      resolveHydration = resolve
    }),
    () => true,
  )
  resolveState(() => {})
  await Promise.resolve()
  assert.equal(hydrationStarted, false)
  resolveCompletion(() => {})
  await Promise.resolve()
  await Promise.resolve()
  assert.equal(hydrationStarted, true)
  onCompletion()
  assert.equal(completionSeen, true)
  resolveHydration()
  await installed
})

test('partial listener registration cleans up every listener that succeeded', async () => {
  let firstStop = false
  const installed = subscriptionsThenSnapshot(
    [
      Promise.resolve(() => { firstStop = true }),
      Promise.reject(new Error('registration failed')),
    ],
    async () => assert.fail('hydration must not start after registration failure'),
    () => true,
  )
  await assert.rejects(installed, /registration failed/)
  assert.equal(firstStop, true)
})

test('listener registration cleans up when hydration fails', async () => {
  let stopped = false
  await assert.rejects(subscriptionsThenSnapshot(
    [Promise.resolve(() => { stopped = true })],
    async () => { throw new Error('hydration failed') },
    () => true,
  ), /hydration failed/)
  assert.equal(stopped, true)
})

test('Last.fm pages and prepared receipts share listings while preserving row choices', async () => {
  const batch = { batchId: 7, artist: 'Artist', album: 'Album' }
  const page = { rows: [
    { matchResult: { candidates: [{ uri: 'spotify:album:a' }], selectedUri: 'spotify:album:a' } },
    { matchResult: { candidates: [], selectedUri: null }, candidatesFrom: 0 },
  ] }
  const gateway = createLastFmGateway(async <T>(command: string) =>
    (command === 'lastfm_import_apply' ? { step: 'advance', prepared: page } : page) as T)
  const receipt = await gateway.apply(batch, [], false, false, { scope: 'batch', importContent: true, includeHistoricalPlayCounts: false, wholeAlbum: true, genre: '', rating: 0 })
  for (const result of [await gateway.page(batch), await gateway.selectMatch(7, 'row', 'uri'), receipt.prepared]) {
    assert.ok(result)
    assert.equal(result.rows[1].matchResult?.candidates, result.rows[0].matchResult?.candidates)
    assert.equal(result.rows[1].matchResult?.selectedUri, null)
  }
  assert.equal(page.rows[1].matchResult.candidates.length, 0)
  page.rows[1].candidatesFrom = 1
  await assert.rejects(gateway.page(batch), /Invalid Last.fm candidate reference/)
})

test('Last.fm gateway preserves every command name and camel-case argument', async () => {
  const calls: Array<[string, Record<string, unknown> | undefined]> = []
  const invoke: Invoker = async <T>(command: string, args?: Record<string, unknown>) => {
    calls.push([command, args])
    return undefined as T
  }
  const lastfm = createLastFmGateway(invoke)
  const batch = { batchId: 7, artist: 'Artist', album: 'Album' }
  const options = { scope: 'batch', importContent: true, includeHistoricalPlayCounts: false, wholeAlbum: true, genre: 'Rock', rating: 4 }

  await lastfm.state()
  await lastfm.queue(100, 25)
  await lastfm.page(batch)
  await lastfm.preparePage(batch)
  await lastfm.combineBatches([7, 8])
  await lastfm.renameBatch(batch, 'Renamed batch')
  await lastfm.review({ ...batch, action: 'skip-album' })
  await lastfm.saveOptions(batch, options)
  await lastfm.apply(batch, ['source-a'], true, false, options)
  await lastfm.retryApply(7)
  await lastfm.countMode('spotify:track:one', 'overwrite')
  await lastfm.activateCollection(batch)
  await lastfm.collectionSearchAlbums(7, 'Artist', 'needle')
  await lastfm.collectionPreviewAlbum(7, 'Artist', 'spotify:album:one')
  await lastfm.collectionAddAlbum(7, 'Artist', 'spotify:album:one')
  await lastfm.collectionRemoveAlbum(7, 'Artist', 'spotify:album:one')
  await lastfm.collectionSetAlbumImport(7, 'Artist', 'spotify:album:one', true)
  await lastfm.changeTrack(7, 'source-a', 'track query')
  await lastfm.changeAlbum(7, 'source-a', 'album query')
  await lastfm.selectMatch(7, 'source-a', 'spotify:track:one')
  await lastfm.selectMatches(7, [{ id: 'source-a', uri: 'spotify:track:one' }])
  const defaults = { importContent: true, includeHistoricalPlayCounts: true, wholeAlbum: false }
  await lastfm.start(defaults)
  await lastfm.acceptAll()
  await lastfm.prepareAcceptAll()
  await lastfm.setSearchTerms(false)
  await lastfm.accountState()
  await lastfm.connectAccount()
  await lastfm.finishAccount()
  await lastfm.disconnectAccount()
  await lastfm.syncPlays()
  await lastfm.syncStatus()

  assert.deepEqual(calls, [
    ['lastfm_import_state', undefined],
    ['lastfm_import_queue', { cursor: 100, limit: 25 }],
    ['lastfm_import_page', batch],
    ['lastfm_import_page', { ...batch, prepareOnly: true }],
    ['lastfm_import_combine_batches', { batchIds: [7, 8] }],
    ['lastfm_import_rename_batch', { ...batch, name: 'Renamed batch' }],
    ['lastfm_import_review', { ...batch, action: 'skip-album' }],
    ['lastfm_import_options', { ...batch, options }],
    ['lastfm_import_apply', { ...batch, selectedIds: ['source-a'], archiveBatch: true, archiveRemainder: false, options }],
    ['lastfm_import_retry_apply', { batchId: 7 }],
    ['lastfm_import_count_mode', { targetUri: 'spotify:track:one', mode: 'overwrite' }],
    ['lastfm_import_activate_collection', batch],
    ['lastfm_import_collection_search_albums', { batchId: 7, artist: 'Artist', query: 'needle' }],
    ['lastfm_import_collection_preview_album', { batchId: 7, artist: 'Artist', uri: 'spotify:album:one' }],
    ['lastfm_import_collection_add_album', { batchId: 7, artist: 'Artist', uri: 'spotify:album:one' }],
    ['lastfm_import_collection_remove_album', { batchId: 7, artist: 'Artist', uri: 'spotify:album:one' }],
    ['lastfm_import_collection_set_album_import', { batchId: 7, artist: 'Artist', uri: 'spotify:album:one', enabled: true }],
    ['lastfm_import_change_track', { batchId: 7, id: 'source-a', query: 'track query' }],
    ['lastfm_import_change_album', { batchId: 7, id: 'source-a', query: 'album query' }],
    ['lastfm_import_select_match', { batchId: 7, id: 'source-a', uri: 'spotify:track:one' }],
    ['lastfm_import_select_matches', { batchId: 7, selections: [{ id: 'source-a', uri: 'spotify:track:one' }] }],
    ['start_lastfm_import', { defaults }],
    ['lastfm_import_accept_all', undefined],
    ['lastfm_import_prepare_accept_all', undefined],
    ['lastfm_import_search_terms', { show: false }],
    ['lastfm_state', undefined],
    ['connect_lastfm', undefined],
    ['finish_lastfm', undefined],
    ['disconnect_lastfm', undefined],
    ['sync_lastfm_plays', undefined],
    ['lastfm_sync_status', undefined],
  ])
})

test('app gateway preserves shell command names and argument shapes', async () => {
  const calls: Array<[string, Record<string, unknown> | undefined]> = []
  const invoke: Invoker = async <T>(command: string, args?: Record<string, unknown>) => {
    calls.push([command, args])
    return undefined as T
  }
  const app = createAppGateway(invoke)
  const fixture = JSON.parse(readFileSync(new URL('../../../crates/retune-app/tests/fixtures/ipc-contracts.json', import.meta.url), 'utf8')) as {
    settingsPatch: SettingsPatch
  }

  await app.settings()
  await app.updateSettings(fixture.settingsPatch)
  await app.appearance()
  await app.audioCacheUsage(160)
  await app.clearAudioCache(160, false)
  await app.clearAudioCache(320, true)
  await app.openPreferences()
  await app.openLastFmImporter()
  await app.diagnostics()
  await app.emailDiagnostics('redacted report')

  assert.deepEqual(calls, [
    ['get_settings', undefined],
    ['update_settings', { patch: fixture.settingsPatch }],
    ['get_appearance', undefined],
    ['audio_cache_usage', { bitrate: 160 }],
    ['clear_audio_cache', { bitrate: 160, onlyOtherQualities: false }],
    ['clear_audio_cache', { bitrate: 320, onlyOtherQualities: true }],
    ['open_preferences', undefined],
    ['open_lastfm_importer', undefined],
    ['load_diagnostics', undefined],
    ['email_diagnostics', { body: 'redacted report' }],
  ])
})

const browseRow = JSON.parse(readFileSync(new URL('../../../crates/retune-app/tests/fixtures/browse-row.json', import.meta.url), 'utf8'))

const known = (args?: Record<string, unknown>) => args?.view as Record<string, unknown> | undefined

function browseReply(revision: number, tracks = [browseRow], total = tracks.length) {
  return { revision, tracks, facets: { genres: ['Rock'], artists: ['Björk'], albums: ['Debut'] },
    counts: { tracks: tracks.length, totalSecs: 231 * tracks.length, perSource: { music: total, podcasts: 0, audiobooks: 0 } },
    albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false }
}

test('navigation resets are one-shot across full and cached replies', async () => {
  const replies = [{ ...browseReply(1), selectionReset: 'cat' },
    { revision: 1, matchingIds: null, selectionReset: 'art' }, { revision: 1, matchingIds: null }]
  const calls: unknown[] = []
  const library = createLibraryGateway(async <T>(_command: string, args?: Record<string, unknown>) => {
    calls.push(args)
    return replies.shift() as T
  })
  const first = await library.browse('music', { cat: ['gone'] }, undefined, 'navigate')
  assert.equal(first.selectionReset, 'cat')
  const second = await library.browse('music', { alb: ['gone'] }, undefined, 'navigate')
  assert.equal(second.selectionReset, 'art')
  assert.equal(second.tracks, first.tracks)
  assert.equal((await library.browse('music', {})).selectionReset, undefined)
  assert.deepEqual(calls, [
    { source: 'music', sel: { genres: ['gone'], artists: [], albums: [] }, navigate: true },
    { source: 'music', sel: { genres: [], artists: [], albums: ['gone'] }, navigate: true, view: { knownRevision: 1, knownStats: 0, knownOrder: undefined } },
    { source: 'music', sel: { genres: [], artists: [], albums: [] }, view: { knownRevision: 1, knownStats: 0, knownOrder: undefined } },
  ])
})

test('library edits publish current rows to commands without replacing the shell snapshot', async () => {
  const replies = [browseReply(1), { revision: 1, matchingIds: null, statsRevision: 1, playUpdates: [],
    overlay: { tracks: [[42, true, null]], overlayEdits: 5 } }]
  const library = createLibraryGateway(async <T>() => replies.shift() as T)
  const initial = await library.browse('music', {})
  const data = createLibraryData(initial)
  const projection = projectTracks(data)
  const layout = projection.getLayout()
  let changes = 0
  const unsubscribe = projection.subscribeRow(0, () => changes++)
  const updated = await library.browse('music', {})
  assert.equal(data.update(updated), true)
  assert.equal(data.getSnapshot().counts.overlayEdits, 5)
  assert.equal(projection.getLayout(), layout)
  assert.equal(projection.getSnapshot()[0].enabled, true)
  assert.equal(initial.tracks[0].enabled, false)
  assert.equal(projection.getSnapshot(), projection.getSnapshot())
  assert.equal(data.update({ ...updated, albumRating: 4 }), false)
  assert.equal(data.update({ ...updated, facets: { ...updated.facets, genres: ['Pop'] } }), false)
  assert.equal(data.update({ ...updated, counts: { ...updated.counts, totalSecs: 0 } }), false)
  assert.equal(data.getSnapshot(), updated)
  unsubscribe()
  data.update({ ...initial, tracks: [{ ...initial.tracks[0], name: 'Renamed' }] })
  assert.notEqual(projection.getLayout(), layout)
  assert.equal(projection.getLayout()[0].name, 'Renamed')
  assert.equal(changes, 1)
})

test('row subscriptions skip offscreen changes, handle reorders and reconnect with fresh positions', async () => {
  const second = [45, 'spotify:track:two', ...browseRow.slice(2)]
  const replies = [browseReply(1, [browseRow, second]),
    { revision: 1, matchingIds: null, statsRevision: 1, playUpdates: [[45, 20, 1]] },
    { revision: 1, matchingIds: null, statsRevision: 2, playUpdates: [[42, 21, 2]] }]
  const library = createLibraryGateway(async <T>() => replies.shift() as T)
  const data = createLibraryData(await library.browse('music', {}))
  const projection = projectTracks(data)
  const calls: string[] = []
  const stopLayout = projection.subscribeLayout(() => calls.push('layout'))
  const stopFirst = projection.subscribeRow(0, () => calls.push('first'))
  data.update(await library.browse('music', {}))
  assert.deepEqual(calls, [])
  assert.equal(projection.getSnapshot()[1].playCount, 20)
  data.update(await library.browse('music', {}))
  assert.deepEqual(calls, ['first'])
  const stopSecond = projection.subscribeRow(1, () => calls.push('second'))
  const snapshot = data.getSnapshot()
  data.update({ ...snapshot, tracks: [...snapshot.tracks].reverse() })
  assert.deepEqual(calls, ['first', 'layout', 'first', 'second'])
  stopFirst()
  stopSecond()
  stopLayout()
  calls.length = 0
  data.update(snapshot)
  const stop = projection.subscribeRow(1, () => calls.push('second'))
  assert.equal(projection.getSnapshot()[1].id, 45)
  data.update({ ...snapshot, tracks: [snapshot.tracks[0], { ...snapshot.tracks[1], enabled: true }] })
  assert.deepEqual(calls, ['second'])
  stop()
})

test('repeated browse facets resolve within one reply and preserve empty labels', async () => {
  const repeat = (id: number, genre: string | null) =>
    [id, browseRow[1], browseRow[2], null, null, genre, ...browseRow.slice(6)]
  const replies = [browseReply(1, [browseRow, repeat(43, null), repeat(44, ''), repeat(45, null)]),
    browseReply(2, [repeat(45, null)])]
  const library = createLibraryGateway(async <T>() => replies.shift() as T)
  const { tracks } = await library.browse('music', {})
  assert.deepEqual(tracks.map(t => t.genre), ['Rock', 'Rock', '', ''])
  assert.equal(tracks[3].artist, 'Björk')
  assert.equal(tracks[3].album, 'Debut')
  await assert.rejects(library.browse('music', {}), /Missing initial browse facets/)
})

test('source positions handle unsorted IDs, holes, sparse imports and invalid keys', async () => {
  const row = (id: number) => [id, ...browseRow.slice(1)]
  const high = Number.MAX_SAFE_INTEGER
  for (const ids of [[high, high - 2], [high, 1]]) {
    const library = createLibraryGateway(async <T>() => browseReply(1, ids.map(row)) as T)
    const { tracks } = await library.browse('music', {})
    const catalog = library.playlistCatalog()!
    assert.equal(catalog.track(ids[0]), tracks[0])
    assert.equal(catalog.track(ids[1]), tracks[1])
    assert.throws(() => catalog.track(high - 1), /Missing library track/)
    assert.throws(() => catalog.track(high + 1), /Missing library track/)
  }
  for (const ids of [[2, 2], [1, high, 1], [high + 1]]) {
    const library = createLibraryGateway(async <T>() => browseReply(1, ids.map(row)) as T)
    await library.browse('music', {})
    assert.equal(library.playlistCatalog(), undefined)
  }
})

test('only a complete source can supply cached tracks and edits retire its revision', async () => {
  const second = [45, 'spotify:track:two', ...browseRow.slice(2)]
  const requests: unknown[] = []
  const replies = [
    browseReply(1, [browseRow], 2),
    browseReply(1, [browseRow, second]),
    { revision: 1, trackIds: [45, 42] },
    browseReply(2, [[42, 'file:///changed', ...browseRow.slice(2)]]),
    { revision: 2, trackIds: [42] },
    browseReply(3, []),
  ]
  const library = createLibraryGateway(async <T>(_command: string, args?: Record<string, unknown>) => {
    requests.push(known(args)?.knownRevision)
    return replies.shift() as T
  })
  await library.browse('music', {}, 'one')
  const all = await library.browse('music', {})
  const selected = await library.browse('music', { cat: ['Rock'] })
  assert.deepEqual(selected.tracks.map(t => t.id), [45, 42])
  assert.equal(selected.tracks[1], all.tracks[0])
  await library.browse('music', {})
  assert.equal((await library.browse('music', { cat: ['Rock'] })).tracks[0].uri, 'file:///changed')
  await library.browse('podcasts', {})
  assert.deepEqual(requests, [undefined, undefined, 1, 1, 2, undefined])
})

test('overlapping browse responses use their own snapshot and reject unknown IDs', async () => {
  let resolve!: (value: unknown) => void
  const held = new Promise<unknown>(done => { resolve = done })
  const replies = [browseReply(1), held, browseReply(2), { revision: 2, trackIds: [99] }, { revision: 1, trackIds: [42] }]
  const library = createLibraryGateway(async <T>() => await replies.shift() as T)
  const first = await library.browse('music', {})
  const pending = library.browse('music', { art: ['Björk'] })
  await library.browse('music', {})
  resolve({ revision: 1, trackIds: [42] })
  assert.equal((await pending).tracks[0], first.tracks[0])
  await assert.rejects(library.browse('music', {}), /Missing library track/)
  await assert.rejects(library.browse('music', {}), /Unexpected library revision/)
})

test('playback patches update even hidden tracks without mutating older browse snapshots', async () => {
  const requests: unknown[] = []
  const rows = [browseRow, [43, ...browseRow.slice(1)]]
  let finish!: (value: unknown) => void
  const pending = new Promise(resolve => { finish = resolve })
  const replies = [
    { ...browseReply(1, rows), statsRevision: 5 },
    pending,
    { revision: 1, statsRevision: 7, matchingIds: [43], totalSecs: 231, playUpdates: [[42, 31, 701]] },
    { revision: 1, statsRevision: 7, matchingIds: null },
    { revision: 1, statsRevision: 8, trackIds: [42], playUpdates: [[42, 32, 702]] },
    { revision: 1, statsRevision: 9, matchingIds: null, playUpdates: [[99, 1, 703]] },
    { revision: 1, statsRevision: 9, matchingIds: null },
  ]
  const library = createLibraryGateway(async <T>(_command: string, args?: Record<string, unknown>) => {
    requests.push(known(args)?.knownStats)
    return await replies.shift() as T
  })
  const initial = await library.browse('music', {})
  const old = library.browse('music', {})
  const filtered = await library.browse('music', {}, 'hidden')
  finish({ revision: 1, statsRevision: 6, matchingIds: null, playUpdates: [[42, 30, 700]] })
  assert.equal((await old).tracks[0].playCount, 30)
  assert.equal(filtered.tracks[0], initial.tracks[1])
  const all = await library.browse('music', {})
  assert.equal(all.tracks[0].playCount, 31)
  assert.equal(all.tracks[0].lastPlayedAt, 701)
  assert.equal(initial.tracks[0].playCount, browseRow[10])
  const selected = await library.browse('music', { cat: ['Rock'] })
  assert.equal(selected.tracks[0].playCount, 32)
  assert.equal(all.tracks[0].playCount, 31)
  await assert.rejects(library.browse('music', {}), /Missing library track/)
  await assert.rejects(library.browse('music', {}), /Unexpected playback revision/)
  assert.deepEqual(requests, [undefined, 5, 5, 7, 7, 8, 8])
})

test('hidden row edits and plays patch the same cached track before filtering', async () => {
  const rows = [browseRow, [43, ...browseRow.slice(1)]]
  const rating = { stars: 5, explicit: true }
  const replies = [
    browseReply(1, rows),
    { revision: 1, statsRevision: 2, matchingIds: [43], totalSecs: 231, playUpdates: [[42, 20, 123]],
      overlay: { tracks: [[42, true, rating]], overlayEdits: 3 } },
    { revision: 1, statsRevision: 2, matchingIds: null },
    { revision: 1, statsRevision: 3, matchingIds: null, playUpdates: [],
      overlay: { tracks: [[42, false, null]], overlayEdits: 2 } },
  ]
  const gateway = createLibraryGateway(async <T>() => replies.shift() as T)
  const before = await gateway.browse('music', {})
  const filtered = await gateway.browse('music', {}, 'hidden')
  assert.equal(filtered.tracks[0], before.tracks[1])
  assert.equal(filtered.counts.overlayEdits, 3)
  const all = await gateway.browse('music', {})
  assert.deepEqual(all.tracks[0], { ...before.tracks[0], enabled: true, rating, playCount: 20, lastPlayedAt: 123 })
  const cleared = await gateway.browse('music', {})
  assert.equal(cleared.tracks[0].rating, null)
  assert.equal(cleared.tracks[0].enabled, false)
  assert.equal(cleared.counts.overlayEdits, 2)
  assert.equal(all.tracks[0].rating, rating)
  assert.equal(before.tracks[0].enabled, false)
  assert.deepEqual(before.tracks[0].rating, browseRow[18])
})

test('compact navigation restores broader columns from the source and respects empty results', async () => {
  const all = browseReply(1)
  const empty = { revision: 1, trackIds: [], counts: { tracks: 0, totalSecs: 0 }, facets: { artists: [], albums: [] } }
  const replies = [all, empty, { ...empty, facets: { albums: ['Selected'] } }]
  const gateway = createLibraryGateway(async <T>() => replies.shift() as T)
  await gateway.browse('music', {})
  const stale = await gateway.browse('music', { cat: ['missing'] })
  assert.deepEqual(stale.facets, { genres: ['Rock'], artists: [], albums: [] })
  assert.equal(stale.counts.totalSecs, 0)
  assert.equal(stale.counts.perSource.music, 1)
  const next = await gateway.browse('music', { art: ['Björk'] }, 'missing')
  assert.equal(next.facets.artists, all.facets.artists)
  assert.deepEqual(next.facets.albums, ['Selected'])
})

test('album updates refresh selected facets and inherited rows when returning to the source', async () => {
  const all = browseReply(1)
  const { tracks, ...facet } = all
  const inherited = { stars: 3, explicit: false }
  const replies = [
    all,
    { ...facet, facets: {}, counts: { tracks: 1, totalSecs: 231 }, trackIds: [42], albumRating: 3, statsRevision: 1, playUpdates: [],
      overlay: { tracks: [[42, false, inherited]], overlayEdits: 2 } },
    { revision: 1, statsRevision: 1, matchingIds: null },
  ]
  const gateway = createLibraryGateway(async <T>() => replies.shift() as T)
  await gateway.browse('music', {})
  const selected = await gateway.browse('music', { alb: ['Debut'] })
  assert.equal(selected.albumRating, 3)
  assert.equal(selected.counts.overlayEdits, 2)
  assert.equal(selected.counts.perSource, all.counts.perSource)
  assert.equal(selected.facets.albums, all.facets.albums)
  assert.deepEqual(selected.tracks[0].rating, inherited)
  const source = await gateway.browse('music', {})
  assert.equal(source.albumRating, null)
  assert.equal(source.tracks[0], selected.tracks[0])
  assert.equal(source.counts.overlayEdits, 2)
  assert.equal(tracks[0][18].stars, 4)
})

test('sparse matches resolve by source position and reject invalid IDs', async () => {
  const rows = Array.from({ length: 100 }, (_, i) => [100 - i, ...browseRow.slice(1)])
  const replies = [
    browseReply(1, rows),
    { revision: 1, matchingIds: [1, 50, 100], totalSecs: 693 },
    { revision: 1, matchingIds: [1, 1], totalSecs: 462 },
    { revision: 1, matchingIds: [101], totalSecs: 231 },
  ]
  const library = createLibraryGateway(async <T>() => replies.shift() as T)
  const all = await library.browse('music', {})
  const hits = await library.browse('music', {}, 'song')
  assert.deepEqual(hits.tracks.map(t => t.id), [100, 50, 1])
  assert.equal(hits.tracks[0], all.tracks[0])
  await assert.rejects(library.browse('music', {}, 'duplicate'), /Duplicate library track/)
  await assert.rejects(library.browse('music', {}, 'missing'), /Missing library track/)
})

test('query matches preserve canonical order and counts without replacing the complete source', async () => {
  const replies = [
    browseReply(1, [browseRow, [43, ...browseRow.slice(1)], [44, ...browseRow.slice(1)]]),
    { revision: 1, matchingIds: [44, 42], totalSecs: 462 },
    { revision: 1, matchingIds: [], totalSecs: 0 },
    { revision: 1, matchingIds: null },
    { revision: 1, matchingIds: [999], totalSecs: 10 },
  ]
  const library = createLibraryGateway(async <T>() => replies.shift() as T)
  const all = await library.browse('music', {})
  const hits = await library.browse('music', {}, 'a')
  assert.deepEqual(hits.tracks.map(t => t.id), [42, 44])
  assert.equal(hits.facets, all.facets)
  assert.deepEqual(hits.counts, { ...all.counts, tracks: 2, totalSecs: 462 })
  assert.deepEqual((await library.browse('music', {}, 'missing')).tracks, [])
  assert.equal(await library.browse('music', {}), all)
  await assert.rejects(library.browse('music', {}, 'broken'), /Missing library track/)
})

test('a filtered view covering every track cannot seed the source order', async () => {
  const library = createLibraryGateway(async <T>(_command: string, args?: Record<string, unknown>) => {
    assert.equal(known(args)?.knownRevision, undefined)
    return browseReply(1) as T
  })
  await library.browse('music', { art: ['Björk'] })
  await library.browse('music', {}, 'a')
  await library.browse('music', {})
})

test('library gateway restores every field from the native browse row', async () => {
  const library = createLibraryGateway(async <T>() => browseReply(1) as T)
  const view = await library.browse('music', {})
  assert.deepEqual(view.tracks, [{
    id: 42, uri: 'file:///M%C3%BAsica/song.flac', name: 'Song "A" 🎵', artist: 'Björk', album: 'Debut',
    genre: 'Rock', discNo: 2, trackNo: 7, durationSecs: 231, enabled: false, playCount: 19,
    lastPlayedAt: 1700000123, addedAt: 1600000000, releaseDate: '1993-07-05', kind: 'FLAC',
    bitrateKbps: 940, overridden: true, isLocal: true, rating: { stars: 4, explicit: false },
  }])
})

test('metadata reuse confirms revision zero and binds each reply to its own offer', async () => {
  const first = { revision: 0, artists: ['First'], albums: [], genres: [] }
  const second = { ...first, revision: 1, artists: ['Second'] }
  let resolveOld!: (value: null) => void
  const old = new Promise<null>((resolve) => { resolveOld = resolve })
  const replies = [first, old, second, null]
  const requests: unknown[] = []
  const library = createLibraryGateway(async <T>(_command: string, args?: Record<string, unknown>) => {
    requests.push(args)
    return await replies.shift() as T
  })
  assert.equal(await library.metadataValues(), first)
  const pending = library.metadataValues()
  assert.equal(await library.metadataValues(), second)
  resolveOld(null)
  assert.equal(await pending, first)
  assert.equal(await library.metadataValues(), second)
  assert.deepEqual(requests, [undefined, { knownRevision: 0 }, { knownRevision: 0 }, { knownRevision: 1 }])
})

test('library gateway preserves command names and argument shapes', async () => {
  const calls: Array<[string, Record<string, unknown> | undefined]> = []
  const invoke: Invoker = async <T>(command: string, args?: Record<string, unknown>) => {
    calls.push([command, args])
    if (command === 'metadata_values') return { revision: 0, artists: [], albums: [], genres: [] } as T
    return (command === 'browse' ? { tracks: [] } : undefined) as T
  }
  const library = createLibraryGateway(invoke)

  await library.browse('music', { cat: ['Rock'] }, null)
  await library.browse('podcasts', { art: ['Host'], alb: ['Series'] }, 'needle')
  await library.metadataValues()
  assert.deepEqual(await library.genreValues(), [])
  await library.getTrack(41)
  await library.mergePreview([41, 42])
  await library.mergeTracks([41, 42], 'spotify:track:one', { name: 'Song', artist: 'Artist', album: 'Album', genre: 'Rock', rating: 4, playCount: { mode: 'custom', value: 25 } }, 'revision')
  await library.undoMerge(41)
  await library.removeTracks([41, 42])
  await library.removedTracks()
  await library.restoreTrack('spotify:track:one')
  await library.editTrack(41, { name: 'Song', ratingChange: { stars: null } })
  await library.editTracks([41, 42], { artist: 'Artist', genre: 'Rock', ratingChange: { stars: 5 } })
  await library.clickTrackStar(41, 4)
  await library.setTrackEnabled(42, false)
  await library.setAlbumRating('audiobooks', 'Author', 'Book', null)

  assert.deepEqual(calls, [
    ['browse', { source: 'music', sel: { genres: ['Rock'], artists: [], albums: [] } }],
    ['browse', { source: 'podcasts', sel: { genres: [], artists: ['Host'], albums: ['Series'] }, query: 'needle' }],
    ['metadata_values', undefined],
    ['genre_values', undefined],
    ['get_track', { id: 41 }],
    ['get_track_merge', { ids: [41, 42], targetUri: null }],
    ['merge_library_tracks', { ids: [41, 42], targetUri: 'spotify:track:one', edit: { name: 'Song', artist: 'Artist', album: 'Album', genre: 'Rock', rating: 4, playCount: { mode: 'custom', value: 25 } }, expectedRevision: 'revision' }],
    ['undo_track_merge', { id: 41 }],
    ['remove_retune_tracks', { ids: [41, 42] }],
    ['removed_retune_tracks', undefined],
    ['restore_retune_track', { uri: 'spotify:track:one' }],
    ['edit_track', { id: 41, edit: { name: 'Song', ratingChange: { stars: null } } }],
    ['set_track_infos', { ids: [41, 42], edit: { artist: 'Artist', genre: 'Rock', ratingChange: { stars: 5 } } }],
    ['click_track_star', { id: 41, stars: 4 }],
    ['set_track_enabled', { id: 42, enabled: false }],
    ['set_album_rating', { source: 'audiobooks', artist: 'Author', album: 'Book', stars: null }],
  ])
})

test('only rows from the indexed source can reference a Rust playback queue', async () => {
  const all = browseReply(7, [browseRow, [43, ...browseRow.slice(1)]])
  const replies = [{ ...all, queueRevision: 7 }, { ...all, revision: 8 }]
  const library = createLibraryGateway(async <T>() => replies.shift() as T)
  const { tracks } = await library.browse('music', {})
  const calls: unknown[] = []
  const playback = createPlaybackGateway(async <T>(_command: string, args?: unknown) => {
    calls.push(args)
    return 'started' as T
  })
  await playback.play(tracks, 1, library.playbackOrder(tracks))
  const reordered = [tracks[1], tracks[0], tracks[1]]
  await playback.play(reordered, null, library.playbackOrder(reordered))
  assert.deepEqual(calls, [
    { libraryQueue: { revision: 7, order: 'source' }, startIndex: 1 },
    { libraryQueue: { revision: 7, order: { positions: [1, 0, 1] } }, startIndex: null },
  ])
  assert.equal(library.playbackOrder([{ ...tracks[0] }]), undefined)
  const next = await library.browse('music', {})
  assert.equal(library.playbackOrder(tracks), undefined)
  assert.equal(library.playbackOrder(next.tracks), undefined)
})

test('playback gateway preserves every command name and argument shape', async () => {
  const calls: Array<[string, Record<string, unknown> | undefined]> = []
  const invoke: Invoker = async <T>(command: string, args?: Record<string, unknown>) => {
    calls.push([command, args])
    return undefined as T
  }
  const playback = createPlaybackGateway(invoke)
  const snapshot = [{ id: 7, uri: 'file:///Music/one.flac', name: 'One', artist: 'Artist', album: 'Album', durationSecs: 180, enabled: true }]

  await playback.play(snapshot, 0)
  await playback.play([], 1, undefined, { id: 'list', generation: 5, metadata: 1 }, 'spotify:track:a')
  await playback.pending(false)
  await playback.pending(true)
  await playback.toggle()
  await playback.previous()
  await playback.next()
  await playback.setVolume(73)
  await playback.seek(42)
  await playback.setRepeat('one')
  await playback.setShuffle(true)

  assert.deepEqual(calls, [
    ['play_tracks', { resources: [{ id: 7, uri: 'file:///Music/one.flac' }], startIndex: 0 }],
    ['play_tracks', { playlistQueue: { id: 'list', generation: 5, metadata: 1 }, startIndex: 1, disconnectedTarget: 'spotify:track:a' }],
    ['pending_playback', { cancel: false }],
    ['pending_playback', { cancel: true }],
    ['player_toggle', undefined],
    ['player_prev', undefined],
    ['player_next', undefined],
    ['player_set_volume', { volume: 73 }],
    ['player_seek', { seconds: 42 }],
    ['set_repeat', { mode: 'one' }],
    ['set_shuffle', { shuffle: true }],
  ])
})

test('Spotify gateway preserves every command name and camel-case argument', async () => {
  const calls: Array<[string, Record<string, unknown> | undefined]> = []
  const invoke: Invoker = async <T>(command: string, args?: Record<string, unknown>) => {
    calls.push([command, args])
    if (command === 'playlist_tracks') return { revision: 'initial', rows: [] } as T
    return undefined as T
  }
  const spotify = createSpotifyGateway(invoke)
  const album = { uri: 'spotify:album:a', name: 'Album', artist: 'Artist' }

  await spotify.connectionState()
  await spotify.connect()
  await spotify.authorizePlayback()
  await spotify.sync()
  await spotify.syncStatus()
  await spotify.search('needle', 20)
  await spotify.albumPage(album.uri)
  await spotify.artistPage('artist-id')
  await spotify.artistFollowing('artist-id')
  await spotify.artistAlbums('artist-id', 40)
  await spotify.followArtist('artist-id', true)
  await spotify.addAlbum(album)
  await spotify.removeAlbum(album.uri)
  await spotify.addTrack('spotify:track:a')
  await spotify.addTracks(['spotify:track:a', 'spotify:track:b'])
  await spotify.removeTrack('spotify:track:b')
  await spotify.artwork('spotify:track:a', 300)
  await spotify.resolveTrackDestination('spotify:track:a', 'artist')
  await spotify.playlists()
  await spotify.playlists(['spotify:track:a'])
  await spotify.createPlaylist('Road Trip')
  await spotify.unfollowPlaylist('playlist-id')
  await spotify.reorderPlaylists(['second', 'first'])
  await spotify.playlistTracks('playlist-id')
  await spotify.addToPlaylist('playlist-id', ['spotify:track:a', 'spotify:track:b'])
  await spotify.addAlbumToPlaylist('playlist-id', 'spotify:album:a', 'Album · Album')
  await spotify.reorderPlaylist('playlist-id', 2, 5, 3, 0)
  await spotify.removeFromPlaylist('playlist-id', [1, 4], 0)
  await spotify.openPlaylist('playlist-id', 'web')

  assert.deepEqual(calls, [
    ['connection_state', undefined],
    ['connect_spotify', undefined],
    ['authorize_spotify_playback', undefined],
    ['sync_from_spotify', undefined],
    ['spotify_sync_status', undefined],
    ['spotify_search', { query: 'needle', offset: 20 }],
    ['spotify_album_page', { uri: 'spotify:album:a' }],
    ['spotify_artist_page', { artistId: 'artist-id' }],
    ['spotify_artist_following', { artistId: 'artist-id' }],
    ['spotify_artist_albums', { artistId: 'artist-id', offset: 40 }],
    ['spotify_follow_artist', { artistId: 'artist-id', follow: true }],
    ['add_spotify_album', album],
    ['remove_spotify_album', { uri: 'spotify:album:a' }],
    ['add_spotify_track', { uri: 'spotify:track:a' }],
    ['add_spotify_tracks', { uris: ['spotify:track:a', 'spotify:track:b'] }],
    ['remove_spotify_track', { uri: 'spotify:track:b' }],
    ['track_artwork', { uri: 'spotify:track:a', minWidth: 300 }],
    ['resolve_spotify_track_destination', { uri: 'spotify:track:a', destination: 'artist' }],
    ['playlists_list', undefined],
    ['playlists_list', { uris: ['spotify:track:a'] }],
    ['playlist_create', { name: 'Road Trip' }],
    ['playlist_unfollow', { id: 'playlist-id' }],
    ['reorder_playlists', { ids: ['second', 'first'] }],
    ['playlist_tracks', { id: 'playlist-id' }],
    ['playlist_add', { id: 'playlist-id', uris: ['spotify:track:a', 'spotify:track:b'] }],
    ['playlist_add_album', { id: 'playlist-id', albumUri: 'spotify:album:a', albumLabel: 'Album · Album' }],
    ['playlist_reorder', { id: 'playlist-id', generation: 0, rangeStart: 2, insertBefore: 5, rangeLength: 3 }],
    ['playlist_remove', { id: 'playlist-id', generation: 0, indices: [1, 4] }],
    ['open_spotify_playlist', { id: 'playlist-id', target: 'web' }],
  ])
})

test('direct playback indexes follow enabled changes and require the complete current source', async () => {
  const change = (statsRevision: number, enabled: boolean) => ({
    revision: 7, matchingIds: null, statsRevision, playUpdates: [],
    overlay: { tracks: [[42, enabled, null]], overlayEdits: 1 },
  })
  const replies = [{ ...browseReply(7), queueRevision: 7 }, change(1, true), change(2, false)]
  const library = createLibraryGateway(async <T>() => replies.shift() as T)
  const rows = async () => (await library.browse('music', {})).tracks
  assert.equal(library.sourcePlaybackIndex(await rows(), 42), undefined)
  const enabled = await rows()
  assert.equal(library.sourcePlaybackIndex(enabled, 42), 0)
  assert.equal(library.sourcePlaybackIndex([...enabled], 42), undefined)
  assert.equal(library.sourcePlaybackIndex(await rows(), 42), undefined)
  assert.equal(library.sourcePlaybackIndex(enabled, 42), undefined)
})

test('playlist rows require validation on every read and expire under row pressure', async () => {
  const calls: unknown[] = []
  const replies = [
    { revision: 'a', rows: [] },
    { revision: 'a', rows: null },
    { revision: 'b', rows: Array(15_000) },
    new Error('unauthorized'),
    { revision: 'c', rows: Array(15_000) },
    { revision: 'd', rows: [] },
  ]
  const spotify = createSpotifyGateway(async <T>(_command: string, args?: Record<string, unknown>) => {
    calls.push(args)
    const reply = replies.shift()
    if (reply instanceof Error) throw reply
    return reply as T
  })
  const empty = await spotify.playlistTracks('one')
  assert.equal(await spotify.playlistTracks('one'), empty)
  assert.equal((await spotify.playlistTracks('one')).length, 15_000)
  await assert.rejects(spotify.playlistTracks('one'), /unauthorized/)
  await spotify.playlistTracks('two')
  await spotify.playlistTracks('one')
  assert.deepEqual(calls, [
    { id: 'one' }, { id: 'one', known: 'a' }, { id: 'one', known: 'a' },
    { id: 'one', known: 'b' }, { id: 'two' }, { id: 'one' },
  ])
})

test('playlist IDs resolve against the offered catalog across a concurrent library update', async () => {
  const replies = [browseReply(7, [[42, 'spotify:track:one', ...browseRow.slice(2)]]),
    { revision: 7, matchingIds: null, statsRevision: 1, playUpdates: [[42, 30, 701]] }]
  const library = createLibraryGateway(async <T>() => replies.shift() as T)
  const initial = await library.browse('music', {})
  const other = ['spotify:track:two', 'Song', 'Artist', 'Album', 180, 2, 7, '1999']
  const spotify = createSpotifyGateway(async <T>(_command: string, args?: Record<string, unknown>) => {
    assert.deepEqual(args?.catalog, [7, 0])
    await library.browse('music', {})
    return { revision: 'one', rows: [42, other, 42] } as T
  }, library.playlistCatalog)
  const rows = await spotify.playlistTracks('mix')
  assert.equal(rows[0], initial.tracks[0])
  assert.deepEqual(rows[1], {
    id: null, uri: 'spotify:track:two', name: 'Song', artist: 'Artist', album: 'Album',
    genre: '', discNo: 2, trackNo: 7, durationSecs: 180, enabled: true, playCount: 0,
    lastPlayedAt: null, addedAt: null, releaseDate: '1999', kind: null,
    bitrateKbps: null, overridden: false, isLocal: false, rating: null,
  })
  assert.equal(rows[2], rows[0])
  assert.equal(library.playlistCatalog()?.track(42).playCount, 30)
})

test('source returns reuse confirmed filters with explicit fallback on displacement', async () => {
  const replies = [{ ...browseReply(1), historyRevision: 8 }, browseReply(2), browseReply(1),
    { historyMiss: true }, { ...browseReply(1), historyRevision: 9 }, browseReply(1), browseReply(1)]
  const filters: unknown[] = []
  const library = createLibraryGateway(async <T>(_command: string, args?: Record<string, unknown>) => {
    filters.push(args?.sel)
    return replies.shift() as T
  })
  const art = ['Ella']
  const explicit = { genres: [], artists: art, albums: [] }
  await library.browse('music', { art }, undefined, 'navigate')
  await library.browse('podcasts', {}, undefined, 'navigate')
  await library.browse('music', { art })
  await library.browse('music', { art }, 'new', 'navigate')
  await library.browse('music', { art }, undefined, 'navigate')
  await library.browse('music', { art: ['Other'] }, undefined, 'navigate')
  assert.deepEqual(filters, [explicit, { genres: [], artists: [], albums: [] }, explicit, 8, explicit, 9, { ...explicit, artists: ['Other'] }])
})

test('track corrections travel on refresh and never stick to the cached source', async () => {
  const selected = { ids: [99], anchor: 99 }
  const corrected = { ids: [], anchor: null }
  const replies = [{ ...browseReply(1), trackSelection: corrected }, { revision: 1, matchingIds: null }]
  const calls: unknown[] = []
  const library = createLibraryGateway(async <T>(_command: string, args?: Record<string, unknown>) => {
    calls.push(args?.navigate)
    return replies.shift() as T
  })
  const first = await library.browse('music', {}, undefined, 'navigate', selected)
  assert.deepEqual(first.trackSelection, corrected)
  assert.equal((await library.browse('music', {}, undefined, 'navigate')).trackSelection, undefined)
  assert.deepEqual(calls, [selected, true])
})

test('source-ordered matches share rows and reject invalid order', async () => {
  const matches = (matchingIds: number[]) => ({ revision: 1, sourceOrdered: true, matchingIds, totalSecs: 462 })
  const replies = [browseReply(1, [[43, ...browseRow.slice(1)], browseRow]), matches([43, 42]), matches([42, 43])]
  const library = createLibraryGateway(async <T>() => replies.shift() as T)
  const all = await library.browse('music', {})
  const hits = await library.browse('music', {}, 'song')
  assert.equal(hits.tracks[0], all.tracks[0])
  await assert.rejects(library.browse('music', {}, 'song'), /Invalid library source order/)
})

const sort = (column: ColumnKey, desc = false, ignoreLeadingThe = false) => ({ column, desc, ignoreLeadingThe })

test('Rust orders apply to the complete source and only their changes are sent', async () => {
  const rows = [42, 43, 44].map(id => [id, ...browseRow.slice(1, 9), true, ...browseRow.slice(10)])
  const calls: unknown[] = []
  const replies: unknown[] = [
    { ...browseReply(7, rows), queueRevision: 7, display: { revision: 21, positions: [2, 1, 0] } },
    { revision: 7, matchingIds: null, display: { revision: 21 } },
    { revision: 7, statsRevision: 1, matchingIds: null, playUpdates: [[43, 30, 701]], display: { revision: 22 } },
    { revision: 7, statsRevision: 1, matchingIds: null, display: { revision: 23, moved: [2, 0] } },
    { revision: 7, statsRevision: 1, matchingIds: [44, 42], totalSecs: 462, displayOrdered: true, display: { revision: 23 } },
    { revision: 7, statsRevision: 1, matchingIds: null, display: { revision: 24, positions: [0, 1, 2] } },
    { revision: 7, statsRevision: 1, matchingIds: null },
  ]
  const library = createLibraryGateway(async <T>(_command: string, args?: Record<string, unknown>) => {
    calls.push(args?.view)
    return replies.shift() as T
  })
  const browse = (column: ColumnKey, query?: string) => library.browse('music', {}, query, 'navigate', undefined, sort(column))
  const ids = (view: { tracks: { id: number }[] }) => view.tracks.map(track => track.id)
  const first = await browse('plays')
  assert.deepEqual(ids(first), [44, 43, 42])
  assert.equal(library.sourcePlaybackIndex(first.tracks, 42), 2)
  assert.deepEqual(library.playbackOrder(first.tracks), { revision: 7, order: { display: 21 } })
  assert.equal(library.playlistCatalog()?.track(42).id, 42)
  // Nothing changed, so nothing needs to repaint.
  assert.equal((await browse('plays')).tracks, first.tracks)
  // One play repaints one row, at its visible position.
  const played = await browse('plays')
  assert.equal(replacementIndex(first.tracks, played.tracks), 1)
  assert.equal(played.tracks[1].playCount, 30)
  assert.equal(first.tracks[1].playCount, browseRow[10])
  const moved = await browse('plays')
  assert.deepEqual(ids(moved), [42, 44, 43])
  assert.equal(moved.tracks[2], played.tracks[1])
  const hits = await browse('plays', 'song')
  assert.deepEqual(ids(hits), [44, 42])
  assert.equal(hits.tracks[0], moved.tracks[1])
  assert.deepEqual(library.playbackOrder(moved.tracks)?.order, { display: 23 })
  // Rows from an older order still name exactly what was on screen.
  assert.deepEqual(ids(await browse('name')), [42, 43, 44])
  assert.deepEqual(library.playbackOrder(moved.tracks)?.order, { positions: [0, 2, 1] })
  const plain = await library.browse('music', {})
  assert.deepEqual(library.playbackOrder(plain.tracks)?.order, 'source')
  assert.deepEqual(calls.slice(0, 2), [
    { sort: sort('plays') },
    { knownRevision: 7, knownStats: 0, knownOrder: 21, sort: sort('plays') },
  ])
  assert.deepEqual(calls[6], { knownRevision: 7, knownStats: 1, knownOrder: 24 })
})

test('a sorted navigation keeps its order when another lookup overtakes it', async () => {
  const rows = [42, 43, 44].map(id => [id, ...browseRow.slice(1)])
  const sorted = { ...browseReply(1, rows), queueRevision: 1, display: { revision: 5, positions: [2, 0, 1] } }
  let finish = (_: unknown) => {}
  const replies = [new Promise(resolve => { finish = resolve }), browseReply(1, [rows[1]], 3), sorted]
  const library = createLibraryGateway(async <T>() => await replies.shift() as T)
  const browse = () => library.browse('music', {}, undefined, 'navigate', undefined, sort('name'))
  const navigation = browse()
  await library.browse('music', { alb: ['Debut'] })
  finish(sorted)
  const { tracks } = await navigation
  assert.deepEqual(tracks.map(track => track.id), [44, 42, 43])
  // Only the latest reply becomes the shared copy.
  assert.equal(library.playbackOrder(tracks), undefined)
  assert.deepEqual(library.playbackOrder((await browse()).tracks)?.order, { display: 5 })
})

test('a sorted list catches up with changes that arrived in other views', async () => {
  const rows = [42, 43, 44].map(id => [id, ...browseRow.slice(1)])
  const display = { revision: 5 }
  const knownOrders: unknown[] = []
  const replies: unknown[] = [
    { ...browseReply(1, rows), queueRevision: 1, display: { ...display, positions: [2, 0, 1] } },
    { revision: 1, statsRevision: 1, trackIds: [43], playUpdates: [[43, 31, 700]] },
    { revision: 1, statsRevision: 2, trackIds: [42], playUpdates: [[42, 32, 701]] },
    { revision: 1, statsRevision: 2, matchingIds: null, display },
    { revision: 1, statsRevision: 3, trackIds: [44], playUpdates: [[44, 33, 702]] },
    { revision: 1, statsRevision: 3, matchingIds: null, display },
  ]
  const library = createLibraryGateway(async <T>(_command: string, args?: Record<string, unknown>) => {
    knownOrders.push(known(args)?.knownOrder)
    return replies.shift() as T
  })
  const browse = (cat?: string[]) => library.browse('music', { cat }, undefined, 'navigate', undefined, sort('name'))
  const plays = async (view: ReturnType<typeof browse>) => (await view).tracks.map(track => [track.id, track.playCount])
  await browse()
  await browse(['Rock'])
  await browse(['Rock'])
  assert.deepEqual(await plays(browse()), [[44, 19], [42, 32], [43, 31]])
  await library.browse('music', { cat: ['Rock'] })
  assert.deepEqual(await plays(browse()), [[44, 33], [42, 32], [43, 31]])
  assert.deepEqual(knownOrders, [undefined, 5, 5, 5, 5, 5])
})

test('the window names the view it has the way Rust reads it', async () => {
  const contracts = JSON.parse(readFileSync(new URL('../../../crates/retune-app/tests/fixtures/ipc-contracts.json', import.meta.url), 'utf8'))
  const calls: unknown[] = []
  const display = { revision: 21, positions: [0] }
  const reply = { ...browseReply(7), queueRevision: 7, statsRevision: 3, ignoreLeadingThe: true, display }
  const library = createLibraryGateway(async <T>(_command: string, args?: Record<string, unknown>) => {
    calls.push(args?.view)
    return reply as T
  })
  const rule = sort('lastPlayed', true, true)
  await library.browse('music', {}, undefined, 'navigate', undefined, rule)
  await library.browse('music', {}, undefined, 'navigate', undefined, rule)
  assert.deepEqual(calls[1], contracts.browseView)
})

test('listing artists differently reloads them, and a wrong order is refused', async () => {
  const rows = [42, 43].map(id => [id, ...browseRow.slice(1)])
  const calls: unknown[] = []
  const full = { ...browseReply(1, rows), queueRevision: 1 }
  const replies: unknown[] = [full, { ...full, ignoreLeadingThe: true, display: { revision: 1, positions: [1, 0] } },
    { revision: 1, matchingIds: null, ignoreLeadingThe: true, display: { revision: 2, positions: [0] } },
    { revision: 1, matchingIds: null, ignoreLeadingThe: true, display: { revision: 3, positions: [0, 5] } }]
  const library = createLibraryGateway(async <T>(_command: string, args?: Record<string, unknown>) => {
    calls.push(known(args)?.knownRevision)
    return replies.shift() as T
  })
  const browse = (ignore: boolean) => library.browse('music', {}, undefined, 'navigate', undefined, sort('name', false, ignore))
  await browse(false)
  const shown = await browse(true)
  await assert.rejects(browse(true), /Invalid library order/)
  await assert.rejects(browse(true), /Invalid library order/)
  assert.deepEqual(library.playbackOrder(shown.tracks)?.order, { display: 1 })
  assert.deepEqual(calls, [undefined, undefined, 1, 1])
})

test('slow draft writes retain only the address and coalesce by scope across regrouping', async () => {
  const first = Promise.withResolvers<void>()
  const sent: string[] = []
  const page = { batchId: 1, artist: 'A', album: 'B', rows: ['unused'] }
  const controls = { scope: 'old', importContent: true, includeHistoricalPlayCounts: true, genre: '', rating: 1, wholeAlbum: false }
  const writes = createDraftWrites(async (target, options) => {
    assert.equal('rows' in target, false)
    sent.push(options.scope + options.rating)
    await first.promise
  })
  const a = writes.save(page, controls)
  const b = writes.save(page, { ...controls, rating: 2 })
  const c = writes.save(page, { ...controls, scope: 'new' })
  const d = writes.save(page, { ...controls, scope: 'new', rating: 3 })
  const accept = writes.accept('old', async () => sent.push('accepted'))
  assert.equal(await writes.save(page, controls), false)
  first.resolve()
  await Promise.all([a,b,c,d,accept])
  assert.deepEqual(sent, ['old1', 'new3', 'accepted'])
})

test('a synchronous draft transport failure does not stall later saves', async () => {
  let calls = 0
  const writes = createDraftWrites(() => {
    if (++calls === 1) throw new Error('offline')
    return Promise.resolve()
  })
  const target = { batchId: 1, artist: 'A', album: 'B' }
  const options = { scope: 'same', importContent: true, includeHistoricalPlayCounts: true, genre: '', rating: 1, wholeAlbum: false }
  await assert.rejects(writes.save(target, options), /offline/)
  assert.equal(await writes.save(target, options), true)
  assert.equal(calls, 2)
})

test('accept starts in the click handler when no draft save is pending', async () => {
  const writes = createDraftWrites(async () => {})
  let submitted = false
  const receipt = writes.accept('ready', async () => { submitted = true })
  assert.equal(submitted, true)
  await receipt
})

test('a refused command says why as text and as a code', () => {
  const contracts = JSON.parse(readFileSync(new URL('../../../crates/retune-app/tests/fixtures/ipc-contracts.json', import.meta.url), 'utf8'))
  const refused = commandError(contracts.importQueueExpired)
  assert.equal(String(refused), contracts.importQueueExpired.message)
  assert.ok(hasCode(refused, QUEUE_EXPIRED))
  assert.ok(hasCode(queueExpired(), QUEUE_EXPIRED))

  // Tauri refuses with text, and nothing may depend on its wording.
  const text = commandError('Last.fm queue snapshot expired.')
  assert.equal(String(text), 'Last.fm queue snapshot expired.')
  assert.equal(hasCode(text, QUEUE_EXPIRED), false)

  const bug = new TypeError('x')
  assert.equal(commandError(bug), bug)
})

test('playlist position edits carry the generation that supplied the rows', async () => {
  const calls: unknown[] = []
  const spotify = createSpotifyGateway(async <T>(command: string, args?: Record<string, unknown>) => {
    if (command === 'playlist_tracks') return { revision: 'one', rows: [], queue: { id: 'mix', generation: 7, metadata: 2 } } as T
    calls.push([command, args])
    return undefined as T
  })
  const rows = await spotify.playlistTracks('mix')
  const generation = spotify.playlistQueue(rows)!.generation
  await spotify.removeFromPlaylist('mix', [0], generation)
  await spotify.reorderPlaylist('mix', 1, 3, 1, generation)
  assert.deepEqual(calls, [
    ['playlist_remove', { id: 'mix', indices: [0], generation: 7 }],
    ['playlist_reorder', { id: 'mix', rangeStart: 1, insertBefore: 3, rangeLength: 1, generation: 7 }],
  ])
})
