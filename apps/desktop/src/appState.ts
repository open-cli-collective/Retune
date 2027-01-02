import { createLibraryData, type LibraryData } from './libraryData.ts'
import { createTrackSelection, type TrackSelection } from './trackSelection.ts'
import { LIBRARY_DEFAULT_COLUMN_ORDER, LIBRARY_DEFAULT_HIDDEN_COLUMNS, rememberSelection, restoreSelection, selectionAfterFacet } from './ui.ts'
import type { UserMessage } from './messages.ts'
import type { BrowseView, BrowserPanes, ConnectionState, ImportSummary, InfoDialog, LastFmImportState, LastFmState, PlaybackAuthorizationPrompt, PlaybackOrigin, Playing, Selection, Settings, Source, SpotifyNavEntry, SpotifyResults, SpotifySyncStatus } from './types.ts'

export type State = {
  source: Source
  sel: Selection
  savedSelections: Record<Source, Selection>
  query: string
  queryReset: number
  scope: 'library' | 'spotify'
  trackSelection: TrackSelection
  playing: Playing | null
  settings: Settings
  settingsHydrated: boolean
  systemDark: boolean
  view: LibraryData | null
  viewKey?: string
  browsePending: boolean
  revision: number
  error?: string
  notice?: UserMessage
  info?: InfoDialog
  setup: boolean
  playbackAuthorization: PlaybackAuthorizationPrompt | null
  connection: ConnectionState
  connectionHydrated: boolean
  spotifySyncStatus: SpotifySyncStatus
  spotifySyncHydrated: boolean
  lastfm: LastFmState
  lastfmImport: LastFmImportState
  spotifyResults: SpotifyResults | null
  spotifySearching: boolean
  spotifySearchError?: string
  spotifyNavigation?: SpotifyNavEntry
  spotifyRestore?: { uri: string; origin: Extract<PlaybackOrigin, { kind: 'spotify' }> }
  selectedPlaylist?: string
  playlistRevision: number
  syncPhase?: UserMessage
  syncProgress?: { tracks: number; fraction: number }
  importStatus?: 'importing' | ImportSummary
}

export type Action =
  | { type: 'playingOrigin'; origin: PlaybackOrigin }
  | { type: 'view'; view: BrowseView; key: string }
  | { type: 'browsePending'; pending: boolean }
  | { type: 'error'; error: string }
  | { type: 'clear-error' }
  | { type: 'source'; source: Source }
  | { type: 'playlist'; id?: string }
  | { type: 'select'; facet: keyof Selection; values: string[] }
  | { type: 'query'; query: string }
  | { type: 'scope'; scope: State['scope'] }
  | { type: 'playerState'; playing: Playing | null }
  | { type: 'hydrateSettings'; settings: Settings }
  | { type: 'settings'; settings: Partial<Settings> }
  | { type: 'browserPanes'; browserPanes: BrowserPanes }
  | { type: 'systemTheme'; dark: boolean }
  | { type: 'refresh' }
  | { type: 'notice'; notice?: UserMessage }
  | { type: 'info'; info?: InfoDialog }
  | { type: 'setup'; open: boolean }
  | { type: 'playbackAuthorization'; prompt: PlaybackAuthorizationPrompt | null }
  | { type: 'connection'; connection: ConnectionState }
  | { type: 'spotifySyncStatus'; status: SpotifySyncStatus }
  | { type: 'lastfm'; lastfm: LastFmState }
  | { type: 'lastfmImport'; lastfmImport: LastFmImportState }
  | { type: 'spotifyResults'; results: SpotifyResults | null }
  | { type: 'spotifySearching'; searching: boolean }
  | { type: 'spotifySearchError'; error?: string }
  | { type: 'spotifyNavigate'; entry: SpotifyNavEntry }
  | { type: 'syncPhase'; phase?: UserMessage }
  | { type: 'syncProgress'; progress: { tracks: number; fraction: number } }
  | { type: 'importStarted' }
  | { type: 'importComplete'; summary: ImportSummary }
  | { type: 'importFailed' }
  | { type: 'clearImportStatus' }
  | { type: 'playlistsRefresh' }

