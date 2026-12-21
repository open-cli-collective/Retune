import { displayPositions } from './orderedView.ts'
import type { SelectionUpdate } from './trackSelection.ts'
import { indexPositions } from './trackPositions.ts'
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
type QueryMatches = { revision: number; sourceOrdered?: boolean; displayOrdered?: boolean } & ({ matchingIds: null } | { matchingIds: number[]; totalSecs: number })
type NavigationUpdate = { trackSelection?: SelectionUpdate; selectionReset?: 'cat' | 'art' }
type RowUpdates = NavigationUpdate & {
  historyRevision?: number
  queueRevision?: number
  overlay?: { tracks: [id: number, enabled: boolean, rating: Track['rating']][]; overlayEdits: number }
  statsRevision?: number
  playUpdates?: [id: number, playCount: number, lastPlayedAt: number | null][]
}
export type LibraryQueue = { revision: number; order: 'source' | { positions: number[] } | { display: number } }
type SourceCache = { indexed: boolean; excluded: number; statsRevision: number; view: BrowseView; source: Source; revision: number; positions: { get(id: number): number | undefined } }

function indexTracks(tracks: Track[]) {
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
  const positions = indexPositions(tracks, min, max)
  if (positions) return { positions, excluded }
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
  let suggestions: (MetadataValues & { revision: number }) | undefined
  let suggestionRequest = 0
  let cache: SourceCache | undefined
  let latest = 0
  let publishing = Promise.resolve()
  const displays = new WeakMap<Track[], { rule: string; rows: Track[] }>()
  let display: { revision: number; rule: string; stats?: number; token?: number } | undefined
  const history = new Map<Source, { selection: Selection; revision: number }>()
  return {
    // The host owns locale collation. Only a whole indexed source can
    // establish a stable order for every future text refinement.
    async publishDisplay(input: Track[], sorted: Track[], rule: string, mutable: boolean) {
      if (!cache?.indexed || input !== cache.view.tracks || !input.length) return
      const { revision, statsRevision } = cache
      const stats = mutable ? statsRevision : undefined
      const positions = displayPositions(input, sorted)
      if (!positions) return
      displays.set(input, { rule, rows: sorted })
      if (display?.revision === revision && display.rule === rule && display.stats === stats) return
      const pending = { revision, rule, stats }
      display = pending
      // Rust holds one slot. Serialize publication so a late sort cannot
      // displace the handle already offered to playback by a newer sort.
      publishing = publishing.then(async () => {
        if (display !== pending) return
        try {
          const token = await invoke<number | null>('set_library_display_order', { revision, stats, positions })
          if (display === pending) display = token == null ? undefined : { ...pending, token }
        } catch {
          // An unavailable handle leaves explicit positions usable.
          if (display === pending) display = undefined
        }
      })
      await publishing
    },
    displayRows(input: Track[], rule: string) {
      const entry = displays.get(input)
      return entry?.rule === rule ? entry.rows : undefined
    },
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
      if (!cache?.indexed || cache.excluded) return
      const position = cache.positions.get(id)
      if (position === undefined || tracks === cache.view.tracks) return position
      const index = displayPositions<PlaybackTrack>(cache.view.tracks, tracks)?.indexOf(position)
      if (index !== undefined && index >= 0) return index
    },
    playbackOrder(tracks: readonly PlaybackTrack[]): LibraryQueue | undefined {
      if (!cache?.indexed || !tracks.length) return
      const { revision, view, positions } = cache
      const sorted = displayPositions<PlaybackTrack>(view.tracks, tracks)
      if (sorted) {
        const current = displays.get(view.tracks)
        if (display?.token && display.revision === revision && current?.rows === tracks
          && display.rule === current.rule && (display.stats === undefined || display.stats === cache.statsRevision)) {
          return { revision, order: { display: display.token } }
        }
        return { revision, order: { positions: sorted } }
      }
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
    async browse(source: Source, sel: Selection, query?: string | null, mode: 'exact' | 'navigate' = 'exact', selection?: SelectionUpdate, rule?: string): Promise<BrowseView & NavigationUpdate> {
      const request = ++latest
      // Keep the exact map offered by this request, even across overlapping navigations.
      const offered = cache?.source === source ? cache : undefined
      // Reducer and input handler build separate objects sharing immutable facet arrays.
      const saved = mode === 'navigate' && history.get(source)
      const token = saved && saved.selection.cat === sel.cat && saved.selection.art === sel.art
        && saved.selection.alb === sel.alb ? saved.revision : undefined
      const ordered = query && offered && display?.rule === rule && display?.revision === offered.revision
        && display.token && (display.stats === undefined || display.stats === offered.statsRevision) ? display : undefined
      const load = (revision?: number) => invoke<((BrowseResponse | QueryMatches) & RowUpdates) | BrowseView | { historyMiss: true }>('browse', {
        source,
        sel: revision ?? { cat: sel.cat ?? [], art: sel.art ?? [], alb: sel.alb ?? [] },
        ...(query == null ? {} : { query }),
        ...(mode === 'navigate' && { navigate: ordered ? { displayRevision: ordered.token, selection } : selection ?? true }),
        ...(offered && { knownRevision: offered.revision, knownStats: offered.statsRevision }),
      })
      let response = await load(token)
      if ('historyMiss' in response && token !== undefined) response = await load()
      if ('historyMiss' in response) throw new Error('Unexpected navigation history miss')
      if (!('revision' in response)) return response
      const { revision, queueRevision, historyRevision, selectionReset, trackSelection, statsRevision = 0, playUpdates, overlay, ...view } = response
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
            let tracks: Track[]
            if (ordered && view.displayOrdered && (ordered.stats === undefined || statsRevision === ordered.stats)) {
              // One ID sequence carries both the visible order and membership.
              // Preserve canonical input for ties if the sort changes mid-search.
              const source = updated.view.tracks
              const selected = new Uint8Array(source.length)
              const rows = view.matchingIds.map(id => {
                const i = positionOf(updated, id)
                if (selected[i]) throw new Error('Duplicate library track')
                selected[i] = 1
                return source[i]
              })
              tracks = new Array(rows.length)
              for (let i = 0, j = 0; i < selected.length; i++) if (selected[i]) tracks[j++] = source[i]
              displays.set(tracks, { rule: ordered.rule, rows })
            } else {
              let previous = -1
              tracks = view.sourceOrdered ? view.matchingIds.map(id => {
                const index = positionOf(updated, id)
                if (index <= previous) throw new Error('Invalid library source order')
                previous = index
                return updated.view.tracks[index]
              }) : orderedMatches(updated, view.matchingIds)
            }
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
        return selectionReset || trackSelection ? { ...result, selectionReset, trackSelection } : result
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
      return selectionReset || trackSelection ? { ...result, selectionReset, trackSelection } : result
    },
    async metadataValues(): Promise<MetadataValues> {
      const request = ++suggestionRequest
      const offered = suggestions
      const values = await invoke<(MetadataValues & { revision: number }) | null>(
        'metadata_values', offered ? { knownRevision: offered.revision } : undefined,
      )
      if (values == null) {
        if (!offered) throw new Error('Missing initial metadata suggestions')
        return offered
      }
      if (request === suggestionRequest) suggestions = values
      return values
    },
    genreValues: async () => (await invoke<string[] | null>('genre_values')) ?? [],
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
