import { lastfmGateway } from './lastfmGateway.ts'
import { queueExpired } from './messages.ts'
import { reviewCursor, queueSnapshotOf, bindQueue } from './lastfmImportState.ts'
import type { ImportQueueItem, QueueEntry, QueueRequest, QueueSnapshot, QueueWindow, ReviewCursor } from './lastfmImportState.ts'

const importQueuePageLimit = 1000

type OpenQueue = Extract<QueueRequest, { kind: 'open' }>

// Dense batch IDs are common, but imported or regrouped queues can be sparse.
export function queueMatches(ids?: number[]) {
  if (!ids) return undefined
  const limit = ids.length * 8
  if (ids.length < 128 || ids.some(id => id >= limit)) return new Set(ids)
  const flags = new Uint8Array(limit)
  for (const id of ids) flags[id] = 1
  return { has: (id: number) => flags[id] === 1 }
}

function focusFor(window: QueueWindow, request: OpenQueue) {
  const { cursor } = window
  if (cursor) return { cursor, anchor: request.selected ?? cursor.selected, sort: request.sort, query: request.query, archived: request.archived }
}

function navigation(window: QueueWindow, request: OpenQueue): ImportQueueItem[] {
  if (!window.index) throw new Error('Missing Last.fm queue index.')
  const snapshot: QueueSnapshot = {
    focus: focusFor(window, request), revision: window.revision, sort: request.sort, query: request.query, states: request.states,
    matches: queueMatches(window.matches),
    rows: new Map(window.items.map(item => [item.page, item])),
  }
  return bindQueue(window.index.map(navigationEntry), snapshot)
}

function navigationEntry(entry: QueueEntry, rank: number): ImportQueueItem {
  const [page, playCount, importedPlayCount = 0, remainingPlayCount = playCount, status, archived = false, remaining = true] = entry
  return {
    rank, page, playCount, importedPlayCount, remainingPlayCount, status, archived, remaining,
    artist: '', album: '', latest: 0, sourceCount: 0, albumEntities: 0, trackEntities: 0,
  }
}

// A response can only patch the exact array and filter that requested it.
export function reconcileReview(previous: ImportQueueItem[], request: OpenQueue, window: QueueWindow) {
  const base = queueSnapshotOf(previous)
  if (!base || base.revision !== request.base || base.sort !== request.sort ||
      base.query !== request.query || base.states !== request.states) throw queueExpired()
  return window.patch ? applyPatch(previous, base, window, request) : navigation(window, request)
}

function applyPatch(previous: ImportQueueItem[], base: QueueSnapshot, window: QueueWindow, request: OpenQueue): ImportQueueItem[] {
  const patch = window.patch
  if (!patch || patch.base !== base.revision) throw queueExpired()
  if (!patch.removed.length && !patch.entries.length && window.revision === base.revision) {
    const live = queueSnapshotOf(previous)
    if (live && window.cursor && live.query === request.query && live.sort === request.sort) live.focus = focusFor(window, request)
    return previous
  }

  const touched = new Set(patch.removed)
  const hits = new Set<number>()
  const snapshot = { ...base, focus: focusFor(window, request), revision: window.revision, rows: new Map(base.rows) }
  for (const [, [page], matches] of patch.entries) {
    touched.add(page)
    if (matches) hits.add(page)
  }
  for (const page of touched) snapshot.rows.delete(page)
  cacheQueueRows(snapshot, window.items)
  // Most option and matching edits leave every batch in place. Copy the
  // contiguous reference array once and only materialize changed records.
  const stable = !patch.removed.length && touched.size === patch.entries.length &&
    patch.entries.every(([rank, [page]], i) => previous[rank]?.page === page &&
      (!i || patch.entries[i - 1][0] < rank))
  if (stable && (!base.matches || patch.entries.every(([, [page], matches]) => base.matches!.has(page) === matches))) {
    const entries = previous.slice()
    for (const [rank, entry] of patch.entries) entries[rank] = navigationEntry(entry, rank)
    return bindQueue(entries, snapshot)
  }
  // Changed rows already carry final ranks. Merge them into the untouched
  // sequence without shifting the tail for every insertion.
  const entries: ImportQueueItem[] = []
  let changed = 0
  const changes = patch.entries
  function insertChanges() {
    while (changes[changed]?.[0] === entries.length) {
      entries.push(navigationEntry(changes[changed++][1], entries.length))
    }
  }
  for (const item of previous) {
    if (touched.has(item.page)) continue
    if (changed < changes.length) insertChanges()
    entries.push(item.rank === entries.length ? item : { ...item, rank: entries.length })
  }
  insertChanges()
  if (changed !== patch.entries.length) throw new Error('Invalid Last.fm queue rank.')
  if (base.matches) snapshot.matches = queueMatches(entries.filter(({ page }) => touched.has(page) ? hits.has(page) : base.matches?.has(page)).map(item => item.page))
  return bindQueue(entries, snapshot)
}

