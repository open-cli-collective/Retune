import { plural, t as tNow } from '@lingui/core/macro'
import { Plural, Trans, useLingui } from '@lingui/react/macro'
import { projectTracks, type LibraryData } from './libraryData.ts'
import { createTrackSelection, infoSelection, positionOf } from './trackSelection.ts'
import { ShadowProgress } from './ShadowProgress'
import type { ShadowProgress as ShadowProgressValue } from './spotifyGateway'
import { ShadowDiscovery } from './ShadowDiscovery'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { Fragment, useCallback, useEffect, useEffectEvent, useLayoutEffect, useMemo, useReducer, useRef, useState, useSyncExternalStore } from 'react'
import { flushSync } from 'react-dom'
import './App.css'
import { appliedZoom, beginPendingEntity, beginRequestGeneration, browseFacetValues, browseRequestKey, browseTypeaheadContextKey, browseViewForRequest, cancelTrackInfoLoad, COLUMN_SPECS, contiguousRange, currentPlaylistRows, entityRequestGeneration, failedPlaylistRows, formatTime, hasLocalTracks, insertionIndexAtY, isCurrentRequestGeneration, isCurrentTrack, subscribeArtwork, loadCurrentGeneration, loadingPlaylistRows, moveBefore, moveToIndex, nativePlaybackUri, normalizeZoom, pendingEntities, playbackAuthorizationPrompt, playbackOriginAction, playbackQueue, playlistLayoutFor, playlistOverride, playlistRows, playlistRowsReady, PLAYLIST_COLUMNS, PLAYLIST_DEFAULT_COLUMN_ORDER, PLAYLIST_DEFAULT_HIDDEN_COLUMNS, playlistSubjectOf, remapPositions, resolvedPlaylistRows, resizedColumnWidth, routeGlobalShortcut, selectionAfterFacet, SYNTHETIC_BASE, trackGridColumns, shouldPreparePlay, visibleColumnOrder } from './ui.ts'
import { facetLabel, labels, trackColumnHeadings, type SourceLabels } from './labels.ts'
import { formatDuration, formatMoment, formatNumber, perLanguage } from './formats.ts'
import { initialState, reducer, type Action, type State } from './appState.ts'
import { GetInfo, MultipleItemInformation, PlaybackAuthorization, SetupLibrary } from './dialogViews.tsx'
import { AlbumRatingStrip, BrowserPane, TrackCell, TrackContextMenu, LibraryTrackList } from './libraryViews.tsx'
import { beginPlaylistDrag, usePlaylistDrag, usePlaylistDrop } from './playlistDrag.ts'
import { SpotifyPageBack, SpotifySearch } from './spotifyViews.tsx'
import type { ActivePane, BrowseView, BrowserPanes, ColumnKey, LastFmImportState, PlaybackOrigin, PlaybackTrack, Playing, PlaylistListView, PlaylistSubject, PlaylistTrack, RepeatMode, Selection, SettingsPatch, Source, SpotifySyncStatus, Theme, Track, TrackSort } from './types.ts'
import { ArtworkLightbox, CheckboxMenu, ContextMenu, ErrorNotice, ModalDialog } from './viewShared.tsx'
import { importDownloadPercent, importDownloadProgressLabel, importStatusText } from './lastfmImportState.ts'
import { libraryEvents, libraryGateway } from './libraryGateway.ts'
import { playbackEvents, playbackGateway } from './playbackGateway.ts'
import { createPlaybackProgress, documentVisible, onlyPlaybackProgressChanged, subscribeDocumentVisibility } from './playbackProgress.ts'
import { useTauriInvalidationSnapshot } from './useTauriInvalidationSnapshot.ts'
import { useTrackWindow } from './useTrackWindow.ts'
import { spotifyEvents, spotifyGateway, type PlaylistQueue, type SpotifyChange } from './spotifyGateway.ts'
import { dispatchMainEvent, subscribeMainEvents, type MainEvent, type SpotifyPlayRequest } from './ipc.ts'
import { showLanguage } from './language.ts'
import { messageText, type UserMessage } from './messages.ts'
import { appGateway } from './appGateway.ts'
import { lastfmGateway } from './lastfmGateway.ts'
import { RemoveTrackDialog, TrackMergeDialog } from './trackDecisionDialogs.tsx'

// `tNow` is for functions outside components and for callbacks that must stay the same
// when the language changes. What a component draws uses the `t` of `useLingui`.
const shadowPlaylistHint = () => tNow`Shadowing keeps a read-only copy of a Spotify playlist’s track list in Retune, so you can browse and play it here. It refreshes automatically as the original changes. The Spotify playlist is never changed, and music still streams from Spotify.`
const localPlaylistHint = () => tNow`Selection includes local files — Spotify playlists can't contain them.`
// The account still works without the permissions that a newer version asks for.
function reauthNotice(missing: string[] = []) {
  const playlists = missing.filter((scope) => scope.startsWith('playlist-')).length
  const following = missing.filter((scope) => scope.startsWith('user-follow-')).length
  if (!missing.length || playlists + following < missing.length) return tNow`Some Spotify features need new permissions. Reconnect to allow them.`
  if (!following) return tNow`Spotify is connected and your library still syncs. Reconnect to allow playlists.`
  if (!playlists) return tNow`Spotify is connected and your library still syncs. Reconnect to allow following artists.`
  return tNow`Spotify is connected and your library still syncs. Reconnect to allow playlists and following artists.`
}

const spotifySyncError = () => tNow`Retune couldn’t sync Spotify; your cached library is unchanged. The network may be blocking Spotify. Try another network or VPN, then sync again.`
const spotifySearchError = () => tNow`Couldn’t search Spotify. Existing results are unchanged. Try another network or VPN, then search again.`
const operationError = () => tNow`Retune couldn’t finish something it was doing. Try again. If it keeps happening, check the Bug tab in Preferences.`
const infrastructureError = () => tNow`Retune couldn’t refresh the app state. Your current view is unchanged. Try again.`
const spotifyPageError = (destination: 'album' | 'artist') => destination === 'album'
  ? tNow`Couldn’t open this Spotify album. Your library is unchanged. Try again.`
  : tNow`Couldn’t open this Spotify artist. Your library is unchanged. Try again.`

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

type PlaylistOrder = { sort: TrackSort; rows?: readonly PlaylistTrack[]; positions?: number[] }
const UPSTREAM_ORDER: PlaylistOrder = { sort: { column: null, desc: false, ignoreLeadingThe: false } }

type PlaylistStart = { queue: PlaylistQueue; index: number }

function playlistPlaybackTrack(track: PlaylistTrack, upstreamIndex: number): PlaybackTrack {
  if (track.id !== null) return track as Track
  const { uri, name, artist, album, durationSecs, enabled } = track
  return { id: SYNTHETIC_BASE + upstreamIndex, uri, name, artist, album, durationSecs, enabled }
}