export const defaultSettings: Settings = {
  theme: 'system',
  language: null,
  zoom: 1,
  zebra: true,
  plCollapsed: false,
  browserVisible: true,
  browserPanes: { cat: true, art: true, alb: true },
  // Mirrors Settings::default() in src-tauri/src/store.rs — keep in sync
  columnOrder: [...LIBRARY_DEFAULT_COLUMN_ORDER],
  columnWidths: {},
  hiddenColumns: [...LIBRARY_DEFAULT_HIDDEN_COLUMNS],
  playlistHiddenColumns: {},
  playlistColumnOrders: {},
  playlistColumnWidths: {},
  sortColumn: null,
  sortDesc: false,
  ignoreLeadingThe: false,
  autoAddSpotifyLibrary: true,
  autoConnect: true,
  spotifyClientId: '',
  playbackBackend: 'local',
  repeat: 'off',
  shuffle: false,
  volume: 62,
  streamingBitrate: 320,
  normalizeVolume: false,
  gapless: true,
  audioCacheGb: 2,
  playThresholdPercent: 100,
  lastfmScrobbling: true,
}

export const initialState: State = {
  source: 'music',
  sel: {},
  savedSelections: { music: {}, podcasts: {}, audiobooks: {} },
  query: '',
  queryReset: 0,
  scope: 'library',
  trackSelection: createTrackSelection(),
  playing: null,
  settings: defaultSettings,
  settingsHydrated: false,
  systemDark: false,
  view: null,
  viewKey: undefined,
  browsePending: false,
  revision: 0,
  setup: false,
  playbackAuthorization: null,
  connection: { connected: false, needsReauth: false, playbackAuthorized: false },
  connectionHydrated: false,
  spotifySyncHydrated: false,
  spotifySyncStatus: { connected: false, running: false, lastFullSync: null, nextSync: null, cooldown: null },
  lastfm: { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null },
  lastfmImport: { phase: null, username: null, spotifyAccountId: null, historyTo: null, downloadedThrough: null, nextPage: 1, totalPages: null, downloadedPages: 0, totalScrobbles: 0, includedScrobbles: 0, processedScrobbles: 0, matchedScrobbles: 0, defaults: { importContent: true, includeHistoricalPlayCounts: true, wholeAlbum: false }, remaining: 0, retryableError: null, searchTerms: true, syncing: false, lastSyncedAt: null, pendingReview: 0, pendingSpotifySaves: 0, syncProblem: null, applyingAll: false, spotifyLimit: null },
  spotifyResults: null,
  spotifySearching: false,
  playlistRevision: 0,
}

