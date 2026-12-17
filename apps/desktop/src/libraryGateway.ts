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
type SourceCache = { source: Source; revision: number; tracks: Map<number, Track> }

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
      const view = await invoke<BrowseResponse | BrowseView>('browse', {
        source,
        sel: { cat: sel.cat ?? [], art: sel.art ?? [], alb: sel.alb ?? [] },
        ...(query == null ? {} : { query }),
        ...(offered && { knownRevision: offered.revision }),
      })
      if (!('revision' in view)) return view
      if ('trackIds' in view) {
        const { trackIds, revision, ...rest } = view
        if (offered?.revision !== revision) throw new Error('Unexpected library revision')
        const tracks = trackIds.map(id => {
          const track = offered.tracks.get(id)
          if (!track) throw new Error('Missing library track')
          return track
        })
        return { ...rest, tracks }
      }
      const { tracks: rows, revision, ...rest } = view
      const tracks = rows.map(unpackTrack)
      if (request === latest) {
        cache = undefined
        if (tracks.length === view.counts.perSource[source] && tracks.every(track => Number.isSafeInteger(track.id))) {
          const byId = new Map<number, Track>()
          for (const track of tracks) byId.set(track.id, track)
          if (byId.size === tracks.length) cache = { source, revision, tracks: byId }
        }
      }
      return { ...rest, tracks }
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
