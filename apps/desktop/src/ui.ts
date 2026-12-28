import type { BrowseView, ColumnKey, PlaybackOrigin, PlaybackTrack, PlayOutcome, PlaylistSubject, Selection, Settings, Source, Track } from './types.ts'

export const LIBRARY_DEFAULT_COLUMN_ORDER: ColumnKey[] = ['track', 'name', 'artist', 'album', 'time', 'plays', 'rating', 'genre', 'disc', 'kind', 'bitrate', 'lastPlayed', 'added', 'releaseDate']
export const LIBRARY_DEFAULT_HIDDEN_COLUMNS: ColumnKey[] = ['disc', 'kind', 'bitrate', 'lastPlayed', 'added', 'releaseDate']
export const PLAYLIST_DEFAULT_COLUMN_ORDER: ColumnKey[] = ['name', 'artist', 'album', 'time', 'rating', 'plays', 'genre', 'disc', 'kind', 'bitrate', 'lastPlayed', 'added', 'releaseDate', 'track']
export const PLAYLIST_DEFAULT_HIDDEN_COLUMNS: ColumnKey[] = ['disc', 'kind', 'bitrate', 'lastPlayed', 'added', 'releaseDate', 'track']
export const PLAYLIST_COLUMNS: readonly ColumnKey[] = PLAYLIST_DEFAULT_COLUMN_ORDER

export function isInteractiveShortcutTarget(target: EventTarget | null) {
  if (!(target instanceof Element)) return false
  const contentEditable = target.closest<HTMLElement>('[contenteditable]')
  return Boolean(target.closest('button, a[href], input, textarea, select, summary, [role="button"], [role="link"], [role="menuitem"], [role="menuitemcheckbox"], [role="slider"], [data-keyboard-row]')
    || (contentEditable && contentEditable.contentEditable !== 'false'))
}

export function routeGlobalShortcut(event: KeyboardEvent) {
  const command = event.metaKey || event.ctrlKey
  return command || !isInteractiveShortcutTarget(event.target)
}

export const normalizeZoom = (zoom: number, min: number, max: number) =>
  Math.min(max, Math.max(min, Math.round(zoom * 100) / 100))

export const appliedZoom = (zoom: number, base: number) => zoom * base

export const browseRequestKey = (source: Source, selection: Selection, query: string, scope: 'library' | 'spotify') =>
  JSON.stringify([source, selection.cat ?? [], selection.art ?? [], selection.alb ?? [], scope === 'library' ? query.trim() : ''])

const browseKeyParts = (key: string | undefined): [Source, string[], string[], string[], string] | undefined => {
  if (!key) return undefined
  try {
    const parsed = JSON.parse(key)
    return Array.isArray(parsed) && parsed.length === 5 ? parsed as [Source, string[], string[], string[], string] : undefined
  } catch {
    return undefined
  }
}

const sameValues = (left: string[], right: string[]) => left.length === right.length && left.every((value, index) => value === right[index])

export const browseViewForRequest = <T>(view: T | null, resolvedKey: string | undefined, requestKey: string) => {
  if (resolvedKey === requestKey) return view
  const resolved = browseKeyParts(resolvedKey)
  const requested = browseKeyParts(requestKey)
  return resolved && requested
    && resolved[0] === requested[0]
    && sameValues(resolved[1], requested[1])
    && sameValues(resolved[2], requested[2])
    && sameValues(resolved[3], requested[3]) ? view : null
}

export function browseFacetValues(view: Pick<BrowseView, 'facets'> | null, resolvedKey: string | undefined, requestKey: string, facet: keyof Selection): string[] {
  if (!view) return []
  const resolved = browseKeyParts(resolvedKey)
  const requested = browseKeyParts(requestKey)
  if (!resolved || !requested || resolved[0] !== requested[0]) return []
  if (facet === 'cat') return view.facets.genres
  if (!sameValues(resolved[1], requested[1])) return []
  return facet === 'art' ? view.facets.artists : sameValues(resolved[2], requested[2]) ? view.facets.albums : []
}

export const browseTypeaheadContextKey = (pane: 'track' | keyof Selection, source: Source, selection: Selection, requestKey: string) => pane === 'cat'
  ? JSON.stringify([pane, source])
  : pane === 'art'
    ? JSON.stringify([pane, source, selection.cat ?? []])
    : pane === 'alb'
      ? JSON.stringify([pane, source, selection.cat ?? [], selection.art ?? []])
      : JSON.stringify([pane, requestKey])

export const selectionAfterFacet = (selection: Selection, facet: keyof Selection, values: string[]): Selection =>
  facet === 'cat' ? { cat: values }
    : facet === 'art' ? { cat: selection.cat, art: values }
      : { ...selection, alb: values }