function usePlayer(connected: boolean, sessionRevision: number | undefined, dispatch: React.Dispatch<Action>) {
  const [progress] = useState(createPlaybackProgress)
  const origin = useRef<PlaybackOrigin | undefined>(undefined)
  const playGeneration = useRef(0)
  // Importer requests and shortcuts need the live session even while WebKit is hidden.
  const playingRef = useRef<Playing | null>(null)
  useLayoutEffect(() => {
    if (origin.current?.kind === 'spotify') origin.current = undefined
    const current = playingRef.current
    if (current?.origin?.kind === 'spotify') playingRef.current = { ...current, origin: undefined }
  }, [connected, sessionRevision])
  const deferred = useRef(false)
  const volumeTimer = useRef<number>(undefined)
  useLayoutEffect(() => subscribeDocumentVisibility(() => {
    if (documentVisible() && deferred.current) {
      deferred.current = false
      dispatch({ type: 'playerState', playing: playingRef.current })
    }
  }), [dispatch])

  const onState = useCallback((player: import('./types.ts').PlayerState) => {
    if (player.external) origin.current = undefined
    progress.update(player.elapsed)
    const current = playingRef.current
    if (onlyPlaybackProgressChanged(current, player)
      && current?.origin === origin.current) return
    playingRef.current = player.trackId === null && !player.name ? null : { ...player, origin: origin.current }
    deferred.current = !documentVisible()
    if (!deferred.current) dispatch({ type: 'playerState', playing: playingRef.current })
  }, [dispatch, progress])

  const onAuthorizationRequired = useCallback(async () => {
    // A queued event may arrive after a newer click or cancellation.
    const request = playGeneration.current
    try {
      const prompt = await playbackGateway.pending(false)
      if (prompt && isCurrentRequestGeneration(request, playGeneration)) dispatch({ type: 'playbackAuthorization', prompt })
    } catch {
      if (isCurrentRequestGeneration(request, playGeneration)) dispatch({ type: 'error', error: tNow`Couldn’t check playback authorization. Try again.` })
    }
  }, [dispatch])

  const run = useCallback((request: () => Promise<unknown>, message: string) => {
    request().catch(() => dispatch({ type: 'error', error: message }))
  }, [dispatch])

  const start = useCallback((id: number, tracks: readonly PlaybackTrack[], launchOrigin?: PlaybackOrigin, collection = false, playlist?: PlaylistStart) => {
    const sourceIndex = playlist?.index ?? (launchOrigin?.kind === 'library' ? libraryGateway.sourcePlaybackIndex(tracks, id) : undefined)
    const target = playlist ? tracks[0] : sourceIndex === undefined ? tracks.find((track) => track.id === id) : tracks[sourceIndex]
    if (!target || (!target.uri.startsWith('file:') && !target.uri.startsWith('spotify:'))) {
      dispatch({ type: 'error', error: tNow`This track can’t be played because its source isn’t supported.` })
      return
    }
    const playable = sourceIndex === undefined ? playbackQueue(tracks, id) : tracks
    const targetIndex = sourceIndex ?? playable.findIndex((track) => track.id === id)
    if (targetIndex < 0) {
      dispatch({ type: 'error', error: tNow`This track can’t be played because its source isn’t supported.` })
      return
    }
    const request = beginRequestGeneration(playGeneration)
    origin.current = launchOrigin
    dispatch({ type: 'playbackAuthorization', prompt: null })
    playbackGateway.play(playable, collection ? null : targetIndex, launchOrigin?.kind === 'library' ? libraryGateway.playbackOrder(playable) : undefined, playlist?.queue, connected ? undefined : target.uri)
      .then((outcome) => {
        if (!isCurrentRequestGeneration(request, playGeneration)) return
        if (outcome === 'connect') run(spotifyGateway.connect, tNow`Couldn’t connect to Spotify. Try again.`)
        else if (playbackAuthorizationPrompt(outcome)) return onAuthorizationRequired()
      })
      .catch(() => {
        if (isCurrentRequestGeneration(request, playGeneration)) dispatch({ type: 'error', error: tNow`Couldn’t start playback. Playback is unchanged. Try again.` })
      })
  }, [connected, dispatch, onAuthorizationRequired, run])

  const startPlaylist = useCallback(async (playlist: PlaylistListView) => {
    if (!playlist.itemsAvailable) {
      dispatch({ type: 'error', error: tNow`Spotify does not make this playlist’s tracks available to Retune.` })
      return
    }
    const request = beginRequestGeneration(playGeneration)
    dispatch({ type: 'playbackAuthorization', prompt: null })
    try {
      await playbackGateway.pending(true)
      if (!isCurrentRequestGeneration(request, playGeneration)) return
      const rows = await spotifyGateway.playlistTracks(playlist.id)
      if (!isCurrentRequestGeneration(request, playGeneration)) return
      const index = rows.findIndex(track => track.enabled && nativePlaybackUri(track.uri))
      if (index < 0) {
        dispatch({ type: 'error', error: tNow`This playlist has no enabled, playable tracks.` })
        return
      }
      const queue = spotifyGateway.playlistQueue(rows)
      const tracks = queue ? [playlistPlaybackTrack(rows[index], index)] : rows.map(playlistPlaybackTrack)
      start(tracks[queue ? 0 : index].id, tracks, { kind: 'playlist', id: playlist.id }, true, queue && { queue, index })
    } catch {
      if (isCurrentRequestGeneration(request, playGeneration)) dispatch({ type: 'error', error: tNow`Couldn’t load this playlist for playback. Try again.` })
    }
  }, [dispatch, start])

  const cancelPending = useCallback(() => {
    beginRequestGeneration(playGeneration)
    dispatch({ type: 'playbackAuthorization', prompt: null })
    run(() => playbackGateway.pending(true), tNow`Couldn’t cancel pending playback. Try again.`)
  }, [dispatch, run])

  const toggle = useCallback(() => {
    if (!playingRef.current || playingRef.current.external) return
    run(playbackGateway.toggle, tNow`Couldn’t change playback. Try again.`)
  }, [run])

  const playRequestedTrack = useCallback((track: SpotifyPlayRequest) => {
    const current = playingRef.current
    if (current?.uri === track.uri && !current.external) toggle()
    else start(SYNTHETIC_BASE, [{
      id: SYNTHETIC_BASE, uri: track.uri, name: track.name, artist: track.artist, album: track.album, durationSecs: track.durationSecs, enabled: true,
    }])
  }, [start, toggle])

  const step = useCallback((direction: number) => {
    const current = playingRef.current
    if (!current || current.external) return
    beginRequestGeneration(playGeneration)
    dispatch({ type: 'playbackAuthorization', prompt: null })
    run(direction < 0 ? playbackGateway.previous : playbackGateway.next, direction < 0
      ? tNow`Couldn’t skip to the previous track. Playback is unchanged. Try again.`
      : tNow`Couldn’t skip to the next track. Playback is unchanged. Try again.`)
  }, [dispatch, run])

  const setVolume = useCallback((volume: number) => {
    window.clearTimeout(volumeTimer.current)
    volumeTimer.current = window.setTimeout(() => run(() => playbackGateway.setVolume(volume), tNow`Couldn’t change the volume. Playback is unchanged. Try again.`), 150)
  }, [run])

  const seek = useCallback((seconds: number) => {
    if (!playingRef.current || playingRef.current.external) return
    run(() => playbackGateway.seek(seconds), tNow`Couldn’t seek in this track. Playback is unchanged. Try again.`)
  }, [run])

  useEffect(() => () => window.clearTimeout(volumeTimer.current), [])

  return useMemo(
    () => ({ start, startPlaylist, toggle, playRequestedTrack, step, setVolume, seek, cancelPending, onState, onAuthorizationRequired, progress }),
    [cancelPending, onAuthorizationRequired, onState, playRequestedTrack, progress, seek, setVolume, start, startPlaylist, step, toggle],
  )
}

