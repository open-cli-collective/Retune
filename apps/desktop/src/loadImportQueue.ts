import { lastfmGateway } from './lastfmGateway.ts'
import type { ImportQueueItem, QueueRequest, QueueSnapshot, QueueWindow } from './lastfmImportState.ts'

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

function navigation(window: QueueWindow, request: OpenQueue): ImportQueueItem[] {
  if (!window.index) throw new Error('Missing Last.fm queue index.')
  const snapshot: QueueSnapshot = {
    revision: window.revision, sort: request.sort, query: request.query,
    matches: queueMatches(window.matches),
    rows: new Map(window.items.map(item => [item.page, item])),
  }
  return window.index.map(([page, playCount, importedPlayCount = 0, remainingPlayCount = playCount, status, archived = false, remaining = true], rank) => ({
    snapshot, rank, page, playCount, importedPlayCount, remainingPlayCount, status, archived, remaining,
    artist: '', album: '', latest: 0, sourceCount: 0, albumEntities: 0, trackEntities: 0,
  }))
}

export async function readQueueWindow(request: Exclude<QueueRequest, OpenQueue>): Promise<QueueWindow> {
  const response = await lastfmGateway.queueView(request)
  if (!('revision' in response) || request.revision !== response.revision) throw new Error('Last.fm queue snapshot expired.')
  return response
}

export function displayQueueRow(item: ImportQueueItem): ImportQueueItem | undefined {
  if (!item.snapshot) return item
  const row = item.snapshot.rows.get(item.page)
  return row && { ...row, snapshot: item.snapshot, rank: item.rank }
}

export function cacheQueueRows(snapshot: QueueSnapshot, rows: ImportQueueItem[]) {
  // Bound retained labels independently of the number of searches or scrolls.
  if (snapshot.rows.size + rows.length > 512) snapshot.rows.clear()
  for (const row of rows) snapshot.rows.set(row.page, row)
}

export async function resolveQueueRow(item: ImportQueueItem): Promise<ImportQueueItem> {
  const current = displayQueueRow(item)
  if (current || !item.snapshot) return current ?? item
  const { items } = await readQueueWindow({ kind: 'rows', revision: item.snapshot.revision, pages: [item.page] })
  if (items[0]?.page !== item.page) throw new Error('Missing Last.fm batch.')
  return { ...items[0], snapshot: item.snapshot, rank: item.rank }
}

// Hosts without an exact cached Spotify identity keep the local paged reader.
export async function loadImportQueue(isCurrent: () => boolean, request?: OpenQueue): Promise<ImportQueueItem[]> {
  for (let attempt = 0; attempt < 2; attempt += 1) {
    const items: ImportQueueItem[] = []
    let cursor = 0
    let total: number | undefined
    while (true) {
      if (!isCurrent()) return []
      const page = cursor === 0 && request ? await lastfmGateway.queueView(request) : await lastfmGateway.queue(cursor, importQueuePageLimit)
      if (!isCurrent()) return []
      if ('revision' in page && request) return navigation(page, request)
      if (!('cursor' in page)) throw new Error('Unexpected Last.fm queue response.')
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