export const rememberSelection = (selections: Record<Source, Selection>, source: Source, selection: Selection) => ({ ...selections, [source]: selection })
export const restoreSelection = (selections: Record<Source, Selection>, source: Source) => selections[source] ?? {}

export const visibleColumnOrder = (order: ColumnKey[], hidden: ColumnKey[]) => order.filter((column) => !hidden.includes(column))
export const playlistOverride = <T>(overrides: Record<string, T>, id: string, value: T, defaultValue: T) => {
  const next = { ...overrides }
  if (JSON.stringify(value) === JSON.stringify(defaultValue)) delete next[id]
  else next[id] = value
  return next
}

export const playlistLayoutFor = (id: string | undefined, settings: Pick<Settings, 'playlistHiddenColumns' | 'playlistColumnOrders' | 'playlistColumnWidths'>) => ({
  hiddenColumns: id !== undefined ? settings.playlistHiddenColumns[id] ?? PLAYLIST_DEFAULT_HIDDEN_COLUMNS : PLAYLIST_DEFAULT_HIDDEN_COLUMNS,
  columnOrder: id !== undefined ? settings.playlistColumnOrders[id] ?? PLAYLIST_DEFAULT_COLUMN_ORDER : PLAYLIST_DEFAULT_COLUMN_ORDER,
  columnWidths: id !== undefined ? settings.playlistColumnWidths[id] ?? {} : {},
})

export const resizedColumnWidth = (startWidth: number, startX: number, clientX: number, scale = 1) =>
  Math.max(28, Math.round((startWidth + clientX - startX) / scale))

export const resizedPaneHeight = (startHeight: number, startY: number, clientY: number, maxHeight: number, zoom: number) =>
  Math.max(90, Math.min(maxHeight, Math.round(startHeight + (clientY - startY) / zoom)))

export const clearedTrackRating = (inherited: number | null) =>
  inherited === null ? null : { stars: inherited, explicit: false }

export const nativePlaybackUri = (uri: string) => uri.startsWith('file:') || uri.startsWith('spotify:')

// Use only the second press. Browsing and single selection must never fetch audio.
export function shouldPreparePlay(event: React.MouseEvent, track: Pick<Track, 'enabled' | 'uri'>) {
  return event.detail === 2 && event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey
    && track.enabled && track.uri.startsWith('spotify:track:') && !(event.target as Element).closest('input,button,[role="button"]')
}

export const playbackQueue = (tracks: readonly PlaybackTrack[], requestedId?: number) =>
  tracks.filter((track) => (track.enabled || track.id === requestedId) && nativePlaybackUri(track.uri))

export const playbackAuthorizationPrompt = (outcome: PlayOutcome | undefined) =>
  typeof outcome === 'object' ? outcome.playbackAuthorizationRequired : null

export const playbackOriginAction = (origin: PlaybackOrigin) => ({ type: 'playingOrigin' as const, origin })

export const isCurrentTrack = (
  playing: { trackId: number | null; uri: string | null } | null,
  track: { id: number | null; uri: string },
) => playing?.uri === track.uri

/** What the library stores as the genre of tracks without one. Only ever shown through `facetLabel`. */
export const UNCATEGORIZED = 'Uncategorized'

export const facetLabel = (label: SourceLabels, facet: keyof Selection, value: string) =>
  facet === 'cat' && value === UNCATEGORIZED ? label.uncategorized : value

// Rust sorts playlists. Every row keeps its place in the Spotify order.
export const playlistRows = <T>(tracks: readonly T[], positions?: readonly number[]) =>
  positions?.map(upstreamIndex => ({ track: tracks[upstreamIndex], upstreamIndex }))
    ?? tracks.map((track, upstreamIndex) => ({ track, upstreamIndex }))

export type KeyedPlaylistRows<T> = {
  playlistId: string
  status: 'loading' | 'ready' | 'error'
  rows: T[]
}

export const loadingPlaylistRows = <T>(playlistId: string): KeyedPlaylistRows<T> => ({ playlistId, status: 'loading', rows: [] })

export const resolvedPlaylistRows = <T>(current: KeyedPlaylistRows<T>, playlistId: string, rows: T[]): KeyedPlaylistRows<T> =>
  current.playlistId === playlistId ? { playlistId, status: 'ready', rows } : current

export const failedPlaylistRows = <T>(current: KeyedPlaylistRows<T>, playlistId: string): KeyedPlaylistRows<T> =>
  current.playlistId === playlistId ? { playlistId, status: 'error', rows: [] } : current

export const currentPlaylistRows = <T>(state: KeyedPlaylistRows<T>, playlistId: string): readonly T[] =>
  state.playlistId === playlistId && state.status === 'ready' ? state.rows : []

