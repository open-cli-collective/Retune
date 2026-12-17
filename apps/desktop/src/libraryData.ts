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

const empty: Track[] = []
export function projectTracks(data: LibraryData | null, order?: (rows: Track[]) => Track[]) {
  let previous: Track[] | undefined
  let result: Track[] = empty
  return {
    subscribe: data?.subscribe ?? (() => () => {}),
    getSnapshot() {
      const rows = data?.getSnapshot().tracks ?? empty
      if (previous !== rows) {
        result = order ? order(rows) : rows
        previous = rows
      }
      return result
    },
  }
}

export type TrackProjection = ReturnType<typeof projectTracks>
