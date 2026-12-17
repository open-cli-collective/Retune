import { replacementIndex } from './rowPatch.ts'
import type { BrowseView, Track } from './types.ts'

const sameValues = (a: string[], b: string[]) =>
  a === b || (a.length === b.length && a.every((value, i) => value === b[i]))

// The shell reads navigation, album and status data. The list subscribes to
// confirmed snapshots. A changed summary requires a new session so the shell
// and list switch together. The overlay count belongs to the full snapshot.
export function createLibraryData(initial: BrowseView) {
  let current = initial
  const listeners = new Set<() => void>()
  const { facets, albumRating, albumRatingArtist, albumRatingAmbiguous } = initial
  const { tracks, totalSecs, perSource } = initial.counts
  return {
    facets, albumRating, albumRatingArtist, albumRatingAmbiguous,
    counts: { tracks, totalSecs, perSource },
    getSnapshot: () => current,
    subscribe(listener: () => void) {
      listeners.add(listener)
      return () => { listeners.delete(listener) }
    },
    update(next: BrowseView) {
      const counts = next.counts
      if (counts.tracks !== tracks || counts.totalSecs !== totalSecs
        || counts.perSource.music !== perSource.music || counts.perSource.podcasts !== perSource.podcasts
        || counts.perSource.audiobooks !== perSource.audiobooks
        || next.albumRating !== albumRating || next.albumRatingArtist !== albumRatingArtist
        || next.albumRatingAmbiguous !== albumRatingAmbiguous
        || !sameValues(next.facets.cats, facets.cats) || !sameValues(next.facets.arts, facets.arts)
        || !sameValues(next.facets.albs, facets.albs)) return false
      if (next !== current) {
        current = next
        for (const listener of listeners) listener()
      }
      return true
    },
  }
}

export type LibraryData = ReturnType<typeof createLibraryData>

function sameLayout(previous: Track[], next: Track[]) {
  if (previous.length !== next.length) return false
  const changed = replacementIndex(previous, next)
  const end = changed === undefined ? next.length : changed + 1
  for (let i = changed ?? 0; i < end; i++) {
    const row = next[i]
    const old = previous[i]
    if (row !== old && (row.id !== old.id || row.uri !== old.uri
      || row.name !== old.name || row.art !== old.art || row.isLocal !== old.isLocal)) return false
  }
  return true
}

const empty: Track[] = []
export function projectTracks(data: LibraryData | null, order?: (rows: Track[]) => Track[]) {
  let previous: Track[] | undefined
  let result: Track[] = empty
  let layout: Track[] = empty

  function getSnapshot() {
    const rows = data?.getSnapshot().tracks ?? empty
    if (previous !== rows) {
      const next = order ? order(rows) : rows
      // The list owns position, accessible labels, drag identity and menu
      // eligibility. Visible cells consume their own current row separately.
      if (!sameLayout(result, next)) layout = next
      result = next
      previous = rows
    }
    return result
  }

  // Subscribe upstream only while this projection has a consumer. A known
  // position can bypass every other row, including the entire viewport.
  type Listener = () => void
  const slots = new Map<number | 'layout', Set<Listener>>()
  let disconnect: (() => void) | undefined
  function subscribe(slot: number | 'layout', listener: Listener) {
    if (!disconnect && data) {
      let published = getSnapshot()
      let publishedLayout = layout
      disconnect = data.subscribe(() => {
        const before = published
        const beforeLayout = publishedLayout
        published = getSnapshot()
        publishedLayout = layout
        if (published === before) return
        if (layout !== beforeLayout) slots.get('layout')?.forEach(notify => notify())
        const changed = replacementIndex(before, published)
        if (changed !== undefined) {
          slots.get(changed)?.forEach(notify => notify())
        } else {
          // Reorders, filtered results and multi-row changes can affect
          // several slots. Only mounted positions need checking.
          for (const [index, listeners] of slots) {
            if (index !== 'layout' && before[index] !== published[index]) listeners.forEach(notify => notify())
          }
        }
      })
    }
    const listeners = slots.get(slot) ?? new Set<Listener>()
    slots.set(slot, listeners)
    listeners.add(listener)
    return () => {
      listeners.delete(listener)
      if (!listeners.size) slots.delete(slot)
      if (!slots.size) {
        disconnect?.()
        disconnect = undefined
      }
    }
  }

  return {
    subscribeLayout: (listener: Listener) => subscribe('layout', listener),
    subscribeRow: (index: number, listener: Listener) => subscribe(index, listener),
    getSnapshot,
    getLayout() {
      getSnapshot()
      return layout
    },
  }
}

export type TrackProjection = ReturnType<typeof projectTracks>
