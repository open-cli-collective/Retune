import { afterEach, expect, test, vi } from 'vitest'
import { lastfmGateway } from '../src/lastfmGateway.ts'
import { loadReviewCursor, loadImportQueue, queueMatches, displayQueueRow } from '../src/loadImportQueue.ts'
import { queueSnapshotOf, bindQueue, applyCurrentImportRefresh, nextRemainingImportQueue, nextArchivedImportQueue } from '../src/lastfmImportState.ts'
import type { ImportQueueItem } from '../src/lastfmImportState.ts'

afterEach(() => vi.restoreAllMocks())

test('superseded queue loads stop after their pending page; newest load retains the complete queue', async () => {
  const items = Array.from({ length: 2100 }, (_, index) => ({ page: index + 1 }) as ImportQueueItem)
  let finishOld!: (value: Awaited<ReturnType<typeof lastfmGateway.queue>>) => void
  const page = (cursor: number) => ({ cursor, items: items.slice(cursor, cursor + 1000), total: items.length, nextCursor: cursor + 1000 < items.length ? cursor + 1000 : null })
  const queue = vi.spyOn(lastfmGateway, 'queue').mockImplementationOnce(() => new Promise(resolve => { finishOld = resolve }))
    .mockImplementation(async cursor => page(cursor))
  const generation = { current: 1 }
  const apply = vi.fn()
  const old = applyCurrentImportRefresh(1, generation, loadImportQueue(() => generation.current === 1), apply)
  generation.current = 2
  const newest = loadImportQueue(() => generation.current === 2)
  finishOld(page(0))
  expect((await old).applied).toBe(false)
  expect(apply).not.toHaveBeenCalled()
  expect(await newest).toEqual(items)
  expect(queue.mock.calls.map(([cursor]) => cursor)).toEqual([0, 0, 1000, 2000])
  queue.mockClear()
  expect(await loadImportQueue(() => false)).toEqual([])
  expect(queue).not.toHaveBeenCalled()
})

test('current queue loads retry changing totals and reject malformed or repeatedly changing pagination', async () => {
  const item = { page: 1 } as ImportQueueItem
  const queue = vi.spyOn(lastfmGateway, 'queue')
    .mockResolvedValueOnce({ cursor: 0, items: [item], total: 2, nextCursor: 1 })
    .mockResolvedValueOnce({ cursor: 1, items: [item], total: 3, nextCursor: 2 })
    .mockResolvedValueOnce({ cursor: 0, items: [item], total: 1, nextCursor: null })
  expect(await loadImportQueue(() => true)).toEqual([item])
  queue.mockResolvedValue({ cursor: 0, items: [item], total: 2, nextCursor: 0 })
  await expect(loadImportQueue(() => true)).rejects.toThrow('pagination is invalid')
  queue.mockResolvedValue({ cursor: 0, items: [item], total: 2, nextCursor: null })
  await expect(loadImportQueue(() => true)).rejects.toThrow('changed while it was loading')
})

test('dense and sparse filter membership preserve stable batch IDs', () => {
  const ids = Array.from({ length: 500 }, (_, i) => i * 2)
  for (const last of [1000, 0xffffffff]) {
    const matches = queueMatches([...ids, last])!
    expect(matches.has(998)).toBe(true)
    expect(matches.has(999)).toBe(false)
    expect(matches.has(last)).toBe(true)
  }
  expect(queueMatches([])?.has(1)).toBe(false)
  expect(queueMatches(undefined)).toBeUndefined()
})

const request = { kind: 'open', query: 'hit', sort: 'plays', archived: false } as const
test('review patches preserve untouched labels, move entries and replace search membership', async () => {
  const rows = [1, 2, 3].map(page => ({ page, album: 'Album ' + page }) as ImportQueueItem)
  const read = vi.spyOn(lastfmGateway, 'queueView')
    .mockResolvedValueOnce({ revision: 1, index: [[1, 3], [2, 7, 2, 5, 'failed', false, true], [3, 1]], matches: [1, 2], items: rows })
    .mockResolvedValueOnce({ revision: 1, items: [], patch: { base: 1, removed: [], entries: [] } })
    .mockResolvedValueOnce({ revision: 2, items: [{ ...rows[2], album: 'Hit' }], patch: { base: 1, removed: [1], entries: [[0, [3, 4], true], [2, [4, 1], false]] } })
    .mockResolvedValueOnce({ revision: 4, items: [], index: [[8, 1]], matches: [] })
  const initial = await loadImportQueue(() => true, request)
  expect(await loadImportQueue(() => true, request, initial)).toBe(initial)
  const next = await loadImportQueue(() => true, request, initial)
  expect(read.mock.calls[2][0]).toEqual({ ...request, base: 1 })
  expect(next.map(item => [item.page, item.rank])).toEqual([[3, 0], [2, 1], [4, 2]])
  expect(next.map(item => queueSnapshotOf(next)?.matches?.has(item.page))).toEqual([true, true, false])
  expect(displayQueueRow(next[0], next)?.album).toBe('Hit')
  expect(displayQueueRow(next[1], next)?.album).toBe('Album 2')
  expect(next[1]).toBe(initial[1])
  expect(queueSnapshotOf(initial)?.rows.get(3)?.album).toBe('Album 3')
  expect((await loadImportQueue(() => true, request, next)).map(item => item.page)).toEqual([8])
})