function App() {
  // Also redraws the texts that messageText makes when the language changes.
  const { t } = useLingui()
  const [state, dispatch] = useReducer(reducer, initialState, initial => ({ ...initial, trackSelection: createTrackSelection() }))
  const { trackSelection } = state
  const reportInfrastructureError = useCallback(() => dispatch({ type: 'error', error: infrastructureError() }), [])
  const reportMainOperationError = useCallback(() => dispatch({ type: 'error', error: operationError() }), [])
  const reportSpotifySyncError = useCallback(() => dispatch({ type: 'error', error: spotifySyncError() }), [])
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
  const [originReveal, setOriginReveal] = useState<{ uri: string; origin: PlaybackOrigin }>()
  const libraryRevealHandled = useRef<typeof originReveal>(undefined)
  const search = useRef<HTMLInputElement>(null)
  const facetAnchors = useRef<Partial<Record<keyof Selection, string>>>({})
  const typeahead = useRef<{ buffer: string; timer: number; context: string; candidates: { value: string; id?: number }[] }>({ buffer: '', timer: 0, context: '', candidates: [] })
  const browseDesiredToken = useRef(0)
  const lastBrowse = useRef<{ key: string; revision: number; sort?: string }>(undefined)
  // The sort of the rows on screen, to go back to when a new one fails.
  const shownSort = useRef<TrackSort>(undefined)
  const refreshRows = useRef(() => dispatch({ type: 'refresh' }))
  const browseInFlight = useRef(false)
  const browsePendingRequest = useRef<{ token: number; sort?: TrackSort; selection?: typeof trackSelection; target?: LibraryData; fromFacet?: boolean; key: string; source: Source; sel: Selection; query?: string } | undefined>(undefined)
  const browseMounted = useRef(true)
  const [setupSaving, setSetupSaving] = useState(false)
  const infoGeneration = useRef(0)
  const ratingGenerations = useRef(new Map<string, { current: number }>())
  const browseKey = browseRequestKey(state.source, state.sel, state.query, state.scope)
  const view = browseViewForRequest(state.view, state.viewKey, browseKey)
  const { sortColumn, sortDesc, ignoreLeadingThe } = state.settings
  // Rust sorts. Before the settings load, it uses the ones it has saved.
  const settingsKnown = state.settingsHydrated || state.settings !== initialState.settings
  const sort = useMemo(() => settingsKnown ? { column: sortColumn, desc: sortDesc, ignoreLeadingThe } : undefined,
    [settingsKnown, sortColumn, sortDesc, ignoreLeadingThe])
  const projection = useMemo(() => projectTracks(view), [view])
  const spotifySearchActive = state.scope === 'spotify' && Boolean(state.query.trim() || state.spotifyNavigation || state.spotifyRestore)
  const tracklistVisible = !spotifySearchActive && !state.selectedPlaylist
  const libraryEmpty = view?.counts.perSource[state.source] === 0 && !state.syncPhase && !state.syncProgress
  const player = usePlayer(state.connection.connected, state.connection.sessionRevision, dispatch)

  const spotifyChanges = useRef<((change: SpotifyChange) => void) | null>(null)
  const handleMainEvent = useEffectEvent((event: MainEvent) => dispatchMainEvent(event, {
    spotifyChanged: (change) => spotifyChanges.current?.(change),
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
    appGateway.updateSettings(patch).catch(() => dispatch({ type: 'error', error: tNow`Couldn’t save settings. Try again.` }))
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
      () => dispatch({ type: 'error', error: tNow`Couldn’t load track details. Your library is unchanged. Try again.` }))
  }
  const openInfo = (id?: number) => {
    cancelTrackInfoLoad(infoGeneration)
    const { ids } = trackSelection.getSnapshot()
    const selectedTracks = infoSelection(projection.getSnapshot(), ids, id)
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
    libraryGateway.browse(request.source, request.sel, request.query, 'navigate', refresh?.request, request.sort).then((next) => {
      if (!browseMounted.current || browseDesiredToken.current !== request.token) return
      if (request.sort) shownSort.current = request.sort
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
      dispatch({ type: 'error', error: tNow`Couldn’t load your library. Existing rows are unchanged. Try again.` })
      const shown = shownSort.current
      if (!shown || !request.sort || !lastBrowse.current) return
      // The settings name the order of the rows, and the next change asks again.
      const order = JSON.stringify(shown)
      lastBrowse.current = { ...lastBrowse.current, sort: order }
      if (order === JSON.stringify(request.sort)) return
      updateSettings({ sortColumn: shown.column, sortDesc: shown.desc, ignoreLeadingThe: shown.ignoreLeadingThe })
    }).finally(() => {
      browseInFlight.current = false
      drain()
    })
  }, [commitFacet, updateSettings])
  const enqueueBrowse = useCallback((key: string, sel: Selection, options: { fromFacet?: boolean; target?: LibraryData }) => {
    const query = state.scope === 'library' ? state.query.trim() || undefined : undefined
    browsePendingRequest.current = { token: ++browseDesiredToken.current, ...options, sort, selection: options.fromFacet ? undefined : trackSelection, key, source: state.source, sel, query }
    drainBrowse()
  }, [state.source, state.scope, state.query, trackSelection, sort, drainBrowse])
  // New rows for the view on screen can skip the shell around the list.
  const rowTarget = tracklistVisible && view && state.viewKey === browseKey && !state.browsePending ? view : undefined
  const requestBrowse = useCallback((key: string, sel: Selection, trigger: 'facet' | 'effect') => {
    const last = lastBrowse.current
    const order = sort && JSON.stringify(sort)
    if (last?.key === key && last.revision === state.revision) {
      if (last.sort === order) return
      lastBrowse.current = { ...last, sort: order }
      // The first reply was already in the saved order.
      if (last.sort === undefined && state.settingsHydrated) shownSort.current = sort
      else enqueueBrowse(key, sel, { target: rowTarget })
      return
    }
    lastBrowse.current = { key, revision: state.revision, sort: order }
    dispatch({ type: 'browsePending', pending: true })
    enqueueBrowse(key, sel, { fromFacet: trigger === 'facet' })
  }, [enqueueBrowse, sort, rowTarget, state.revision, state.settingsHydrated])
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
    refreshRows.current = rowTarget
      ? () => enqueueBrowse(browseKey, state.sel, { target: rowTarget })
      : () => dispatch({ type: 'refresh' })
  }, [rowTarget, browseKey, state.sel, enqueueBrowse])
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
      .catch(() => active && dispatch({ type: 'error', error: tNow`Couldn’t load Spotify playlists. Existing playlists are unchanged. Try again.` }))
    return () => { active = false }
  }, [state.playlistRevision, state.connection])

  useEffect(() => {
    if (playlists && state.selectedPlaylist && !playlists.some((playlist) => playlist.id === state.selectedPlaylist)) {
      dispatch({ type: 'source', source: 'music' })
    }
  }, [playlists, state.selectedPlaylist])

  useTauriInvalidationSnapshot('settings-changed', appGateway.settings,
    (settings) => {
      dispatch({ type: 'hydrateSettings', settings })
      showLanguage(settings.language).catch(reportInfrastructureError)
    }, reportInfrastructureError)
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
    player.onAuthorizationRequired,
  ), [player.onAuthorizationRequired, reportInfrastructureError])

  useTauriEvent('get-info', () => openInfo(), reportInfrastructureError)
  useTauriEvent(libraryEvents.changed, () => refreshRows.current(), reportInfrastructureError)
  useTauriEvent<UserMessage | null>(spotifyEvents.syncProgress, (phase) => dispatch({ type: 'syncPhase', phase: phase ?? undefined }), reportInfrastructureError)
  useTauriEvent<{ tracks: number; fraction: number }>(spotifyEvents.syncProgressCount, (progress) => dispatch({ type: 'syncProgress', progress }), reportInfrastructureError)
  useTauriEvent(spotifyEvents.playlistsChanged, () => dispatch({ type: 'playlistsRefresh' }), reportInfrastructureError)
  useTauriEvent(libraryEvents.localImportStarted, () => dispatch({ type: 'importStarted' }), reportInfrastructureError)
  useTauriEvent(libraryEvents.localImportFailed, () => dispatch({ type: 'importFailed' }), reportInfrastructureError)
  useTauriEvent<boolean>(libraryEvents.localDragChanged, setNativeDragActive, reportInfrastructureError)

  useEffect(() => {
    if (!state.importStatus || state.importStatus === 'importing') return
    const timeout = window.setTimeout(() => dispatch({ type: 'clearImportStatus' }), 10_000)
    return () => window.clearTimeout(timeout)
  }, [state.importStatus])

  useEffect(() => {
    const query = state.query.trim()
    if (state.spotifyRestore) return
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
          dispatch({ type: 'spotifySearchError', error: spotifySearchError() })
        })
    }, 300)
    return () => {
      active = false
      window.clearTimeout(timer)
    }
  }, [state.scope, state.query, state.connection.connected, state.connection.sessionRevision, state.spotifyRestore, spotifySearchRetry])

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
    const title = { music: t`Retune — Library`, podcasts: t`Retune — Podcasts`, audiobooks: t`Retune — Audiobooks` }[state.source]
    getCurrentWindow().setTitle(title).catch(reportInfrastructureError)
  }, [reportInfrastructureError, state.source, t])

  const setTrackEnabled = useCallback((id: number, enabled: boolean) => {
    libraryGateway.setTrackEnabled(id, enabled)
      .then(() => refreshRows.current())
      .catch(() => dispatch({ type: 'error', error: tNow`Couldn’t update track playback inclusion. Your library is unchanged. Try again.` }))
  }, [])
  const rate = useCallback((key: string, mutation: () => Promise<unknown>) => {
    void loadCurrentGeneration(entityRequestGeneration(ratingGenerations.current, key), mutation, () => refreshRows.current(), () => dispatch({ type: 'error', error: tNow`Couldn’t update the rating. Your library is unchanged. Try again.` }))
  }, [])
  const rateTrack = useCallback((id: number, stars: number) =>
    rate(`track:${id}`, () => libraryGateway.clickTrackStar(id, stars)), [rate])
  const navigateSpotify = (track: Pick<Track, 'uri'>, destination: 'album' | 'artist') => spotifyGateway.resolveTrackDestination(track.uri, destination)
    .then((entry) => dispatch({ type: 'spotifyNavigate', entry }))
    .catch(() => dispatch({ type: 'error', error: spotifyPageError(destination) }))
  const navigateFacetSpotify = async (facet: 'art' | 'alb', value: string) => {
    let track: Track | undefined
    try {
      const selection = selectionAfterFacet(state.sel, facet, [value])
      const result = await libraryGateway.browse(state.source, selection, state.query.trim() || undefined)
      track = result.tracks.find((candidate) => candidate.uri.startsWith('spotify:track:'))
    } catch {
      dispatch({ type: 'error', error: spotifyPageError(facet === 'alb' ? 'album' : 'artist') })
      return
    }
    if (!track) {
      dispatch({ type: 'error', error: facet === 'alb' ? tNow`This album has no Spotify tracks to open.` : tNow`This artist has no Spotify tracks to open.` })
      return
    }
    void navigateSpotify(track, facet === 'alb' ? 'album' : 'artist')
  }
  const addAlbumsToPlaylist = async (albums: string[]) => {
    try {
      const { tracks } = await libraryGateway.browse(state.source, selectionAfterFacet(state.sel, 'alb', albums), state.query.trim() || undefined)
      if (!tracks.length) return
      const [name] = albums
      const albumCount = albums.length
      setPlaylistSubject({ ...playlistSubjectOf(tracks), label: albumCount === 1 ? tNow`Album · ${name}` : plural(albumCount, { one: '# album', other: '# albums' }) })
    } catch {
      dispatch({ type: 'error', error: tNow`Couldn’t read these album tracks. Your library is unchanged. Try again.` })
    }
  }
  const setZoom = useCallback((zoom: number) => {
    updateSettings({ zoom: normalizeZoom(zoom, ZOOM_MIN, ZOOM_MAX) })
  }, [updateSettings])
  const openPreferences = () => {
    appGateway.openPreferences().catch(() => dispatch({ type: 'error', error: tNow`Couldn’t open Preferences. Try again.` }))
  }
  const openLastfmImporter = () => {
    appGateway.openLastFmImporter().catch(() => dispatch({ type: 'error', error: tNow`Couldn’t open the Last.fm importer. Try again.` }))
  }
  const syncSpotify = useCallback(() => {
    dispatch({ type: 'clear-error' })
    spotifyGateway.sync().catch(() => dispatch({ type: 'error', error: spotifySyncError() }))
  }, [])
  // Returns whether the Client ID is new. Until it is saved the old one counts,
  // so that a retry after a failure saves it again.
  const saveSetupClientId = async (spotifyClientId: string) => {
    if (spotifyClientId === state.settings.spotifyClientId) return false
    setSetupSaving(true)
    try {
      await appGateway.updateSettings({ spotifyClientId })
    } finally {
      setSetupSaving(false)
    }
    dispatch({ type: 'settings', settings: { spotifyClientId } })
    return true
  }
  const selectedAlbum = state.sel.alb?.length === 1 ? state.sel.alb[0] : undefined
  const handlePrefix = (event: Pick<KeyboardEvent, 'key' | 'altKey' | 'ctrlKey' | 'metaKey' | 'preventDefault' | 'stopPropagation'>, pane: ActivePane): boolean => {
    if (event.altKey || event.ctrlKey || event.metaKey || event.key.length !== 1) return false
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
      const values = facet ? browseFacetValues(state.view, state.viewKey, browseKey, facet) : []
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
    const sourceLabels = labels()[state.source]
    const candidate = typeahead.current.candidates.find(({ value }) => {
      const label = pane === 'track' ? value : facetLabel(sourceLabels, pane, value)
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
      else if (state.setup) { if (!setupSaving) dispatch({ type: 'setup', open: false }) }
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
        const facetValues = browseFacetValues(state.view, state.viewKey, browseKey, activePane)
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
    setOriginReveal(origin.kind === 'spotify' ? undefined : { uri: state.playing!.uri!, origin })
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
        onPrepareStep={state.settings.playbackBackend === 'local' && state.connection.playbackAuthorized ? playbackGateway.preloadStep : undefined}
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
            name: state.playing?.name ?? t`Unknown Track`,
            trackId: id !== undefined && id < SYNTHETIC_BASE ? id : undefined,
          })
        }}
      />
      {playingMenu && <TrackContextMenu x={playingMenu.x} y={playingMenu.y} onClose={() => setPlayingMenu(undefined)}
        onPlaylist={() => setPlaylistSubject(playlistSubjectOf([playingMenu]))}
        onLibrary={playingMenu.trackId === undefined && playingMenu.uri.startsWith('spotify:track:') ? () => void spotifyGateway.addTrack(playingMenu.uri).catch(() => dispatch({ type: 'error', error: tNow`Couldn’t confirm adding this track to Retune. Refresh your library and try again.` })) : undefined}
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
          onShuffle={(shuffle) => playbackGateway.setShuffle(shuffle).then(() => dispatch({ type: 'settings', settings: { shuffle } })).catch(() => dispatch({ type: 'error', error: tNow`Couldn’t change shuffle. Playback is unchanged. Try again.` }))}
          onRepeat={(repeat) => playbackGateway.setRepeat(repeat).then(() => dispatch({ type: 'settings', settings: { repeat } })).catch(() => dispatch({ type: 'error', error: tNow`Couldn’t change repeat mode. Playback is unchanged. Try again.` }))}
          onDrop={(id, subject) => addToPlaylist(id, subject).catch(() => dispatch({ type: 'error', error: tNow`Couldn’t confirm adding this selection to the playlist. Refresh Spotify and try again.` }))}
          onError={(error) => dispatch({ type: 'error', error })}
          artwork={artworkOpen && state.playing?.uri ? <ArtworkPanel
            uri={state.playing.uri}
            name={state.playing.name ?? t`Now Playing`}
            onClose={() => setArtworkOpen(false)}
          /> : undefined}
        />
        <section className="content" aria-busy={state.browsePending}>
          {state.connection.needsReauth && state.spotifySyncHydrated && !state.spotifySyncStatus.running && <div className="startup-notice reauth-notice"><span>{reauthNotice(state.connection.missingScopes)}</span><button onClick={() => spotifyGateway.connect().catch(() => dispatch({ type: 'error', error: tNow`Couldn’t reconnect Spotify. Try again.` }))}><Trans>Reconnect</Trans></button></div>}
          {spotifySearchActive ? (
            !state.connectionHydrated ? <div className="spotify-stub"><span><Trans>Checking Spotify connection…</Trans></span></div> : state.connection.connected ? <SpotifySearch
              key={state.connection.sessionRevision}
              changes={spotifyChanges}
              sessionRevision={state.connection.sessionRevision}
              queryReset={state.queryReset}
              restore={state.spotifyRestore}
              query={state.query.trim()}
              searching={state.spotifySearching}
              results={state.spotifyResults}
              searchError={state.spotifySearchError}
              navigation={state.spotifyNavigation}
              playingUri={state.playing?.uri ?? null}
              onAdd={(album) => spotifyGateway.addAlbum(album)
                .catch((error) => { dispatch({ type: 'error', error: tNow`Couldn’t confirm adding this album to Retune. Refresh your library and try again.` }); throw error })}
              onAddTrack={(uri) => spotifyGateway.addTrack(uri)
                .catch((error) => { dispatch({ type: 'error', error: tNow`Couldn’t confirm adding this track to Retune. Refresh your library and try again.` }); throw error })}
              onRemoveTrack={(uri) => spotifyGateway.removeTrack(uri)
                .catch((error) => { dispatch({ type: 'error', error: tNow`Couldn’t confirm removing this track from Retune. Refresh your library and try again.` }); throw error })}
              onPlay={player.start}
              onPlaylist={setPlaylistSubject}
              onClose={() => dispatch({ type: 'scope', scope: 'library' })}
              onRetrySearch={retrySpotifySearch}
              onDismissSearch={() => dispatch({ type: 'spotifySearchError' })}
              onError={(error) => dispatch({ type: 'error', error })}
            /> : <div className="spotify-stub"><span><Trans>Connect to Spotify to search artists and albums.</Trans></span><button onClick={() => spotifyGateway.connect().catch(() => dispatch({ type: 'error', error: tNow`Couldn’t connect to Spotify. Try again.` }))}><Trans>Connect to Spotify</Trans></button></div>
          ) : selectedPlaylist ? <PlaylistView
            key={selectedPlaylist.id}
            playlist={selectedPlaylist}
            loadPlaylist={loadPlaylist}
            ignoreLeadingThe={state.settings.ignoreLeadingThe}
            onTotals={setPlaylistTotals}
            backLabel={labels()[state.source].name}
            revision={state.playlistRevision}
            libraryRevision={state.revision}
            playing={state.playing}
            revealRequest={originReveal?.origin.kind === 'playlist' && originReveal.origin.id === selectedPlaylist.id ? originReveal : undefined}
            columnOrder={playlistLayout.columnOrder}
            columnWidths={playlistLayout.columnWidths}
            hiddenColumns={playlistLayout.hiddenColumns}
            onBack={() => dispatch({ type: 'playlist' })}
            onPreparePlay={state.settings.playbackBackend === 'local' && state.connection.playbackAuthorized ? playbackGateway.preloadPlaylistTrack : undefined}
            onPlay={(id, tracks, sortColumn, sortDesc, playlist) => player.start(id, tracks, { kind: 'playlist', id: selectedPlaylist.id, sortColumn, sortDesc }, false, playlist)}
            onRate={rateTrack}
            onOpen={(target) => spotifyGateway.openPlaylist(selectedPlaylist.id, target).catch(() => dispatch({ type: 'error', error: tNow`Couldn’t open this playlist in Spotify. Try again.` }))}
            onPlaylist={setPlaylistSubject}
            onInfo={(tracks) => {
              if (tracks.length > 1 || tracks[0]?.id === null) {
                cancelTrackInfoLoad(infoGeneration)
                dispatch({ type: 'info', info: { kind: 'multiple', tracks } })
              }
              else if (tracks[0]) openSingleInfo(tracks[0].id)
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
              <BrowserPane state={{ ...state, browseKey }} anchors={facetAnchors} onActivate={setActivePane} onSelect={selectFacet} onPlay={playFacet} onToggle={toggleBrowserPane} onNavigate={(facet, value) => void navigateFacetSpotify(facet, value)} onPlaylist={(albums) => void addAlbumsToPlaylist(albums)} onPrefix={(event, facet) => handlePrefix(event.nativeEvent, facet)} />
              {selectedAlbum !== undefined && view && !view.albumRatingAmbiguous && view.albumRatingArtist !== null && (
                <AlbumRatingStrip
                  album={selectedAlbum}
                  rating={view?.albumRating ?? null}
                  onRate={(stars) => rate(`album:${state.source}:${view.albumRatingArtist}:${selectedAlbum}`, () => libraryGateway.setAlbumRating(state.source, view.albumRatingArtist!, selectedAlbum, stars))}
                />
              )}
              {state.notice && <div className="startup-notice"><span>{messageText(state.notice)}</span><button aria-label={t`Dismiss notice`} onClick={() => dispatch({ type: 'notice' })}>×</button></div>}
              <LibraryTrackList
                projection={projection}
                label={labels()[state.source]}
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
                onPreparePlay={state.settings.playbackBackend === 'local' && state.connection.playbackAuthorized ? playbackGateway.preloadLibraryTrack : undefined}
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
          <StatusBar view={view} counts={selectedPlaylist ? playlistTotals?.playlistId === selectedPlaylist.id ? playlistTotals.counts : null : undefined} unit={selectedPlaylist ? 'track' : labels()[state.source].item} browsePending={!selectedPlaylist && state.browsePending} syncPhase={state.syncPhase && messageText(state.syncPhase)} syncProgress={state.syncProgress} importStatus={state.importStatus} spotifySyncStatus={state.spotifySyncStatus} lastfmImport={state.lastfmImport} onSpotifySync={syncSpotify} onLastfmImport={openLastfmImporter} empty={!selectedPlaylist && libraryEmpty} />
        </section>
      </div>
      {state.info?.kind === 'single' && <GetInfo key={state.info.track.id} track={state.info.track} onCancel={closeInfo} onSaved={closeInfo} onError={(error) => dispatch({ type: 'error', error })} />}
      {state.info?.kind === 'multiple' && <MultipleItemInformation tracks={state.info.tracks} onCancel={closeInfo} onSaved={closeInfo} onError={(error) => dispatch({ type: 'error', error })} />}
      {trackDecision?.kind === 'merge' && <TrackMergeDialog ids={trackDecision.ids} onClose={() => setTrackDecision(undefined)} onChanged={(id) => {
        dispatch({ type: 'refresh' })
        trackSelection.reset(id)
      }} />}
      {trackDecision?.kind === 'remove' && <RemoveTrackDialog tracks={trackDecision.tracks} spotify={trackDecision.spotify} onClose={() => setTrackDecision(undefined)} onChanged={() => { dispatch({ type: 'refresh' }); trackSelection.reset() }} />}
      {state.setup && <SetupLibrary settings={state.settings} saving={setupSaving} connected={state.connection.connected} connectionHydrated={state.connectionHydrated} onCancel={() => dispatch({ type: 'setup', open: false })} onConnect={(clientId) => saveSetupClientId(clientId)
        .then(spotifyGateway.connect)
        .catch(() => dispatch({ type: 'error', error: tNow`Couldn’t connect to Spotify. Try again.` }))} onSync={(clientId) => saveSetupClientId(clientId)
        .then((changed) => {
          dispatch({ type: 'setup', open: false })
          // A new Client ID ended the old connection. Connecting also syncs.
          return changed ? spotifyGateway.connect() : spotifyGateway.sync()
        })
        .catch(() => dispatch({ type: 'error', error: spotifySyncError() }))} />}
      {state.playbackAuthorization && <PlaybackAuthorization prompt={state.playbackAuthorization} onCancel={player.cancelPending} onAuthorize={spotifyGateway.authorizePlayback} />}
      {playlistSubject && <AddToPlaylist subject={playlistSubject} revision={state.playlistRevision} onAdd={addToPlaylist} onClose={() => setPlaylistSubject(undefined)} onError={(error) => dispatch({ type: 'error', error })} />}
      {nativeDragActive && <div className="native-drop-overlay"><strong><Trans>Drop to add to Library</Trans></strong><span><Trans>Audio files and folders</Trans></span></div>}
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
    setArtwork(null)
    if (uri) return subscribeArtwork(() => spotifyGateway.artwork(uri, minWidth), setArtwork)
  }, [minWidth, uri])
  return artwork
}

function ArtworkPanel({ uri, name, onClose }: { uri: string; name: string; onClose: () => void }) {
  const { t } = useLingui()
  const [expanded, setExpanded] = useState(false)
  const artwork = useArtwork(uri, 300)
  return <>
    <div className="sidebar-artwork">
      <button type="button" className="sidebar-artwork-close" aria-label={t`Hide album artwork`} onClick={onClose}>×</button>
      <button type="button" className="sidebar-artwork-open" aria-label={t`Enlarge artwork for ${name}`} disabled={!artwork} onClick={() => setExpanded(true)}>
        {artwork ? <img src={artwork} alt={t`${name} album artwork`} /> : <span aria-hidden="true">♪</span>}
      </button>
    </div>
    {expanded && <TrackArtworkLightbox uri={uri} name={name} onClose={() => setExpanded(false)} />}
  </>
}

function TrackArtworkLightbox({ uri, name, onClose }: { uri: string; name: string; onClose: () => void }) {
  const artwork = useArtwork(uri, 640)
  return <ArtworkLightbox artwork={artwork} name={name} onClose={onClose} />
}

// Paint the digits once. Moving a clipped strip avoids keeping WebKit's
// raster buffers populated just to update two small labels every second.
const decimalDigits = Array.from('0123456789').join('\n')

function PlaybackTime({ text }: { text: string }) {
  return <time aria-label={text}>
    <span aria-hidden="true">{Array.from(text, (character, index) => {
      if (character < '0' || character > '9') return character
      return <span className="time-digit" key={index}>
        <span style={{ transform: `translate3d(0, -${Number(character) * 10}%, 0)` }}>{decimalDigits}</span>
      </span>
    })}</span>
  </time>
}

const noProgressSubscription = () => () => {}

function PlaybackPosition({ playing, progress, label, onSeek }: {
  playing: Playing | null
  progress?: ReturnType<typeof createPlaybackProgress>
  label: string
  onSeek: (seconds: number) => void
}) {
  const nativeElapsed = useSyncExternalStore(progress?.subscribe ?? noProgressSubscription, progress?.getSnapshot ?? (() => playing?.elapsed ?? 0))
  const elapsed = !playing ? 0 : nativeElapsed
  const duration = playing?.durationSecs ?? 0
  const position = Math.max(0, Math.min(elapsed, duration))
  return (
    <div className="progress-row">
      <PlaybackTime text={playing ? formatTime(elapsed) : '—:—'} />
      <div className="playback-seek">
        <div className="seek-rail" aria-hidden="true">
          {playing && duration > 0 && <span style={{ transform: `translate3d(${(position / duration - 1) * 100}%, 0, 0)` }} />}
        </div>
        <input
          aria-label={label}
          type="range"
          min="0"
          max={duration || 1}
          value={position}
          disabled={!playing || !duration}
          onInput={(event) => onSeek(Number(event.currentTarget.value))}
        />
      </div>
      <PlaybackTime text={playing ? `-${formatTime(Math.max(0, duration - elapsed))}` : ''} />
    </div>
  )
}

const transportTexts = perLanguage(() => ({
  unknownTrack: tNow`Unknown Track`,
  previous: tNow`Previous track`,
  next: tNow`Next track`,
  play: tNow({ message: 'Play', comment: 'Button: start playback' }),
  pause: tNow({ message: 'Pause', comment: 'Button: pause playback' }),
  volume: tNow`Volume`,
  showSource: tNow`Show playing source`,
  showArtwork: tNow`Show album artwork`,
  notPlaying: tNow`Not Playing`,
  position: tNow`Playback position`,
  searchLibrary: tNow`Search Library`,
  searchSpotify: tNow`Search Spotify`,
  searchScope: tNow`Search scope`,
  library: tNow`Library`,
}))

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
  const texts = transportTexts()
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
  const shown = playing && {
    name: (playing.name ?? texts.unknownTrack) + (playing.external ? ' (Spotify)' : ''),
    artist: playing.artist ?? '',
    album: playing.album ?? '',
  }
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
        <button aria-label={texts.previous} onMouseDown={event => prepareStep(event, -1)} onClick={onPrev}>⏮</button>
        <button className="play-button" aria-label={playing?.isPlaying ? texts.pause : texts.play} onClick={onPlay}>{playing?.isPlaying ? '⏸' : '▶'}</button>
        <button aria-label={texts.next} onMouseDown={event => prepareStep(event, 1)} onClick={onNext}>⏭</button>
      </div>
      <label className="volume-control"><span aria-hidden="true">−</span><input aria-label={texts.volume} type="range" min="0" max="100" value={volume} style={{ '--volume': `${volume}%` } as React.CSSProperties} onChange={(event) => onVolume(Number(event.target.value))} /><span aria-hidden="true">+</span></label>
    </div>
    <div
      className={`lcd ${playing?.external ? 'external' : ''} ${shown ? '' : 'idle'} ${playing?.origin ? 'returnable' : ''}`}
      role={playing?.origin ? 'button' : undefined}
      tabIndex={playing?.origin ? 0 : undefined}
      aria-label={playing?.origin ? texts.showSource : undefined}
      title={playing?.origin ? texts.showSource : undefined}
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
      <button type="button" className="lcd-artwork" aria-label={texts.showArtwork} disabled={!uri} onClick={(event) => { event.stopPropagation(); onArtwork() }}>{artwork ? <img src={artwork} alt="" /> : <span aria-hidden="true">♪</span>}</button>
      <div className="lcd-copy">
        <Marquee text={shown?.name ?? 'Retune'} strong />
        <div className="lcd-meta">{shown ? <><span className="lcd-artist">{shown.artist}</span><span className="lcd-album"> · {shown.album}</span></> : texts.notPlaying}</div>
        <PlaybackPosition playing={playing} progress={progress} label={texts.position} onSeek={onSeek} />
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
      }} onBlur={() => commitQuery(queryDraft)} placeholder={`⌕ ${scope === 'library' ? texts.searchLibrary : texts.searchSpotify}`} />
      <div className="search-scope">
        <div className="scope-pills" aria-label={texts.searchScope}>
          <button className={scope === 'library' ? 'active' : ''} onClick={() => { commitQuery(queryDraft); onScope('library') }}>{texts.library}</button>
          <button className={scope === 'spotify' ? 'active' : ''} onClick={() => { commitQuery(queryDraft); onScope('spotify') }}>Spotify</button>
        </div>
      </div>
    </div>
  </header>
}

