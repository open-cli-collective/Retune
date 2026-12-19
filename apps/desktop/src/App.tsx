import { projectTracks, type LibraryData } from './libraryData.ts'
import { createTrackSelection, positionOf } from './trackSelection.ts'
import { createOrderCache, createOrderedView } from './orderedView.ts'
import { ShadowProgress } from './ShadowProgress'
import type { ShadowProgress as ShadowProgressValue } from './spotifyGateway'
import { ShadowDiscovery } from './ShadowDiscovery'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { Fragment, useCallback, useEffect, useEffectEvent, useLayoutEffect, useMemo, useReducer, useRef, useState, useSyncExternalStore } from 'react'
import { flushSync } from 'react-dom'
import './App.css'
import { prepareTrackOrders, appliedZoom, beginPendingEntity, beginRequestGeneration, browseFacetValues, browseRequestKey, browseTypeaheadContextKey, browseViewForRequest, cancelTrackInfoLoad, COLUMN_SPECS, compareBrowseTracks, createTrackOrder, contiguousRange, currentPlaybackAuthorization, currentPlaylistRows, DRAG_LOCAL_TYPE, DRAG_TYPE, entityRequestGeneration, facetLabel, failedPlaylistRows, formatTime, hasLocalTracks, insertionIndexAtY, isCurrentRequestGeneration, isCurrentTrack, labels, loadArtwork, loadCurrentGeneration, loadingPlaylistRows, moveBefore, moveToIndex, nativePlaybackUri, normalizeZoom, pendingEntities, pendingPlaybackTarget, playbackAuthorizationPrompt, playbackOriginAction, playbackQueue, playbackRetryReady, playbackStartAction, playlistLayoutFor, playlistOverride, playlistRows, playlistRowsReady, PLAYLIST_COLUMNS, PLAYLIST_DEFAULT_COLUMN_ORDER, PLAYLIST_DEFAULT_HIDDEN_COLUMNS, resolvedPlaylistRows, resizedColumnWidth, routeGlobalShortcut, selectionAfterFacet, SYNTHETIC_BASE, trackColumnHeadings, trackGridColumns, shouldPreparePlay, visibleColumnOrder } from './ui.ts'
import { initialState, reducer, type Action, type State } from './appState.ts'
import { GetInfo, MultipleItemInformation, PlaybackAuthorization, SetupLibrary } from './dialogViews.tsx'
import { AlbumRatingStrip, BrowserPane, TrackCell, TrackContextMenu, LibraryTrackList } from './libraryViews.tsx'
import { SpotifyPageBack, SpotifySearch } from './spotifyViews.tsx'
import type { ActivePane, BrowseView, BrowserPanes, ColumnKey, LastFmImportState, PlaybackOrigin, PlaybackTrack, Playing, PlaylistListView, PlaylistSubject, PlaylistTrack, RepeatMode, Selection, SettingsPatch, Source, SpotifySyncStatus, Theme, Track } from './types.ts'
import { ArtworkLightbox, CheckboxMenu, ContextMenu, ErrorNotice, ModalDialog } from './viewShared.tsx'
import { importDownloadPercent, importDownloadProgressLabel, importStatusText } from './lastfmImportState.ts'
import { libraryEvents, libraryGateway } from './libraryGateway.ts'
import { playbackEvents, playbackGateway } from './playbackGateway.ts'
import { createPlaybackProgress, documentVisible, onlyPlaybackProgressChanged, subscribeDocumentVisibility } from './playbackProgress.ts'
import { useTauriInvalidationSnapshot } from './useTauriInvalidationSnapshot.ts'
import { useTrackWindow } from './useTrackWindow.ts'
import { spotifyEvents, spotifyGateway, type PlaylistQueue } from './spotifyGateway.ts'
import { dispatchMainEvent, subscribeMainEvents, type MainEvent, type SpotifyPlayRequest } from './ipc.ts'
import { appGateway } from './appGateway.ts'
import { lastfmGateway } from './lastfmGateway.ts'
import { RemoveTrackDialog, TrackMergeDialog } from './trackDecisionDialogs.tsx'

const SHADOW_PLAYLIST_HINT = 'Shadowing keeps a read-only copy of a Spotify playlist’s track list in Retune, so you can browse and play it here. It refreshes automatically as the original changes. The Spotify playlist is never changed, and music still streams from Spotify.'
const LOCAL_PLAYLIST_HINT = "Selection includes local files — Spotify playlists can't contain them."
const SPOTIFY_SYNC_ERROR = 'Retune couldn’t sync Spotify; your cached library is unchanged. The network may be blocking Spotify. Try another network or VPN, then sync again.'
const SPOTIFY_SEARCH_ERROR = 'Couldn’t search Spotify. Existing results are unchanged. Try another network or VPN, then search again.'
const INFRASTRUCTURE_ERROR = 'Retune couldn’t refresh the app state. Your current view is unchanged. Try again.'

const emptyTracks: Track[] = []
const ZOOM_MIN = 0.7
const ZOOM_MAX = 1.8
const ZOOM_BASE = 1.15
function useTauriEvent<T = unknown>(event: string, handler: (payload: T) => void, onError: (error: unknown) => void = () => {}) {
  const handle = useEffectEvent(handler)
  const reportError = useEffectEvent(onError)
  useEffect(() => {
    let active = true
    const sub = listen<T>(event, ({ payload }) => { if (active) handle(payload) })
    void sub.catch((error) => { if (active) reportError(error) })
    return () => {
      active = false
      void sub.then((stop) => stop()).catch(() => {})
    }
  }, [event])
}


type PlaylistStart = { queue: PlaylistQueue; index: number }

function playlistPlaybackTrack(track: PlaylistTrack, upstreamIndex: number): PlaybackTrack {
  if (track.id !== null) return track as Track
  const { uri, name, art, alb, durationSecs, enabled } = track
  return { id: SYNTHETIC_BASE + upstreamIndex, uri, name, art, alb, durationSecs, enabled }
}

function usePlayer(connected: boolean, playbackAuthorized: boolean, playing: Playing | null, dispatch: React.Dispatch<Action>) {
  const [progress] = useState(createPlaybackProgress)
  const retryTracks = useRef<readonly PlaybackTrack[]>(emptyTracks)
  const playlistStart = useRef<PlaylistStart | undefined>(undefined)
  const origin = useRef<PlaybackOrigin | undefined>(undefined)
  const collectionStart = useRef(false)
  const pendingPlay = useRef<{ id: number; tracks: readonly PlaybackTrack[]; origin?: PlaybackOrigin; collection?: boolean; playlist?: PlaylistStart; awaitingPlaybackAuthorization: boolean } | null>(null)
  const playGeneration = useRef(0)
  const playingRef = useRef(playing)
  const volumeTimer = useRef<number>(undefined)
  playingRef.current = playing

  const onState = useCallback((player: import('./types.ts').PlayerState) => {
    if (player.external) origin.current = undefined
    progress.update(player.elapsed)
    const current = playingRef.current
    if (onlyPlaybackProgressChanged(current, player)
      && current?.origin === origin.current) return
    dispatch({ type: 'playerState', player, origin: origin.current })
  }, [dispatch, progress])

  const onAuthorizationRequired = useCallback(async (prompt: import('./types.ts').PlaybackAuthorizationPrompt) => {
    let playlist = playlistStart.current
    let tracks = retryTracks.current
    // An advance or shuffled start may need authorization for another row.
    // Consult the original revision only on this exceptional path.
    if (playlist && (tracks[0]?.uri !== prompt.targetTrackUri || tracks[0]?.id !== prompt.targetTrackId)) {
      const request = playGeneration.current
      const { queue } = playlist
      try {
        const rows = await spotifyGateway.playlistTracks(queue.id)
        if (!isCurrentRequestGeneration(request, playGeneration)) return
        const current = spotifyGateway.playlistQueue(rows)
        if (!current || current.generation !== queue.generation || current.metadata !== queue.metadata) throw new Error()
        const upstream = rows.findIndex((row, i) => row.uri === prompt.targetTrackUri && (row.id ?? SYNTHETIC_BASE + i) === prompt.targetTrackId)
        if (upstream < 0) return
        const index = queue.positions?.indexOf(upstream) ?? upstream
        if (index < 0) return
        playlist = { queue, index }
        tracks = [playlistPlaybackTrack(rows[upstream], upstream)]
      } catch {
        if (isCurrentRequestGeneration(request, playGeneration)) dispatch({ type: 'error', error: 'Couldn’t restore this playlist. Select the track again.' })
        return
      }
    }
    const id = pendingPlaybackTarget(prompt, tracks)
    if (id === null) return
    beginRequestGeneration(playGeneration)
    pendingPlay.current = { id, tracks, playlist, origin: origin.current, collection: collectionStart.current, awaitingPlaybackAuthorization: true }
    dispatch({ type: 'playbackAuthorization', prompt })
  }, [dispatch])

  const run = useCallback((request: () => Promise<unknown>, message: string) => {
    request().catch(() => dispatch({ type: 'error', error: message }))
  }, [dispatch])

  const start = useCallback((id: number, tracks: readonly PlaybackTrack[], launchOrigin?: PlaybackOrigin, collection = false, playlist?: PlaylistStart) => {
    const sourceIndex = playlist?.index ?? (launchOrigin?.kind === 'library' ? libraryGateway.sourcePlaybackIndex(tracks, id) : undefined)
    const target = playlist ? tracks[0] : sourceIndex === undefined ? tracks.find((track) => track.id === id) : tracks[sourceIndex]
    if (!target || (!target.uri.startsWith('file:') && !target.uri.startsWith('spotify:'))) {
      dispatch({ type: 'error', error: 'This track can’t be played because its source isn’t supported.' })
      return
    }
    const playable = sourceIndex === undefined ? playbackQueue(tracks, id) : tracks
    const targetIndex = sourceIndex ?? playable.findIndex((track) => track.id === id)
    if (targetIndex < 0) {
      dispatch({ type: 'error', error: 'This track can’t be played because its source isn’t supported.' })
      return
    }
    const request = beginRequestGeneration(playGeneration)
    retryTracks.current = playable
    playlistStart.current = playlist
    origin.current = launchOrigin
    collectionStart.current = collection
    pendingPlay.current = null
    dispatch({ type: 'playbackAuthorization', prompt: null })
    if (playbackStartAction(target.uri, connected) === 'connect') {
      // Kick off the OAuth flow instead of erroring; the pending play fires
      // once connection-changed reports connected.
      pendingPlay.current = { id, tracks: playable, origin: launchOrigin, collection, playlist, awaitingPlaybackAuthorization: false }
      run(spotifyGateway.connect, 'Couldn’t connect to Spotify. Try again.')
      return
    }
    playbackGateway.play(playable, collection ? null : targetIndex, launchOrigin?.kind === 'library' ? libraryGateway.playbackOrder(playable) : undefined, playlist?.queue)
      .then((outcome) => {
        if (playlist && isCurrentRequestGeneration(request, playGeneration)) {
          const prompt = playbackAuthorizationPrompt(outcome)
          if (prompt) return onAuthorizationRequired(prompt)
        }
        const authorization = currentPlaybackAuthorization(request, playGeneration, outcome, playable)
        if (!authorization) {
          if (isCurrentRequestGeneration(request, playGeneration)) collectionStart.current = false
          return
        }
        pendingPlay.current = { id: authorization.id, tracks: playable, origin: launchOrigin, collection, playlist, awaitingPlaybackAuthorization: true }
        dispatch({ type: 'playbackAuthorization', prompt: authorization.prompt })
      })
      .catch(() => {
        if (isCurrentRequestGeneration(request, playGeneration)) dispatch({ type: 'error', error: 'Couldn’t start playback. Playback is unchanged. Try again.' })
      })
  }, [connected, dispatch, onAuthorizationRequired, run])

  const startPlaylist = useCallback(async (playlist: PlaylistListView) => {
    if (!playlist.itemsAvailable) {
      dispatch({ type: 'error', error: 'Spotify does not make this playlist’s tracks available to Retune.' })
      return
    }
    const request = beginRequestGeneration(playGeneration)
    pendingPlay.current = null
    try {
      const rows = await spotifyGateway.playlistTracks(playlist.id)
      if (!isCurrentRequestGeneration(request, playGeneration)) return
      const index = rows.findIndex(track => track.enabled && nativePlaybackUri(track.uri))
      if (index < 0) {
        dispatch({ type: 'error', error: 'This playlist has no enabled, playable tracks.' })
        return
      }
      const queue = spotifyGateway.playlistQueue(rows)
      const tracks = queue ? [playlistPlaybackTrack(rows[index], index)] : rows.map(playlistPlaybackTrack)
      start(tracks[queue ? 0 : index].id, tracks, { kind: 'playlist', id: playlist.id }, true, queue && { queue, index })
    } catch {
      if (isCurrentRequestGeneration(request, playGeneration)) dispatch({ type: 'error', error: 'Couldn’t load this playlist for playback. Try again.' })
    }
  }, [dispatch, start])

  useEffect(() => {
    if (!connected || !pendingPlay.current) return
    if (!playbackRetryReady(connected, playbackAuthorized, pendingPlay.current.awaitingPlaybackAuthorization)) return
    const { id, tracks, origin: launchOrigin, collection, playlist } = pendingPlay.current
    pendingPlay.current = null
    start(id, tracks, launchOrigin, collection, playlist)
  }, [connected, playbackAuthorized, start])

  const cancelPending = useCallback(() => {
    beginRequestGeneration(playGeneration)
    pendingPlay.current = null
    dispatch({ type: 'playbackAuthorization', prompt: null })
  }, [dispatch])

  const toggle = useCallback(() => {
    if (!playingRef.current || playingRef.current.external) return
    run(playbackGateway.toggle, 'Couldn’t change playback. Try again.')
  }, [run])

  const playRequestedTrack = useCallback((track: SpotifyPlayRequest) => {
    const current = playingRef.current
    if (current?.uri === track.uri && !current.external) toggle()
    else start(SYNTHETIC_BASE, [{
      id: SYNTHETIC_BASE, uri: track.uri, name: track.name, art: track.artist, alb: track.album, durationSecs: track.durationSecs, enabled: true,
    }])
  }, [start, toggle])

  const step = useCallback((direction: number) => {
    const current = playingRef.current
    if (!current || current.external) return
    run(direction < 0 ? playbackGateway.previous : playbackGateway.next, `Couldn’t skip to the ${direction < 0 ? 'previous' : 'next'} track. Playback is unchanged. Try again.`)
  }, [run])

  const setVolume = useCallback((volume: number) => {
    window.clearTimeout(volumeTimer.current)
    volumeTimer.current = window.setTimeout(() => run(() => playbackGateway.setVolume(volume), 'Couldn’t change the volume. Playback is unchanged. Try again.'), 150)
  }, [run])

  const seek = useCallback((seconds: number) => {
    if (!playingRef.current || playingRef.current.external) return
    run(() => playbackGateway.seek(seconds), 'Couldn’t seek in this track. Playback is unchanged. Try again.')
  }, [run])

  useEffect(() => () => window.clearTimeout(volumeTimer.current), [])

  return useMemo(
    () => ({ start, startPlaylist, toggle, playRequestedTrack, step, setVolume, seek, cancelPending, onState, onAuthorizationRequired, progress }),
    [cancelPending, onAuthorizationRequired, onState, playRequestedTrack, progress, seek, setVolume, start, startPlaylist, step, toggle],
  )
}

