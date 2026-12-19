import { nativePlaybackUri } from './ui.ts'
import { replaceRow } from './rowPatch.ts'
import { tauriInvoker, type Invoker } from './ipc.ts'
import type { BrowseView, DecisionTrack, MetadataValues, PlaybackTrack, Selection, Source, Track, TrackInfo, TrackMergeEdit, TrackMergePreview } from './types.ts'

type BrowseRow = [
  id: number, uri: string, name: string, art: string | null, alb: string | null, cat: string | null,
  discNo: number | null, trackNo: number | null, durationSecs: number, enabled: boolean,
  playCount: number, lastPlayedAt: number | null, addedAt: number | null,
  releaseDate: string | null, kind: string | null, bitrateKbps: number | null,
  overridden: boolean, isLocal: boolean, rating: Track['rating'],
]
type BrowseResponse = Omit<BrowseView, 'tracks' | 'counts' | 'facets'> & { revision: number } & (
  | (Pick<BrowseView, 'counts' | 'facets'> & { tracks: BrowseRow[] })
  | { trackIds: number[]; facets: Partial<BrowseView['facets']>; counts: Pick<BrowseView['counts'], 'tracks' | 'totalSecs'> }
)
type QueryMatches = { revision: number } & ({ matchingIds: null } | { matchingIds: number[]; totalSecs: number })
type NavigationUpdate = { selectionReset?: 'cat' | 'art' }
type RowUpdates = NavigationUpdate & {
  historyRevision?: number
  queueRevision?: number
  overlay?: { tracks: [id: number, enabled: boolean, rating: Track['rating']][]; overlayEdits: number }
  statsRevision?: number
  playUpdates?: [id: number, playCount: number, lastPlayedAt: number | null][]
}
export type LibraryQueue = { revision: number; order: 'source' | { positions: number[] } }
type SourceCache = { indexed: boolean; excluded: number; statsRevision: number; view: BrowseView; source: Source; revision: number; positions: { get(id: number): number | undefined } }

// Local IDs normally occupy a narrow range even when browse order is shuffled.
// Store one-based positions so zero marks a hole. Sparse imports keep a Map.
function indexTracks(tracks: Track[]): Pick<SourceCache, 'positions' | 'excluded'> | undefined {
  let excluded = 0
  let min = Infinity
  let max = -Infinity
  for (const track of tracks) {
    const id = track.id
    if (!track.enabled || !nativePlaybackUri(track.uri)) excluded++
    if (!Number.isSafeInteger(id)) return
    min = Math.min(min, id)
    max = Math.max(max, id)
  }
  if (tracks.length && max - min < Math.min(tracks.length * 2, 0xffff_ffff)) {
    const slots = new Uint32Array(max - min + 1)
    for (let i = 0; i < tracks.length; i++) {
      const key = tracks[i].id - min
      if (slots[key]) return
      slots[key] = i + 1
    }
    const positions = {
      get(id: number) {
        const slot = Number.isSafeInteger(id) && slots[id - min]
        return slot ? slot - 1 : undefined
      },
    }
    return { positions, excluded }
  }
  const positions = new Map<number, number>()
  tracks.forEach(({ id }, i) => positions.set(id, i))
  if (positions.size === tracks.length) return { positions, excluded }
}

function positionOf(cache: SourceCache, id: number): number {
  const index = cache.positions.get(id)
  if (index === undefined) throw new Error('Missing library track')
  return index
}