function PlaylistDragLabel({ zoom, droppable }: { zoom: number; droppable: boolean }) {
  const drag = usePlaylistDrag((current) => current)
  if (!drag?.labelled) return null
  return <div className={`playlist-drag-label ${droppable ? 'droppable' : ''}`} style={{ left: (drag.x + 12) / zoom, top: (drag.y + 12) / zoom }}>{drag.subject.label}</div>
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
  const { t } = useLingui()
  const sources = labels()
  const shadowHint = shadowPlaylistHint()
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
  usePlaylistDrop((id, subject) => {
    if (!playlists?.find((playlist) => playlist.id === id)?.owned) return
    if (hasLocalTracks(subject)) onError(localPlaylistHint())
    else onDrop(id, subject)
  })
  const dragSubject = usePlaylistDrag((drag) => drag?.subject)
  const dragOver = usePlaylistDrag((drag) => drag?.playlistId)
  const dropTarget = dragSubject && !hasLocalTracks(dragSubject) && playlists?.find((playlist) => playlist.id === dragOver)?.owned ? dragOver : undefined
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
      onError(tNow`Couldn’t confirm playlist creation. Refresh Spotify playlists and try again.`)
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
    catch { onReorder(playlists); onError(tNow`Couldn’t confirm playlist order. Refresh Spotify playlists and try again.`) }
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
      onError(tNow`Couldn’t confirm unfollowing this playlist. Refresh Spotify playlists and try again.`)
    } finally {
      setBusy(false)
    }
  }
  const { repeat, shuffle } = state.settings
  const shuffleLabel = shuffle ? t`Shuffle: on` : t`Shuffle: off`
  const repeatLabel = repeat === 'off' ? t`Repeat: off` : repeat === 'all' ? t`Repeat: all` : t`Repeat: one`
  const confirmingName = confirming?.name
  return <><aside className="sidebar" tabIndex={0} onPointerDownCapture={() => { playlistPrefix.current = { text: '', at: 0 } }} onBlur={(event) => {
    if (!event.currentTarget.contains(event.relatedTarget as Node | null)) playlistPrefix.current = { text: '', at: 0 }
  }} onKeyDown={(event) => {
    if (!event.altKey && !event.ctrlKey && !event.metaKey && event.key.length === 1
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
    <div className="section-label"><Trans>Library</Trans></div>
    {(Object.keys(sources) as Source[]).map((source) => <button key={source} className={`source-row ${state.source === source && !state.selectedPlaylist ? 'active' : ''}`} onClick={() => onSource(source)}>
      <span>{sources[source].icons}</span><span>{sources[source].name}</span><span className="source-count">{state.view?.counts.perSource[source] ?? '—'}</span>
    </button>)}
    <button className="section-label playlists-label" aria-expanded={!state.settings.plCollapsed} onClick={onCollapse}><span className={`disclosure ${state.settings.plCollapsed ? 'collapsed' : ''}`} aria-hidden="true">▾</span><span><Trans>Playlists</Trans></span></button>
    <div className="playlist-list">
    {!state.settings.plCollapsed && creating && <div className="playlist-new-row"><input autoFocus aria-label={t`Playlist name`} disabled={createBusy} value={name} onChange={(event) => setName(event.target.value)} onKeyDown={(event) => {
      if (event.key === 'Enter') void create()
      else if (event.key === 'Escape') { setCreating(false); setName('') }
    }} /></div>}
    {!state.settings.plCollapsed && playlists?.map((playlist, index) => <Fragment key={playlist.id}>{playlist.shadow && !playlists[index - 1]?.shadow && <div className="section-label"><Trans>Shadowed playlists</Trans></div>}<button
      data-playlist-name={playlist.name}
      data-playlist-id={playlist.id}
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
      onContextMenu={(event) => { event.preventDefault(); setMenu({ x: event.clientX, y: event.clientY, playlist }) }}
    >
      <span title={playlist.shadow ? shadowHint : undefined}>{playlist.shadow ? '◐' : playlist.owned ? '' : '🌐'}</span><span title={playlist.name}>{playlist.name}</span><span className="source-count">{playlist.trackCount}</span>
    </button>{menu?.playlist.id === playlist.id && <ContextMenu x={menu.x} y={menu.y} onClose={() => setMenu(undefined)}>{playlist.shadow ? <><button disabled={shadowBusy} onClick={() => void shadowAction(() => spotifyGateway.refreshShadows(playlist.id, true))}><Trans comment="Button: update Retune’s copy of the playlist">Refresh shadow</Trans></button><button disabled={shadowBusy} onClick={() => void shadowAction(() => spotifyGateway.stopShadowing(playlist.id))}><Trans>Stop shadowing</Trans></button></> : <>{!playlist.owned && <button disabled={shadowBusy} onClick={() => void shadowAction(() => spotifyGateway.shadowPlaylist(playlist.id))}><Trans comment="Button: keep a copy of this playlist in Retune">Shadow playlist</Trans></button>}<button onClick={() => { setConfirming(playlist); setMenu(undefined) }}>{playlist.owned ? <Trans>Delete Playlist…</Trans> : <Trans>Unfollow Playlist…</Trans>}</button></>}</ContextMenu>}</Fragment>)}
    </div>
    <button className="shadow-discover-button" title={shadowHint} aria-description={shadowHint} onClick={() => setDiscovering(true)}><Trans comment="Button: choose Spotify playlists to keep a copy of in Retune">Shadow playlists…</Trans></button>
    {artwork}
    <div className="sidebar-actions">
      <button data-tooltip={t`New playlist`} aria-label={t`New playlist`} onClick={() => { setCreating(true); if (state.settings.plCollapsed) onCollapse() }}><svg aria-hidden="true" width="14" height="14" viewBox="0 0 18 18" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round"><path d="M9 3.6v10.8M3.6 9h10.8" /></svg></button>
      <button className={state.settings.shuffle ? 'active' : ''} data-tooltip={shuffleLabel} aria-label={shuffleLabel} aria-pressed={state.settings.shuffle} onClick={() => onShuffle(!state.settings.shuffle)}><svg aria-hidden="true" width="15" height="15" viewBox="0 0 18 18" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round"><path d="M2.6 5h3.2C7 5 7.9 6.4 9 9s2 4 3.2 4h2.6M2.6 13h3.2C7 13 7.9 11.6 9 9s2-4 3.2-4h2.6M12.9 3.1 15.1 5l-2.2 1.9M12.9 11.1l2.2 1.9-2.2 1.9" /></svg></button>
      <button className={state.settings.repeat !== 'off' ? 'active' : ''} data-tooltip={repeatLabel} aria-label={repeatLabel} aria-pressed={state.settings.repeat !== 'off'} onClick={() => onRepeat(state.settings.repeat === 'off' ? 'all' : state.settings.repeat === 'all' ? 'one' : 'off')}><svg aria-hidden="true" width="15" height="15" viewBox="0 0 18 18" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round"><path d="M3.9 9.4V7.2a3 3 0 0 1 3-3h6.5M11.6 2.4l2.1 1.8L11.6 6M14.1 8.6v2.2a3 3 0 0 1-3 3H4.6M6.4 12l-2.1 1.8 2.1 1.8" /></svg>{state.settings.repeat === 'one' && <span className="repeat-one-badge" aria-hidden="true">1</span>}</button>
    </div>
  </aside><PlaylistDragLabel zoom={appliedZoom(state.settings.zoom, ZOOM_BASE)} droppable={Boolean(dropTarget)} />{discovering && <ShadowDiscovery playlists={playlists ?? []} onClose={() => setDiscovering(false)} />}{confirming && <ModalDialog className="get-info playlist-confirm" labelledBy="playlist-confirm-title" onCancel={busy ? undefined : () => setConfirming(undefined)} onSubmit={busy ? undefined : unfollow} closeOnBackdrop><h2 id="playlist-confirm-title">{confirming.owned ? <Trans>Delete Playlist?</Trans> : <Trans>Unfollow Playlist?</Trans>}</h2><p>{confirming.owned ? <Trans>Delete “{confirmingName}” from Spotify?</Trans> : <Trans>Stop following “{confirmingName}”?</Trans>}</p><div className="modal-actions"><button type="button" autoFocus disabled={busy} onClick={() => setConfirming(undefined)}><Trans>Cancel</Trans></button><button type="submit" className="danger" disabled={busy}>{busy ? <Trans>Working…</Trans> : confirming.owned ? <Trans comment="Button: delete the playlist">Delete</Trans> : <Trans comment="Button: stop following the playlist">Unfollow</Trans>}</button></div></ModalDialog>}</>
}

const playlistHeadings = perLanguage(() => ({
  ...trackColumnHeadings(labels().music),
  track: tNow({ message: 'Track', comment: 'Column heading: number of the track on its album' }),
}))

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
  const { t } = useLingui()
  const { name, owner, trackCount } = playlist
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
  // The sort on screen, with the positions Rust gave for exactly these rows.
  const [{ sort, rows: orderedRows, positions }, setOrder] = useState<PlaylistOrder>(UPSTREAM_ORDER)
  const { column: sortColumn, desc: sortDesc } = sort
  const wantedSort = useRef(UPSTREAM_ORDER.sort)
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
  const latestTracks = useRef(tracks)
  latestTracks.current = tracks
  // Rows stay visible while a newer revision loads, but their positions may be stale.
  const [reloadRows, setReloadRows] = useState(0)
  const [rowsRevision, setRowsRevision] = useState<number>()
  useEffect(() => {
    onTotals({ playlistId: playlist.id, counts: playlistRowsReady(trackState, playlist.id) ? {
      tracks: trackState.rows.length, totalSecs: trackState.rows.reduce((total, track) => total + track.durationSecs, 0),
    } : null })
  }, [onTotals, playlist.id, trackState])
  const canChangePlaylist = playlist.owned && rowsRevision === revision && playlistRowsReady(trackState, playlist.id) && tracks.length === playlist.trackCount
  const canReorder = canChangePlaylist && sortColumn === null
  useEffect(() => setLiveWidths(columnWidths), [columnWidths])
  useEffect(() => {
    setTrackState(loadingPlaylistRows(playlist.id))
    setSelected(new Set())
    setSelectionAnchor(undefined)
    setFocusedUpstreamIndex(undefined)
    setMenu(undefined)
    trackPrefix.current = { text: '', at: 0 }
  }, [playlist.id, playlist.itemsAvailable])
  useEffect(() => {
    // A reorder in progress would drop onto positions from the old revision.
    trackDrag.current = undefined
    dragInsertBefore.current = undefined
    setInsertBefore(undefined)
  }, [revision])
  // New rows arrive in the wanted order, however often that changes meanwhile.
  const orderRows = useCallback(async (rows: readonly PlaylistTrack[]): Promise<PlaylistOrder> => {
    for (;;) {
      const sort = wantedSort.current
      if (sort.column === null) return UPSTREAM_ORDER
      const positions = await spotifyGateway.playlistOrder(rows, sort)
      if (sort === wantedSort.current) return { sort, rows, positions }
    }
  }, [])
  useLayoutEffect(() => {
    wantedSort.current = UPSTREAM_ORDER.sort
    setOrder(UPSTREAM_ORDER)
  }, [playlist.id])
  const sortRows = (column: ColumnKey | null, desc: boolean) => {
    const wanted = { column, desc, ignoreLeadingThe }
    wantedSort.current = wanted
    if (column === null) return setOrder(UPSTREAM_ORDER)
    // Rows still loading pick the order up when they arrive.
    if (!playlistRowsReady(trackState, playlist.id)) return
    const rows = latestTracks.current
    spotifyGateway.playlistOrder(rows, wanted).then(positions => {
      if (wantedSort.current === wanted && latestTracks.current === rows) setOrder({ sort: wanted, rows, positions })
    }).catch(() => {
      // A newer version of the playlist is on its way and brings its own order.
      if (wantedSort.current !== wanted || latestTracks.current !== rows) return
      wantedSort.current = sort
      onErrorRef.current(tNow`Couldn’t sort this playlist. Its order is unchanged. Try again.`)
    })
  }
  const resortRows = useEffectEvent(sortRows)
  useEffect(() => {
    const { column, desc } = wantedSort.current
    if (column !== null) resortRows(column, desc)
  }, [ignoreLeadingThe])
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
      .then(async rows => {
        const order = await orderRows(rows)
        if (!active) return
        // Commit the validated rows before WebKit takes its next rendering opportunity.
        const remap = remapPositions(latestTracks.current, rows)
        flushSync(() => {
          setTrackState((current) => resolvedPlaylistRows(current, playlist.id, rows))
          setRowsRevision(revision)
          setOrder(order)
          if (!remap) return
          const move = (index: number | undefined) => index === undefined ? undefined : remap(index)
          setSelected((current) => new Set([...current].map(remap).filter((index) => index !== undefined)))
          setSelectionAnchor(move)
          setFocusedUpstreamIndex(move)
          setMenu((current) => {
            if (current?.upstreamIndex === undefined) return current
            const upstreamIndex = remap(current.upstreamIndex)
            return upstreamIndex === undefined ? undefined : { ...current, upstreamIndex }
          })
        })
      })
      .catch(async () => {
        if (!active) return
        // Deleting the open playlist refreshes this view before the sidebar drops it.
        const listed = await spotifyGateway.playlists().catch(() => undefined)
        if (!active || (listed && !listed.some(({ id }) => id === playlist.id))) return
        setTrackState((current) => playlistRowsReady(current, playlist.id) ? current : failedPlaylistRows(current, playlist.id))
        onErrorRef.current(tNow`Couldn’t load this playlist. Existing tracks are unchanged. Try again.`)
      })
    return () => { active = false }
  }, [playlist.id, playlist.itemsAvailable, revision, libraryRevision, loadPlaylist, orderRows, reloadRows])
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
  const rows = useMemo(() => playlistRows(tracks, orderedRows === tracks ? positions : undefined), [tracks, orderedRows, positions])
  const rovingUpstreamIndex = rows.some((row) => row.upstreamIndex === focusedUpstreamIndex)
    ? focusedUpstreamIndex
    : rows.find((row) => selected.has(row.upstreamIndex))?.upstreamIndex ?? rows[0]?.upstreamIndex
  const playRow = (index: number) => {
    if (previewing) return
    const handle = spotifyGateway.playlistQueue(tracks)
    const queue = handle && sortColumn !== null
      ? { ...handle, positions }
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
      const wanted = wantedSort.current
      if (wanted.column !== (origin.sortColumn ?? null) || wanted.desc !== (origin.sortDesc ?? false)) {
        resortRows(origin.sortColumn ?? null, origin.sortDesc ?? false)
      }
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
  const headings = playlistHeadings()
  const columnName = sortColumn && headings[sortColumn]
  const label = labels().music
  const shadowHint = shadowPlaylistHint()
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
  const editGeneration = () => {
    const generation = spotifyGateway.playlistQueue(tracks)?.generation
    if (generation == null) {
      setRowsRevision(undefined)
      setReloadRows((current) => current + 1)
      setMenu(undefined)
      setInsertBefore(undefined)
    }
    return generation
  }
  const reorder = async (range: { start: number; length: number }, index: number) => {
    if (index >= range.start && index <= range.start + range.length) {
      setInsertBefore(undefined)
      return
    }
    const generation = editGeneration()
    if (generation == null) return
    setMutating(true)
    setInsertBefore(undefined)
    try {
      await spotifyGateway.reorderPlaylist(playlist.id, range.start, index, range.length, generation)
    } catch {
      onError(tNow`Couldn’t confirm track order in this playlist. Refresh Spotify and try again.`)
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
    const count = indices.length
    if (!count || !window.confirm(t`Remove ${plural(count, { one: '# selected track', other: '# selected tracks' })} from “${name}”?`)) return
    const generation = editGeneration()
    if (generation == null) return
    setMutating(true)
    try {
      await spotifyGateway.removeFromPlaylist(playlist.id, indices, generation)
    } catch {
      onError(tNow`Couldn’t confirm removing tracks from this playlist. Refresh Spotify and try again.`)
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
      onError(tNow`Couldn’t confirm adding these tracks to Retune. Refresh your library and try again.`)
    } finally {
      setMutating(false)
      setAddingToLibrary(0)
    }
  }
  const addToAnotherPlaylist = (target?: number) => {
    const chosen = selectedIndices(target).map((index) => tracks[index])
    if (!chosen.length) return
    setMenu(undefined)
    onPlaylist(playlistSubjectOf(chosen))
  }
  const getInfo = (target?: number) => {
    const chosen = selectedIndices(target).map((index) => tracks[index])
    if (!chosen.length) return
    setMenu(undefined)
    onInfo(chosen)
  }
  const updated = playlist.shadow && formatMoment(playlist.shadow.refreshedAt)
  const refreshError = playlist.shadow?.error && messageText(playlist.shadow.error)
  return <div className="playlist-view">
    <SpotifyPageBack label={backLabel} onBack={onBack} />
    <header className="playlist-header"><strong>{name}</strong><span><Plural value={trackCount} one="# track" other="# tracks" />{owner ? <> · <Trans>by {owner}</Trans></> : ''}{columnName ? <> · <Trans>sorted by {columnName}</Trans></> : ''}</span>{playlist.owned && <button disabled={!canChangePlaylist || !selected.size || mutating} onClick={() => void remove()}><Trans comment="Button: remove the selected tracks from the playlist">Remove</Trans></button>}</header>
    {addingToLibrary > 0 && <div className="shadow-progress" role="status"><span><Trans>Adding <Plural value={addingToLibrary} one="# song" other="# songs" /> to your library…</Trans></span><progress aria-label={t`Adding songs to library`} /></div>}
    {playlist.itemsAvailable && shadowBusy && <ShadowProgress progress={shadowProgress} />}
    {playlist.itemsAvailable && shadowError && <p className="shadow-error" role="alert"><Trans>Shadow failed. {shadowError}</Trans></p>}
    {playlist.shadow && <div className="shadow-status"><span title={shadowHint}>◐ <Trans>Shadow · read-only</Trans> · <Trans>Updated {updated}</Trans>{refreshError ? <> · <Trans>Refresh failed: {refreshError} Cached tracks kept.</Trans></> : ''}</span><button disabled={shadowBusy} onClick={() => void shadowAction()}>{shadowBusy ? <Trans>Refreshing…</Trans> : <Trans comment="Button: update Retune’s copy of the playlist">Refresh shadow</Trans>}</button><button onClick={() => onOpen('app')}><Trans>Open in Spotify</Trans></button></div>}
    {!playlist.itemsAvailable ? <div className="playlist-unavailable"><strong><Trans>Tracks unavailable in Retune</Trans></strong><span><Trans>Shadow this playlist to cache and play its tracks in Retune. The original stays read-only.</Trans></span>{shadowBusy && <ShadowProgress progress={shadowProgress} />}{shadowError && <p className="shadow-error" role="alert"><Trans>Shadow failed. {shadowError}</Trans></p>}<div className="playlist-open-actions"><button disabled={shadowBusy} onClick={() => void shadowAction()}>{shadowBusy ? <Trans>Shadowing…</Trans> : <Trans comment="Button: keep a copy of this playlist in Retune">Shadow playlist</Trans>}</button><button onClick={() => onOpen('app')}><Trans>Open in Spotify app</Trans></button><button onClick={() => onOpen('web')}><Trans>Open on Spotify Web</Trans></button></div></div> : <>
    <div ref={scroll} onScroll={readViewport} className="playlist-track-scroll" aria-label={t`${name} tracks`} onClick={(event) => {
      if (event.target !== event.currentTarget && !(event.target as Element).matches('.playlist-end-drop, .playlist-track-window')) return
      setSelected(new Set())
      setSelectionAnchor(undefined)
    }}>
      <div className="playlist-track-table"><div className="playlist-track-header track-header" style={{ gridTemplateColumns: columns }} onContextMenu={(event) => { event.preventDefault(); setMenu({ x: event.clientX, y: event.clientY }) }}>
        <button type="button" aria-label={t`Restore Spotify playlist order`} title={t`Spotify order · click to restore`} className={sortColumn === null ? 'active' : ''} onClick={() => sortRows(null, false)}>#</button>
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
          const wanted = wantedSort.current
          sortRows(column, wanted.column === column && !wanted.desc)
        }}><span className="track-header-label" title={headings[column]}>{headings[column]}{sortColumn === column ? sortDesc ? ' ▼' : ' ▲' : ''}</span><span className="column-resize-handle" draggable={false} onPointerDown={(event) => beginResize(event, column)} onPointerMove={moveResize} onPointerUp={endResize} onPointerCancel={cancelResize} onClick={(event) => {
          event.preventDefault()
          event.stopPropagation()
        }} onDragStart={(event) => {
          event.preventDefault()
          event.stopPropagation()
        }} /></button>)}
      </div>
      <div className="playlist-track-window" role="list" aria-label={t`Playlist tracks`} aria-busy={previewing} inert={previewing} style={{ height: rowCount * rowHeight }}>{rowIndices.map(rowIndex => {
        const { track, upstreamIndex } = rows[rowIndex]
        return <div
        key={`${track.uri}-${upstreamIndex}`}
        role="listitem"
        aria-posinset={rowIndex + 1}
        aria-setsize={rowCount}
        data-upstream-index={upstreamIndex}
        aria-label={label.row.track(track.name, track.artist)}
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
          if (!event.altKey && !event.ctrlKey && !event.metaKey && event.key.length === 1) {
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
        onPointerDown={(event) => {
          if (event.button !== 0 || (event.target as Element).closest('button, input, select, textarea, a')) return
          beginPlaylistDrag(event, () => playlistSubjectOf(selectedIndices(upstreamIndex).map((index) => tracks[index])), canReorder)
          if (!canReorder || mutating) return
          setFocusedUpstreamIndex(upstreamIndex)
          suppressTrackClick.current = false
          trackDrag.current = { indices: selected.has(upstreamIndex) ? [...selected] : [upstreamIndex], pointerId: event.pointerId, startY: event.clientY, moved: false }
          event.currentTarget.setPointerCapture(event.pointerId)
        }}
        onPointerMove={canReorder && !mutating ? (event) => {
          const drag = trackDrag.current
          if (!drag || drag.pointerId !== event.pointerId || (!drag.moved && Math.abs(event.clientY - drag.startY) < 4)) return
          drag.moved = true
          event.preventDefault()
          const bounds = event.currentTarget.parentElement!.getBoundingClientRect()
          // Left of the list is the sidebar, where the drag adds to a playlist instead.
          if (event.clientX < bounds.left || !contiguousRange(drag.indices)) {
            dragInsertBefore.current = undefined
            setInsertBefore(undefined)
            return
          }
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
          if (moved && !range && event.clientX >= event.currentTarget.parentElement!.getBoundingClientRect().left) onError(tNow`Select a contiguous block of tracks to reorder.`)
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
      ><span className="track-number">{upstreamIndex + 1}</span>{visibleColumns.map((column) => <TrackCell key={column} track={track} column={column} label={label} playing={isCurrentTrack(playing, track) ? playing?.isPlaying ? 'playing' : 'paused' : false} selected={selected.has(upstreamIndex)} onRate={track.id === null ? undefined : onRate.bind(null, track.id)} />)}</div>
      })}</div></div>
      {canReorder && <div className={`playlist-end-drop ${insertBefore === tracks.length ? 'insert-before' : ''}`} />}
    </div>
    {menu && (menu.upstreamIndex === undefined
      ? <CheckboxMenu x={menu.x} y={menu.y} onClose={() => setMenu(undefined)} items={customizableColumns.map((column) => ({ key: column, label: headings[column], checked: !hiddenColumns.includes(column), disabled: column === 'name', onChange: (checked) => onHiddenColumns(checked ? hiddenColumns.filter((hidden) => hidden !== column) : [...hiddenColumns, column]) }))} />
      : <ContextMenu x={menu.x} y={menu.y} onClose={() => setMenu(undefined)}>
        <button onClick={() => { setSelected(new Set(tracks.map((_, index) => index))); setSelectionAnchor(tracks.length ? 0 : undefined); setMenu(undefined) }}><Trans>Select All</Trans></button>
        <button disabled={mutating || !selectedIndices(menu.upstreamIndex).some((index) => tracks[index].id === null)} onClick={() => void addToLibrary(menu.upstreamIndex)}><Trans>Add to Library</Trans></button>
        <button onClick={() => addToAnotherPlaylist(menu.upstreamIndex)}><Trans>Add to Playlist…</Trans></button>
        <button onClick={() => getInfo(menu.upstreamIndex)}><Trans>Get Info</Trans></button>
        {playlist.owned && <button disabled={!canChangePlaylist || mutating} onClick={() => { setMenu(undefined); void remove(menu.upstreamIndex) }}><Trans>Remove from Playlist…</Trans></button>}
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
  const { t } = useLingui()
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
      .catch(() => active && reportError(tNow`Couldn’t load your playlists. Existing playlists are unchanged. Try again.`))
    return () => { active = false }
  }, [revision, subject])
  const add = async (id: string) => {
    if (!beginPendingEntity(pending.current, id)) return
    setBusy(pendingEntities(pending.current))
    try { await onAdd(id, subject) }
    catch { onError(tNow`Couldn’t confirm adding this selection to the playlist. Refresh Spotify and try again.`) }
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
      onError(tNow`Couldn’t confirm creating the playlist or adding this selection. Refresh Spotify and try again.`)
    } finally {
      pending.current.delete('new')
      setBusy(pendingEntities(pending.current))
    }
  }
  return <ModalDialog className="playlist-popover" labelledBy="add-to-playlist-title" onCancel={onClose} closeOnBackdrop>
      <header><h2 id="add-to-playlist-title"><Trans>Add to Playlist</Trans></h2><span>{subject.label}</span></header>
      {local && <p className="playlist-local-hint">{localPlaylistHint()}</p>}
      <div className="playlist-popover-list">{playlists.map((playlist) => <button type="button" key={playlist.id} disabled={local || !playlist.owned || busy.has(playlist.id)} onClick={() => void add(playlist.id)}>
        <span>{playlist.contains ? '✓' : ''}</span><span>{playlist.owned ? '' : '🌐'}</span><strong>{playlist.name}</strong>{busy.has(playlist.id) ? <small><Trans>Adding…</Trans></small> : !playlist.owned && <small>{playlist.owner}</small>}
      </button>)}</div>
      <footer>{creating
        ? <input autoFocus aria-label={t`Playlist name`} disabled={busy.has('new')} value={name} onChange={(event) => setName(event.target.value)} onKeyDown={(event) => {
          if (event.key === 'Enter') void create()
        }} />
        : <button type="button" className="new-playlist-button" disabled={local} onClick={() => setCreating(true)}>+ <Trans>New Playlist</Trans></button>}
        <button type="button" className="done-button" onClick={onClose}><Trans>Done</Trans></button></footer>
  </ModalDialog>
}

function localImportText(status: NonNullable<State['importStatus']>) {
  if (status === 'importing') return tNow`Importing local files…`
  const { added, duplicates } = status
  const failed = formatNumber(status.failureCount)
  return tNow`Imported ${plural(added, { one: '# track', other: '# tracks' })} (${plural(duplicates, { one: '# duplicate skipped', other: '# duplicates skipped' })}, ${failed} failed)`
}

const syncedTracks = (count: number) => plural(count, { one: '# track synced', other: '# tracks synced' })

type TotalsUnit = SourceLabels['item'] | 'track'

function libraryTotals(unit: TotalsUnit, count: number, totalSecs: number) {
  const time = `${Math.floor(totalSecs / 3600)}:${String(Math.floor((totalSecs % 3600) / 60)).padStart(2, '0')}`
  switch (unit) {
    case 'song': return tNow`${plural(count, { one: '# song', other: '# songs' })}, ${time} hours`
    case 'episode': return tNow`${plural(count, { one: '# episode', other: '# episodes' })}, ${time} hours`
    case 'chapter': return tNow`${plural(count, { one: '# chapter', other: '# chapters' })}, ${time} hours`
    case 'track': return tNow`${plural(count, { one: '# track', other: '# tracks' })}, ${time} hours`
  }
}

// The labels use whole minutes. Elapsed minutes roll over at the boundary,
// remaining minutes one second after it (the display rounds down).
function useSyncStatusTime({ connected, running, lastFullSync, nextSync, cooldown }: SpotifySyncStatus) {
  const [now, setNow] = useState(() => Math.floor(Date.now() / 1000))
  const last = !running && connected ? lastFullSync : null
  const pausedUntil = running || !connected ? null : cooldown?.deadline ?? null
  const next = running || !connected ? null : pausedUntil ?? nextSync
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
        remaining >= 60 ? remaining % 60 + 1 : pausedUntil && remaining > 0 ? remaining : Infinity)
      if (Number.isFinite(delay)) timer = window.setTimeout(refresh, (seconds + delay) * 1000 - ms)
    }
    const unsubscribe = subscribeDocumentVisibility(refresh)
    refresh()
    return () => { unsubscribe(); window.clearTimeout(timer) }
  }, [last, next, pausedUntil])
  return now
}