function App() {
  const [state, dispatch] = useReducer(reducer, initialState, initial => ({ ...initial, trackSelection: createTrackSelection() }))
  const { trackSelection } = state
  const reportInfrastructureError = useCallback(() => dispatch({ type: 'error', error: INFRASTRUCTURE_ERROR }), [])
  const reportMainOperationError = useCallback(() => dispatch({ type: 'error', error: INFRASTRUCTURE_ERROR }), [])
  const reportSpotifySyncError = useCallback(() => dispatch({ type: 'error', error: SPOTIFY_SYNC_ERROR }), [])
  const [nativeDragActive, setNativeDragActive] = useState(false)
  const [activePane, setActivePane] = useState<ActivePane>('track')
  const [playlists, setPlaylists] = useState<PlaylistListView[]>()
  const [playlistSubject, setPlaylistSubject] = useState<PlaylistSubject>()
  const [playlistTotals, setPlaylistTotals] = useState<{ playlistId: string; counts: Pick<BrowseView['counts'], 'tracks' | 'totalSecs'> | null }>()
  const [artworkOpen, setArtworkOpen] = useState(false)
  const [trackDecision, setTrackDecision] = useState<{ kind: 'merge'; ids: number[] } | { kind: 'remove'; tracks: Pick<Track, 'id' | 'uri' | 'name'>[]; spotify: boolean }>()
  const [spotifySearchRetry, setSpotifySearchRetry] = useState(0)
  const [playingMenu, setPlayingMenu] = useState<{ x: number; y: number; uri: string; name: string; trackId?: number }>()
  const [browserPlayKey, setBrowserPlayKey] = useState<string>()
  const [originReveal, setOriginReveal] = useState<{ uri: string; origin: PlaybackOrigin; queryReset: number }>()
  const libraryRevealHandled = useRef<typeof originReveal>(undefined)
  const search = useRef<HTMLInputElement>(null)
  const facetAnchors = useRef<Partial<Record<keyof Selection, string>>>({})
  const typeahead = useRef<{ buffer: string; timer: number; context: string; candidates: { value: string; id?: number }[] }>({ buffer: '', timer: 0, context: '', candidates: [] })
  const browseDesiredToken = useRef(0)
  const lastBrowse = useRef<{ key: string; revision: number }>(undefined)
  const refreshRows = useRef(() => dispatch({ type: 'refresh' }))
  const browseInFlight = useRef(false)
  const browsePendingRequest = useRef<{ token: number; rule?: string; selection?: typeof trackSelection; target?: LibraryData; fromFacet?: boolean; key: string; source: Source; sel: Selection; query?: string } | undefined>(undefined)
  const browseMounted = useRef(true)
  const infoGeneration = useRef(0)
  const ratingGenerations = useRef(new Map<string, { current: number }>())
  const browseKey = browseRequestKey(state.source, state.sel, state.query, state.scope)
  const view = browseViewForRequest(state.view, state.viewKey, browseKey)
  const { sortColumn, sortDesc, ignoreLeadingThe } = state.settings
  const displayRule = sortColumn || ignoreLeadingThe ? JSON.stringify([sortColumn, sortDesc, ignoreLeadingThe]) : undefined
  const recentOrders = useMemo(createOrderCache, [])
  const orderTracks = useMemo(() => {
    if (!displayRule) return
    const local = sortColumn
      ? createTrackOrder(sortColumn, sortDesc, ignoreLeadingThe, recentOrders)
      : createOrderedView<Track>((a, b) => compareBrowseTracks(a, b, state.sel))
    return (rows: Track[]) => libraryGateway.displayRows(rows, displayRule) ?? local(rows)
  }, [sortColumn, sortDesc, ignoreLeadingThe, state.sel, displayRule, recentOrders])
  const projection = useMemo(() => projectTracks(view, orderTracks), [view, orderTracks])
  const spotifySearchActive = state.scope === 'spotify' && Boolean(state.query.trim() || state.spotifyNavigation)
  const tracklistVisible = !spotifySearchActive && !state.selectedPlaylist
  useEffect(() => {
    if (!displayRule || !view || !tracklistVisible) return
    const mutable = sortColumn === 'rating' || sortColumn === 'plays' || sortColumn === 'lastPlayed'
    // Give WebKit a rendering opportunity before serializing the entire order.
    // Immediate playback can already use the projection's explicit positions.
    let timer: number | undefined
    const frame = requestAnimationFrame(() => {
      timer = window.setTimeout(() => {
        void libraryGateway.publishDisplay(view.getSnapshot().tracks, projection.getSnapshot(), displayRule, mutable)
      }, 0)
    })
    return () => {
      cancelAnimationFrame(frame)
      window.clearTimeout(timer)
    }
  }, [displayRule, projection, sortColumn, tracklistVisible, view])
  const { hiddenColumns } = state.settings
  useEffect(() => {
    if (!tracklistVisible || !view || view.counts.tracks !== view.counts.perSource[state.source]) return
    const rows = view.getSnapshot().tracks
    if (rows.length < 4096 || rows.length > 65536) return
    const common: ColumnKey[] = ['name', 'artist', 'album']
    const work = prepareTrackOrders(rows, common.filter(key => !hiddenColumns.includes(key)), ignoreLeadingThe, recentOrders)
    // WKWebView lacks requestIdleCallback. Wait for a quiet interval and
    // yield frequently so a header click never waits for a whole sort.
    let timer: number
    const inputs = ['keydown', 'pointerdown', 'wheel', 'visibilitychange']
    function postpone() {
      window.clearTimeout(timer)
      if (documentVisible()) timer = window.setTimeout(step, 500)
    }
    function stop() {
      window.clearTimeout(timer)
      for (const event of inputs) document.removeEventListener(event, postpone, true)
    }
    function step() {
      if (view?.getSnapshot().tracks !== rows) return stop()
      const until = performance.now() + 2
      do {
        if (work.next().done) return stop()
      } while (performance.now() < until)
      timer = window.setTimeout(step, 4)
    }
    for (const event of inputs) document.addEventListener(event, postpone, { passive: true, capture: true })
    postpone()
    return stop
  }, [view, tracklistVisible, state.source, hiddenColumns, ignoreLeadingThe, recentOrders])
  const libraryEmpty = view?.counts.perSource[state.source] === 0 && !state.syncPhase && !state.syncProgress
  const player = usePlayer(state.connection.connected, state.connection.playback_authorized, state.playing, dispatch)

  const handleMainEvent = useEffectEvent((event: MainEvent) => dispatchMainEvent(event, {
    spotifyPlayRequested: player.playRequestedTrack,
    playerState: player.onState,
    playbackAuthorizationRequired: player.onAuthorizationRequired,
    operationError: reportMainOperationError,
    spotifySyncError: reportSpotifySyncError,
    operationRecovered: () => dispatch({ type: 'clear-error' }),
    localImportComplete: (summary) => dispatch({ type: 'importComplete', summary }),
    startupNotice: (notice) => dispatch({ type: 'notice', notice }),
  }))
  const persistSettings = useCallback((patch: SettingsPatch) => {
    appGateway.updateSettings(patch).catch(() => dispatch({ type: 'error', error: 'Couldn’t save settings. Try again.' }))
  }, [])
  const updateSettings = useCallback((patch: SettingsPatch) => {
    dispatch({ type: 'settings', settings: patch })
    persistSettings(patch)
  }, [persistSettings])
  const addToPlaylist = useCallback((id: string, subject: PlaylistSubject) => subject.kind === 'album'
    ? spotifyGateway.addAlbumToPlaylist(id, subject.albumUri, subject.label)
    : spotifyGateway.addToPlaylist(id, subject.uris), [])
  const commitFacet = useCallback((facet: keyof Selection, values: string[], anchor?: string) => {
    facetAnchors.current[facet] = anchor
    if (facet === 'cat') {
      delete facetAnchors.current.art
      delete facetAnchors.current.alb
    } else if (facet === 'art') {
      delete facetAnchors.current.alb
    }
    dispatch({ type: 'select', facet, values })
  }, [])
  useEffect(() => {
    if (!browserPlayKey) return
    if (browserPlayKey !== browseKey) {
      setBrowserPlayKey(undefined)
      return
    }
    if (state.viewKey !== browserPlayKey) return
    setBrowserPlayKey(undefined)
    const displayedTracks = projection.getSnapshot()
    const first = displayedTracks.find((track) => track.enabled)
    if (first && tracklistVisible) player.start(first.id, displayedTracks, { kind: 'library', source: state.source, selection: state.sel, query: state.scope === 'library' ? state.query : '' }, true)
  }, [browserPlayKey, browseKey, projection, player, state.source, state.sel, state.query, state.scope, state.viewKey, tracklistVisible])
  const setBrowserPanes = useCallback((browserPanes: BrowserPanes) => {
    for (const facet of ['cat', 'art', 'alb'] as const) {
      if (!browserPanes[facet]) delete facetAnchors.current[facet]
    }
    dispatch({ type: 'browserPanes', browserPanes })
    persistSettings({ browserPanes })
  }, [persistSettings])
  const toggleBrowser = useCallback(() => {
    updateSettings({ browserVisible: !state.settings.browserVisible })
  }, [state.settings.browserVisible, updateSettings])
  const toggleBrowserPane = useCallback((facet: keyof BrowserPanes) => {
    const browserPanes = { ...state.settings.browserPanes, [facet]: !state.settings.browserPanes[facet] }
    setBrowserPanes(browserPanes)
    if (!browserPanes[facet]) setActivePane('track')
  }, [setBrowserPanes, state.settings.browserPanes])
  const openSingleInfo = (id: number) => {
    cancelTrackInfoLoad(infoGeneration)
    dispatch({ type: 'info' })
    void loadCurrentGeneration(infoGeneration,
      () => libraryGateway.getTrack(id),
      (track) => dispatch({ type: 'info', info: { kind: 'single', track } }),
      () => dispatch({ type: 'error', error: 'Couldn’t load track details. Your library is unchanged. Try again.' }))
  }
  const openInfo = (id?: number) => {
    cancelTrackInfoLoad(infoGeneration)
    const { ids } = trackSelection.getSnapshot()
    const selectedTracks = projection.getSnapshot().filter((track) => ids.has(track.id))
    if (selectedTracks.length > 1) {
      dispatch({ type: 'info', info: { kind: 'multiple', tracks: selectedTracks } })
      return
    }
    const target = id ?? selectedTracks[0]?.id
    if (target === undefined) return
    openSingleInfo(target)
  }
  const closeInfo = () => {
    cancelTrackInfoLoad(infoGeneration)
    dispatch({ type: 'info' })
  }

  const drainBrowse = useCallback(function drain() {
    if (browseInFlight.current || !browsePendingRequest.current || !browseMounted.current) return
    const request = browsePendingRequest.current
    browsePendingRequest.current = undefined
    browseInFlight.current = true
    const refresh = request.selection?.refresh()
    libraryGateway.browse(request.source, request.sel, request.query, 'navigate', refresh?.request, request.rule).then((next) => {
      if (!browseMounted.current || browseDesiredToken.current !== request.token) return
      const reset = next.selectionReset
      if (!reset) refresh?.apply(next.tracks, next.trackSelection)
      if (reset) {
        // Rust returned the corrected rows in this reply. Commit both sides
        // together and let the effect recognize the already resolved key.
        const sel = selectionAfterFacet(request.sel, reset, [])
        const key = browseRequestKey(request.source, sel, request.query ?? '', 'library')
        if (lastBrowse.current?.key === request.key) lastBrowse.current = { ...lastBrowse.current, key }
        commitFacet(reset, [])
        dispatch({ type: 'view', view: next, key })
      } else if (!request.target?.update(next)) {
        const publish = () => dispatch({ type: 'view', view: next, key: request.key })
        // A separate React task can miss the next frame after IPC. Only
        // direct facet navigation needs the result committed in this turn.
        if (request.fromFacet) flushSync(publish)
        else publish()
      }
    }).catch(() => {
      if (!browseMounted.current || browseDesiredToken.current !== request.token) return
      dispatch({ type: 'browsePending', pending: false })
      dispatch({ type: 'error', error: 'Couldn’t load your library. Existing rows are unchanged. Try again.' })
    }).finally(() => {
      browseInFlight.current = false
      drain()
    })
  }, [commitFacet])
  const enqueueBrowse = useCallback((key: string, sel: Selection, options: { fromFacet?: boolean; target?: LibraryData }) => {
    const query = state.scope === 'library' ? state.query.trim() || undefined : undefined
    browsePendingRequest.current = { token: ++browseDesiredToken.current, ...options, rule: displayRule, selection: options.fromFacet ? undefined : trackSelection, key, source: state.source, sel, query }
    drainBrowse()
  }, [state.source, state.scope, state.query, trackSelection, displayRule, drainBrowse])
  const requestBrowse = useCallback((key: string, sel: Selection, trigger: 'facet' | 'effect') => {
    if (lastBrowse.current?.key === key && lastBrowse.current.revision === state.revision) return
    lastBrowse.current = { key, revision: state.revision }
    dispatch({ type: 'browsePending', pending: true })
    enqueueBrowse(key, sel, { fromFacet: trigger === 'facet' })
  }, [enqueueBrowse, state.revision])
  const selectFacet = useCallback((facet: keyof Selection, values: string[], anchor?: string) => {
    const sel = selectionAfterFacet(state.sel, facet, values)
    const key = browseRequestKey(state.source, sel, state.query, state.scope)
    // Start IPC in the input event and batch the pending state with selection.
    // The effect below covers other navigation and concurrent revision changes.
    requestBrowse(key, sel, 'facet')
    commitFacet(facet, values, anchor)
    return key
  }, [commitFacet, requestBrowse, state.query, state.scope, state.sel, state.source])
  const playFacet = useCallback((facet: keyof Selection, values: string[], anchor?: string) => {
    setBrowserPlayKey(selectFacet(facet, values, anchor))
  }, [selectFacet])
  useEffect(() => {
    requestBrowse(browseKey, state.sel, 'effect')
  }, [browseKey, requestBrowse, state.sel])
  // An edit may finish after navigation. Refresh the currently committed view,
  // and keep playlist invalidation and pending navigations on the full path.
  useLayoutEffect(() => {
    refreshRows.current = tracklistVisible && view && state.viewKey === browseKey && !state.browsePending
      ? () => enqueueBrowse(browseKey, state.sel, { target: view })
      : () => dispatch({ type: 'refresh' })
  }, [tracklistVisible, view, state.viewKey, browseKey, state.sel, state.browsePending, enqueueBrowse])
  useEffect(() => {
    browseMounted.current = true
    drainBrowse()
    return () => {
      browseMounted.current = false
    }
  }, [drainBrowse])

  useEffect(() => {
    let active = true
    spotifyGateway.playlists()
      .then((rows) => active && setPlaylists(rows))
      .catch(() => active && dispatch({ type: 'error', error: 'Couldn’t load Spotify playlists. Existing playlists are unchanged. Try again.' }))
    return () => { active = false }
  }, [state.playlistRevision, state.connection])

  useEffect(() => {
    if (!state.connection.connected || !state.connection.playback_authorized) return
    const refresh = () => { void spotifyGateway.refreshShadows().catch(() => { /* Refresh errors remain on the shadow. */ }) }
    refresh()
    const timer = window.setInterval(refresh, 15 * 60 * 1000)
    return () => window.clearInterval(timer)
  }, [state.connection.connected, state.connection.playback_authorized])

  useEffect(() => {
    if (playlists && state.selectedPlaylist && !playlists.some((playlist) => playlist.id === state.selectedPlaylist)) {
      dispatch({ type: 'source', source: 'music' })
    }
  }, [playlists, state.selectedPlaylist])

  useTauriInvalidationSnapshot('settings-changed', appGateway.settings,
    (settings) => dispatch({ type: 'hydrateSettings', settings }), reportInfrastructureError)
  useTauriInvalidationSnapshot(spotifyEvents.connectionChanged, spotifyGateway.connectionState,
    (connection) => dispatch({ type: 'connection', connection }), reportInfrastructureError)
  useTauriInvalidationSnapshot(spotifyEvents.syncStatusChanged, spotifyGateway.syncStatus,
    (status) => dispatch({ type: 'spotifySyncStatus', status }), reportInfrastructureError)
  useTauriInvalidationSnapshot('lastfm-changed', lastfmGateway.accountState,
    (lastfm) => dispatch({ type: 'lastfm', lastfm }), reportInfrastructureError)
  useTauriInvalidationSnapshot('lastfm-import-changed', lastfmGateway.state,
    (lastfmImport) => {
      dispatch({ type: 'lastfmImport', lastfmImport })
      spotifyGateway.syncStatus().then((status) => dispatch({ type: 'spotifySyncStatus', status })).catch(reportInfrastructureError)
    }, reportInfrastructureError)

  useEffect(() => subscribeMainEvents(
    handleMainEvent,
    reportInfrastructureError,
  ), [reportInfrastructureError])

  useTauriEvent('get-info', () => openInfo(), reportInfrastructureError)
  useTauriEvent(libraryEvents.changed, () => refreshRows.current(), reportInfrastructureError)
  useTauriEvent<string>(spotifyEvents.syncProgress, (phase) => dispatch({ type: 'syncPhase', phase: phase || undefined }), reportInfrastructureError)
  useTauriEvent<{ tracks: number; fraction: number }>(spotifyEvents.syncProgressCount, (progress) => dispatch({ type: 'syncProgress', progress }), reportInfrastructureError)
  useTauriEvent(spotifyEvents.playlistsChanged, () => dispatch({ type: 'playlistsRefresh' }), reportInfrastructureError)
  useTauriEvent(libraryEvents.localImportStarted, () => dispatch({ type: 'importStarted' }), reportInfrastructureError)
  useTauriEvent(libraryEvents.localImportFailed, () => dispatch({ type: 'importFailed' }), reportInfrastructureError)
  useTauriEvent<boolean>(libraryEvents.localDragChanged, setNativeDragActive, reportInfrastructureError)

  useEffect(() => {
    if (!state.importStatus || state.importStatus === 'Importing local files…') return
    const timeout = window.setTimeout(() => dispatch({ type: 'clearImportStatus' }), 10_000)
    return () => window.clearTimeout(timeout)
  }, [state.importStatus])

  useEffect(() => {
    const query = state.query.trim()
    if (state.scope !== 'spotify' || !query || !state.connection.connected) {
      dispatch({ type: 'spotifyResults', results: null })
      return
    }
    dispatch({ type: 'spotifySearching', searching: true })
    let active = true
    const timer = window.setTimeout(() => {
      spotifyGateway.search(query, 0)
        .then((results) => active && dispatch({ type: 'spotifyResults', results }))
        .catch(() => {
          if (!active) return
          dispatch({ type: 'spotifySearchError', error: SPOTIFY_SEARCH_ERROR })
        })
    }, 300)
    return () => {
      active = false
      window.clearTimeout(timer)
    }
  }, [state.scope, state.query, state.connection.connected, spotifySearchRetry])

  const retrySpotifySearch = useCallback(() => {
    const query = state.query.trim()
    if (!query || !state.connection.connected) return
    dispatch({ type: 'spotifySearchError' })
    setSpotifySearchRetry((current) => current + 1)
  }, [state.connection.connected, state.query])

  useEffect(() => {
    const media = window.matchMedia('(prefers-color-scheme: dark)')
    const sync = () => dispatch({ type: 'systemTheme', dark: media.matches })
    sync()
    media.addEventListener('change', sync)
    return () => media.removeEventListener('change', sync)
  }, [])

  useEffect(() => {
    document.documentElement.dataset.theme = state.settings.theme === 'system'
      ? state.systemDark ? 'dark' : 'light'
      : state.settings.theme
  }, [state.settings.theme, state.systemDark])

  useEffect(() => {
    const title = state.source === 'music' ? 'Retune — Library' : `Retune — ${labels[state.source].name}`
    getCurrentWindow().setTitle(title).catch(reportInfrastructureError)
  }, [reportInfrastructureError, state.source])

  const setTrackEnabled = useCallback((id: number, enabled: boolean) => {
    libraryGateway.setTrackEnabled(id, enabled)
      .then(() => refreshRows.current())
      .catch(() => dispatch({ type: 'error', error: 'Couldn’t update track playback inclusion. Your library is unchanged. Try again.' }))
  }, [])
  const rate = useCallback((key: string, mutation: () => Promise<unknown>) => {
    void loadCurrentGeneration(entityRequestGeneration(ratingGenerations.current, key), mutation, () => refreshRows.current(), () => dispatch({ type: 'error', error: 'Couldn’t update the rating. Your library is unchanged. Try again.' }))
  }, [])
  const rateTrack = useCallback((id: number, stars: number) =>
    rate(`track:${id}`, () => libraryGateway.clickTrackStar(id, stars)), [rate])
  const navigateSpotify = (track: Pick<Track, 'uri'>, destination: 'album' | 'artist') => spotifyGateway.resolveTrackDestination(track.uri, destination)
    .then((entry) => dispatch({ type: 'spotifyNavigate', entry }))
    .catch(() => dispatch({ type: 'error', error: `Couldn’t open this Spotify ${destination}. Your library is unchanged. Try again.` }))
  const navigateFacetSpotify = async (facet: 'art' | 'alb', value: string) => {
    let track: Track | undefined
    try {
      const selection = selectionAfterFacet(state.sel, facet, [value])
      const result = await libraryGateway.browse(state.source, selection, state.query.trim() || undefined)
      track = result.tracks.find((candidate) => candidate.uri.startsWith('spotify:track:'))
    } catch {
      dispatch({ type: 'error', error: `Couldn’t open this Spotify ${facet === 'alb' ? 'album' : 'artist'}. Your library is unchanged. Try again.` })
      return
    }
    if (!track) {
      dispatch({ type: 'error', error: `This ${facet === 'alb' ? 'album' : 'artist'} has no Spotify tracks to open.` })
      return
    }
    void navigateSpotify(track, facet === 'alb' ? 'album' : 'artist')
  }
  const setZoom = useCallback((zoom: number) => {
    updateSettings({ zoom: normalizeZoom(zoom, ZOOM_MIN, ZOOM_MAX) })
  }, [updateSettings])
  const openPreferences = () => {
    appGateway.openPreferences().catch(() => dispatch({ type: 'error', error: 'Couldn’t open Preferences. Try again.' }))
  }
  const openLastfmImporter = () => {
    appGateway.openLastFmImporter().catch(() => dispatch({ type: 'error', error: 'Couldn’t open the Last.fm importer. Try again.' }))
  }
  const syncSpotify = useCallback(() => {
    dispatch({ type: 'clear-error' })
    spotifyGateway.sync().catch(() => dispatch({ type: 'error', error: SPOTIFY_SYNC_ERROR }))
  }, [])
  const saveSetupClientId = async (spotifyClientId: string) => {
    if (spotifyClientId === state.settings.spotifyClientId) return
    dispatch({ type: 'settings', settings: { spotifyClientId } })
    await appGateway.updateSettings({ spotifyClientId })
  }
  const selectedAlbum = state.sel.alb?.length === 1 ? state.sel.alb[0] : undefined
  const handlePrefix = (event: Pick<KeyboardEvent, 'key' | 'altKey' | 'ctrlKey' | 'metaKey' | 'isComposing' | 'preventDefault' | 'stopPropagation'>, pane: ActivePane): boolean => {
    if (event.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.key.length !== 1) return false
    const context = browseTypeaheadContextKey(pane, state.source, state.sel, browseKey) + state.settings.ignoreLeadingThe
    if (typeahead.current.context !== context) {
      window.clearTimeout(typeahead.current.timer)
      typeahead.current.buffer = ''
      typeahead.current.context = context
      typeahead.current.candidates = []
    }
    if (event.key === ' ' && !typeahead.current.buffer) return false
    if (!typeahead.current.buffer) {
      const facet = pane === 'track' ? undefined : pane
      const values = facet ? browseFacetValues(state.view, state.viewKey, browseKey, facet, state.settings.ignoreLeadingThe) : []
      typeahead.current = {
        ...typeahead.current,
        buffer: '',
        context,
        candidates: pane === 'track'
          ? projection.getSnapshot().map((track) => ({ value: track.name, id: track.id }))
          : values.map((value) => ({ value })),
      }
    }
    event.preventDefault()
    event.stopPropagation()
    typeahead.current.buffer += event.key
    window.clearTimeout(typeahead.current.timer)
    typeahead.current.timer = window.setTimeout(() => { typeahead.current.buffer = '' }, 1000)
    const prefix = typeahead.current.buffer.toLocaleLowerCase()
    const candidate = typeahead.current.candidates.find(({ value }) => {
      const label = pane === 'track' ? value : facetLabel(labels[state.source].facets[pane === 'cat' ? 0 : pane === 'art' ? 1 : 2], value)
      return label.toLocaleLowerCase().startsWith(prefix)
    })
    if (!candidate) return true
    if (pane === 'track') {
      if (candidate.id === undefined) return true
      trackSelection.single(candidate.id)
      window.requestAnimationFrame(() => {
        const row = document.querySelector<HTMLElement>(`[data-track-id="${candidate.id}"]`)
        row?.focus()
        row?.scrollIntoView({ block: 'nearest' })
      })
    } else {
      selectFacet(pane, [candidate.value], candidate.value)
      const values = typeahead.current.candidates
      const index = values.indexOf(candidate)
      window.requestAnimationFrame(() => {
        const row = document.querySelector<HTMLElement>(`[data-facet="${pane}"] [data-row-index="${index + 1}"]`)
        row?.focus()
        row?.scrollIntoView({ block: 'nearest' })
      })
    }
    return true
  }

  useTauriEvent<string>('view-action', (payload) => {
    if (payload === 'zoom_in') setZoom(state.settings.zoom + 0.1)
    else if (payload === 'zoom_out') setZoom(state.settings.zoom - 0.1)
    else if (payload === 'actual_size') setZoom(1)
    else if (payload === 'toggle_zebra') updateSettings({ zebra: !state.settings.zebra })
    else if (payload === 'toggle_browser') toggleBrowser()
    else if (payload.startsWith('theme_')) updateSettings({ theme: payload.slice(6) as Theme })
  }, reportInfrastructureError)
  useTauriEvent<string>(playbackEvents.action, (payload) => {
    if (payload === 'play_pause') player.toggle()
    else player.step(payload === 'previous' ? -1 : 1)
  }, reportInfrastructureError)
  useTauriEvent('open-preferences', openPreferences, reportInfrastructureError)
  useTauriEvent('open-setup', () => dispatch({ type: 'setup', open: true }), reportInfrastructureError)

  const onKeyDown = useEffectEvent((event: KeyboardEvent) => {
    const modalOpen = Boolean(state.info || state.setup || state.playbackAuthorization || playlistSubject)
    if (event.key === 'Escape' && modalOpen) {
      event.preventDefault()
      if (state.info) closeInfo()
      else if (state.setup) dispatch({ type: 'setup', open: false })
      else if (state.playbackAuthorization) player.cancelPending()
      else setPlaylistSubject(undefined)
      return
    }
    const command = event.metaKey || event.ctrlKey
    if (modalOpen || !routeGlobalShortcut(event)) return
    if (command && ['=', '+', '-', '0'].includes(event.key)) {
      event.preventDefault()
      setZoom(event.key === '0' ? 1 : state.settings.zoom + (event.key === '-' ? -0.1 : 0.1))
    } else if (command && event.key.toLowerCase() === 'a' && activePane === 'track' && tracklistVisible && !(event.target instanceof Element && event.target.closest('input, textarea, [contenteditable]'))) {
      event.preventDefault()
      trackSelection.all(projection.getLayout())
    } else if (command && event.key.toLowerCase() === 'i') {
      event.preventDefault()
      openInfo()
    } else if (command && event.key.toLowerCase() === 'l') {
      event.preventDefault()
      dispatch({ type: 'scope', scope: 'library' })
      window.requestAnimationFrame(() => search.current?.focus())
    } else if (command && event.key === ',') {
      event.preventDefault()
      openPreferences()
    } else if (!command && event.key === ' ' && (!typeahead.current.buffer || typeahead.current.context !== browseTypeaheadContextKey(activePane, state.source, state.sel, browseKey) + state.settings.ignoreLeadingThe)) {
      event.preventDefault()
      typeahead.current.buffer = ''
      player.toggle()
    } else if (!command && event.key.length === 1) {
      handlePrefix(event, activePane)
    } else if (!command && event.key === 'ArrowLeft') {
      event.preventDefault()
      player.step(-1)
    } else if (!command && event.key === 'ArrowRight') {
      event.preventDefault()
      player.step(1)
    } else if (!command && (event.key === 'ArrowUp' || event.key === 'ArrowDown')) {
      if (event.target instanceof Element && event.target.closest('.sidebar')) return
      event.preventDefault()
      const direction = event.key === 'ArrowUp' ? -1 : 1
      if (activePane === 'track') {
        const displayedTracks = projection.getLayout()
        if (!displayedTracks.length) return
        const { anchor } = trackSelection.getSnapshot()
        const current = anchor === undefined ? -1 : positionOf(displayedTracks, anchor) ?? -1
        const index = current < 0 ? 0 : Math.max(0, Math.min(displayedTracks.length - 1, current + direction))
        trackSelection.single(displayedTracks[index].id)
        window.requestAnimationFrame(() => document.querySelector<HTMLElement>(`[data-track-id="${displayedTracks[index].id}"]`)?.scrollIntoView({ block: 'nearest' }))
      } else {
        const facetValues = browseFacetValues(state.view, state.viewKey, browseKey, activePane, state.settings.ignoreLeadingThe)
        const values: (string | undefined)[] = [undefined, ...facetValues]
        const current = values.indexOf(facetAnchors.current[activePane] ?? state.sel[activePane]?.[0])
        const index = Math.max(0, Math.min(values.length - 1, current + direction))
        selectFacet(activePane, values[index] === undefined ? [] : [values[index]], values[index])
        window.requestAnimationFrame(() => document.querySelector<HTMLElement>(`[data-facet="${activePane}"] [data-row-index="${index}"]`)?.scrollIntoView({ block: 'nearest' }))
      }
    }
  })
  useEffect(() => {
    window.addEventListener('keydown', onKeyDown)
    return () => {
      window.removeEventListener('keydown', onKeyDown)
      window.clearTimeout(typeahead.current.timer)
    }
  }, [])

  useEffect(() => {
    const onWheel = (event: WheelEvent) => {
      if (!(event.metaKey || event.ctrlKey) || state.info || state.setup || state.playbackAuthorization || playlistSubject) return
      event.preventDefault()
      setZoom(state.settings.zoom + (event.deltaY < 0 ? 0.1 : -0.1))
    }
    window.addEventListener('wheel', onWheel, { passive: false })
    return () => window.removeEventListener('wheel', onWheel)
  }, [playlistSubject, setZoom, state.info, state.playbackAuthorization, state.setup, state.settings.zoom])

  useEffect(() => {
    if (!originReveal || originReveal.origin.kind !== 'library' || libraryRevealHandled.current === originReveal || !view || !tracklistVisible) return
    libraryRevealHandled.current = originReveal
    const track = projection.getSnapshot().find(track => track.uri === originReveal.uri)
    if (track) trackSelection.single(track.id)
  }, [originReveal, view, tracklistVisible, projection, trackSelection])

  // Overlap the IPC round trip with mounting the new playlist. Only its first
  // layout effect can consume this request. Refreshes always revalidate.
  type Opening = { id: string; request: Promise<PlaylistTrack[]>; preview?: (rows: PlaylistTrack[]) => void }
  const opening = useRef<Opening | undefined>(undefined)
  const openPlaylist = (playlist: PlaylistListView) => {
    if (playlist.itemsAvailable && state.selectedPlaylist !== playlist.id) {
      const pending: Opening = {
        id: playlist.id,
        request: spotifyGateway.playlistTracks(playlist.id, playlist.trackCount >= 4096
          ? rows => pending.preview?.(rows)
          : undefined),
      }
      void pending.request.catch(() => {}) // Navigation can be superseded before mount.
      opening.current = pending
    }
    dispatch({ type: 'playlist', id: playlist.id })
  }
  const loadPlaylist = useCallback((id: string, preview: (rows: PlaylistTrack[]) => void) => {
    const pending = opening.current
    opening.current = undefined
    if (pending?.id !== id) return spotifyGateway.playlistTracks(id)
    pending.preview = preview
    return pending.request
  }, [])
  useLayoutEffect(() => { opening.current = undefined })

  const selectedPlaylist = playlists?.find((playlist) => playlist.id === state.selectedPlaylist)
  const playlistLayout = playlistLayoutFor(selectedPlaylist?.id, state.settings)
  const showPlayingOrigin = () => {
    const origin = state.playing?.origin
    if (!origin) return
    facetAnchors.current = {}
    setOriginReveal({ uri: state.playing!.uri!, origin, queryReset: state.queryReset + 1 })
    dispatch(playbackOriginAction(origin))
  }
  return (
    <main className={`app-shell ${state.settings.zebra ? 'zebra' : ''}`} style={{ zoom: appliedZoom(state.settings.zoom, ZOOM_BASE) }}>
      <TransportBar
        playing={state.playing}
        progress={player.progress}
        query={state.query}
        queryReset={state.queryReset}
        scope={state.scope}
        volume={state.settings.volume}
        searchRef={search}
        onQuery={(query) => dispatch({ type: 'query', query })}
        onScope={(scope) => dispatch({ type: 'scope', scope })}
        onPlay={player.toggle}
        onPrepareStep={state.settings.playbackBackend === 'local' && state.connection.playback_authorized ? playbackGateway.preloadStep : undefined}
        onPrev={() => player.step(-1)}
        onNext={() => player.step(1)}
        onVolume={(volume) => { dispatch({ type: 'settings', settings: { volume } }); player.setVolume(volume) }}
        onSeek={player.seek}
        onOrigin={showPlayingOrigin}
        onArtwork={() => setArtworkOpen(true)}
        onContextMenu={(event) => {
          const uri = state.playing?.uri
          if (!uri) return
          event.preventDefault()
          const id = state.playing?.external ? undefined : state.playing?.trackId ?? undefined
          setPlayingMenu({ x: event.clientX, y: event.clientY, uri,
            name: state.playing?.name ?? 'Unknown Track',
            trackId: id !== undefined && id < SYNTHETIC_BASE ? id : undefined,
          })
        }}
      />
      {playingMenu && <TrackContextMenu x={playingMenu.x} y={playingMenu.y} onClose={() => setPlayingMenu(undefined)}
        onPlaylist={() => setPlaylistSubject({ kind: 'tracks', label: `Track · ${playingMenu.name}`, uris: [playingMenu.uri] })}
        onGoToAlbum={playingMenu.uri.startsWith('spotify:track:') ? () => navigateSpotify(playingMenu, 'album') : undefined}
        onGoToArtist={playingMenu.uri.startsWith('spotify:track:') ? () => navigateSpotify(playingMenu, 'artist') : undefined}
        onInfo={playingMenu.trackId === undefined ? undefined : () => openSingleInfo(playingMenu.trackId!)}
        onRemoveRetune={playingMenu.trackId === undefined ? undefined : () => setTrackDecision({ kind: 'remove', tracks: [{ id: playingMenu.trackId!, uri: playingMenu.uri, name: playingMenu.name }], spotify: false })}
        onRemoveSpotify={playingMenu.trackId === undefined || !playingMenu.uri.startsWith('spotify:track:') ? undefined : () => setTrackDecision({ kind: 'remove', tracks: [{ id: playingMenu.trackId!, uri: playingMenu.uri, name: playingMenu.name }], spotify: true })}
      />}
      <div className="body-grid">
        <Sidebar
          state={{ ...state, view }}
          playlists={playlists}
          onSource={(source) => { facetAnchors.current = {}; dispatch({ type: 'source', source }) }}
          onPlaylist={openPlaylist}
          onPlayPlaylist={player.startPlaylist}
          onReorder={setPlaylists}
          onCollapse={() => updateSettings({ plCollapsed: !state.settings.plCollapsed })}
          onShuffle={(shuffle) => playbackGateway.setShuffle(shuffle).then(() => dispatch({ type: 'settings', settings: { shuffle } })).catch(() => dispatch({ type: 'error', error: 'Couldn’t change shuffle. Playback is unchanged. Try again.' }))}
          onRepeat={(repeat) => playbackGateway.setRepeat(repeat).then(() => dispatch({ type: 'settings', settings: { repeat } })).catch(() => dispatch({ type: 'error', error: 'Couldn’t change repeat mode. Playback is unchanged. Try again.' }))}
          onDrop={(id, subject) => addToPlaylist(id, subject).catch(() => dispatch({ type: 'error', error: 'Couldn’t confirm adding this selection to the playlist. Refresh Spotify and try again.' }))}
          onError={(error) => dispatch({ type: 'error', error })}
          artwork={artworkOpen && state.playing?.uri ? <ArtworkPanel
            uri={state.playing.uri}
            name={state.playing.name ?? 'Now Playing'}
            onClose={() => setArtworkOpen(false)}
          /> : undefined}
        />
        <section className="content" aria-busy={state.browsePending}>
          {state.connection.needs_reauth && <div className="startup-notice reauth-notice"><span>Spotify needs to be reconnected to enable playlists.</span><button onClick={() => spotifyGateway.connect().catch(() => dispatch({ type: 'error', error: 'Couldn’t reconnect Spotify. Try again.' }))}>Reconnect</button></div>}
          {spotifySearchActive ? (
            !state.connectionHydrated ? <div className="spotify-stub"><span>Checking Spotify connection…</span></div> : state.connection.connected ? <SpotifySearch
              key={JSON.stringify([state.query.trim(), state.spotifyNavigation ?? null, state.queryReset])}
              restore={originReveal?.origin.kind === 'spotify' && originReveal.queryReset === state.queryReset ? originReveal : undefined}
              query={state.query.trim()}
              searching={state.spotifySearching}
              results={state.spotifyResults}
              searchError={state.spotifySearchError}
              navigation={state.spotifyNavigation}
              playingUri={state.playing?.uri ?? null}
              onAdd={(album) => spotifyGateway.addAlbum(album)
                .catch((error) => { dispatch({ type: 'error', error: 'Couldn’t confirm adding this album to Retune. Refresh your library and try again.' }); throw error })}
              onAddTrack={(uri) => spotifyGateway.addTrack(uri)
                .catch((error) => { dispatch({ type: 'error', error: 'Couldn’t confirm adding this track to Retune. Refresh your library and try again.' }); throw error })}
              onRemoveTrack={(uri) => spotifyGateway.removeTrack(uri)
                .catch((error) => { dispatch({ type: 'error', error: 'Couldn’t confirm removing this track from Retune. Refresh your library and try again.' }); throw error })}
              onPlay={player.start}
              onPlaylist={setPlaylistSubject}
              onClose={() => dispatch({ type: 'scope', scope: 'library' })}
              onRetrySearch={retrySpotifySearch}
              onDismissSearch={() => dispatch({ type: 'spotifySearchError' })}
              onError={(error) => dispatch({ type: 'error', error })}
            /> : <div className="spotify-stub"><span>Connect to Spotify to search artists and albums.</span><button onClick={() => spotifyGateway.connect().catch(() => dispatch({ type: 'error', error: 'Couldn’t connect to Spotify. Try again.' }))}>Connect to Spotify</button></div>
          ) : selectedPlaylist ? <PlaylistView
            key={selectedPlaylist.id}
            playlist={selectedPlaylist}
            loadPlaylist={loadPlaylist}
            ignoreLeadingThe={state.settings.ignoreLeadingThe}
            onTotals={setPlaylistTotals}
            backLabel={labels[state.source].name}
            revision={state.playlistRevision}
            libraryRevision={state.revision}
            playing={state.playing}
            revealRequest={originReveal?.origin.kind === 'playlist' && originReveal.origin.id === selectedPlaylist.id ? originReveal : undefined}
            columnOrder={playlistLayout.columnOrder}
            columnWidths={playlistLayout.columnWidths}
            hiddenColumns={playlistLayout.hiddenColumns}
            onBack={() => dispatch({ type: 'playlist' })}
            onPreparePlay={state.settings.playbackBackend === 'local' && state.connection.playback_authorized ? playbackGateway.preloadPlaylistTrack : undefined}
            onPlay={(id, tracks, sortColumn, sortDesc, playlist) => player.start(id, tracks, { kind: 'playlist', id: selectedPlaylist.id, sortColumn, sortDesc }, false, playlist)}
            onRate={rateTrack}
            onOpen={(target) => spotifyGateway.openPlaylist(selectedPlaylist.id, target).catch(() => dispatch({ type: 'error', error: 'Couldn’t open this playlist in Spotify. Try again.' }))}
            onPlaylist={setPlaylistSubject}
            onInfo={(tracks) => {
              if (tracks.length > 1 || tracks[0]?.id === null) {
                cancelTrackInfoLoad(infoGeneration)
                dispatch({ type: 'info', info: { kind: 'multiple', tracks } })
              }
              else openInfo(tracks[0]?.id)
            }}
            onReorder={(columnOrder) => updateSettings({
              playlistColumnOrders: playlistOverride(state.settings.playlistColumnOrders, selectedPlaylist.id, columnOrder, PLAYLIST_DEFAULT_COLUMN_ORDER),
            })}
            onColumnWidths={(columnWidths) => updateSettings({
              playlistColumnWidths: playlistOverride(state.settings.playlistColumnWidths, selectedPlaylist.id, columnWidths, {}),
            })}
            onHiddenColumns={(hiddenColumns) => updateSettings({
              playlistHiddenColumns: playlistOverride(state.settings.playlistHiddenColumns, selectedPlaylist.id, hiddenColumns, PLAYLIST_DEFAULT_HIDDEN_COLUMNS),
            })}
            onError={(error) => dispatch({ type: 'error', error })}
          />
          : (
            <>
              <BrowserPane state={{ ...state, browseKey }} anchors={facetAnchors} onActivate={setActivePane} onSelect={selectFacet} onPlay={playFacet} onToggle={toggleBrowserPane} onNavigate={(facet, value) => void navigateFacetSpotify(facet, value)} onPrefix={(event, facet) => handlePrefix(event.nativeEvent, facet)} />
              {selectedAlbum !== undefined && view && !view.albumRatingAmbiguous && view.albumRatingArtist !== null && (
                <AlbumRatingStrip
                  album={selectedAlbum}
                  rating={view?.albumRating ?? null}
                  onRate={(stars) => rate(`album:${state.source}:${view.albumRatingArtist}:${selectedAlbum}`, () => libraryGateway.setAlbumRating(state.source, view.albumRatingArtist!, selectedAlbum, stars))}
                />
              )}
              {state.notice && <div className="startup-notice"><span>{state.notice}</span><button aria-label="Dismiss notice" onClick={() => dispatch({ type: 'notice' })}>×</button></div>}
              <LibraryTrackList
                projection={projection}
                label={labels[state.source]}
                selection={trackSelection}
                playing={state.playing}
                columnOrder={state.settings.columnOrder}
                columnWidths={state.settings.columnWidths}
                hiddenColumns={state.settings.hiddenColumns}
                sortColumn={state.settings.sortColumn}
                sortDesc={state.settings.sortDesc}
                empty={libraryEmpty}
                onActivate={() => setActivePane('track')}
                onSetup={() => dispatch({ type: 'setup', open: true })}
                onPreparePlay={state.settings.playbackBackend === 'local' && state.connection.playback_authorized ? playbackGateway.preloadLibraryTrack : undefined}
                onPlay={(id) => player.start(id, projection.getSnapshot(), { kind: 'library', source: state.source, selection: state.sel, query: state.scope === 'library' ? state.query : '' })}
                onEnabled={setTrackEnabled}
                onRate={rateTrack}
                onInfo={openInfo}
                onMerge={(tracks) => setTrackDecision({ kind: 'merge', ids: tracks.map((track) => track.id) })}
                onRemoveRetune={(tracks) => setTrackDecision({ kind: 'remove', tracks, spotify: false })}
                onRemoveSpotify={(track) => setTrackDecision({ kind: 'remove', tracks: [track], spotify: true })}
                onPlaylist={setPlaylistSubject}
                onGoToAlbum={(track) => navigateSpotify(track, 'album')}
                onGoToArtist={(track) => navigateSpotify(track, 'artist')}
                onReorder={(columnOrder) => updateSettings({ columnOrder })}
                onColumnWidths={(columnWidths) => updateSettings({ columnWidths })}
                onHiddenColumns={(hiddenColumns) => updateSettings({ hiddenColumns })}
                onSort={(sortColumn, sortDesc) => updateSettings({ sortColumn, sortDesc })}
                onPrefix={(event) => handlePrefix(event.nativeEvent, 'track')}
              />
            </>
          )}
          {state.error && <ErrorNotice className="error-banner" onDismiss={() => dispatch({ type: 'clear-error' })}><span>{state.error}</span></ErrorNotice>}
          <StatusBar view={view} counts={selectedPlaylist ? playlistTotals?.playlistId === selectedPlaylist.id ? playlistTotals.counts : null : undefined} unit={selectedPlaylist ? 'track' : labels[state.source].item} browsePending={!selectedPlaylist && state.browsePending} syncPhase={state.syncPhase} syncProgress={state.syncProgress} importStatus={state.importStatus} spotifySyncStatus={state.spotifySyncStatus} lastfmImport={state.lastfmImport} onSpotifySync={syncSpotify} onLastfmImport={openLastfmImporter} empty={!selectedPlaylist && libraryEmpty} />
        </section>
      </div>
      {state.info?.kind === 'single' && <GetInfo key={state.info.track.id} track={state.info.track} onCancel={closeInfo} onSaved={() => {
        closeInfo()
        dispatch({ type: 'refresh' })
      }} onError={(error) => dispatch({ type: 'error', error })} />}
      {state.info?.kind === 'multiple' && <MultipleItemInformation tracks={state.info.tracks} onCancel={closeInfo} onSaved={closeInfo} onError={(error) => dispatch({ type: 'error', error })} />}
      {trackDecision?.kind === 'merge' && <TrackMergeDialog ids={trackDecision.ids} onClose={() => setTrackDecision(undefined)} onChanged={(id) => {
        dispatch({ type: 'refresh' })
        trackSelection.reset(id)
      }} />}
      {trackDecision?.kind === 'remove' && <RemoveTrackDialog tracks={trackDecision.tracks} spotify={trackDecision.spotify} onClose={() => setTrackDecision(undefined)} onChanged={() => { dispatch({ type: 'refresh' }); trackSelection.reset() }} />}
      {state.setup && <SetupLibrary settings={state.settings} connected={state.connection.connected} connectionHydrated={state.connectionHydrated} onCancel={() => dispatch({ type: 'setup', open: false })} onConnect={(clientId) => saveSetupClientId(clientId)
        .then(spotifyGateway.connect)
        .catch(() => dispatch({ type: 'error', error: 'Couldn’t connect to Spotify. Try again.' }))} onSync={(clientId) => saveSetupClientId(clientId)
        .then(() => {
          dispatch({ type: 'setup', open: false })
          return spotifyGateway.sync()
        })
        .catch(() => dispatch({ type: 'error', error: SPOTIFY_SYNC_ERROR }))} />}
      {state.playbackAuthorization && <PlaybackAuthorization prompt={state.playbackAuthorization} onCancel={player.cancelPending} onAuthorize={spotifyGateway.authorizePlayback} />}
      {playlistSubject && <AddToPlaylist subject={playlistSubject} revision={state.playlistRevision} onAdd={addToPlaylist} onClose={() => setPlaylistSubject(undefined)} onError={(error) => dispatch({ type: 'error', error })} />}
      {nativeDragActive && <div className="native-drop-overlay"><strong>Drop to add to Library</strong><span>Audio files and folders</span></div>}
    </main>
  )
}