export const playlistRowsReady = <T>(state: KeyedPlaylistRows<T>, playlistId: string): boolean =>
  state.playlistId === playlistId && state.status === 'ready'

// Maps positions across a reload by URI and occurrence, so repeated tracks stay
// distinct. Returns undefined when the order did not change.
export function remapPositions(before: readonly { uri: string }[], after: readonly { uri: string }[]) {
  if (before.length === after.length && before.every(({ uri }, index) => uri === after[index].uri)) return
  const positions = new Map<string, number[]>()
  after.forEach(({ uri }, index) => {
    const found = positions.get(uri)
    if (found) found.push(index)
    else positions.set(uri, [index])
  })
  const seen = new Map<string, number>()
  const mapped = before.map(({ uri }) => {
    const occurrence = seen.get(uri) ?? 0
    seen.set(uri, occurrence + 1)
    return positions.get(uri)?.[occurrence]
  })
  return (index: number): number | undefined => mapped[index]
}

export const dialogTabTarget = (current: number, count: number, backward: boolean) => {
  if (!count) return null
  if (current < 0) return backward ? count - 1 : 0
  if (backward && current === 0) return count - 1
  if (!backward && current === count - 1) return 0
  return null
}

// Catalog lists are immutable for a metadata revision. Check ordering once
// because locale-sorted genres and Unicode case mappings can differ from Rust.
const orderedSuggestions = new WeakMap<readonly string[], boolean>()
export function prepareCompletion(values: readonly string[]) {
  if (values.length < 128 || orderedSuggestions.has(values)) return
  let previous = ''
  for (const value of values) {
    const key = value.toLowerCase()
    if (key < previous) {
      orderedSuggestions.set(values, false)
      return
    }
    previous = key
  }
  orderedSuggestions.set(values, true)
}

export function completePrefix(values: readonly string[], typed: string) {
  const prefix = typed.toLowerCase()
  if (!orderedSuggestions.get(values)) {
    return values.find((value) => value.length > typed.length && value.toLowerCase().startsWith(prefix))
  }
  let low = 0
  let high = values.length
  while (low < high) {
    const middle = Math.floor((low + high) / 2)
    if (values[middle].toLowerCase() < prefix) low = middle + 1
    else high = middle
  }
  for (let i = low; i < values.length; i++) {
    if (!values[i].toLowerCase().startsWith(prefix)) break
    if (values[i].length > typed.length) return values[i]
  }
}

export const overlayEditTargets = (tracks: readonly { id: number | null; uri: string }[]) => ({
  ids: [...new Set(tracks.flatMap((track) => track.id === null ? [] : [track.id]))],
  missingUris: [...new Set(tracks.filter((track) => track.id === null).map((track) => track.uri))],
})

export const COLUMN_SPECS: Record<ColumnKey, { width: string; numeric?: boolean }> = {
  disc: { width: '34px', numeric: true }, track: { width: '34px', numeric: true }, name: { width: 'minmax(160px, 1.6fr)' }, time: { width: '52px', numeric: true }, artist: { width: '1.1fr' },
  album: { width: '1.1fr' }, genre: { width: '.9fr' }, rating: { width: '84px' }, plays: { width: '48px', numeric: true }, kind: { width: '140px' },
  bitrate: { width: '64px', numeric: true }, lastPlayed: { width: '88px', numeric: true }, added: { width: '88px', numeric: true }, releaseDate: { width: '88px', numeric: true },
}

export const trackColumnHeadings = (label: SourceLabels): Record<ColumnKey, string> => ({
  disc: 'Disc', track: '#', name: label.item[0].toUpperCase() + label.item.slice(1), time: 'Time', artist: label.facets[1], album: label.facets[2], genre: label.facets[0], rating: 'Rating', plays: 'Plays', kind: 'Kind', bitrate: 'Bit Rate', lastPlayed: 'Last Played', added: 'Date Added', releaseDate: 'Release Date',
})

export const trackGridColumns = (columns: ColumnKey[], widths: Partial<Record<ColumnKey, number>>, leading = '16px') =>
  `${leading} ${columns.map((column) => widths[column] === undefined ? COLUMN_SPECS[column].width : `${widths[column]}px`).join(' ')}`

export const moveBefore = <T>(items: T[], item: T, target?: T) => {
  if (!items.includes(item) || item === target) return items
  const next = items.filter((candidate) => candidate !== item)
  const index = target === undefined ? next.length : next.indexOf(target)
  if (index < 0) return items
  next.splice(index, 0, item)
  return next
}

export const moveToIndex = <T>(items: T[], item: T, target: number) => {
  const source = items.indexOf(item)
  if (source < 0) return items
  const next = items.filter((candidate) => candidate !== item)
  next.splice(Math.max(0, Math.min(target - (source < target ? 1 : 0), next.length)), 0, item)
  return next
}