export function StatusBar({ view, counts = view?.counts, unit, browsePending, syncPhase, syncProgress, importStatus, spotifySyncStatus, lastfmImport, onSpotifySync, onLastfmImport, empty }: { view: Pick<BrowseView, 'counts'> | null; counts?: Pick<BrowseView['counts'], 'tracks' | 'totalSecs'> | null; unit: TotalsUnit; browsePending?: boolean; syncPhase?: string; syncProgress?: { tracks: number; fraction: number }; importStatus?: State['importStatus']; spotifySyncStatus: SpotifySyncStatus; lastfmImport: LastFmImportState; onSpotifySync: () => void; onLastfmImport: () => void; empty: boolean }) {
  const { t } = useLingui()
  const sourceWork = lastfmImport.phase === 'downloading' || lastfmImport.phase === 'aggregating'
  const lastfmLoading = lastfmImport.syncProblem?.code === 'lastfm-loading'
  const now = useSyncStatusTime(spotifySyncStatus)
  const cooldown = spotifySyncStatus.cooldown?.deadline ?? 0
  const pausedUntil = cooldown > now ? cooldown : null

  const librarySummary = importStatus ? localImportText(importStatus)
    : browsePending ? t`Filtering library…`
      : empty ? t`No library — set up to begin`
        : counts === null ? t`Track totals unavailable`
          : libraryTotals(unit, counts?.tracks ?? 0, counts?.totalSecs ?? 0)
  const { lastFullSync, nextSync } = spotifySyncStatus
  const sinceSync = lastFullSync && formatDuration(now - lastFullSync)
  const untilSync = nextSync && formatDuration(nextSync - now)
  const pause = pausedUntil && formatDuration(pausedUntil - now)
  const pauseEnd = pausedUntil && formatMoment(pausedUntil)
  const spotifySegment = spotifySyncStatus.running
    ? <span className="sync-status status-spotify"><span>⟳ {syncPhase ?? t`Syncing from Spotify…`}</span>{syncProgress && <><progress className="sync-meter" max={1} value={syncProgress.fraction} /><span>{syncedTracks(syncProgress.tracks)}</span></>}</span>
    : spotifySyncStatus.connected
      ? <span className="status-spotify"><span className="status-facts">{sinceSync ? t`Last sync: ${sinceSync}` : t`Last sync: never`} · {pausedUntil
        ? <span title={t`Spotify is limiting requests until ${pauseEnd}`}>{t`Sync available in ${pause}`}</span>
        : untilSync ? t`Next sync: ${untilSync}` : t`Next sync: not scheduled`}</span><span> · </span><button type="button" className="status-sync-link" disabled={pausedUntil !== null} onClick={onSpotifySync}><Trans>Sync now</Trans></button></span>
      : <span className="status-spotify"><Trans>Spotify disconnected</Trans></span>
  const plays = lastfmImport.matchedScrobbles ?? 0
  const lastfmSegment = sourceWork
    ? <span className="status-lastfm">{importStatusText(lastfmImport.phase, lastfmImport.username)} · {importDownloadProgressLabel(lastfmImport.processedScrobbles, lastfmImport.totalScrobbles, importDownloadPercent(lastfmImport.downloadedPages, lastfmImport.totalPages))}</span>
    : lastfmImport.syncing ? <span className="status-lastfm">⟳ <Trans>Syncing Last.fm plays…</Trans></span>
      : lastfmLoading ? <span className="status-lastfm">⟳ <Trans>Loading Last.fm…</Trans></span>
      : <span className="status-lastfm">{lastfmImport.syncProblem ? '⚠' : '♪'} <Trans><Plural value={plays} one="# play" other="# plays" /> <button type="button" className="status-import-link" onClick={onLastfmImport}>matched</button> from Last.fm</Trans></span>
  return <footer className="status-bar">{spotifySegment}<span className="status-library" role={browsePending ? 'status' : undefined}>{librarySummary}</span>{lastfmSegment}</footer>
}

export default App
