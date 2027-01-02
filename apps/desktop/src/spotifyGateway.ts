import { libraryGateway } from './libraryGateway.ts'
import { createProgressChannel, tauriInvoker, type Invoker } from './ipc.ts'
import type { AlbumPageView, ArtistAlbumsPage, ArtistPageView, ConnectionState, PlaylistListView, PlaylistTrack, SpotifyNavEntry, SpotifyResults, SpotifySyncStatus, TrackSort } from './types.ts'

export type SpotifyRouteAction = { kind: 'open'; entry: SpotifyNavEntry } | { kind: 'back' } | { kind: 'restore'; uri: string }
export type SpotifyRoute = {
  navigation: SpotifyNavEntry[]
  backTo: 'library' | 'results' | SpotifyNavEntry['kind']
  reveal: string | null
  close: boolean
}

export type ShadowProgress = { completed: number; total: number }
const progressArgs = (handler?: (progress: ShadowProgress) => void) => ({ progress: createProgressChannel(handler ?? (() => {})) })

export type SpotifyUpdate =
  | { kind: 'artist'; id: string; following: boolean }
  | { kind: 'album'; uri: string; saved: boolean }
  | { kind: 'track'; uri: string; saved: boolean; trackId: number | null; removedId: number | null; enabled: boolean }

export type SpotifyChange = { sessionRevision: number; update: SpotifyUpdate }

export const spotifyEvents = {
  changed: 'spotify-changed',
  connectionChanged: 'connection-changed',
  syncProgress: 'sync-progress',
  syncProgressCount: 'sync-progress-count',
  syncStatusChanged: 'spotify-sync-status-changed',
  playlistsChanged: 'playlists-changed',
} as const

type ExternalTrack = [
  uri: string, name: string, artist: string, album: string, durationSecs: number,
  discNo: number | null, trackNo: number | null, releaseDate: string | null,
]

function externalTrack([uri, name, artist, album, durationSecs, discNo, trackNo, releaseDate]: ExternalTrack): PlaylistTrack {
  return {
    id: null, uri, name, artist, album, genre: '', discNo, trackNo, durationSecs, enabled: true,
    playCount: 0, lastPlayedAt: null, addedAt: null, releaseDate, kind: null,
    bitrateKbps: null, overridden: false, isLocal: false, rating: null,
  }
}

type PlaylistWireRow = PlaylistTrack | ExternalTrack | number
export type PlaylistQueue = { id: string; generation: number; metadata: number; positions?: number[] }
type PlaylistRows = { revision: string; rows: PlaylistTrack[] }
const maxPlaylists = 8
const maxRows = 25_000