function Marquee({ text, strong }: { text: string; strong?: boolean }) {
  const visible = useSyncExternalStore(subscribeDocumentVisibility, documentVisible)
  const outer = useRef<HTMLDivElement>(null)
  const inner = useRef<HTMLSpanElement>(null)
  const [distance, setDistance] = useState(0)
  useEffect(() => {
    const measure = () => setDistance(Math.max(0, (inner.current?.scrollWidth ?? 0) - (outer.current?.clientWidth ?? 0)))
    measure()
    window.addEventListener('resize', measure)
    return () => window.removeEventListener('resize', measure)
  }, [text])
  return <div ref={outer} className="lcd-line">
    <span
      ref={inner}
      className={`marquee${distance > 0 ? ' scrolling' : ''}${strong ? ' strong' : ''}`}
      style={distance > 0 ? { '--marquee-distance': `-${distance}px`, animationDuration: `${Math.max(8, Math.round(distance / 12))}s`, animationPlayState: visible ? 'running' : 'paused' } as React.CSSProperties : undefined}
    >{text}</span>
  </div>
}

function useArtwork(uri: string | null | undefined, minWidth: number) {
  const [artwork, setArtwork] = useState<string | null>(null)
  useEffect(() => {
    let current = true
    if (!uri) {
      setArtwork(null)
      return () => { current = false }
    }
    setArtwork(null)
    loadArtwork(() => spotifyGateway.artwork(uri, minWidth))
      .then((url) => {
        if (current) setArtwork(url)
      })
    return () => { current = false }
  }, [minWidth, uri])
  return artwork
}

