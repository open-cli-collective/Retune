type Rows = readonly { id: number }[]
type Snapshot = { ids: ReadonlySet<number>; anchor?: number }

// One session per library navigation. Selection is independent of the renderer
// and of the transport used to obtain the ordered rows.
export function createTrackSelection() {
  let current: Snapshot = { ids: new Set() }
  const listeners = new Set<() => void>()

  function publish(ids: Set<number>, anchor?: number) {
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
    single,
    reset(id?: number) {
      publish(new Set(id === undefined ? [] : [id]))
    },
    all(rows: Rows) {
      const ids = new Set(rows.map(row => row.id))
      const anchor = current.anchor
      publish(ids, anchor !== undefined && ids.has(anchor) ? anchor : rows[0]?.id)
    },
    select(rows: Rows, id: number, extend: boolean, toggle: boolean) {
      const { anchor } = current
      if (extend && anchor !== undefined) {
        const start = rows.findIndex(row => row.id === anchor)
        const end = rows.findIndex(row => row.id === id)
        if (start >= 0 && end >= 0) {
          const ids = new Set<number>()
          for (let i = Math.min(start, end); i <= Math.max(start, end); i++) ids.add(rows[i].id)
          publish(ids, anchor)
          return
        }
      }
      if (toggle) {
        const ids = new Set(current.ids)
        if (!ids.delete(id)) ids.add(id)
        publish(ids, id)
      } else single(id)
    },
  }
}

export type TrackSelection = ReturnType<typeof createTrackSelection>
