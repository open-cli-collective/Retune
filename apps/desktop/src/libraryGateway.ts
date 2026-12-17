import { tauriInvoker, type Invoker } from './ipc.ts'
import type { BrowseView, DecisionTrack, MetadataValues, Selection, Source, Track, TrackInfo, TrackMergeEdit, TrackMergePreview } from './types.ts'

type BrowseRow = [
  id: number, uri: string, name: string, art: string, alb: string, cat: string,
  discNo: number | null, trackNo: number | null, durationSecs: number, enabled: boolean,
  playCount: number, lastPlayedAt: number | null, addedAt: number | null,
  releaseDate: string | null, kind: string | null, bitrateKbps: number | null,
  overridden: boolean, isLocal: boolean, rating: Track['rating'],
]
type BrowseResponse = Omit<BrowseView, 'tracks'> & { revision: number } & (
  { tracks: BrowseRow[] } | { trackIds: number[] }
)
type QueryMatches = { revision: number; matchingIds: number[] | null; totalSecs: number }
type SourceCache = { view: BrowseView; source: Source; revision: number; positions: Map<number, number> }

function positionOf(cache: SourceCache, id: number): number {
  const index = cache.positions.get(id)
  if (index === undefined) throw new Error('Missing library track')
  return index
}

function orderedMatches(cache: SourceCache, ids: number[]): Track[] {
  const source = cache.view.tracks
  // Small results need only their own positions. For broad queries a linear
  // scan avoids sorting most of the source.
  if (ids.length * 16 < source.length) {
    const positions = ids.map(id => positionOf(cache, id)).sort((a, b) => a - b)
    return positions.map((position, index) => {
      if (positions[index - 1] === position) throw new Error('Duplicate library track')
      return source[position]
    })
  }
  const matches = new Set(ids)
  const tracks = source.filter(track => matches.has(track.id))
  if (tracks.length !== ids.length) throw new Error('Missing library track')
  return tracks
}

function unpackTrack(row: BrowseRow): Track {
  const [id, uri, name, art, alb, cat, discNo, trackNo, durationSecs, enabled, playCount,
    lastPlayedAt, addedAt, releaseDate, kind, bitrateKbps, overridden, isLocal, rating] = row
  return { id, uri, name, art, alb, cat, discNo, trackNo, durationSecs, enabled, playCount,
    lastPlayedAt, addedAt, releaseDate, kind, bitrateKbps, overridden, isLocal, rating }
}

type TrackEdit = Partial<Pick<TrackInfo, 'name' | 'art' | 'alb' | 'cat'>> & {
  ratingChange?: { stars: number | null }
}

export const libraryEvents = {
  changed: 'library-changed',
  localImportStarted: 'local-import-started',
  localImportFailed: 'local-import-failed',
  localDragChanged: 'local-drag-changed',
} as const

export function createLibraryGateway(invoke: Invoker) {
  let cache: SourceCache | undefined
  let latest = 0
  return {
    async browse(source: Source, sel: Selection, query?: string | null): Promise<BrowseView> {
      const request = ++latest
      // Keep the exact map offered by this request, even across overlapping navigations.
      const offered = cache?.source === source ? cache : undefined
      const view = await invoke<BrowseResponse | QueryMatches | BrowseView>('browse', {
        source,
        sel: { cat: sel.cat ?? [], art: sel.art ?? [], alb: sel.alb ?? [] },
        ...(query == null ? {} : { query }),
        ...(offered && { knownRevision: offered.revision }),
      })
      if (!('revision' in view)) return view
      if ('matchingIds' in view) {
        if (offered?.revision !== view.revision) throw new Error('Unexpected library revision')
        if (view.matchingIds === null) return offered.view
        // Rust scans in insertion order. Keep the source's stable browse order.
        const tracks = orderedMatches(offered, view.matchingIds)
        return { ...offered.view, tracks, counts: { ...offered.view.counts, tracks: tracks.length, totalSecs: view.totalSecs } }
      }
      if ('trackIds' in view) {
        const { trackIds, revision, ...rest } = view
        if (offered?.revision !== revision) throw new Error('Unexpected library revision')
        const tracks = trackIds.map(id => offered.view.tracks[positionOf(offered, id)])
        return { ...rest, tracks }
      }
      const { tracks: rows, revision, ...rest } = view
      const tracks = rows.map(unpackTrack)
      const result = { ...rest, tracks }
      if (request === latest) {
        cache = undefined
        if (!query && !sel.cat?.length && !sel.art?.length && !sel.alb?.length
          && tracks.length === view.counts.perSource[source] && tracks.every(track => Number.isSafeInteger(track.id))) {
          const positions = new Map<number, number>()
          tracks.forEach((track, index) => positions.set(track.id, index))
          if (positions.size === tracks.length) cache = { view: result, source, revision, positions }
        }
      }
      return result
    },
    metadataValues: () => invoke<MetadataValues>('metadata_values'),
    genreValues: () => invoke<string[]>('genre_values'),
    getTrack: (id: number) => invoke<TrackInfo>('get_track', { id }),
    mergePreview: (ids: number[], targetUri?: string) => invoke<TrackMergePreview>('get_track_merge', { ids, targetUri: targetUri ?? null }),
    mergeTracks: (ids: number[], targetUri: string, edit: TrackMergeEdit, expectedRevision: string) => invoke<number>('merge_library_tracks', { ids, targetUri, edit, expectedRevision }),
    undoMerge: (id: number) => invoke<void>('undo_track_merge', { id }),
    removeTracks: (ids: number[]) => invoke<void>('remove_retune_tracks', { ids }),
    removedTracks: () => invoke<DecisionTrack[]>('removed_retune_tracks'),
    restoreTrack: (uri: string) => invoke<number>('restore_retune_track', { uri }),
    editTrack: (id: number, edit: TrackEdit) => invoke<void>('edit_track', { id, edit }),
    editTracks: (ids: number[], edit: TrackEdit) => invoke<void>('set_track_infos', { ids, edit }),
    clickTrackStar: (id: number, stars: number) => invoke<void>('click_track_star', { id, stars }),
    setTrackEnabled: (id: number, enabled: boolean) => invoke<void>('set_track_enabled', { id, enabled }),
    setAlbumRating: (source: Source, art: string, alb: string, stars: number | null) => invoke<void>('set_album_rating', { source, art, alb, stars }),
  }
}

export const libraryGateway = createLibraryGateway(tauriInvoker)