function ArtworkPanel({ uri, name, onClose }: { uri: string; name: string; onClose: () => void }) {
  const [expanded, setExpanded] = useState(false)
  const artwork = useArtwork(uri, 300)
  return <>
    <div className="sidebar-artwork">
      <button type="button" className="sidebar-artwork-close" aria-label="Hide album artwork" onClick={onClose}>×</button>
      <button type="button" className="sidebar-artwork-open" aria-label={`Enlarge artwork for ${name}`} disabled={!artwork} onClick={() => setExpanded(true)}>
        {artwork ? <img src={artwork} alt={`${name} album artwork`} /> : <span aria-hidden="true">♪</span>}
      </button>
    </div>
    {expanded && <TrackArtworkLightbox uri={uri} name={name} onClose={() => setExpanded(false)} />}
  </>
}

function TrackArtworkLightbox({ uri, name, onClose }: { uri: string; name: string; onClose: () => void }) {
  const artwork = useArtwork(uri, 640)
  return <ArtworkLightbox artwork={artwork} name={name} onClose={onClose} />
}

const noProgressSubscription = () => () => {}

export function TransportBar({ playing, progress, query, queryReset, scope, volume, searchRef, onQuery, onScope, onPlay, onPrepareStep, onPrev, onNext, onVolume, onSeek, onOrigin, onArtwork, onContextMenu }: {
  playing: State['playing']; query: string; queryReset?: number; scope: State['scope']
  progress?: ReturnType<typeof createPlaybackProgress>
  volume: number
  searchRef: React.RefObject<HTMLInputElement | null>
  onQuery: (query: string) => void; onScope: (scope: State['scope']) => void; onSeek: (seconds: number) => void
  onPrepareStep?: (currentId: number, direction: -1 | 1) => void
  onPlay: () => void; onPrev: () => void; onNext: () => void; onVolume: (volume: number) => void; onOrigin: () => void; onArtwork: () => void
  onContextMenu?: React.MouseEventHandler<HTMLDivElement>
}) {
  const [queryDraft, setQueryDraft] = useState(query)
  const queryTimer = useRef(0)
  const lastQueryEdit = useRef(-Infinity)
  const previousQueryReset = useRef(queryReset)
  useEffect(() => {
    // Only navigation resets the edit buffer; an applied query may be an older edit.
    if (previousQueryReset.current === queryReset) return
    previousQueryReset.current = queryReset
    lastQueryEdit.current = -Infinity
    window.clearTimeout(queryTimer.current)
    setQueryDraft(query)
  }, [query, queryReset])
  useEffect(() => () => window.clearTimeout(queryTimer.current), [])
  const commitQuery = (next: string) => {
    window.clearTimeout(queryTimer.current)
    if (next !== query) onQuery(next)
  }
  const nativeElapsed = useSyncExternalStore(progress?.subscribe ?? noProgressSubscription, progress?.getSnapshot ?? (() => playing?.elapsed ?? 0))
  const elapsed = !playing ? 0 : nativeElapsed
  const shown = playing && {
    name: (playing.name ?? 'Unknown Track') + (playing.external ? ' (Spotify)' : ''),
    art: playing.art ?? '',
    alb: playing.alb ?? '',
  }
  const duration = playing?.durationSecs ?? 0
  const uri = playing?.uri
  const artwork = useArtwork(uri, 128)
  function prepareStep(event: React.MouseEvent, direction: -1 | 1) {
    if (event.button === 0 && !event.ctrlKey && playing && !playing.external && playing.trackId !== null) {
      onPrepareStep?.(playing.trackId, direction)
    }
  }
  return <header className="transport">
    <div className="transport-controls">
      <div className="transport-buttons">
        <button aria-label="Previous track" onMouseDown={event => prepareStep(event, -1)} onClick={onPrev}>⏮</button>
        <button className="play-button" aria-label={playing?.isPlaying ? 'Pause' : 'Play'} onClick={onPlay}>{playing?.isPlaying ? '⏸' : '▶'}</button>
        <button aria-label="Next track" onMouseDown={event => prepareStep(event, 1)} onClick={onNext}>⏭</button>
      </div>
      <label className="volume-control"><span aria-hidden="true">−</span><input aria-label="Volume" type="range" min="0" max="100" value={volume} style={{ '--volume': `${volume}%` } as React.CSSProperties} onChange={(event) => onVolume(Number(event.target.value))} /><span aria-hidden="true">+</span></label>
    </div>
    <div
      className={`lcd ${playing?.external ? 'external' : ''} ${shown ? '' : 'idle'} ${playing?.origin ? 'returnable' : ''}`}
      role={playing?.origin ? 'button' : undefined}
      tabIndex={playing?.origin ? 0 : undefined}
      aria-label={playing?.origin ? 'Show playing source' : undefined}
      title={playing?.origin ? 'Show playing source' : undefined}
      onContextMenu={onContextMenu}
      onClick={(event) => {
        if (!playing?.origin || (event.target as Element).closest('input')) return
        onOrigin()
      }}
      onKeyDown={(event) => {
        if (event.target !== event.currentTarget || !playing?.origin || (event.key !== 'Enter' && event.key !== ' ')) return
        event.preventDefault()
        onOrigin()
      }}
    >
      <button type="button" className="lcd-artwork" aria-label="Show album artwork" disabled={!uri} onClick={(event) => { event.stopPropagation(); onArtwork() }}>{artwork ? <img src={artwork} alt="" /> : <span aria-hidden="true">♪</span>}</button>
      <div className="lcd-copy">
        <Marquee text={shown?.name ?? 'Retune'} strong />
        <div className="lcd-meta">{shown ? <><span className="lcd-artist">{shown.art}</span><span className="lcd-album"> · {shown.alb}</span></> : 'Not Playing'}</div>
        <div className="progress-row"><time>{shown ? formatTime(elapsed) : '—:—'}</time><input
          aria-label="Playback position"
          type="range"
          min="0"
          max={duration || 1}
          value={Math.min(elapsed, duration || 1)}
          disabled={!shown || !duration}
          style={{ '--progress': `${duration ? Math.min(100, elapsed / duration * 100) : 0}%` } as React.CSSProperties}
          onInput={(event) => onSeek(Number(event.currentTarget.value))}
        /><time>{shown ? `-${formatTime(Math.max(0, duration - elapsed))}` : ''}</time></div>
      </div>
    </div>
    <div className="search-area">
      <input ref={searchRef} className="search" type="search" value={queryDraft} onChange={(event) => {
        const next = event.target.value
        setQueryDraft(next)
        window.clearTimeout(queryTimer.current)
        const now = performance.now()
        const rapidEdit = now - lastQueryEdit.current < 16
        lastQueryEdit.current = now
        // Yield the input event before projecting results, even with a warm index.
        const delay = scope === 'spotify' ? 80 : rapidEdit ? 12 : 0
        queryTimer.current = window.setTimeout(() => onQuery(next), delay)
      }} onBlur={() => commitQuery(queryDraft)} placeholder={`⌕ Search ${scope === 'library' ? 'Library' : 'Spotify'}`} />
      <div className="search-scope">
        <div className="scope-pills" aria-label="Search scope">
          <button className={scope === 'library' ? 'active' : ''} onClick={() => { commitQuery(queryDraft); onScope('library') }}>Library</button>
          <button className={scope === 'spotify' ? 'active' : ''} onClick={() => { commitQuery(queryDraft); onScope('spotify') }}>Spotify</button>
        </div>
      </div>
    </div>
  </header>
}

