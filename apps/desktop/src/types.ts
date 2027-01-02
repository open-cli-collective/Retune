import type { UserMessage } from './messages.ts'

export type Source = 'music' | 'podcasts' | 'audiobooks'
export type Theme = 'light' | 'dark' | 'system'
export type PlaybackBackend = 'connect' | 'local'
export type PlayThresholdPercent = 50 | 75 | 90 | 100
export type RepeatMode = 'off' | 'all' | 'one'
export type BrowserPanes = { cat: boolean; art: boolean; alb: boolean }
export type ColumnKey = 'name' | 'artist' | 'album' | 'disc' | 'track' | 'time' | 'rating' | 'genre' | 'plays' | 'kind' | 'bitrate' | 'lastPlayed' | 'added' | 'releaseDate'
export type Selection = { cat?: string[]; art?: string[]; alb?: string[] }
export type ActivePane = 'track' | keyof Selection

export type Settings = {
  theme: Theme
  /** The language chosen for the interface, or null for the system's. */
  language: string | null
  zoom: number
  zebra: boolean
  plCollapsed: boolean
  browserVisible: boolean
  browserPanes: BrowserPanes
  columnOrder: ColumnKey[]
  columnWidths: Partial<Record<ColumnKey, number>>
  hiddenColumns: ColumnKey[]
  playlistHiddenColumns: Record<string, ColumnKey[]>
  playlistColumnOrders: Record<string, ColumnKey[]>
  playlistColumnWidths: Record<string, Partial<Record<ColumnKey, number>>>
  sortColumn: ColumnKey | null
  sortDesc: boolean
  ignoreLeadingThe: boolean
  autoAddSpotifyLibrary: boolean
  autoConnect: boolean
  spotifyClientId: string
  playbackBackend: PlaybackBackend
  repeat: RepeatMode
  shuffle: boolean
  volume: number
  streamingBitrate: number
  normalizeVolume: boolean
  gapless: boolean
  audioCacheGb: number
  playThresholdPercent: PlayThresholdPercent
  lastfmScrobbling: boolean
}

/** `otherQualityBytes` is the part not played at the requested streaming quality. */
export type AudioCacheUsage = { bytes: number; otherQualityBytes: number }

export type TrackSort = { column: ColumnKey | null; desc: boolean; ignoreLeadingThe: boolean }
export type SettingsPatch = Partial<Omit<Settings, 'repeat' | 'shuffle' | 'volume'>>
export type Appearance = Pick<Settings, 'theme' | 'language'>

export type ConnectionState = { sessionRevision?: number; connected: boolean; needsReauth: boolean; playbackAuthorized: boolean; missingScopes?: string[] }
export type SpotifySyncStatus = {
  connected: boolean
  running: boolean
  lastFullSync: number | null
  nextSync: number | null
  cooldown: { kind: 'transient' | 'quota'; deadline: number } | null
}
export type LastFmState = {
  available: boolean
  connected: boolean
  username: string | null
  pending: boolean
  reconnectRequired: boolean
  problem: UserMessage | null
}
export type LastFmImportDefaults = {
  importContent: boolean
  includeHistoricalPlayCounts: boolean
  wholeAlbum: boolean
}
export type LastFmImportState = {
  phase: 'downloading' | 'aggregating' | 'review' | 'done' | 'suspended' | null
  username: string | null
  spotifyAccountId: string | null
  historyTo: number | null
  downloadedThrough: number | null
  nextPage: number
  totalPages: number | null
  downloadedPages: number
  totalScrobbles: number
  includedScrobbles: number
  processedScrobbles: number
  matchedScrobbles: number
  defaults: LastFmImportDefaults
  remaining: number
  retryableError: UserMessage & { attempt: number; retryable: boolean } | null
  searchTerms: boolean
  syncing: boolean
  syncProgress?: { downloadedPages: number; totalPages: number | null } | null
  lastSyncedAt: number | null
  pendingReview: number
  pendingSpotifySaves: number
  syncProblem: UserMessage | null
  applyingAll: boolean
  spotifyLimit: { kind: 'transient' | 'quota'; deadline: number } | null
}
export type PlaybackAuthorizationPrompt = {
  reason: 'missing' | 'rejected'
  message: string
  targetTrackId: number
  targetTrackUri: string
}
export type PlayOutcome = 'connect' | 'started' | { playbackAuthorizationRequired: PlaybackAuthorizationPrompt }
export type ImportSummary = { added: number; duplicates: number; failureCount: number }
export type PlaylistListView = {
  id: string
  name: string
  owned: boolean
  owner: string | null
  contains: boolean
  trackCount: number
  itemsAvailable: boolean
  shadow?: { account: string; refreshedAt: number; attemptedAt: number; error: UserMessage | null } | null
}
type RatingView = { stars: number; explicit: boolean }
export type SearchAlbum = {
  uri: string
  name: string
  artist: string
  year: string | null
  imageUrl: string | null
  albumType: string | null
  trackCount: number
  inLibrary: boolean
}
export type SearchArtist = { id: string; name: string; genre: string | null; followers: number | null; imageUrl: string | null }
export type SearchTrack = { uri: string; name: string; artist: string; album: string; durationSecs: number; imageUrl: string | null; albumUri: string | null; inLibrary: boolean }
export type SpotifyResultGroup<T> = { items: T[]; total: number; nextOffset: number | null }
export type SpotifyResultGroupKey = 'artists' | 'albums' | 'tracks'
export type SpotifyResults = {
  artists: SpotifyResultGroup<SearchArtist>
  albums: SpotifyResultGroup<SearchAlbum>
  tracks: SpotifyResultGroup<SearchTrack>
}
export type SpotifyNavEntry = { kind: 'artist'; id: string } | { kind: 'album'; uri: string; highlight?: string }