export const insertionIndexAtY = (midpoints: number[], clientY: number) => {
  const index = midpoints.findIndex((midpoint) => clientY < midpoint)
  return index < 0 ? midpoints.length : index
}

export const mergeByUri = <T extends { uri: string }>(current: T[], incoming: T[]) => {
  const seen = new Set(current.map((item) => item.uri))
  return [...current, ...incoming.filter((item) => {
    if (seen.has(item.uri)) return false
    seen.add(item.uri)
    return true
  })]
}

export type RequestGeneration = { current: number }

export const beginRequestGeneration = (generation: RequestGeneration) => ++generation.current

export const isCurrentRequestGeneration = (request: number, generation: RequestGeneration) => request === generation.current

export async function loadCurrentGeneration<T>(generation: RequestGeneration, load: () => Promise<T>, apply: (value: T) => void, fail: (error: unknown) => void) {
  const request = beginRequestGeneration(generation)
  try {
    const value = await load()
    if (isCurrentRequestGeneration(request, generation)) apply(value)
  } catch (error) {
    if (isCurrentRequestGeneration(request, generation)) fail(error)
  }
}

export const cancelTrackInfoLoad = (generation: RequestGeneration) => { generation.current += 1 }

export const entityRequestGeneration = (generations: Map<string, RequestGeneration>, key: string) => {
  const current = generations.get(key) ?? { current: 0 }
  generations.set(key, current)
  return current
}

export const beginPendingEntity = (pending: Set<string>, key: string) => {
  if (pending.has(key)) return false
  pending.add(key)
  return true
}

export const pendingEntities = (pending: Set<string>) => new Set(pending)

export function subscribeArtwork(load: () => Promise<string | ArrayBuffer | number[] | null>, show: (url: string | null) => void) {
  let active = true
  let owned: string | undefined
  void loadArtwork(load).then(value => {
    if (!active) return
    if (value === null || typeof value === 'string') return show(value)
    // Tauri's message fallback can deliver a byte array instead of an ArrayBuffer.
    const bytes = Array.isArray(value) ? new Uint8Array(value) : value
    owned = URL.createObjectURL(new Blob([bytes]))
    show(owned)
  })
  return () => {
    active = false
    if (owned) URL.revokeObjectURL(owned)
  }
}

export async function loadArtwork<T>(load: () => Promise<T>) {
  try {
    return await load()
  } catch {
    return null
  }
}

export const menuPosition = (x: number, y: number, width: number, height: number, viewportWidth: number, viewportHeight: number, zoom: number, margin = 6) => {
  const left = Math.max(margin, Math.min(x, viewportWidth - width - margin))
  const preferredTop = y + height + margin <= viewportHeight ? y : y - height
  const top = Math.max(margin, Math.min(preferredTop, viewportHeight - height - margin))
  return { left: left / zoom, top: top / zoom }
}

export const contiguousRange = (indices: number[]) => {
  const sorted = [...indices].sort((left, right) => left - right)
  return sorted.length && sorted.every((row, offset) => row === sorted[0] + offset)
    ? { start: sorted[0], length: sorted.length }
    : undefined
}

export const SYNTHETIC_BASE = 2 ** 40

export const playlistSubjectOf = (tracks: readonly { name: string; uri: string; playlistUri?: string }[]): PlaylistSubject => ({
  kind: 'tracks',
  label: tracks.length === 1 ? `Track · ${tracks[0].name}` : `${tracks.length} tracks`,
  uris: tracks.map((track) => track.playlistUri ?? track.uri),
})

export const hasLocalTracks = (subject: PlaylistSubject) => subject.kind === 'tracks'
  ? subject.uris.some((uri) => uri.startsWith('file:'))
  : subject.albumUri.startsWith('file:')

export const labels = {
  music: { facets: ['Genre', 'Artist', 'Album'], item: 'song', uncategorized: 'No Genre', icons: '♪', name: 'Music' },
  podcasts: { facets: ['Category', 'Podcaster', 'Show'], item: 'episode', uncategorized: 'Uncategorized', icons: '🎙', name: 'Podcasts' },
  audiobooks: { facets: ['Category', 'Author', 'Book'], item: 'chapter', uncategorized: 'Uncategorized', icons: '📖', name: 'Audiobooks' },
} as const

export type SourceLabels = (typeof labels)[Source]

export function formatTime(seconds: number) {
  const hours = Math.floor(seconds / 3600)
  const minutes = Math.floor((seconds % 3600) / 60)
  const secs = Math.floor(seconds % 60)
  return hours
    ? `${hours}:${String(minutes).padStart(2, '0')}:${String(secs).padStart(2, '0')}`
    : `${minutes}:${String(secs).padStart(2, '0')}`
}