function Sidebar({ state, playlists: incomingPlaylists, onSource, onPlaylist, onPlayPlaylist, onReorder, onCollapse, onShuffle, onRepeat, onDrop, onError, artwork }: {
  state: State
  playlists?: PlaylistListView[]
  onSource: (source: Source) => void
  onPlaylist: (playlist: PlaylistListView) => void
  onPlayPlaylist: (playlist: PlaylistListView) => void
  onReorder: (playlists: PlaylistListView[]) => void
  onCollapse: () => void
  onShuffle: (shuffle: boolean) => void
  onRepeat: (repeat: RepeatMode) => void
  onDrop: (id: string, subject: PlaylistSubject) => void
  onError: (error: string) => void
  artwork?: React.ReactNode
}) {
  const playlists = useMemo(() => incomingPlaylists ? [...incomingPlaylists.filter(p => !p.shadow), ...incomingPlaylists.filter(p => p.shadow)] : undefined, [incomingPlaylists])
  const [discovering, setDiscovering] = useState(false)
  const [shadowBusy, setShadowBusy] = useState(false)
  const shadowPending = useRef(false)
  const shadowAction = async (action: () => Promise<void>) => {
    if (shadowPending.current) return
    shadowPending.current = true
    setShadowBusy(true)
    setMenu(undefined)
    try { await action() } catch (error) { onError(String(error)) }
    finally { shadowPending.current = false; setShadowBusy(false) }
  }
  const [creating, setCreating] = useState(false)
  const [name, setName] = useState('')
  const [dropTarget, setDropTarget] = useState<string>()
  const [dragging, setDragging] = useState<string>()
  const [insertBefore, setInsertBefore] = useState<number>()
  const [menu, setMenu] = useState<{ x: number; y: number; playlist: PlaylistListView }>()
  const [confirming, setConfirming] = useState<PlaylistListView>()
  const [busy, setBusy] = useState(false)
  const [createBusy, setCreateBusy] = useState(false)
  const createPending = useRef(new Set<string>())
  const playlistDrag = useRef<{ id: string; pointerId: number; startY: number; moved: boolean } | undefined>(undefined)
  const dragInsertBefore = useRef<number | undefined>(undefined)
  const suppressPlaylistClick = useRef(false)
  const playlistPrefix = useRef({ text: '', at: 0 })
  const create = async () => {
    if (!name.trim() || !beginPendingEntity(createPending.current, 'create')) return
    setCreateBusy(true)
    try {
      await spotifyGateway.createPlaylist(name)
      setName('')
      setCreating(false)
    } catch {
      onError('Couldn’t confirm playlist creation. Refresh Spotify playlists and try again.')
    } finally {
      createPending.current.delete('create')
      setCreateBusy(false)
    }
  }
  const reorder = async (dragged: string, target: number) => {
    if (!playlists) return
    const ids = moveToIndex(playlists.map((playlist) => playlist.id), dragged, target)
    const reordered = ids.map((id) => playlists.find((playlist) => playlist.id === id)!)
    setInsertBefore(undefined)
    onReorder(reordered)
    try { await spotifyGateway.reorderPlaylists(ids) }
    catch { onReorder(playlists); onError('Couldn’t confirm playlist order. Refresh Spotify playlists and try again.') }
  }
  const cancelPlaylistDrag = () => {
    playlistDrag.current = undefined
    dragInsertBefore.current = undefined
    setDragging(undefined)
    setInsertBefore(undefined)
  }
  const unfollow = async () => {
    if (!confirming) return
    setBusy(true)
    try {
      await spotifyGateway.unfollowPlaylist(confirming.id)
      setConfirming(undefined)
    } catch {
      onError('Couldn’t confirm unfollowing this playlist. Refresh Spotify playlists and try again.')
    } finally {
      setBusy(false)
    }
  }
  return <><aside className="sidebar" tabIndex={0} onPointerDownCapture={() => { playlistPrefix.current = { text: '', at: 0 } }} onBlur={(event) => {
    if (!event.currentTarget.contains(event.relatedTarget as Node | null)) playlistPrefix.current = { text: '', at: 0 }
  }} onKeyDown={(event) => {
    if (!event.nativeEvent.isComposing && !event.altKey && !event.ctrlKey && !event.metaKey && event.key.length === 1
      && (event.target === event.currentTarget || (event.target as Element).closest('.playlist-row, .source-row'))) {
      const now = performance.now()
      if (now - playlistPrefix.current.at > 1000) playlistPrefix.current.text = ''
      if (event.key !== ' ' || playlistPrefix.current.text) {
        event.preventDefault()
        event.stopPropagation()
        playlistPrefix.current = { text: playlistPrefix.current.text + event.key, at: now }
        const row = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('.playlist-row')]
          .find(row => row.dataset.playlistName?.toLocaleLowerCase().startsWith(playlistPrefix.current.text.toLocaleLowerCase()))
        row?.click()
        row?.focus()
        row?.scrollIntoView({ block: 'nearest' })
        return
      }
    }
    if (event.target instanceof HTMLInputElement || (event.key !== 'ArrowUp' && event.key !== 'ArrowDown')) return
    event.preventDefault()
    event.stopPropagation()
    playlistPrefix.current = { text: '', at: 0 }
    const rows = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('.source-row, .playlist-row')]
    const current = rows.findIndex((row) => row.classList.contains('active'))
    const next = rows[current + (event.key === 'ArrowUp' ? -1 : 1)]
    next?.click()
    next?.focus()
    next?.scrollIntoView({ block: 'nearest' })
  }}>
    <div className="section-label">Library</div>
    {(Object.keys(labels) as Source[]).map((source) => <button key={source} className={`source-row ${state.source === source && !state.selectedPlaylist ? 'active' : ''}`} onClick={() => onSource(source)}>
      <span>{labels[source].icons}</span><span>{labels[source].name}</span><span className="source-count">{state.view?.counts.perSource[source] ?? '—'}</span>
    </button>)}
    <button className="section-label playlists-label" aria-expanded={!state.settings.plCollapsed} onClick={onCollapse}><span className={`disclosure ${state.settings.plCollapsed ? 'collapsed' : ''}`} aria-hidden="true">▾</span><span>Playlists</span></button>
    <div className="playlist-list">
    {!state.settings.plCollapsed && creating && <div className="playlist-new-row"><input autoFocus aria-label="Playlist name" disabled={createBusy} value={name} onChange={(event) => setName(event.target.value)} onKeyDown={(event) => {
      if (event.key === 'Enter') void create()
      else if (event.key === 'Escape') { setCreating(false); setName('') }
    }} /></div>}
    {!state.settings.plCollapsed && playlists?.map((playlist, index) => <Fragment key={playlist.id}>{playlist.shadow && !playlists[index - 1]?.shadow && <div className="section-label">Shadowed playlists</div>}<button
      data-playlist-name={playlist.name}
      className={`playlist-row ${state.selectedPlaylist === playlist.id || dropTarget === playlist.id ? 'active' : ''} ${dragging === playlist.id ? 'dragging' : ''} ${insertBefore === index ? 'insert-before' : ''} ${insertBefore === playlists.length && index === playlists.length - 1 ? 'insert-after' : ''}`}
      onClick={(event) => {
        if (suppressPlaylistClick.current) { suppressPlaylistClick.current = false; event.preventDefault(); return }
        onPlaylist(playlist)
      }}
      onDoubleClick={() => { if (!suppressPlaylistClick.current) onPlayPlaylist(playlist) }}
      onPointerDown={(event) => {
        if (event.button !== 0) return
        suppressPlaylistClick.current = false
        playlistDrag.current = { id: playlist.id, pointerId: event.pointerId, startY: event.clientY, moved: false }
        event.currentTarget.setPointerCapture(event.pointerId)
      }}
      onPointerMove={(event) => {
        const drag = playlistDrag.current
        if (!drag || drag.pointerId !== event.pointerId || (!drag.moved && Math.abs(event.clientY - drag.startY) < 4)) return
        drag.moved = true
        event.preventDefault()
        setDragging(drag.id)
        const rows = [...event.currentTarget.parentElement!.querySelectorAll<HTMLElement>('.playlist-row')]
        const target = insertionIndexAtY(rows.map((row) => { const bounds = row.getBoundingClientRect(); return bounds.top + bounds.height / 2 }), event.clientY)
        dragInsertBefore.current = target
        setInsertBefore(target)
      }}
      onPointerUp={(event) => {
        const drag = playlistDrag.current
        if (!drag || drag.pointerId !== event.pointerId) return
        const target = dragInsertBefore.current
        const moved = drag.moved
        cancelPlaylistDrag()
        if (!moved || target === undefined) return
        event.preventDefault()
        suppressPlaylistClick.current = true
        window.setTimeout(() => { suppressPlaylistClick.current = false }, 0)
        void reorder(drag.id, target)
      }}
      onPointerCancel={cancelPlaylistDrag}
      onDragOver={(event) => {
        if (!playlist.owned) return
        if (!event.dataTransfer.types.includes(DRAG_TYPE)) return
        if (event.dataTransfer.types.includes(DRAG_LOCAL_TYPE)) { setDropTarget(undefined); return }
        event.preventDefault()
        event.dataTransfer.dropEffect = 'copy'
        setDropTarget(playlist.id)
      }}
      onDragLeave={(event) => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDropTarget(undefined) }}
      onDrop={(event) => {
        event.preventDefault()
        if (!playlist.owned) return
        setDropTarget(undefined)
        try {
          const subject = JSON.parse(event.dataTransfer.getData(DRAG_TYPE)) as PlaylistSubject
          if (hasLocalTracks(subject)) onError(LOCAL_PLAYLIST_HINT)
          else onDrop(playlist.id, subject)
        }
        catch { onError('Couldn’t read the dragged playlist item. Nothing was changed. Try again.') }
      }}
      onContextMenu={(event) => { event.preventDefault(); setMenu({ x: event.clientX, y: event.clientY, playlist }) }}
    >
      <span title={playlist.shadow ? SHADOW_PLAYLIST_HINT : undefined}>{playlist.shadow ? '◐' : playlist.owned ? '' : '🌐'}</span><span title={playlist.name}>{playlist.name}</span><span className="source-count">{playlist.trackCount}</span>
    </button>{menu?.playlist.id === playlist.id && <ContextMenu x={menu.x} y={menu.y} onClose={() => setMenu(undefined)}>{playlist.shadow ? <><button disabled={shadowBusy} onClick={() => void shadowAction(() => spotifyGateway.refreshShadows(playlist.id, true))}>Refresh shadow</button><button disabled={shadowBusy} onClick={() => void shadowAction(() => spotifyGateway.stopShadowing(playlist.id))}>Stop shadowing</button></> : <>{!playlist.owned && <button disabled={shadowBusy} onClick={() => void shadowAction(() => spotifyGateway.shadowPlaylist(playlist.id))}>Shadow playlist</button>}<button onClick={() => { setConfirming(playlist); setMenu(undefined) }}>{playlist.owned ? 'Delete Playlist…' : 'Unfollow Playlist…'}</button></>}</ContextMenu>}</Fragment>)}
    </div>
    <button className="shadow-discover-button" title={SHADOW_PLAYLIST_HINT} aria-description={SHADOW_PLAYLIST_HINT} onClick={() => setDiscovering(true)}>Shadow playlists…</button>
    {artwork}
    <div className="sidebar-actions">
      <button data-tooltip="New playlist" aria-label="New playlist" onClick={() => { setCreating(true); if (state.settings.plCollapsed) onCollapse() }}><svg aria-hidden="true" width="14" height="14" viewBox="0 0 18 18" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round"><path d="M9 3.6v10.8M3.6 9h10.8" /></svg></button>
      <button className={state.settings.shuffle ? 'active' : ''} data-tooltip={`Shuffle: ${state.settings.shuffle ? 'on' : 'off'}`} aria-label={`Shuffle: ${state.settings.shuffle ? 'on' : 'off'}`} aria-pressed={state.settings.shuffle} onClick={() => onShuffle(!state.settings.shuffle)}><svg aria-hidden="true" width="15" height="15" viewBox="0 0 18 18" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round"><path d="M2.6 5h3.2C7 5 7.9 6.4 9 9s2 4 3.2 4h2.6M2.6 13h3.2C7 13 7.9 11.6 9 9s2-4 3.2-4h2.6M12.9 3.1 15.1 5l-2.2 1.9M12.9 11.1l2.2 1.9-2.2 1.9" /></svg></button>
      <button className={state.settings.repeat !== 'off' ? 'active' : ''} data-tooltip={`Repeat: ${state.settings.repeat}`} aria-label={`Repeat: ${state.settings.repeat}`} aria-pressed={state.settings.repeat !== 'off'} onClick={() => onRepeat(state.settings.repeat === 'off' ? 'all' : state.settings.repeat === 'all' ? 'one' : 'off')}><svg aria-hidden="true" width="15" height="15" viewBox="0 0 18 18" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round"><path d="M3.9 9.4V7.2a3 3 0 0 1 3-3h6.5M11.6 2.4l2.1 1.8L11.6 6M14.1 8.6v2.2a3 3 0 0 1-3 3H4.6M6.4 12l-2.1 1.8 2.1 1.8" /></svg>{state.settings.repeat === 'one' && <span className="repeat-one-badge" aria-hidden="true">1</span>}</button>
    </div>
  </aside>{discovering && <ShadowDiscovery playlists={playlists ?? []} onClose={() => setDiscovering(false)} />}{confirming && <ModalDialog className="get-info playlist-confirm" labelledBy="playlist-confirm-title" onCancel={busy ? undefined : () => setConfirming(undefined)} onSubmit={busy ? undefined : unfollow} closeOnBackdrop><h2 id="playlist-confirm-title">{confirming.owned ? 'Delete Playlist?' : 'Unfollow Playlist?'}</h2><p>{confirming.owned ? `Delete “${confirming.name}” from Spotify?` : `Stop following “${confirming.name}”?`}</p><div className="modal-actions"><button type="button" autoFocus disabled={busy} onClick={() => setConfirming(undefined)}>Cancel</button><button type="submit" className="danger" disabled={busy}>{busy ? 'Working…' : confirming.owned ? 'Delete' : 'Unfollow'}</button></div></ModalDialog>}</>
}