export type AlbumPageView = {
  uri: string
  name: string
  artist: string
  artistId: string
  albumType: string
  year: string | null
  imageUrl: string | null
  totalDurationSecs: number
  savedAlbum: boolean
  contentComplete: boolean
  addedAt: number | null
  albumRating: number | null
  tracks: {
    uri: string
    name: string
    trackNo: number | null
    durationSecs: number
    enabled: boolean
    trackId: number | null
    savedIndividually: boolean
    rating: RatingView | null
  }[]
}

export type ArtistPageView = {
  id: string
  name: string
  genre: string | null
  followers: number | null
  imageUrl: string | null
}

export type ArtistAlbumsPage = { albums: SearchAlbum[]; nextOffset: number | null; total: number }

export type Track = {
  id: number
  uri: string
  name: string
  artist: string
  album: string
  genre: string
  discNo: number | null
  trackNo: number | null
  durationSecs: number
  enabled: boolean
  playCount: number
  lastPlayedAt: number | null
  addedAt: number | null
  releaseDate: string | null
  kind: string | null
  bitrateKbps: number | null
  overridden: boolean
  isLocal: boolean
  rating: RatingView | null
}

export type PlaybackTrack = Pick<Track, 'id' | 'uri' | 'name' | 'artist' | 'album' | 'durationSecs' | 'enabled'>
export type PlaybackOrigin =
  | { kind: 'library'; source: Source; selection?: Selection; query?: string }
  | { kind: 'playlist'; id: string; sortColumn?: ColumnKey | null; sortDesc?: boolean }
  | { kind: 'spotify'; query: string; navigation: SpotifyNavEntry[]; search: import('./spotifySearch.ts').SpotifySearchState }
// playlistUri is the Spotify item behind a row that plays a local file.
export type PlaylistTrack = Omit<Track, 'id'> & { id: number | null; playlistUri?: string }
export type PlaylistSubject =
  | { kind: 'tracks'; label: string; uris: string[] }
  | { kind: 'album'; label: string; albumUri: string }

export type PlayerState = {
  queueIndex?: number | null
  queueLength?: number
  queueRevision?: number
  trackId: number | null
  uri: string | null
  elapsed: number
  isPlaying: boolean
  stopped?: boolean
  external: boolean
  name: string | null
  artist: string | null
  album: string | null
  durationSecs: number | null
  shuffle: boolean
}

export type Playing = PlayerState & { origin?: PlaybackOrigin }

export type BrowseView = {
  facets: { genres: string[]; artists: string[]; albums: string[] }
  tracks: Track[]
  albumRating: number | null
  albumRatingArtist: string | null
  albumRatingAmbiguous: boolean
  counts: {
    tracks: number
    totalSecs: number
    overlayEdits?: number
    perSource: Record<Source, number>
  }
}

export type TrackInfo = {
  id: number
  uri: string
  localPath: string | null
  source: Source
  name: string
  artist: string
  album: string
  genre: string
  originalGenre: string | null
  rating: RatingView | null
  inheritedRating: number | null
  enabled: boolean
  playCount: number
  addedAt: number | null
  lastPlayedAt: number | null
  sources: LibrarySources
  mergedSources: DecisionTrack[]
  latestMergeAt: number | null
}

export type LibrarySources = {
  savedTrack: boolean | null
  savedAlbums: string[]
  wholeAlbum: boolean
  membershipKnown: boolean
  retained: boolean
  localFile: boolean
}

export type DecisionTrack = {
  id: number | null
  uri: string
  name: string
  artist: string
  album: string
  genre: string
  rating: number | null
  playCount: number
  addedAt: number | null
  lastPlayedAt: number | null
  durationSecs: number
  enabled: boolean
  sources: LibrarySources
}
export type MergePlayCount = { mode: 'highest' | 'sum' } | { mode: 'custom'; value: number }
export type TrackMergePreview = { tracks: DecisionTrack[]; target: DecisionTrack | null; revision: string }
export type TrackMergeEdit = Pick<DecisionTrack, 'name' | 'artist' | 'album' | 'genre' | 'rating'> & { playCount: MergePlayCount }

export type MetadataValues = { artists: string[]; albums: string[]; genres: string[]; sourceGenres?: Partial<Record<Source, string[]>> }

export type InfoDialog =
  | { kind: 'single'; track: TrackInfo }
  | { kind: 'multiple'; tracks: PlaylistTrack[] }

export type ShadowCandidate = { id: string; name: string; owner: string; account: string }