export async function readQueueWindow(request: Exclude<QueueRequest, OpenQueue>): Promise<QueueWindow> {
  const response = await lastfmGateway.queueView(request)
  if (!('revision' in response) || request.revision !== response.revision) throw queueExpired()
  return response
}

// A keypress can arrive while the effect for the same anchor is loading.
const pendingFocus = new WeakMap<QueueSnapshot, { selected: number; archived: boolean; query: string; result: Promise<ReviewCursor> }>()

export function loadReviewCursor(snapshot: QueueSnapshot, selected: number, archived: boolean): Promise<ReviewCursor> {
  const cached = reviewCursor(snapshot, selected, archived)
  if (cached) return Promise.resolve(cached)
  const { revision, sort, query, states } = snapshot
  const pending = pendingFocus.get(snapshot)
  if (pending && pending.selected === selected && pending.archived === archived && pending.query === query) return pending.result
  const result = readQueueWindow({ kind: 'focus', revision, sort, query, states, selected, archived }).then(({ cursor }) => {
    if (!cursor) throw new Error('Missing Last.fm review cursor.')
    return cursor
  }).finally(() => {
    if (pendingFocus.get(snapshot)?.result === result) pendingFocus.delete(snapshot)
  })
  pendingFocus.set(snapshot, { selected, archived, query, result })
  return result
}

export function displayQueueRow(item: ImportQueueItem, list: ImportQueueItem[]): ImportQueueItem | undefined {
  const snapshot = queueSnapshotOf(list)
  if (!snapshot) return item
  const row = snapshot.rows.get(item.page)
  return row && { ...row, rank: item.rank }
}

export function cacheQueueRows(snapshot: QueueSnapshot, rows: ImportQueueItem[]) {
  // Bound retained labels independently of the number of searches or scrolls.
  if (snapshot.rows.size + rows.length > 512) snapshot.rows.clear()
  for (const row of rows) snapshot.rows.set(row.page, row)
}

export async function resolveQueueRow(item: ImportQueueItem, list: ImportQueueItem[]): Promise<ImportQueueItem> {
  const snapshot = queueSnapshotOf(list)
  const current = displayQueueRow(item, list)
  if (current || !snapshot) return current ?? item
  const { items } = await readQueueWindow({ kind: 'rows', revision: snapshot.revision, pages: [item.page] })
  if (items[0]?.page !== item.page) throw new Error('Missing Last.fm batch.')
  return { ...items[0], rank: item.rank }
}

// Hosts without an exact cached Spotify identity keep the local paged reader.
export async function loadImportQueue(isCurrent: () => boolean, request?: OpenQueue, previous: ImportQueueItem[] = []): Promise<ImportQueueItem[]> {
  // Capture the filter membership before an in-flight search can replace it.
  const snapshot = queueSnapshotOf(previous)
  const base = snapshot && request && snapshot.sort === request.sort && snapshot.query === request.query && snapshot.states === request.states ? { ...snapshot } : undefined
  for (let attempt = 0; attempt < 2; attempt += 1) {
    const items: ImportQueueItem[] = []
    let cursor = 0
    let total: number | undefined
    while (true) {
      if (!isCurrent()) return []
      const page = cursor === 0 && request ? await lastfmGateway.queueView(base ? { ...request, base: base.revision } : request) : await lastfmGateway.queue(cursor, importQueuePageLimit)
      if (!isCurrent()) return []
      if ('revision' in page && request) {
        if (page.patch && base) return applyPatch(previous, base, page, request)
        return navigation(page, request)
      }
      if (!('total' in page)) throw new Error('Unexpected Last.fm queue response.')
      if (page.cursor !== cursor || page.items.length > importQueuePageLimit) throw new Error('Last.fm import queue pagination is invalid.')
      if (total !== undefined && page.total !== total) break
      total ??= page.total
      items.push(...page.items)
      if (page.nextCursor === null) {
        if (items.length === page.total) return items
        break
      }
      if (!Number.isSafeInteger(page.nextCursor) || page.nextCursor <= cursor || page.nextCursor > page.total) throw new Error('Last.fm import queue pagination is invalid.')
      cursor = page.nextCursor
    }
  }
  throw new Error('Last.fm import queue changed while it was loading. Please retry.')
}