function PlaylistView({ playlist, loadPlaylist, ignoreLeadingThe, onTotals, backLabel, revision, libraryRevision, playing, revealRequest, columnOrder, columnWidths, hiddenColumns, onBack, onPlay, onPreparePlay, onRate, onOpen, onPlaylist, onInfo, onReorder, onColumnWidths, onHiddenColumns, onError }: {
  playlist: PlaylistListView
  loadPlaylist: (id: string, preview: (rows: PlaylistTrack[]) => void) => Promise<PlaylistTrack[]>
  ignoreLeadingThe: boolean
  onTotals: (totals: { playlistId: string; counts: Pick<BrowseView['counts'], 'tracks' | 'totalSecs'> | null }) => void
  backLabel: string
  revision: number
  libraryRevision: number
  playing: State['playing']
  revealRequest?: { uri: string; origin: PlaybackOrigin }
  columnOrder: ColumnKey[]
  columnWidths: Partial<Record<ColumnKey, number>>
  hiddenColumns: ColumnKey[]
  onBack: () => void
  onPreparePlay?: typeof playbackGateway.preloadPlaylistTrack
  onPlay: (id: number, tracks: readonly PlaybackTrack[], sortColumn: ColumnKey | null, sortDesc: boolean, playlist?: PlaylistStart) => void
  onRate: (id: number, stars: number) => void
  onOpen: (target: 'app' | 'web') => void
  onPlaylist: (subject: PlaylistSubject) => void
  onInfo: (tracks: PlaylistTrack[]) => void
  onReorder: (order: ColumnKey[]) => void
  onColumnWidths: (widths: Partial<Record<ColumnKey, number>>) => void
  onHiddenColumns: (columns: ColumnKey[]) => void
  onError: (error: string) => void
}) {
  const [shadowBusy, setShadowBusy] = useState(false)
  const [shadowProgress, setShadowProgress] = useState<ShadowProgressValue>()
  const [shadowError, setShadowError] = useState('')
  const shadowPending = useRef(false)
  const shadowAction = async () => {
    if (shadowPending.current) return
    shadowPending.current = true
    setShadowBusy(true)
    setShadowProgress(undefined)
    setShadowError('')
    try {
      if (playlist.shadow) await spotifyGateway.refreshShadows(playlist.id, true, setShadowProgress)
      else await spotifyGateway.shadowPlaylist(playlist.id, undefined, setShadowProgress)
    } catch (error) { setShadowError(String(error)); onError(String(error)) }
    finally { shadowPending.current = false; setShadowBusy(false) }
  }
  const isShadow = !!playlist.shadow
  useEffect(() => {
    if (isShadow) void spotifyGateway.refreshShadows(playlist.id).catch(() => { /* Status is stored with the cached shadow. */ })
  }, [playlist.id, isShadow])
  const [trackState, setTrackState] = useState(() => loadingPlaylistRows<PlaylistTrack>(playlist.id))
  const [selected, setSelected] = useState<Set<number>>(new Set())
  const [selectionAnchor, setSelectionAnchor] = useState<number>()
  const [focusedUpstreamIndex, setFocusedUpstreamIndex] = useState<number>()
  const trackPrefix = useRef({ text: '', at: 0 })
  const pendingRowFocus = useRef<number>(undefined)
  const [insertBefore, setInsertBefore] = useState<number>()
  const [mutating, setMutating] = useState(false)
  const [addingToLibrary, setAddingToLibrary] = useState(0)
  const [sortColumn, setSortColumn] = useState<ColumnKey | null>(null)
  const [sortDesc, setSortDesc] = useState(false)
  const [liveWidths, setLiveWidths] = useState(columnWidths)
  const [menu, setMenu] = useState<{ x: number; y: number; upstreamIndex?: number }>()
  const onErrorRef = useRef(onError)
  const trackDrag = useRef<{ indices: number[]; pointerId: number; startY: number; moved: boolean } | undefined>(undefined)
  const dragInsertBefore = useRef<number | undefined>(undefined)
  const suppressTrackClick = useRef(false)
  const headerDragged = useRef(false)
  const columnDrag = useRef<{ column: ColumnKey; pointerId: number; startX: number; element: HTMLButtonElement } | undefined>(undefined)
  const resize = useRef<{ column: ColumnKey; pointerId: number; startX: number; startWidth: number; scale: number } | undefined>(undefined)
  onErrorRef.current = onError
  const previewing = trackState.playlistId === playlist.id && trackState.status === 'loading' && trackState.rows.length > 0 && sortColumn === null
  const tracks = previewing ? trackState.rows : currentPlaylistRows(trackState, playlist.id)
  useEffect(() => {
    onTotals({ playlistId: playlist.id, counts: playlistRowsReady(trackState, playlist.id) ? {
      tracks: trackState.rows.length, totalSecs: trackState.rows.reduce((total, track) => total + track.durationSecs, 0),
    } : null })
  }, [onTotals, playlist.id, trackState])
  const canChangePlaylist = playlist.owned && playlistRowsReady(trackState, playlist.id) && tracks.length === playlist.trackCount
  const canReorder = canChangePlaylist && sortColumn === null
  useEffect(() => setLiveWidths(columnWidths), [columnWidths])
  useEffect(() => {
    setTrackState(loadingPlaylistRows(playlist.id))
    setSelected(new Set())
    setSelectionAnchor(undefined)
    setFocusedUpstreamIndex(undefined)
    trackPrefix.current = { text: '', at: 0 }
  }, [playlist.id, playlist.itemsAvailable, revision])
  useLayoutEffect(() => {
    if (!playlist.itemsAvailable) {
      return
    }
    let active = true
    loadPlaylist(playlist.id, rows => {
      if (!active) return
      flushSync(() => setTrackState(current => current.status === 'loading' && current.playlistId === playlist.id
        ? { ...current, rows } : current))
    })
      .then((rows) => {
        if (!active) return
        // Commit the validated rows before WebKit takes its next rendering opportunity.
        flushSync(() => setTrackState((current) => resolvedPlaylistRows(current, playlist.id, rows)))
      })
      .catch(() => {
        if (!active) return
        setTrackState((current) => playlistRowsReady(current, playlist.id) ? current : failedPlaylistRows(current, playlist.id))
        onErrorRef.current('Couldn’t load this playlist. Existing tracks are unchanged. Try again.')
      })
    return () => { active = false }
  }, [playlist.id, playlist.itemsAvailable, revision, libraryRevision, loadPlaylist])
  useEffect(() => {
    setSortColumn(null)
    setSortDesc(false)
  }, [playlist.id])
  useEffect(() => {
    const selectAll = (event: KeyboardEvent) => {
      if (!(event.metaKey || event.ctrlKey) || event.key.toLowerCase() !== 'a' || (event.target as Element | null)?.closest('input, textarea, select')) return
      event.preventDefault()
      if (previewing) return
      setSelected(new Set(tracks.map((_, index) => index)))
      setSelectionAnchor(tracks.length ? 0 : undefined)
    }
    window.addEventListener('keydown', selectAll)
    return () => window.removeEventListener('keydown', selectAll)
  }, [tracks, previewing])
  const rows = useMemo(() => playlistRows(tracks, sortColumn, sortDesc, ignoreLeadingThe), [tracks, sortColumn, sortDesc, ignoreLeadingThe])
  const rovingUpstreamIndex = rows.some((row) => row.upstreamIndex === focusedUpstreamIndex)
    ? focusedUpstreamIndex
    : rows.find((row) => selected.has(row.upstreamIndex))?.upstreamIndex ?? rows[0]?.upstreamIndex
  const playRow = (index: number) => {
    if (previewing) return
    const handle = spotifyGateway.playlistQueue(tracks)
    const queue = handle && sortColumn !== null
      ? { ...handle, positions: rows.map(row => row.upstreamIndex) }
      : handle
    const playback = queue
      ? [playlistPlaybackTrack(rows[index].track, rows[index].upstreamIndex)]
      : rows.map(({ track, upstreamIndex }) => playlistPlaybackTrack(track, upstreamIndex))
    onPlay(playback[queue ? 0 : index].id, playback, sortColumn, sortDesc, queue && { queue, index })
  }
  const rowHeight = 20
  const rowCount = previewing ? playlist.trackCount : rows.length
  const { scroll, readViewport, reveal, indices: rowIndices } = useTrackWindow(rows.length, rowHeight, rows.findIndex(row => row.upstreamIndex === rovingUpstreamIndex))
  useLayoutEffect(() => {
    if (pendingRowFocus.current === undefined) return
    // Focus before the next key arrives; virtualization may have removed its old target.
    scroll.current?.querySelector<HTMLElement>(`[data-upstream-index="${pendingRowFocus.current}"]`)?.focus({ preventScroll: true })
    pendingRowFocus.current = undefined
  })
  const handledReveal = useRef<typeof revealRequest>(undefined)
  useEffect(() => {
    if (!revealRequest || handledReveal.current === revealRequest || !playlistRowsReady(trackState, playlist.id)) return
    const origin = revealRequest.origin
    if (origin.kind !== 'playlist') return
    if (sortColumn !== (origin.sortColumn ?? null) || sortDesc !== (origin.sortDesc ?? false)) {
      setSortColumn(origin.sortColumn ?? null)
      setSortDesc(origin.sortDesc ?? false)
      return
    }
    handledReveal.current = revealRequest
    const index = rows.findIndex(({ track }) => track.uri === revealRequest.uri)
    if (index < 0) return
    const upstreamIndex = rows[index].upstreamIndex
    setSelected(new Set([upstreamIndex]))
    setSelectionAnchor(upstreamIndex)
    setFocusedUpstreamIndex(upstreamIndex)
    reveal(index)
  }, [revealRequest, trackState, playlist.id, rows, sortColumn, sortDesc, reveal])
  const headings = { ...trackColumnHeadings(labels.music), track: 'Track' }
  const customizableColumns = columnOrder.filter((column) => PLAYLIST_COLUMNS.includes(column))
  const visibleColumns = visibleColumnOrder(customizableColumns, hiddenColumns)
  const columns = trackGridColumns(visibleColumns, liveWidths, '35px')
  const moveColumn = (event: React.PointerEvent<HTMLButtonElement>) => {
    const active = columnDrag.current
    if (!active || active.pointerId !== event.pointerId) return
    if (Math.abs(event.clientX - active.startX) > 4) {
      headerDragged.current = true
      active.element.classList.add('dragging')
    }
  }
  const endColumn = (event: React.PointerEvent<HTMLButtonElement>) => {
    const active = columnDrag.current
    if (!active || active.pointerId !== event.pointerId) return
    active.element.classList.remove('dragging')
    columnDrag.current = undefined
    if (!headerDragged.current) return
    const target = visibleColumns.find((column) => {
      const element = event.currentTarget.parentElement?.querySelector<HTMLElement>(`[data-column="${column}"]`)
      return element != null && event.clientX < element.getBoundingClientRect().left + element.getBoundingClientRect().width / 2
    })
    onReorder(moveBefore(columnOrder, active.column, target))
  }
  const beginResize = (event: React.PointerEvent<HTMLSpanElement>, column: ColumnKey) => {
    event.preventDefault()
    event.stopPropagation()
    headerDragged.current = true
    event.currentTarget.setPointerCapture(event.pointerId)
    const element = event.currentTarget.parentElement
    const startWidth = element?.getBoundingClientRect().width ?? 60
    resize.current = { column, pointerId: event.pointerId, startX: event.clientX, startWidth, scale: element?.offsetWidth ? startWidth / element.offsetWidth : 1 }
  }
  const moveResize = (event: React.PointerEvent<HTMLSpanElement>) => {
    const active = resize.current
    if (!active || active.pointerId !== event.pointerId) return
    setLiveWidths((widths) => ({ ...widths, [active.column]: resizedColumnWidth(active.startWidth, active.startX, event.clientX, active.scale) }))
  }
  const endResize = (event: React.PointerEvent<HTMLSpanElement>) => {
    const active = resize.current
    if (!active || active.pointerId !== event.pointerId) return
    const width = resizedColumnWidth(active.startWidth, active.startX, event.clientX, active.scale)
    resize.current = undefined
    onColumnWidths({ ...columnWidths, [active.column]: width })
  }
  const cancelResize = (event: React.PointerEvent<HTMLSpanElement>) => {
    if (resize.current?.pointerId !== event.pointerId) return
    resize.current = undefined
    setLiveWidths(columnWidths)
  }
  const select = (upstreamIndex: number, event: Pick<React.MouseEvent | React.KeyboardEvent, 'shiftKey' | 'metaKey' | 'ctrlKey'>) => {
    if (event.shiftKey && selectionAnchor !== undefined) {
      const anchor = rows.findIndex((row) => row.upstreamIndex === selectionAnchor)
      const current = rows.findIndex((row) => row.upstreamIndex === upstreamIndex)
      if (anchor >= 0 && current >= 0) {
        setSelected(new Set(rows.slice(Math.min(anchor, current), Math.max(anchor, current) + 1).map((row) => row.upstreamIndex)))
        return
      }
    }
    if (event.metaKey || event.ctrlKey) {
      const next = new Set(selected)
      if (!next.delete(upstreamIndex)) next.add(upstreamIndex)
      setSelected(next)
      setSelectionAnchor(upstreamIndex)
    } else {
      setSelected(new Set([upstreamIndex]))
      setSelectionAnchor(upstreamIndex)
    }
  }
  const selectedIndices = (target?: number) => {
    const indices = target !== undefined && !selected.has(target) ? [target] : [...selected]
    return indices.sort((left, right) => left - right)
  }
  const reorder = async (range: { start: number; length: number }, index: number) => {
    if (index >= range.start && index <= range.start + range.length) {
      setInsertBefore(undefined)
      return
    }
    setMutating(true)
    setInsertBefore(undefined)
    try {
      await spotifyGateway.reorderPlaylist(playlist.id, range.start, index, range.length)
    } catch {
      onError('Couldn’t confirm track order in this playlist. Refresh Spotify and try again.')
    } finally {
      setSelected(new Set())
      setSelectionAnchor(undefined)
      setMutating(false)
    }
  }
  const cancelTrackDrag = () => {
    trackDrag.current = undefined
    dragInsertBefore.current = undefined
    setInsertBefore(undefined)
  }
  const remove = async (target?: number) => {
    const indices = selectedIndices(target)
    if (!indices.length || !window.confirm(`Remove ${indices.length} selected ${indices.length === 1 ? 'track' : 'tracks'} from “${playlist.name}”?`)) return
    setMutating(true)
    try {
      await spotifyGateway.removeFromPlaylist(playlist.id, indices)
    } catch {
      onError('Couldn’t confirm removing tracks from this playlist. Refresh Spotify and try again.')
    } finally {
      setSelected(new Set())
      setSelectionAnchor(undefined)
      setMutating(false)
    }
  }
  const addToLibrary = async (target?: number) => {
    const uris = selectedIndices(target).map((index) => tracks[index]).filter((track) => track.id === null).map((track) => track.uri)
    if (!uris.length) return
    setMenu(undefined)
    setMutating(true)
    setAddingToLibrary(new Set(uris).size)
    try {
      await spotifyGateway.addTracks(uris)
    } catch {
      onError('Couldn’t confirm adding these tracks to Retune. Refresh your library and try again.')
    } finally {
      setMutating(false)
      setAddingToLibrary(0)
    }
  }
  const addToAnotherPlaylist = (target?: number) => {
    const chosen = selectedIndices(target).map((index) => tracks[index])
    if (!chosen.length) return
    setMenu(undefined)
    onPlaylist({ kind: 'tracks', label: chosen.length === 1 ? `Track · ${chosen[0].name}` : `${chosen.length} tracks`, uris: chosen.map((track) => track.uri) })
  }
  const getInfo = (target?: number) => {
    const chosen = selectedIndices(target).map((index) => tracks[index])
    if (!chosen.length) return
    setMenu(undefined)
    onInfo(chosen)
  }
  return <div className="playlist-view">
    <SpotifyPageBack label={backLabel} onBack={onBack} />
    <header className="playlist-header"><strong>{playlist.name}</strong><span>{playlist.trackCount} {playlist.trackCount === 1 ? 'track' : 'tracks'}{playlist.owner ? ` · by ${playlist.owner}` : ''}{sortColumn ? ` · sorted by ${headings[sortColumn]}` : ''}</span>{playlist.owned && <button disabled={!canChangePlaylist || !selected.size || mutating} onClick={() => void remove()}>Remove</button>}</header>
    {addingToLibrary > 0 && <div className="shadow-progress" role="status"><span>Adding {addingToLibrary.toLocaleString()} {addingToLibrary === 1 ? 'song' : 'songs'} to your library…</span><progress aria-label="Adding songs to library" /></div>}
    {playlist.itemsAvailable && shadowBusy && <ShadowProgress progress={shadowProgress} />}
    {playlist.itemsAvailable && shadowError && <p className="shadow-error" role="alert">Shadow failed. {shadowError}</p>}
    {playlist.shadow && <div className="shadow-status"><span title={SHADOW_PLAYLIST_HINT}>◐ Shadow · read-only · Updated {new Date(playlist.shadow.refreshedAt * 1000).toLocaleString()}{playlist.shadow.error ? ` · Refresh failed: ${playlist.shadow.error} Cached tracks kept.` : ''}</span><button disabled={shadowBusy} onClick={() => void shadowAction()}>{shadowBusy ? 'Refreshing…' : 'Refresh shadow'}</button><button onClick={() => onOpen('app')}>Open in Spotify</button></div>}
    {!playlist.itemsAvailable ? <div className="playlist-unavailable"><strong>Tracks unavailable in Retune</strong><span>Shadow this playlist to cache and play its tracks in Retune. The original stays read-only.</span>{shadowBusy && <ShadowProgress progress={shadowProgress} />}{shadowError && <p className="shadow-error" role="alert">Shadow failed. {shadowError}</p>}<div className="playlist-open-actions"><button disabled={shadowBusy} onClick={() => void shadowAction()}>{shadowBusy ? 'Shadowing…' : 'Shadow playlist'}</button><button onClick={() => onOpen('app')}>Open in Spotify app</button><button onClick={() => onOpen('web')}>Open on Spotify Web</button></div></div> : <>
    <div ref={scroll} onScroll={readViewport} className="playlist-track-scroll" aria-label={`${playlist.name} tracks`} onClick={(event) => {
      if (event.target !== event.currentTarget && !(event.target as Element).matches('.playlist-end-drop, .playlist-track-window')) return
      setSelected(new Set())
      setSelectionAnchor(undefined)
    }}>
      <div className="playlist-track-table"><div className="playlist-track-header track-header" style={{ gridTemplateColumns: columns }} onContextMenu={(event) => { event.preventDefault(); setMenu({ x: event.clientX, y: event.clientY }) }}>
        <button type="button" aria-label="Restore Spotify playlist order" title="Spotify order · click to restore" className={sortColumn === null ? 'active' : ''} onClick={() => { setSortColumn(null); setSortDesc(false) }}>#</button>
        {visibleColumns.map((column) => <button type="button" key={column} data-column={column} className={COLUMN_SPECS[column].numeric ? 'track-number' : ''} onPointerDown={(event) => {
          if (event.button !== 0) return
          headerDragged.current = false
          columnDrag.current = { column, pointerId: event.pointerId, startX: event.clientX, element: event.currentTarget }
          event.currentTarget.setPointerCapture(event.pointerId)
        }} onPointerMove={moveColumn} onPointerUp={endColumn} onPointerCancel={() => {
          columnDrag.current?.element.classList.remove('dragging')
          columnDrag.current = undefined
        }} onClick={() => {
          if (headerDragged.current) return
          setSortDesc(sortColumn === column ? !sortDesc : false)
          setSortColumn(column)
        }}><span className="track-header-label">{headings[column]}{sortColumn === column ? sortDesc ? ' ▼' : ' ▲' : ''}</span><span className="column-resize-handle" draggable={false} onPointerDown={(event) => beginResize(event, column)} onPointerMove={moveResize} onPointerUp={endResize} onPointerCancel={cancelResize} onClick={(event) => {
          event.preventDefault()
          event.stopPropagation()
        }} onDragStart={(event) => {
          event.preventDefault()
          event.stopPropagation()
        }} /></button>)}
      </div>
      <div className="playlist-track-window" role="list" aria-label="Playlist tracks" aria-busy={previewing} inert={previewing} style={{ height: rowCount * rowHeight }}>{rowIndices.map(rowIndex => {
        const { track, upstreamIndex } = rows[rowIndex]
        return <div
        key={`${track.uri}-${upstreamIndex}`}
        role="listitem"
        aria-posinset={rowIndex + 1}
        aria-setsize={rowCount}
        data-upstream-index={upstreamIndex}
        aria-label={`${track.name} by ${track.art}`}
        data-keyboard-row
        tabIndex={rovingUpstreamIndex === upstreamIndex ? 0 : -1}
        className={`playlist-track-row track-row ${rowIndex % 2 === 0 ? 'alternate' : ''} ${canReorder && !mutating ? 'reorderable' : ''} ${selected.has(upstreamIndex) ? 'selected' : ''} ${insertBefore === upstreamIndex ? 'insert-before' : ''} ${isCurrentTrack(playing, track) ? 'playing' : ''}`}
        style={{ gridTemplateColumns: columns, top: rowIndex * rowHeight }}
        onFocus={() => setFocusedUpstreamIndex(upstreamIndex)}
        onMouseDown={(event) => {
          if (!mutating && shouldPreparePlay(event, track)) onPreparePlay?.(playlist.id, upstreamIndex, track.uri)
        }}
        onClick={(event) => {
          if (suppressTrackClick.current) { suppressTrackClick.current = false; event.preventDefault(); return }
          trackPrefix.current = { text: '', at: 0 }
          select(upstreamIndex, event)
        }}
        onDoubleClick={() => playRow(rowIndex)}
        onKeyDown={(event) => {
          if (event.target !== event.currentTarget) return
          if (!event.nativeEvent.isComposing && !event.altKey && !event.ctrlKey && !event.metaKey && event.key.length === 1) {
            const now = performance.now()
            if (now - trackPrefix.current.at > 1000) trackPrefix.current.text = ''
            if (event.key !== ' ' || trackPrefix.current.text) {
              event.preventDefault()
              event.stopPropagation()
              trackPrefix.current = { text: trackPrefix.current.text + event.key, at: now }
              const nextIndex = rows.findIndex(({ track }) => track.name.toLocaleLowerCase().startsWith(trackPrefix.current.text.toLocaleLowerCase()))
              const next = rows[nextIndex]
              if (next) {
                setSelected(new Set([next.upstreamIndex]))
                setSelectionAnchor(next.upstreamIndex)
                setFocusedUpstreamIndex(next.upstreamIndex)
                reveal(nextIndex)
                pendingRowFocus.current = next.upstreamIndex
              }
              return
            }
          }
          if (event.key === 'Enter') {
            event.preventDefault()
            playRow(rowIndex)
            return
          }
          if (event.key === ' ') {
            event.preventDefault()
            select(upstreamIndex, event)
            return
          }
          if (!['ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) return
          event.preventDefault()
          const nextIndex = event.key === 'Home' ? 0 : event.key === 'End' ? rows.length - 1 : Math.max(0, Math.min(rows.length - 1, rowIndex + (event.key === 'ArrowUp' ? -1 : 1)))
          const next = rows[nextIndex]
          if (!next) return
          select(next.upstreamIndex, event)
          setFocusedUpstreamIndex(next.upstreamIndex)
          reveal(nextIndex)
          pendingRowFocus.current = next.upstreamIndex
        }}
        onPointerDown={canReorder && !mutating ? (event) => {
          if (event.button !== 0 || (event.target as Element).closest('button, input, select, textarea, a')) return
          setFocusedUpstreamIndex(upstreamIndex)
          suppressTrackClick.current = false
          trackDrag.current = { indices: selected.has(upstreamIndex) ? [...selected] : [upstreamIndex], pointerId: event.pointerId, startY: event.clientY, moved: false }
          event.currentTarget.setPointerCapture(event.pointerId)
        } : undefined}
        onPointerMove={canReorder && !mutating ? (event) => {
          const drag = trackDrag.current
          if (!drag || drag.pointerId !== event.pointerId || (!drag.moved && Math.abs(event.clientY - drag.startY) < 4)) return
          if (!contiguousRange(drag.indices)) {
            cancelTrackDrag()
            onError('Select a contiguous block of tracks to reorder.')
            return
          }
          drag.moved = true
          event.preventDefault()
          const bounds = event.currentTarget.parentElement!.getBoundingClientRect()
          const target = Math.max(0, Math.min(rows.length, Math.floor((event.clientY - bounds.top) / (bounds.height / rows.length) + 0.5)))
          dragInsertBefore.current = target
          setInsertBefore(target)
        } : undefined}
        onPointerUp={canReorder && !mutating ? (event) => {
          const drag = trackDrag.current
          if (!drag || drag.pointerId !== event.pointerId) return
          const range = contiguousRange(drag.indices)
          const target = dragInsertBefore.current
          const moved = drag.moved
          cancelTrackDrag()
          if (!moved || !range || target === undefined) return
          event.preventDefault()
          suppressTrackClick.current = true
          window.setTimeout(() => { suppressTrackClick.current = false }, 0)
          void reorder(range, target)
        } : undefined}
        onPointerCancel={cancelTrackDrag}
        onContextMenu={(event) => {
          event.preventDefault()
          event.currentTarget.focus()
          if (!selected.has(upstreamIndex)) select(upstreamIndex, event)
          setMenu({ x: event.clientX, y: event.clientY, upstreamIndex })
        }}
      ><span className="track-number">{upstreamIndex + 1}</span>{visibleColumns.map((column) => <TrackCell key={column} track={track} column={column} facetTitle={headings.genre} playing={isCurrentTrack(playing, track) ? playing?.isPlaying ? 'playing' : 'paused' : false} selected={selected.has(upstreamIndex)} onRate={track.id === null ? undefined : onRate.bind(null, track.id)} />)}</div>
      })}</div></div>
      {canReorder && <div className={`playlist-end-drop ${insertBefore === tracks.length ? 'insert-before' : ''}`} />}
    </div>
    {menu && (menu.upstreamIndex === undefined
      ? <CheckboxMenu x={menu.x} y={menu.y} onClose={() => setMenu(undefined)} items={customizableColumns.map((column) => ({ key: column, label: headings[column], checked: !hiddenColumns.includes(column), disabled: column === 'name', onChange: (checked) => onHiddenColumns(checked ? hiddenColumns.filter((hidden) => hidden !== column) : [...hiddenColumns, column]) }))} />
      : <ContextMenu x={menu.x} y={menu.y} onClose={() => setMenu(undefined)}>
        <button onClick={() => { setSelected(new Set(tracks.map((_, index) => index))); setSelectionAnchor(tracks.length ? 0 : undefined); setMenu(undefined) }}>Select All</button>
        <button disabled={mutating || !selectedIndices(menu.upstreamIndex).some((index) => tracks[index].id === null)} onClick={() => void addToLibrary(menu.upstreamIndex)}>Add to Library</button>
        <button onClick={() => addToAnotherPlaylist(menu.upstreamIndex)}>Add to Playlist…</button>
        <button onClick={() => getInfo(menu.upstreamIndex)}>Get Info</button>
        {playlist.owned && <button disabled={!canChangePlaylist || mutating} onClick={() => { setMenu(undefined); void remove(menu.upstreamIndex) }}>Remove from Playlist…</button>}
      </ContextMenu>)}
    </>}
  </div>
}

function AddToPlaylist({ subject, revision, onAdd, onClose, onError }: {
  subject: PlaylistSubject
  revision: number
  onAdd: (id: string, subject: PlaylistSubject) => Promise<unknown>
  onClose: () => void
  onError: (error: string) => void
}) {
  const local = hasLocalTracks(subject)
  const [playlists, setPlaylists] = useState<PlaylistListView[]>([])
  const [busy, setBusy] = useState<Set<string>>(new Set())
  const pending = useRef(new Set<string>())
  const [creating, setCreating] = useState(false)
  const [name, setName] = useState('')
  const reportError = useEffectEvent(onError)
  useEffect(() => {
    let active = true
    spotifyGateway.playlists(subject.kind === 'tracks' ? subject.uris : undefined)
      .then((rows) => active && setPlaylists(rows))
      .catch(() => active && reportError('Couldn’t load your playlists. Existing playlists are unchanged. Try again.'))
    return () => { active = false }
  }, [revision, subject])
  const add = async (id: string) => {
    if (!beginPendingEntity(pending.current, id)) return
    setBusy(pendingEntities(pending.current))
    try { await onAdd(id, subject) }
    catch { onError('Couldn’t confirm adding this selection to the playlist. Refresh Spotify and try again.') }
    finally { pending.current.delete(id); setBusy(pendingEntities(pending.current)) }
  }
  const create = async () => {
    if (!name.trim() || !beginPendingEntity(pending.current, 'new')) return
    setBusy(pendingEntities(pending.current))
    try {
      const playlist = await spotifyGateway.createPlaylist(name)
      await onAdd(playlist.id, subject)
      setName('')
      setCreating(false)
    } catch {
      onError('Couldn’t confirm creating the playlist or adding this selection. Refresh Spotify and try again.')
    } finally {
      pending.current.delete('new')
      setBusy(pendingEntities(pending.current))
    }
  }
  return <ModalDialog className="playlist-popover" labelledBy="add-to-playlist-title" onCancel={onClose} closeOnBackdrop>
      <header><h2 id="add-to-playlist-title">Add to Playlist</h2><span>{subject.label}</span></header>
      {local && <p className="playlist-local-hint">{LOCAL_PLAYLIST_HINT}</p>}
      <div className="playlist-popover-list">{playlists.map((playlist) => <button type="button" key={playlist.id} disabled={local || !playlist.owned || busy.has(playlist.id)} onClick={() => void add(playlist.id)}>
        <span>{playlist.contains ? '✓' : ''}</span><span>{playlist.owned ? '' : '🌐'}</span><strong>{playlist.name}</strong>{!playlist.owned && <small>{playlist.owner}</small>}
      </button>)}</div>
      <footer>{creating
        ? <input autoFocus aria-label="Playlist name" disabled={busy.has('new')} value={name} onChange={(event) => setName(event.target.value)} onKeyDown={(event) => {
          if (event.key === 'Enter') void create()
        }} />
        : <button type="button" className="new-playlist-button" disabled={local} onClick={() => setCreating(true)}>+ New Playlist</button>}
        <button type="button" className="done-button" onClick={onClose}>Done</button></footer>
  </ModalDialog>
}

function statusTimestamp(value: number | null) {
  if (value === null) return 'never'
  return new Date(value * 1000).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' })
}

function statusDuration(totalSeconds: number) {
  let seconds = Math.max(0, totalSeconds)
  const weeks = Math.floor(seconds / 604_800)
  seconds %= 604_800
  const days = Math.floor(seconds / 86_400)
  seconds %= 86_400
  const hours = Math.floor(seconds / 3_600)
  seconds %= 3_600
  const minutes = Math.floor(seconds / 60)
  const parts: string[] = []
  if (weeks) parts.push(`${weeks}w`)
  if (days) parts.push(`${days}d`)
  if (hours) parts.push(`${hours}h`)
  if (minutes) parts.push(`${minutes}m`)
  return parts.slice(0, 3).join(' ') || '<1m'
}

// The labels use whole minutes. Elapsed minutes roll over at the boundary,
// remaining minutes one second after it (the display rounds down).
function useSyncStatusTime({ connected, running, lastFullSync, nextSync, cooldown }: SpotifySyncStatus) {
  const [now, setNow] = useState(() => Math.floor(Date.now() / 1000))
  const last = !running && !cooldown && connected ? lastFullSync : null
  const next = running ? null : cooldown?.deadline ?? (connected ? nextSync : null)
  useEffect(() => {
    if (!last && !next) return
    let timer: number | undefined
    const refresh = () => {
      window.clearTimeout(timer)
      if (!documentVisible()) return
      const ms = Date.now()
      const seconds = Math.floor(ms / 1000)
      setNow(seconds)
      const elapsed = last ? Math.max(0, seconds - last) : 0
      const remaining = next ? next - seconds : 0
      const delay = Math.min(last ? 60 - elapsed % 60 : Infinity,
        remaining >= 60 ? remaining % 60 + 1 : Infinity)
      if (Number.isFinite(delay)) timer = window.setTimeout(refresh, (seconds + delay) * 1000 - ms)
    }
    const unsubscribe = subscribeDocumentVisibility(refresh)
    refresh()
    return () => { unsubscribe(); window.clearTimeout(timer) }
  }, [last, next])
  return now
}

export function StatusBar({ view, counts = view?.counts, unit, browsePending, syncPhase, syncProgress, importStatus, spotifySyncStatus, lastfmImport, onSpotifySync, onLastfmImport, empty }: { view: Pick<BrowseView, 'counts'> | null; counts?: Pick<BrowseView['counts'], 'tracks' | 'totalSecs'> | null; unit: string; browsePending?: boolean; syncPhase?: string; syncProgress?: { tracks: number; fraction: number }; importStatus?: string; spotifySyncStatus: SpotifySyncStatus; lastfmImport: LastFmImportState; onSpotifySync: () => void; onLastfmImport: () => void; empty: boolean }) {
  const total = counts?.totalSecs ?? 0
  const hours = Math.floor(total / 3600)
  const minutes = Math.floor((total % 3600) / 60)
  const count = counts?.tracks ?? 0
  const sourceWork = lastfmImport.phase === 'downloading' || lastfmImport.phase === 'aggregating'
  const lastfmLoading = lastfmImport.syncProblem === 'Retune is still loading Last.fm import state.'
  const progress = importDownloadProgressLabel(lastfmImport.processedScrobbles, lastfmImport.totalScrobbles, importDownloadPercent(lastfmImport.downloadedPages, lastfmImport.totalPages))
  const now = useSyncStatusTime(spotifySyncStatus)

  const librarySummary = importStatus ?? (browsePending ? 'Filtering library…' : empty ? 'No library — set up to begin' : counts === null ? 'Track totals unavailable' : `${count.toLocaleString()} ${count === 1 ? unit : `${unit}s`}, ${hours}:${String(minutes).padStart(2, '0')} hours`)
  const spotifySegment = spotifySyncStatus.running
    ? <span className="sync-status status-spotify"><span>⟳ {syncPhase ?? 'Syncing from Spotify…'}</span>{syncProgress && <><progress className="sync-meter" max={1} value={syncProgress.fraction} /><span>{syncProgress.tracks} tracks synced</span></>}</span>
    : spotifySyncStatus.cooldown
      ? <span className="status-spotify status-cooldown">Spotify paused until {statusTimestamp(spotifySyncStatus.cooldown.deadline)} · {statusDuration(spotifySyncStatus.cooldown.deadline - now)} remaining</span>
      : spotifySyncStatus.connected
        ? <span className="status-spotify">Last sync: {spotifySyncStatus.lastFullSync ? statusDuration(now - spotifySyncStatus.lastFullSync) : 'never'} · Next sync: {spotifySyncStatus.nextSync ? statusDuration(spotifySyncStatus.nextSync - now) : 'not scheduled'} · <button type="button" className="status-sync-link" onClick={onSpotifySync}>Sync now</button></span>
        : <span className="status-spotify">Spotify disconnected</span>
  const lastfmSegment = sourceWork
    ? <span className="status-lastfm">{importStatusText(lastfmImport.phase, lastfmImport.username)} · {progress}</span>
    : lastfmImport.syncing ? <span className="status-lastfm">⟳ Syncing Last.fm plays…</span>
      : lastfmLoading ? <span className="status-lastfm">⟳ Loading Last.fm…</span>
      : <span className="status-lastfm">{lastfmImport.syncProblem ? '⚠' : '♪'} {(lastfmImport.matchedScrobbles ?? 0).toLocaleString()} plays <button type="button" className="status-import-link" onClick={onLastfmImport}>matched</button> from Last.fm</span>
  return <footer className="status-bar">{spotifySegment}<span className="status-library" role={browsePending ? 'status' : undefined}>{librarySummary}</span>{lastfmSegment}</footer>
}

export default App