test('in-place edits share the untouched tail and preserve independent search results and labels', async () => {
  const index: [number, number][] = Array.from({ length: 20445 }, (_, i) => [i + 1, 1])
  const label = (album: string) => ({ page: 1, album }) as ImportQueueItem
  vi.spyOn(lastfmGateway, 'queueView')
    .mockResolvedValueOnce({ revision: 1, index, matches: [1, 2], items: [label('Before')] })
    .mockResolvedValueOnce({ revision: 2, items: [label('After')], patch: { base: 1, removed: [], entries: [[0, [1, 3], true]] } })
    .mockResolvedValueOnce({ revision: 3, items: [], patch: { base: 2, removed: [], entries: [[0, [1, 3], false]] } })
  const before = await loadImportQueue(() => true, request)
  const after = await loadImportQueue(() => true, request, before)
  const hidden = await loadImportQueue(() => true, request, after)
  expect(after.filter((item, i) => item !== before[i])).toHaveLength(1)
  expect(after[0].playCount).toBe(3)
  expect(displayQueueRow(before[0], before)?.album).toBe('Before')
  expect(displayQueueRow(after[0], after)?.album).toBe('After')
  expect(queueSnapshotOf(after)?.matches?.has(1)).toBe(true)
  expect(queueSnapshotOf(hidden)?.matches?.has(1)).toBe(false)
  expect(queueSnapshotOf(hidden)?.matches?.has(2)).toBe(true)
})

test('a patch can replace every batch and rejects gaps in final ranks', async () => {
  vi.spyOn(lastfmGateway, 'queueView')
    .mockResolvedValueOnce({ revision: 1, index: [[1, 1]], items: [] })
    .mockResolvedValueOnce({ revision: 2, items: [], patch: { base: 1, removed: [1], entries: [[0, [2, 2], true], [1, [3, 1], true]] } })
    .mockResolvedValueOnce({ revision: 3, items: [], patch: { base: 2, removed: [], entries: [[3, [4, 1], true]] } })
  const initial = await loadImportQueue(() => true, request)
  const edited = await loadImportQueue(() => true, request, initial)
  expect(edited.map(row => row.page)).toEqual([2, 3])
  await expect(loadImportQueue(() => true, request, edited)).rejects.toThrow('Invalid Last.fm queue rank')
})

test('archive navigation waits for the hidden anchor instead of wrapping to the first result', async () => {
  const read = vi.spyOn(lastfmGateway, 'queueView')
    .mockResolvedValueOnce({ revision: 1, index: [[1, 1]], items: [] })
    .mockResolvedValue({ revision: 1, items: [], cursor: { selected: 1, next: null, previous: 1 } })
  const items = await loadImportQueue(() => true, { ...request, archived: true })
  const pending = loadReviewCursor(queueSnapshotOf(items)!, 2, true)
  expect(loadReviewCursor(queueSnapshotOf(items)!, 2, true)).toBe(pending)
  expect(await pending).toMatchObject({ next: null, previous: 1 })
  expect(read).toHaveBeenCalledTimes(2)
  expect(read).toHaveBeenLastCalledWith({ ...request, kind: 'focus', archived: true, revision: 1, selected: 2 })
})

test('cursor respects the search scope and skips optimistically hidden neighbors', async () => {
  const cursor = { selected: 1, next: 3, previous: null }
  vi.spyOn(lastfmGateway, 'queueView').mockResolvedValue({ revision: 1, index: [[1, 3], [2, 2], [3, 1]], items: [], cursor })
  const items = await loadImportQueue(() => true, request)
  const next = (rows: ImportQueueItem[]) => nextRemainingImportQueue(rows, items[0], request.sort)
  expect(next(items)).toBe(items[2])
  expect(next(bindQueue(items.slice(0, 2), items))).toBe(items[1])
  expect(nextArchivedImportQueue(items, items[0])).toBe(items[1])
  queueSnapshotOf(items)!.query = ''
  expect(next(items)).toBe(items[1])
})

test.skipIf(!process.env.RETUNE_SESSION_AUDIT)('measures parsing and applying confirmed queue changes', async () => {
  const index = Array.from({ length: 20445 }, (_, i) => [i + 1, 1])
  const items = index.slice(0, 64).map(([page]) => ({ page, album: 'Album ' + page, artist: 'Artist', remaining: true }))
  const full = JSON.stringify({ revision: 1, index, items })
  const idle = JSON.stringify({ revision: 1, items: [], patch: { base: 1, removed: [], entries: [] } })
  const edit = JSON.stringify({ revision: 2, items: [{ ...items[0], album: 'Edited' }], patch: { base: 1, removed: [], entries: [[0, [1, 1], true]] } })
  let payload = full
  vi.spyOn(lastfmGateway, 'queueView').mockImplementation(async () => JSON.parse(payload))
  const open = { ...request, query: '' }
  const previous = await loadImportQueue(() => true, open)
  const samples = [[], [], []] as number[][]
  for (let n = 0; n < 36; n++) {
    for (let offset = 0; offset < 3; offset++) {
      const mode = (offset + n) % 3
      payload = [full, idle, edit][mode]
      const start = performance.now()
      const result = await loadImportQueue(() => true, open, previous)
      if (n >= 5) samples[mode].push(performance.now() - start)
      expect(result).toHaveLength(index.length)
    }
  }
  console.log('PATCH', samples.map(values => values.sort((a, b) => a - b)[15]))
})

test('unchanged queue refresh replaces the cursor without rebuilding entries', async () => {
  const read = vi.spyOn(lastfmGateway, 'queueView')
    .mockResolvedValueOnce({ revision: 3, index: [[1, 1], [2, 1]], items: [] })
    .mockResolvedValueOnce({ revision: 3, items: [], patch: { base: 3, removed: [], entries: [] }, cursor: { selected: 1, previous: 1, next: 1 } })
  const items = await loadImportQueue(() => true, request)
  expect(await loadImportQueue(() => true, { ...request, selected: 2 }, items)).toBe(items)
  expect((await loadReviewCursor(queueSnapshotOf(items)!, 2, false)).previous).toBe(1)
  expect(read).toHaveBeenCalledTimes(2)
})