export function reducer(state: State, action: Action): State {
  switch (action.type) {
    case 'playingOrigin': {
      const origin = action.origin
      const base = { ...state, query: '', queryReset: state.queryReset + 1, scope: 'library' as const, spotifyRestore: undefined, spotifyNavigation: undefined, selectedPlaylist: undefined, trackSelection: createTrackSelection() }
      if (origin.kind === 'playlist') return { ...base, selectedPlaylist: origin.id }
      if (origin.kind === 'spotify') return {
        ...base, scope: 'spotify', query: origin.query,
        spotifyRestore: { uri: state.playing?.uri ?? '', origin },
        spotifySearching: false, spotifySearchError: undefined, spotifyResults: null,
      }
      const sel = origin.selection ?? {}
      return { ...base, source: origin.source, sel, query: origin.query ?? '', savedSelections: rememberSelection(state.savedSelections, origin.source, sel) }
    }
    case 'view':
      return { ...state, view: createLibraryData(action.view), viewKey: action.key, browsePending: false }
    case 'browsePending':
      return { ...state, browsePending: action.pending }
    case 'error':
      return { ...state, error: action.error, syncProgress: undefined }
    case 'clear-error':
      return { ...state, error: undefined }
    case 'source':
      return { ...state, source: action.source, sel: restoreSelection(state.savedSelections, action.source), query: '', queryReset: state.queryReset + 1, spotifyRestore: undefined, spotifyNavigation: undefined, selectedPlaylist: undefined, trackSelection: createTrackSelection() }
    case 'playlist': {
      const leaveSearch = action.id && state.scope === 'spotify'
        ? { scope: 'library' as const, query: '', queryReset: state.queryReset + 1, spotifyResults: null, spotifySearching: false, spotifySearchError: undefined }
        : {}
      return { ...state, ...leaveSearch, selectedPlaylist: action.id, spotifyRestore: undefined, spotifyNavigation: undefined, trackSelection: createTrackSelection() }
    }
    case 'select': {
      const sel = selectionAfterFacet(state.sel, action.facet, action.values)
      return { ...state, sel, savedSelections: rememberSelection(state.savedSelections, state.source, sel), trackSelection: createTrackSelection() }
    }
    case 'query':
      return { ...state, query: action.query, spotifyResults: null, spotifySearching: false, spotifySearchError: undefined, spotifyRestore: undefined, spotifyNavigation: undefined, trackSelection: createTrackSelection() }
    case 'scope':
      return { ...state, scope: action.scope, spotifyRestore: undefined, spotifyNavigation: undefined }
    case 'playerState':
      return { ...state, playing: action.playing }
    case 'hydrateSettings': {
      // A persisted sort echoes the optimistic settings. Preserve the active
      // projection, unless a hidden pane still needs its selection cleared.
      const panes = action.settings.browserPanes
      if (state.settingsHydrated && (panes.cat || !state.sel.cat) && (panes.art || !state.sel.art)
        && (panes.alb || !state.sel.alb) && JSON.stringify(state.settings) === JSON.stringify(action.settings)) return state
      const next = reducer(state, { type: 'browserPanes', browserPanes: action.settings.browserPanes })
      return { ...next, settings: action.settings, settingsHydrated: true }
    }
    case 'settings':
      return { ...state, settings: { ...state.settings, ...action.settings } }
    case 'browserPanes': {
      const sel = { ...state.sel }
      for (const facet of ['cat', 'art', 'alb'] as const) if (!action.browserPanes[facet]) delete sel[facet]
      return { ...state, sel, savedSelections: rememberSelection(state.savedSelections, state.source, sel), settings: { ...state.settings, browserPanes: action.browserPanes } }
    }
    case 'systemTheme':
      return { ...state, systemDark: action.dark }
    case 'refresh':
      return { ...state, revision: state.revision + 1 }
    case 'notice':
      return { ...state, notice: action.notice }
    case 'info':
      return { ...state, info: action.info, setup: false }
    case 'setup':
      return { ...state, setup: action.open, info: undefined }
    case 'playbackAuthorization':
      if (!action.prompt && !state.playbackAuthorization) return state
      return action.prompt
        ? { ...state, playbackAuthorization: action.prompt, info: undefined, setup: false }
        : { ...state, playbackAuthorization: null }
    case 'connection': {
      const previous = state.connection.sessionRevision ?? 0
      const revision = action.connection.sessionRevision ?? 0
      if (revision < previous) return state
      const replaced = state.connectionHydrated && (revision !== previous || !action.connection.connected)
      return {
        ...state,
        ...(replaced && {
          spotifyResults: null, spotifySearching: false, spotifySearchError: undefined, spotifyNavigation: undefined,
          playing: state.playing?.origin?.kind === 'spotify' ? { ...state.playing, origin: undefined } : state.playing,
        }),
        connection: action.connection,
        spotifyRestore: !replaced && action.connection.connected ? state.spotifyRestore : undefined,
        connectionHydrated: true,
        spotifySyncStatus: { ...state.spotifySyncStatus, connected: action.connection.connected },
        playbackAuthorization: action.connection.playbackAuthorized ? null : state.playbackAuthorization,
      }
    }
    case 'spotifySyncStatus':
      return { ...state, spotifySyncStatus: action.status, spotifySyncHydrated: true }
    case 'lastfm':
      return { ...state, lastfm: action.lastfm }
    case 'lastfmImport':
      return { ...state, lastfmImport: action.lastfmImport }
    case 'spotifyResults':
      return { ...state, spotifyResults: action.results, spotifySearching: false, spotifySearchError: undefined }
    case 'spotifySearching':
      return { ...state, spotifySearching: action.searching }
    case 'spotifySearchError':
      return { ...state, spotifySearchError: action.error, spotifySearching: false }
    case 'spotifyNavigate':
      return { ...state, scope: 'spotify', query: '', queryReset: state.queryReset + 1, spotifyRestore: undefined, spotifyNavigation: action.entry, selectedPlaylist: undefined }
    case 'syncPhase':
      return { ...state, syncPhase: action.phase, syncProgress: action.phase ? state.syncProgress : undefined }
    case 'syncProgress':
      return { ...state, syncProgress: action.progress.fraction < 1 ? action.progress : undefined }
    case 'importStarted':
      return { ...state, importStatus: 'importing' }
    case 'importComplete':
      return { ...state, importStatus: action.summary }
    case 'importFailed':
      return { ...state, importStatus: undefined }
    case 'clearImportStatus':
      return { ...state, importStatus: undefined }
    case 'playlistsRefresh':
      return { ...state, playlistRevision: state.playlistRevision + 1 }
  }
}