export function createSpotifyGateway(invoke: Invoker, getCatalog: typeof libraryGateway.playlistCatalog = () => undefined) {
  const recent = new Map<string, PlaylistRows>()
  const queues = new WeakMap<readonly PlaylistTrack[], PlaylistQueue>()
  async function playlistTracks(id: string, onPreview?: (tracks: PlaylistTrack[]) => void) {
    const cached = recent.get(id)
    // Hold the exact offered snapshot across IPC, including any concurrent browse.
    const catalog = getCatalog()
    const decode = (row: PlaylistWireRow) => {
      if (Array.isArray(row)) return externalTrack(row)
      if (typeof row !== 'number') return row
      if (!catalog) throw new Error('Missing playlist catalog')
      return catalog.track(row)
    }
    const preview = onPreview && !cached
      ? createProgressChannel<PlaylistWireRow[]>(rows => onPreview(rows.map(decode)))
      : undefined
    const reply = await invoke<{ revision: string; queue?: PlaylistQueue; rows: PlaylistWireRow[] | null }>(
      'playlist_tracks', { id, ...(cached && { known: cached.revision }), ...(catalog && { catalog: catalog.version }), ...(preview && { preview }) },
    )
    // Only complete replies can enter the cache.
    const entry = reply.rows === null ? cached : { revision: reply.revision, rows: reply.rows.map(decode) }
    if (!entry || entry.revision !== reply.revision) throw new Error('Invalid playlist revision')
    if (recent.get(id) === cached) {
      recent.delete(id)
      if (entry.rows.length <= maxRows) {
        recent.set(id, entry)
        let count = 0
        for (const list of recent.values()) count += list.rows.length
        for (const [key, list] of recent) {
          if (count <= maxRows && recent.size <= maxPlaylists) break
          count -= list.rows.length
          recent.delete(key)
        }
      }
    }
    if (reply.queue?.id === id) queues.set(entry.rows, reply.queue)
    return entry.rows
  }

  return {
    connectionState: () => invoke<ConnectionState>('connection_state'),
    connect: () => invoke<void>('connect_spotify'),
    startSignIn: () => invoke<void>('start_spotify_sign_in'),
    authorizePlayback: () => invoke<void>('authorize_spotify_playback'),
    sync: () => invoke<void>('sync_from_spotify'),
    syncStatus: () => invoke<SpotifySyncStatus>('spotify_sync_status'),
    route: (query: string, navigation: SpotifyNavEntry[], action: SpotifyRouteAction) =>
      invoke<SpotifyRoute>('resolve_spotify_route', { route: { query, navigation, action } }),
    search: (query: string, offset: number) => invoke<SpotifyResults>('spotify_search', { query, offset }),
    albumPage: (uri: string) => invoke<AlbumPageView>('spotify_album_page', { uri }),
    artistPage: (artistId: string) => invoke<ArtistPageView>('spotify_artist_page', { artistId }),
    artistFollowing: (artistId: string) => invoke<boolean>('spotify_artist_following', { artistId }),
    artistAlbums: (artistId: string, offset: number) => invoke<ArtistAlbumsPage>('spotify_artist_albums', { artistId, offset }),
    followArtist: (artistId: string, follow: boolean) => invoke<void>('spotify_follow_artist', { artistId, follow }),
    addAlbum: (album: { uri: string; name: string; artist: string }) => invoke<void>('add_spotify_album', album),
    removeAlbum: (uri: string) => invoke<void>('remove_spotify_album', { uri }),
    addTrack: (uri: string) => invoke<void>('add_spotify_track', { uri }),
    addTracks: (uris: string[]) => invoke<number[]>('add_spotify_tracks', { uris }),
    removeTrack: (uri: string) => invoke<void>('remove_spotify_track', { uri }),
    artwork: (uri: string, minWidth: number) => invoke<string | ArrayBuffer | number[] | null>('track_artwork', { uri, minWidth }),
    resolveTrackDestination: (uri: string, destination: 'album' | 'artist') => invoke<SpotifyNavEntry>('resolve_spotify_track_destination', { uri, destination }),
    playlists: (uris?: string[]) => uris === undefined
      ? invoke<PlaylistListView[]>('playlists_list')
      : invoke<PlaylistListView[]>('playlists_list', { uris }),
    createPlaylist: (name: string) => invoke<PlaylistListView>('playlist_create', { name }),
    unfollowPlaylist: (id: string) => invoke<void>('playlist_unfollow', { id }),
    reorderPlaylists: (ids: string[]) => invoke<void>('reorder_playlists', { ids }),
    discoverShadows: () => invoke<import('./types').ShadowCandidate[]>('discover_shadow_playlists'),
    shadowPlaylist: (id: string, account?: string, progress?: (update: ShadowProgress) => void) => invoke<void>('shadow_playlist', { id, account: account ?? null, ...progressArgs(progress) }),
    stopShadowing: (id: string) => invoke<void>('stop_shadowing_playlist', { id }),
    refreshShadows: (id?: string, force = false, progress?: (update: ShadowProgress) => void) => invoke<void>('refresh_shadow_playlists', { id: id ?? null, force, ...progressArgs(progress) }),
    playlistTracks,
    async playlistOrder(rows: readonly PlaylistTrack[], sort: TrackSort) {
      const queue = queues.get(rows)
      if (!queue) throw new Error('Unknown playlist rows')
      return invoke<number[]>('playlist_order', { queue, sort })
    },
    playlistQueue: (rows: readonly PlaylistTrack[]) => queues.get(rows),
    addToPlaylist: (id: string, uris: string[]) => invoke<void>('playlist_add', { id, uris }),
    addAlbumToPlaylist: (id: string, albumUri: string, albumLabel: string) => invoke<void>('playlist_add_album', { id, albumUri, albumLabel }),
    reorderPlaylist: (id: string, rangeStart: number, insertBefore: number, rangeLength: number, generation?: number) => invoke<void>('playlist_reorder', { id, rangeStart, insertBefore, rangeLength, ...(generation === undefined ? {} : { generation }) }),
    removeFromPlaylist: (id: string, indices: number[], generation?: number) => invoke<void>('playlist_remove', { id, indices, ...(generation === undefined ? {} : { generation }) }),
    openPlaylist: (id: string, target: 'app' | 'web') => invoke<void>('open_spotify_playlist', { id, target }),
  }
}

export const spotifyGateway = createSpotifyGateway(tauriInvoker, libraryGateway.playlistCatalog)
