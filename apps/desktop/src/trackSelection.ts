import { indexPositions } from './trackPositions.ts'

type Rows = readonly { id: number }[]
type SelectedIds = Pick<ReadonlySet<number>, 'size' | 'has' | typeof Symbol.iterator> & { toggle?(id: number): SelectedIds }
export type SelectionUpdate = { ids: number[]; anchor: number | null }
type Snapshot = { ids: SelectedIds; anchor?: number }
type Order = { ids: number[]; positions: NonNullable<ReturnType<typeof indexPositions>> }

// Only range gestures need an index. Old selections pin IDs, never row metadata.
const orders = new WeakMap<Rows, Order>()
function orderFor(rows: Rows) {
  let order = orders.get(rows)
  if (!order) {
    const ids = new Array<number>(rows.length)
    let min = Infinity
    let max = -Infinity
    for (let i = 0; i < rows.length; i++) {
      const id = rows[i].id
      if (!Number.isSafeInteger(id)) return
      ids[i] = id
      min = Math.min(min, id)
      max = Math.max(max, id)
    }
    const positions = indexPositions(rows, min, max)
    if (!positions) return
    order = { ids, positions }
    orders.set(rows, order)
  }
  return order
}

// Repeated keyboard steps and range extensions stay near the last endpoint.
const hints = new WeakMap<Rows, number>()
export function positionOf(rows: Rows, id: number) {
  const order = orders.get(rows)
  if (order) return order.positions.get(id)
  if (!rows.length) return
  const hint = hints.get(rows) ?? 0
  for (let left = hint, right = hint + 1; left >= 0 || right < rows.length; left--, right++) {
    if (left >= 0 && rows[left].id === id) {
      hints.set(rows, left)
      return left
    }
    if (right < rows.length && rows[right].id === id) {
      hints.set(rows, right)
      return right
    }
  }
}

// Only a multi-selection needs the full display order. A keyboard request
// still verifies that a single selected ID belongs to the current view.
export function infoSelection<T extends { id: number }>(rows: readonly T[], ids: SelectedIds, clicked?: number) {
  if (ids.size > 1) return rows.filter((row) => ids.has(row.id))
  if (clicked !== undefined || !ids.size) return []
  const [id] = ids
  const index = positionOf(rows, id)
  return index === undefined ? [] : [rows[index]]
}

function range(order: Order, lo: number, hi: number, removed = new Set<number>(), added = new Set<number>()) {
  return {
    size: hi - lo + 1 - removed.size + added.size,
    has(id: number) {
      const i = order.positions.get(id)
      return (i !== undefined && i >= lo && i <= hi && !removed.has(id)) || added.has(id)
    },
    [Symbol.iterator]() {
      if (!removed.size && !added.size && lo === 0 && hi === order.ids.length - 1) return order.ids.values()
      const ids = order.ids.slice(lo, hi + 1)
      if (removed.size) {
        let write = 0
        for (const id of ids) if (!removed.has(id)) ids[write++] = id
        ids.length = write
      }
      for (const id of added) ids.push(id)
      return ids.values()
    },
    toggle(id: number): SelectedIds {
      // A re-added ID goes at the end, matching Set insertion order.
      if (added.has(id)) {
        const next = new Set(added)
        next.delete(id)
        return range(order, lo, hi, removed, next)
      }
      if (this.has(id)) return range(order, lo, hi, new Set(removed).add(id), added)
      return range(order, lo, hi, removed, new Set(added).add(id))
    },
  }
}

// One session per library navigation. Selection is independent of the renderer
// and of the transport used to obtain the ordered rows.
export function createTrackSelection() {
  let current: Snapshot = { ids: new Set() }
  const listeners = new Set<() => void>()

  function publish(ids: SelectedIds, anchor?: number) {
    current = { ids, anchor }
    for (const listener of listeners) listener()
  }

  function single(id: number) {
    if (current.anchor === id && current.ids.size === 1 && current.ids.has(id)) return
    publish(new Set([id]), id)
  }

  return {
    subscribe(listener: () => void) {
      listeners.add(listener)
      return () => { listeners.delete(listener) }
    },
    getSnapshot: () => current,
    // Only refreshes cross the host boundary. Never expand a large range for IPC.
    refresh() {
      const before = current
      if (!before.ids.size && before.anchor === undefined) return
      const request = before.ids.size <= 256
        ? { ids: [...before.ids], anchor: before.anchor ?? null } : undefined
      return {
        request,
        apply(rows: Rows, update?: SelectionUpdate) {
          if (current !== before) return
          if (request) {
            if (update) publish(new Set(update.ids), update.anchor ?? undefined)
            return
          }
          // For large snapshots intersect locally with the returned projection.
          let anchor: number | undefined
          let count = 0
          for (const row of rows) {
            if (row.id === before.anchor) anchor = row.id
            if (before.ids.has(row.id)) count++
          }
          if (count === before.ids.size && anchor === before.anchor) return
          const visible = new Set(rows.map(row => row.id))
          publish(new Set([...before.ids].filter(id => visible.has(id))), anchor)
        },
      }
    },
    single,
    reset(id?: number) {
      publish(new Set(id === undefined ? [] : [id]))
    },
    all(rows: Rows) {
      const order = orderFor(rows)
      const ids = order ? range(order, 0, rows.length - 1) : new Set(rows.map(row => row.id))
      const anchor = current.anchor
      publish(ids, anchor !== undefined && ids.has(anchor) ? anchor : rows[0]?.id)
    },
    select(rows: Rows, id: number, extend: boolean, toggle: boolean) {
      const { anchor } = current
      if (extend && anchor !== undefined) {
        // Small ranges can avoid indexing a whole layout.
        const order = orders.get(rows)
        const start = positionOf(rows, anchor)
        const end = positionOf(rows, id)
        if (start !== undefined && end !== undefined) {
          const lo = Math.min(start, end)
          const hi = Math.max(start, end)
          const indexed = order ?? (hi - lo > 256 && orderFor(rows))
          if (indexed) return publish(range(indexed, lo, hi), anchor)
          const ids = new Set<number>()
          for (let i = lo; i <= hi; i++) ids.add(rows[i].id)
          publish(ids, anchor)
          return
        }
      }
      if (toggle) {
        if (current.ids.toggle) return publish(current.ids.toggle(id), id)
        const ids = new Set(current.ids)
        if (!ids.delete(id)) ids.add(id)
        publish(ids, id)
      } else single(id)
    },
  }
}

export type TrackSelection = ReturnType<typeof createTrackSelection>