function applyUpdates(cache: SourceCache, { statsRevision = 0, playUpdates, overlay }: RowUpdates): SourceCache {
  if (statsRevision === cache.statsRevision && !playUpdates && !overlay) return cache
  if (statsRevision <= cache.statsRevision || !playUpdates) throw new Error('Unexpected playback revision')
  // Keep previous renders and any other in-flight browse on their original snapshot.
  if (!playUpdates.length && !overlay) return { ...cache, statsRevision }
  const single = playUpdates.length + (overlay?.tracks.length ?? 0) === 1
  let tracks = single ? cache.view.tracks : cache.view.tracks.slice()
  function update(index: number, track: Track) {
    if (single) tracks = replaceRow(tracks, index, track)
    else tracks[index] = track
  }
  for (const [id, playCount, lastPlayedAt] of playUpdates) {
    const index = positionOf(cache, id)
    update(index, { ...tracks[index], playCount, lastPlayedAt })
  }
  let excluded = cache.excluded
  for (const [id, enabled, rating] of overlay?.tracks ?? []) {
    const index = positionOf(cache, id)
    if (nativePlaybackUri(tracks[index].uri)) excluded += Number(tracks[index].enabled) - Number(enabled)
    update(index, { ...tracks[index], enabled, rating })
  }
  const counts = overlay ? { ...cache.view.counts, overlayEdits: overlay.overlayEdits } : cache.view.counts
  return { ...cache, excluded, statsRevision, view: { ...cache.view, tracks, counts } }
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

// A null facet repeats the previous row's exact label within this reply.
function facet(value: string | null, previous?: string) {
  if (value !== null) return value
  if (previous === undefined) throw new Error('Missing initial browse facets')
  return previous
}

function unpackTrack(row: BrowseRow, previous?: Track): Track {
  const [id, uri, name, art, alb, cat, discNo, trackNo, durationSecs, enabled, playCount,
    lastPlayedAt, addedAt, releaseDate, kind, bitrateKbps, overridden, isLocal, rating] = row
  return { id, uri, name, art: facet(art, previous?.art), alb: facet(alb, previous?.alb),
    cat: facet(cat, previous?.cat), discNo, trackNo, durationSecs, enabled, playCount,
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
  const history = new Map<Source, { selection: Selection; revision: number }>()
  return {
    playlistCatalog() {
      const snapshot = cache
      if (!snapshot) return
      return {
        version: [snapshot.revision, snapshot.statsRevision] as const,
        track: (id: number) => snapshot.view.tracks[positionOf(snapshot, id)],
      }
    },
    // Only an unchanged, fully playable source can skip filtering and ID scans.
    sourcePlaybackIndex(tracks: readonly PlaybackTrack[], id: number) {
      if (cache?.indexed && !cache.excluded && tracks === cache.view.tracks) return cache.positions.get(id)
    },
    playbackOrder(tracks: readonly PlaybackTrack[]): LibraryQueue | undefined {
      if (!cache?.indexed || !tracks.length) return
      const { revision, view, positions } = cache
      // Only immutable rows from this exact source may use its row numbers.
      if (tracks === view.tracks || (tracks.length === view.tracks.length && tracks.every((track, i) => track === view.tracks[i]))) {
        return { revision, order: 'source' }
      }
      const order: number[] = []
      for (const track of tracks) {
        const position = positions.get(track.id)
        if (position === undefined || view.tracks[position] !== track) return
        order.push(position)
      }
      return { revision, order: { positions: order } }
    },
    async browse(source: Source, sel: Selection, query?: string | null, mode: 'exact' | 'navigate' = 'exact'): Promise<BrowseView & NavigationUpdate> {
      const request = ++latest
      // Keep the exact map offered by this request, even across overlapping navigations.
      const offered = cache?.source === source ? cache : undefined
      // Reducer and input handler build separate objects sharing immutable facet arrays.
      const saved = mode === 'navigate' && history.get(source)
      const token = saved && saved.selection.cat === sel.cat && saved.selection.art === sel.art
        && saved.selection.alb === sel.alb ? saved.revision : undefined
      const load = (revision?: number) => invoke<((BrowseResponse | QueryMatches) & RowUpdates) | BrowseView | { historyMiss: true }>('browse', {
        source,
        sel: revision ?? { cat: sel.cat ?? [], art: sel.art ?? [], alb: sel.alb ?? [] },
        ...(query == null ? {} : { query }),
        ...(mode === 'navigate' && { navigate: true }),
        ...(offered && { knownRevision: offered.revision, knownStats: offered.statsRevision }),
      })
      let response = await load(token)
      if ('historyMiss' in response && token !== undefined) response = await load()
      if ('historyMiss' in response) throw new Error('Unexpected navigation history miss')
      if (!('revision' in response)) return response
      const { revision, queueRevision, historyRevision, selectionReset, statsRevision = 0, playUpdates, overlay, ...view } = response
      if (mode === 'navigate' && request === latest) {
        if (historyRevision !== undefined && !selectionReset) history.set(source, { selection: sel, revision: historyRevision })
        else history.delete(source)
      }
      if (!('tracks' in view)) {
        if (offered?.revision !== revision) throw new Error('Unexpected library revision')
        const updated = applyUpdates(offered, { statsRevision, playUpdates, overlay })
        let result: BrowseView
        if ('matchingIds' in view) {
          result = updated.view
          if (view.matchingIds !== null) {
            const tracks = orderedMatches(updated, view.matchingIds)
            result = { ...result, tracks, counts: { ...result.counts, tracks: tracks.length, totalSecs: view.totalSecs } }
          }
        } else {
          const { trackIds, ...rest } = view
          const tracks = trackIds.map(id => updated.view.tracks[positionOf(updated, id)])
          result = {
            ...rest, tracks,
            facets: { ...updated.view.facets, ...rest.facets },
            counts: { ...updated.view.counts, ...rest.counts },
          }
        }
        if (request === latest) cache = updated
        return selectionReset ? { ...result, selectionReset } : result
      }
      const { tracks: rows, ...rest } = view
      const tracks: Track[] = new Array(rows.length)
      for (let i = 0; i < rows.length; i++) tracks[i] = unpackTrack(rows[i], tracks[i - 1])
      const result = { ...rest, tracks }
      if (request === latest) {
        cache = undefined
        // A repaired request may have returned the complete source. Never
        // store the one-shot correction on the reusable catalog itself.
        const complete = selectionReset === 'cat' || (!sel.cat?.length && (selectionReset === 'art' || (!sel.art?.length && !sel.alb?.length)))
        if (!query && complete
          && tracks.length === view.counts.perSource[source]) {
          const index = indexTracks(tracks)
          if (index) cache = { ...index, indexed: queueRevision === revision, view: result, source, revision, statsRevision }
        }
      }
      return selectionReset ? { ...result, selectionReset } : result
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
