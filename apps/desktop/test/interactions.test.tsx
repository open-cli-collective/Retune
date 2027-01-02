// @vitest-environment jsdom

import { act, createRef, Profiler, StrictMode, useState } from 'react'
import { i18n } from '@lingui/core'
import { I18nProvider } from '@lingui/react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { AlbumPageView, AudioCacheUsage, BrowseView, DecisionTrack, LastFmImportState, LastFmState, LibrarySources, PlayerState, PlaybackOrigin, Settings, SpotifyNavEntry, SpotifyResults, SpotifySyncStatus, Track, TrackInfo, TrackMergePreview, TrackSort } from '../src/types.ts'
import { ignoreInputMethodKeys } from '../src/inputMethod.ts'
import { showLanguage } from '../src/language.ts'
import { useTrackWindow } from '../src/useTrackWindow.ts'
import type { MainEvent } from '../src/ipc.ts'

const invokeMock = vi.hoisted(() => vi.fn<(command: string, args?: Record<string, unknown>) => Promise<unknown>>(async () => null))
// Existing fixtures describe rows. Supply the corresponding page projection
// at the mocked transport boundary, including when a test edits its rows.
function withFixtureDraft(value: unknown) {
  if (!value || typeof value !== 'object' || !('rows' in value) || !('options' in value) || 'draft' in value) return value
  const page = value as Omit<import('../src/lastfmGateway.ts').PageView, 'draft' | 'controls'> & { options: { importContent: boolean; includeHistoricalPlayCounts: boolean; wholeAlbum: boolean; genre: string | null; rating: number | null; selectedTrackIds: string[] }; suggestedGenre?: string }
  const draft: import('../src/lastfmGateway.ts').ReviewDraft = { mapped: [], missing: [], albumRow: null, toggle: null }
  page.rows.forEach(({ source, matchResult: match, decision }, index) => {
    if (match?.selectedUri?.startsWith('spotify:album:')) draft.albumRow ??= index
    if (page.archived || !['pending', 'skipped'].includes(decision.status)) return
    draft.toggle = decision.status === 'pending' ? 'skip-album' : draft.toggle ?? 'restore'
    const uri = match?.trackMatches[source.stableId] ?? match?.selectedUri
    if (uri && match?.candidates.some(candidate => candidate.trackUris.includes(uri))) draft.mapped.push(index)
    else draft.missing.push(index)
  })
  const { importContent, includeHistoricalPlayCounts, wholeAlbum, genre, rating } = page.options
  const scope = JSON.stringify([page.batchId, page.rows.map(row => row.source.stableId).sort()])
  const controls = { scope, importContent, includeHistoricalPlayCounts, wholeAlbum: wholeAlbum && draft.albumRow !== null, genre: genre ?? page.suggestedGenre ?? '', rating }
  return { ...page, draft, controls }
}

const closeWindowMock = vi.hoisted(() => vi.fn(async () => {}))
const nativeEventHandlers = vi.hoisted(() => new Map<string, Set<(payload: unknown) => void>>())
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => {
    const response = invokeMock(command, args)
    if (command === 'lastfm_import_apply') return response.then(value => value && typeof value === 'object' && 'step' in value ? value : { step: typeof value === 'string' ? value : 'advance', prepared: null })
    return command.startsWith('lastfm_import_') ? response.then(withFixtureDraft) : response
  },
  Channel: class { onmessage: (event: unknown) => void; constructor(onmessage: (event: unknown) => void) { this.onmessage = onmessage } },
}))
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    const listener = (payload: unknown) => handler({ payload })
    const listeners = nativeEventHandlers.get(name) ?? new Set()
    listeners.add(listener)
    nativeEventHandlers.set(name, listeners)
    return () => {
      listeners.delete(listener)
      if (!listeners.size) nativeEventHandlers.delete(name)
    }
  }),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ onDragDropEvent: vi.fn(async () => () => {}), setTitle: vi.fn(async () => {}), close: closeWindowMock }) }))

import { createPlaybackProgress } from '../src/playbackProgress.ts'
import App, { StatusBar, TransportBar } from '../src/App.tsx'
import { defaultSettings } from '../src/appState.ts'
import { LastFmSync } from '../src/LastFmSync.tsx'
import LastFmImporter, { ImportQueueFilter } from '../src/LastFmImporter.tsx'
import { GetInfo, MultipleItemInformation, Preferences } from '../src/dialogViews.tsx'
import PreferencesWindow from '../src/PreferencesWindow.tsx'
import * as reviewState from '../src/lastfmImportState.ts'
import { filterImportQueue, type ImportQueueItem } from '../src/lastfmImportState.ts'
import { TrackList } from '../src/libraryViews.tsx'
import { SpotifySearch } from '../src/spotifyViews.tsx'
import { routeGlobalShortcut } from '../src/ui.ts'
import { labels } from '../src/labels.ts'
import { ContextMenu } from '../src/viewShared.tsx'
import { RemovedTracksManager, RemoveTrackDialog, TrackMergeDialog } from '../src/trackDecisionDialogs.tsx'

;(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true

let root: Root | undefined
let container: HTMLDivElement | undefined

const deferred = <T,>() => {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((done) => { resolve = done })
  return { promise, resolve }
}

const sources = (overrides: Partial<LibrarySources> = {}): LibrarySources => ({ savedTrack: false, savedAlbums: [], wholeAlbum: false, membershipKnown: true, retained: false, localFile: false, ...overrides })
const info = (track: Track, overrides: Partial<TrackInfo> = {}): TrackInfo => ({ ...track, source: 'music', localPath: null, origCat: null, inheritedRating: null, sources: sources(), mergedSources: [], latestMergeAt: null, ...overrides })

beforeEach(() => {
  closeWindowMock.mockClear()
  nativeEventHandlers.clear()
  Object.defineProperty(window, 'matchMedia', { configurable: true, value: () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }) })
  Object.defineProperty(globalThis, 'ResizeObserver', { configurable: true, value: class { observe() {} unobserve() {} disconnect() {} } })
  HTMLElement.prototype.scrollIntoView = vi.fn()
})

async function emitNativeEvent(name: string, payload: unknown) {
  await act(async () => {
    for (const handler of nativeEventHandlers.get(name) ?? []) handler(payload)
  })
}

const show = (element: React.ReactNode) => root?.render(<I18nProvider i18n={i18n}>{element}</I18nProvider>)

async function render(element: React.ReactNode) {
  container = document.createElement('div')
  document.body.append(container)
  root = createRoot(container)
  await act(async () => show(element))
  return container
}

ignoreInputMethodKeys()
function key(target: Element, value: string, options: KeyboardEventInit = {}) {
  const event = new KeyboardEvent('keydown', { key: value, bubbles: true, cancelable: true, ...options })
  target.dispatchEvent(event)
  return event
}

async function typeInput(input: HTMLInputElement, value: string) {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(input, value)
  input.setSelectionRange(value.length, value.length)
  await act(async () => input.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText', data: value.at(-1) })))
}

async function typeTextArea(textarea: HTMLTextAreaElement, value: string) {
  Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!.call(textarea, value)
  textarea.setSelectionRange(value.length, value.length)
  await act(async () => textarea.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText', data: value.at(-1) })))
}

async function waitFor(assertion: () => void) {
  let error: unknown
  for (let attempt = 0; attempt < 20; attempt += 1) {
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 0)) })
    try { assertion(); return } catch (reason) { error = reason }
  }
  throw error
}

afterEach(async () => {
  await act(async () => root?.unmount())
  container?.remove()
  root = undefined
  container = undefined
  invokeMock.mockClear()
  vi.useRealTimers()
})

const cacheUsage = (gb: number, otherGb = 0): AudioCacheUsage => ({ bytes: gb * 1024 ** 3, otherQualityBytes: otherGb * 1024 ** 3 })

const idleLastFmImport = (overrides: Partial<LastFmImportState> = {}): LastFmImportState => ({
  phase: null,
  username: null,
  spotifyAccountId: null,
  historyTo: null,
  downloadedThrough: null,
  nextPage: 1,
  totalPages: null,
  downloadedPages: 0,
  totalScrobbles: 0,
  includedScrobbles: 0,
  processedScrobbles: 0,
  matchedScrobbles: 0,
  defaults: { importContent: true, includeHistoricalPlayCounts: true, wholeAlbum: false },
  remaining: 0,
  retryableError: null,
  searchTerms: false,
  syncing: false,
  lastSyncedAt: null,
  pendingReview: 0, pendingSpotifySaves: 0,
  syncProblem: null,
  applyingAll: false,
  spotifyLimit: null,
  ...overrides,
})

const spotifyStatus = (overrides: Partial<SpotifySyncStatus> = {}): SpotifySyncStatus => ({
  connected: true,
  running: false,
  lastFullSync: 1_700_000_000,
  nextSync: 1_700_003_600,
  cooldown: null,
  ...overrides,
})

describe('Spotify and Last.fm status bar', () => {
  it('wakes only at elapsed and remaining minute boundaries and catches up after hiding', async () => {
    vi.useFakeTimers()
    const start = 1_700_000_000
    vi.setSystemTime(start * 1000)
    const view = await render(<StatusBar view={null} unit="song" empty={false}
      spotifySyncStatus={spotifyStatus({ lastFullSync: start - 110, nextSync: start + 120 })}
      lastfmImport={idleLastFmImport()} onSpotifySync={vi.fn()} onLastfmImport={vi.fn()} />)
    expect(view.textContent).toContain('Last sync: 1m · Next sync: 2m')
    await act(async () => { vi.advanceTimersToNextTimer() })
    expect(Date.now()).toBe((start + 1) * 1000)
    expect(view.textContent).toContain('Next sync: 1m')
    await act(async () => { vi.advanceTimersToNextTimer() })
    expect(Date.now()).toBe((start + 10) * 1000)
    expect(view.textContent).toContain('Last sync: 2m')
    const visibility = vi.spyOn(document, 'visibilityState', 'get')
    try {
      visibility.mockReturnValue('hidden')
      await act(async () => { document.dispatchEvent(new Event('visibilitychange')) })
      expect(vi.getTimerCount()).toBe(0)
      await act(async () => { vi.advanceTimersByTime(120_000) })
      visibility.mockReturnValue('visible')
      await act(async () => { document.dispatchEvent(new Event('visibilitychange')) })
      expect(view.textContent).toContain('Last sync: 4m · Next sync: <1m')
    } finally { visibility.mockRestore() }
  })

  it('shows loading while Last.fm state hydrates', async () => {
    const view = await render(<StatusBar
      view={null}
      unit="song"
      spotifySyncStatus={spotifyStatus()}
      lastfmImport={idleLastFmImport({ syncProblem: { code: 'lastfm-loading', message: 'Retune is still loading Last.fm import state.' } })}
      onSpotifySync={() => {}}
      onLastfmImport={() => {}}
      empty={false}
    />)

    expect(view.querySelector('.status-lastfm')?.textContent).toBe('⟳ Loading Last.fm…')
    expect(view.querySelector('.status-import-link')).toBeNull()
  })

  it('lays out Spotify, visible library, and cumulative Last.fm status', async () => {
    const onSpotifySync = vi.fn()
    const onLastfmImport = vi.fn()
    const lastfm = { ...idleLastFmImport(), matchedScrobbles: 24_905 }
    const view = await render(<StatusBar
      view={null}
      unit="song"
      spotifySyncStatus={spotifyStatus()}
      lastfmImport={lastfm}
      onSpotifySync={onSpotifySync}
      onLastfmImport={onLastfmImport}
      empty={false}
    />)

    expect(view.textContent).toContain('Last sync:')
    expect(view.textContent).toContain('· Next sync:')
    expect(view.textContent).toContain('♪ 24,905 plays matched from Last.fm')
    expect(view.querySelector('.status-library')?.textContent).toBe('0 songs, 0:00 hours')
    expect(view.querySelector('.status-spotify')?.tagName).toBe('SPAN')
    expect(view.querySelector('.status-sync-link')?.textContent).toBe('Sync now')
    expect(view.querySelector('.status-import-link')?.textContent).toBe('matched')

    await act(async () => view.querySelector<HTMLButtonElement>('.status-sync-link')?.click())
    await act(async () => view.querySelector<HTMLButtonElement>('.status-import-link')?.click())
    expect(onSpotifySync).toHaveBeenCalledTimes(1)
    expect(onLastfmImport).toHaveBeenCalledTimes(1)
  })

  it('pauses Sync now beside the sync details until Spotify accepts requests again', async () => {
    const start = 1_700_000_000
    vi.useFakeTimers()
    vi.setSystemTime(start * 1000)
    const onSpotifySync = vi.fn()
    const cooldownStatus = spotifyStatus({
      lastFullSync: start - 7_200,
      nextSync: start + 90,
      cooldown: { kind: 'quota', deadline: start + 90 },
    })
    const cooldownView = await render(<StatusBar
      view={null}
      unit="track"
      spotifySyncStatus={cooldownStatus}
      lastfmImport={idleLastFmImport()}
      onSpotifySync={onSpotifySync}
      onLastfmImport={() => {}}
      empty={false}
    />)
    const syncNow = () => cooldownView.querySelector<HTMLButtonElement>('.status-sync-link')
    expect(cooldownView.querySelector('.status-spotify')?.textContent).toBe('Last sync: 2h · Sync available in 1m · Sync now')
    expect(cooldownView.querySelector('[role="alert"]')).toBeNull()
    expect(syncNow()?.disabled).toBe(true)
    await act(async () => syncNow()?.click())
    expect(onSpotifySync).not.toHaveBeenCalled()

    await act(async () => { vi.advanceTimersByTime(89_000) })
    expect(syncNow()?.disabled).toBe(true)
    await act(async () => { vi.advanceTimersByTime(1_000) })
    expect(cooldownView.textContent).not.toContain('Sync available')
    expect(syncNow()?.disabled).toBe(false)

    await act(async () => show(<StatusBar
      view={null}
      unit="track"
      syncPhase="Syncing saved albums…"
      syncProgress={{ tracks: 42, fraction: 0.5 }}
      spotifySyncStatus={spotifyStatus({ running: true, cooldown: cooldownStatus.cooldown })}
      lastfmImport={idleLastFmImport()}
      onSpotifySync={onSpotifySync}
      onLastfmImport={() => {}}
      empty={false}
    />))
    expect(cooldownView.textContent).toContain('Syncing saved albums')
    expect(cooldownView.textContent).toContain('42 tracks synced')
    expect(cooldownView.querySelector('.status-sync-link')).toBeNull()
    expect(onSpotifySync).not.toHaveBeenCalled()
  })
})

describe('mounted native interaction boundaries', () => {
  it.each([true, false])('plays an importer match through the main player (connected: %s)', async (initiallyConnected) => {
    const fixtures = importerFixtures()
    const page = fixtures.pages.get(1)!
    const candidate = page.rows[0].matchResult.candidates[0]
    candidate.trackUris = ['spotify:track:matched']
    candidate.trackNames = ['Matched Recording']
    page.rows[0].matchResult.trackMatches['source-1'] = candidate.trackUris[0]
    const mainTrack = { ...track(55, 'Main Window Recording'), uri: 'spotify:track:main' }
    const second = structuredClone(page.rows[0])
    second.source.stableId = 'source-second'
    second.source.track = 'Other Match'
    second.matchResult.trackMatches = { 'source-second': 'spotify:track:other' }
    second.matchResult.candidates[0].trackUris = ['spotify:track:other']
    second.matchResult.candidates[0].trackNames = ['Other Recording']
    page.rows.push(second)
    let playback: PlayerState = { trackId: null, uri: null, elapsed: 0, isPlaying: false, external: false, name: null, artist: null, album: null, durationSecs: 180, shuffle: false }
    const publishPlayback = () => {
      channel.onmessage({ type: 'playerState', payload: playback })
      for (const handler of nativeEventHandlers.get('lastfm-import-playback') ?? []) handler({ uri: playback.uri, isPlaying: playback.isPlaying })
    }
    let connected = initiallyConnected
    let channel: { onmessage: (event: MainEvent) => void }
    let rejectRequest = false
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'browse') return { facets: { genres: [], artists: [], albums: [] }, tracks: [mainTrack], albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false, counts: { tracks: 1, totalSecs: 180, perSource: { music: 1, podcasts: 0, audiobooks: 0 } } }
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: true, connected: true, username: 'listener', pending: false, reconnectRequired: false, problem: null }
      if (command === 'playlists_list' || command === 'genre_values') return []
      if (command === 'lastfm_import_playback') return { uri: playback.uri, isPlaying: playback.isPlaying }
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [fixtures.queue[0]], total: 1, nextCursor: null }
      if (command === 'lastfm_import_page') return page
      if (command === 'get_appearance') return { theme: 'light' }
      if (command === 'subscribe_main_events') { channel = args?.channel as typeof channel; return 1 }
      if (command === 'lastfm_import_play_track') {
        if (rejectRequest) throw new Error('Playback request failed')
        channel.onmessage({ type: 'spotifyPlayRequested', payload: args?.track as Extract<MainEvent, { type: 'spotifyPlayRequested' }>['payload'] })
      }
      if (command === 'play_tracks') {
        if (!connected) return 'connect'
        const resource = (args!.resources as Array<{ id: number; uri: string }>)[0]
        const name = resource.uri === mainTrack.uri ? mainTrack.name : resource.uri === 'spotify:track:matched' ? 'Matched Recording' : 'Other Recording'
        playback = { ...playback, trackId: resource.id, uri: resource.uri, name, artist: 'Artist', album: 'Selected Release', elapsed: 0, isPlaying: true }
        publishPlayback()
        return 'started'
      }
      if (command === 'player_toggle') { playback = { ...playback, isPlaying: !playback.isPlaying }; publishPlayback() }
      return null
    })
    const view = await render(<><App /><LastFmImporter /></>)
    const importer = view.querySelector<HTMLElement>('.lastfm-importer')!
    await waitFor(() => expect(importer.querySelector('.import-play-button')).not.toBeNull())
    expect(importer.querySelector('.import-footer-counts')?.textContent).toBe('0 plays imported / 3 plays remaining · 0 batches imported / 1 batch remains')
    const play = importer.querySelector<HTMLButtonElement>('button[aria-label="Play Matched Recording on Spotify"]')!
    play.focus()
    await act(async () => {
      expect(key(play, ' ').defaultPrevented).toBe(false)
      expect(key(play, 'Enter').defaultPrevented).toBe(false)
      play.click()
    })
    expect(invokeMock).toHaveBeenCalledWith('lastfm_import_play_track', { track: { uri: 'spotify:track:matched', name: 'Matched Recording', artist: 'Artist', album: 'Selected Release', durationSecs: 180 } })
    if (!initiallyConnected) {
      await waitFor(() => expect(invokeMock.mock.calls.some(([command]) => command === 'connect_spotify')).toBe(true))
      expect(invokeMock).toHaveBeenCalledWith('play_tracks', expect.objectContaining({ disconnectedTarget: 'spotify:track:matched' }))
      connected = true
      await emitNativeEvent('connection-changed', null)
      playback = { ...playback, trackId: 1, uri: 'spotify:track:matched', name: 'Matched Recording', artist: 'Artist', album: 'Selected Release', isPlaying: true }
      await act(async () => publishPlayback())
    }
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('play_tracks', expect.objectContaining({ resources: [{ id: expect.any(Number), uri: 'spotify:track:matched' }], startIndex: 0 })))
    expect(view.querySelector('.lcd .marquee')?.textContent).toBe('Matched Recording')
    const position = view.querySelector<HTMLInputElement>('.lcd input[aria-label="Playback position"]')!
    expect(position.disabled).toBe(false)
    expect(position.max).toBe('180')
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(position, '60')
    await act(async () => position.dispatchEvent(new InputEvent('input', { bubbles: true })))
    expect(invokeMock).toHaveBeenCalledWith('player_seek', { seconds: 60 })
    expect(importer.querySelectorAll('.import-track-row.selected')).toHaveLength(0)
    expect(invokeMock.mock.calls.some(([command]) => ['lastfm_import_apply', 'lastfm_import_review', 'lastfm_import_select_match'].includes(command))).toBe(false)
    expect(play.textContent).toBe('⏸Pause')
    await act(async () => play.click())
    expect(play.textContent).toBe('▶Play')
    expect(view.querySelector('.transport-buttons .play-button')?.getAttribute('aria-label')).toBe('Play')
    await act(async () => play.click())
    expect(play.textContent).toBe('⏸Pause')
    expect(invokeMock.mock.calls.filter(([command]) => command === 'play_tracks')).toHaveLength(1)
    await act(async () => view.querySelector<HTMLButtonElement>('.transport-buttons .play-button')!.click())
    expect(play.textContent).toBe('▶Play')
    const other = importer.querySelector<HTMLButtonElement>('button[aria-label="Play Other Recording on Spotify"]')!
    // The hidden main window still routes importer toggles to the latest native session.
    const visibility = vi.spyOn(document, 'visibilityState', 'get')
    try {
      visibility.mockReturnValue('hidden')
      await act(async () => document.dispatchEvent(new Event('visibilitychange')))
      await act(async () => other.click())
      expect(other.textContent).toBe('⏸Pause')
      expect(play.textContent).toBe('▶Play')
      expect(playback.uri).toBe('spotify:track:other')
      await act(async () => other.click())
      expect(playback.isPlaying).toBe(false)
      expect(invokeMock.mock.calls.filter(([command]) => command === 'play_tracks')).toHaveLength(2)
      expect(view.querySelector('.lcd .marquee')?.textContent).toBe('Matched Recording')
      visibility.mockReturnValue('visible')
      await act(async () => document.dispatchEvent(new Event('visibilitychange')))
      expect(view.querySelector('.lcd .marquee')?.textContent).toBe('Other Recording')
      expect(view.querySelector('.transport-buttons .play-button')?.getAttribute('aria-label')).toBe('Play')
    } finally {
      visibility.mockRestore()
    }
    await act(async () => view.querySelector('[data-track-id="55"]')!.dispatchEvent(new MouseEvent('dblclick', { bubbles: true })))
    expect(playback.uri).toBe('spotify:track:main')
    expect(other.textContent).toBe('▶Play')
    expect(play.textContent).toBe('▶Play')
    await act(async () => play.click())
    expect(playback.uri).toBe('spotify:track:matched')
    expect(play.textContent).toBe('⏸Pause')
    expect(other.textContent).toBe('▶Play')
    if (process.env.RETUNE_PLAY_PREVIEW && initiallyConnected) {
      const { writeFileSync, readFileSync } = await import('node:fs')
      writeFileSync(process.env.RETUNE_PLAY_PREVIEW, '<!doctype html><html data-theme="light"><meta charset="utf-8"><style>' + ['src/index.css', 'src/App.css', 'src/lastfmImporter.css'].map((path) => readFileSync(path, 'utf8')).join('\n') + '</style><body>' + importer.outerHTML + '</body></html>')
    }
    rejectRequest = true
    await act(async () => play.click())
    expect(importer.querySelector('[role="alert"]')?.textContent).toContain('Your import queue is unchanged')
  })

  it('shows unfiltered play and completed-batch totals in the footer and refreshes them', async () => {
    const fixtures = importerFixtures()
    const base = fixtures.queue[0]
    let queue: ImportQueueItem[] = [
      { ...base, importedPlayCount: 300, remainingPlayCount: 50, playCount: 350 },
      { ...fixtures.queue[1], status: 'skipped', remainingPlayCount: 20, playCount: 20 },
      { ...base, page: 3, status: 'done', remaining: false, importedPlayCount: 1200, remainingPlayCount: 0, playCount: 1200 },
      { ...base, page: 4, status: 'done', remaining: false, importedPlayCount: 15, remainingPlayCount: 0, playCount: 15 },
      { ...base, page: 5, status: 'ignored-album', remaining: false, remainingPlayCount: 0 },
      { ...base, page: 6, status: 'ignored-album', remaining: false, remainingPlayCount: 0 },
      { ...base, page: 7, status: 'failed', remainingPlayCount: 10, playCount: 10 },
      // An acknowledged apply is hidden before its durable completion arrives.
      { ...base, page: 8, status: 'done', remaining: false },
    ]
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: queue, total: queue.length, nextCursor: null }
      if (command === 'lastfm_import_page') return fixtures.pages.get(Number(args?.batchId))
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    const totals = () => view.querySelector('.import-footer-counts')?.textContent
    const progress = () => view.querySelector<HTMLProgressElement>('progress[aria-label="Imported play progress"]')
    const expected = '1,515 plays imported / 80 plays remaining · 2 batches imported / 3 batches remain'
    await waitFor(() => expect(totals()).toBe(expected))
    expect(progress()?.value).toBe(1515)
    expect(progress()?.max).toBe(1595)
    expect(view.querySelector('.import-queue-progress')?.textContent).toBe('1,515 of 1,595 non-archived plays imported')
    expect(view.querySelector('.import-footer')?.textContent).toContain('Last.fm: listener')
    expect(view.querySelector<HTMLSelectElement>('select[aria-label="Queue view"]')?.value).toBe('active')
    await typeInput(view.querySelector<HTMLInputElement>('input[aria-label="Filter import queue"]')!, 'Release Two')
    await act(async () => key(view.querySelector('input[aria-label="Filter import queue"]')!, 'Enter'))
    expect(view.querySelectorAll('[data-import-nav="queue"]')).toHaveLength(1)
    expect(totals()).toBe(expected)
    queue = queue.map((item) => item.page === 1 ? { ...item, importedPlayCount: 350, remainingPlayCount: 0, remaining: false, status: 'done' } : item)
    await emitNativeEvent('lastfm-import-changed', null)
    await waitFor(() => expect(totals()).toBe('1,565 plays imported / 30 plays remaining · 3 batches imported / 2 batches remain'))
    expect(progress()?.value).toBe(1565)
    expect(progress()?.max).toBe(1595)
  })

  it('opens the importer with the current playback state and follows later changes', async () => {
    const { state, queue, pages } = importerFixtures()
    const uri = pages.get(1)!.rows[0].matchResult.trackMatches['source-1']
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: queue, total: queue.length, nextCursor: null }
      if (command === 'lastfm_import_page') return pages.get(Number(args?.batchId))
      if (command === 'lastfm_import_playback') return { uri, isPlaying: true }
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('.import-play-button')?.textContent).toBe('⏸Pause'))
    await emitNativeEvent('lastfm-import-playback', { uri, isPlaying: false })
    expect(view.querySelector('.import-play-button')?.textContent).toBe('▶Play')
    await emitNativeEvent('lastfm-import-playback', { uri: 'spotify:track:another', isPlaying: true })
    expect(view.querySelector('.import-play-button')?.textContent).toBe('▶Play')
    await act(async () => root?.unmount())
    root = undefined
    expect(nativeEventHandlers.has('lastfm-import-playback')).toBe(false)
  })

  it('clips overscan at both edges and keeps the offscreen keyboard row', async () => {
    function List() {
      const { scroll, readViewport, indices } = useTrackWindow(500, 20, 250)
      return <div ref={scroll} onScroll={readViewport}>{indices.join(',')}</div>
    }
    const view = await render(<List />)
    const element = view.firstElementChild!
    const rows = () => element.textContent!.split(',').map(Number)
    const range = (start: number, count: number) => Array.from({ length: count }, (_, i) => start + i)
    expect(rows()).toEqual([...range(0, 42), 250])
    element.scrollTop = 4800
    await act(async () => element.dispatchEvent(new Event('scroll')))
    expect(rows()).toEqual(range(228, 54))
    element.scrollTop = 9400
    await act(async () => element.dispatchEvent(new Event('scroll')))
    expect(rows()).toEqual([250, ...range(458, 42)])
  })

  it('reuses viewport geometry until a shorter list can clamp the scroll position', async () => {
    function List({ count }: { count: number }) {
      const { scroll, readViewport, indices } = useTrackWindow(count, 18, -1)
      return <div ref={scroll} onScroll={readViewport}>{indices[0]}</div>
    }
    const view = await render(<List count={500} />)
    const element = view.firstElementChild!
    const height = vi.fn(() => 180)
    Object.defineProperty(element, 'clientHeight', { get: height })
    await act(async () => show(<List count={400} />))
    expect(height).not.toHaveBeenCalled()
    element.scrollTop = 1800
    await act(async () => element.dispatchEvent(new Event('scroll')))
    expect(Number(element.textContent)).toBeGreaterThan(0)
    // Emulate the browser clamping the offset before it fires a scroll event.
    element.scrollTop = 0
    await act(async () => show(<List count={80} />))
    expect(element.textContent).toBe('0')
  })

  it('starts facet navigation in the click and only publishes the latest selection', async () => {
    const initial: BrowseView = {
      facets: { genres: ['Jazz', 'Rock'], artists: [], albums: [] }, tracks: [track(1, 'Original')],
      albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false,
      counts: { tracks: 1, totalSecs: 180, perSource: { music: 1, podcasts: 0, audiobooks: 0 } },
    }
    const held: ReturnType<typeof deferred<BrowseView>>[] = []
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'browse') {
        if (!(args?.sel as { genres: string[] } | undefined)?.genres?.length) return initial
        const reply = deferred<BrowseView>()
        held.push(reply)
        return reply.promise
      }
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: false, needsReauth: false, playbackAuthorized: false }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return []
      return null
    })
    const view = await render(<StrictMode><App /></StrictMode>)
    const genre = (index: number) => view.querySelector<HTMLButtonElement>(`[data-facet="cat"] [data-row-index="${index}"]`)!
    await act(async () => {
      genre(1).click()
      expect(held).toHaveLength(1)
    })
    expect(view.querySelector('.content')?.getAttribute('aria-busy')).toBe('true')
    expect(view.querySelector('[data-track-id]')).toBeNull()
    await act(async () => genre(2).click())
    expect(held).toHaveLength(1)
    await act(async () => held[0].resolve({ ...initial, tracks: [track(2, 'Stale')] }))
    expect(view.querySelector('[data-track-id]')).toBeNull()
    expect(held).toHaveLength(2)
    await act(async () => {
      held[1].resolve({ ...initial, tracks: [track(3, 'Latest')] })
      // Check at the frame boundary, before act drains deferred React work.
      await new Promise(requestAnimationFrame)
      expect(view.querySelector('[data-track-id="3"]')).not.toBeNull()
    })
    expect(view.querySelector('.content')?.getAttribute('aria-busy')).toBe('false')
    await act(async () => genre(2).click())
    expect(held).toHaveLength(2)

    const before = invokeMock.mock.calls.filter(([command]) => command === 'browse').length
    await act(async () => genre(1).click())
    const corrected = { ...initial, selectionReset: 'cat', tracks: [track(4, 'Restored')] }
    await act(async () => held[2].resolve(corrected))
    expect(genre(0).classList.contains('active')).toBe(true)
    expect(view.querySelector('[data-track-id="4"]')).not.toBeNull()
    expect(invokeMock.mock.calls.filter(([command]) => command === 'browse')).toHaveLength(before + 1)
  })

  it.each(['cat', 'art', 'alb'].flatMap(facet => [false, true].map(shuffle => ({ facet, shuffle }))))('double-clicking $facet starts its scope as a collection with shuffle=$shuffle', async ({ facet, shuffle }) => {
    const tracks = [track(1, 'First'), { ...track(2, 'Disabled'), enabled: false }, track(3, 'Last')]
    const browse: BrowseView = {
      facets: { genres: ['Rock'], artists: ['Artist'], albums: ['Album'] }, tracks,
      albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false,
      counts: { tracks: tracks.length, totalSecs: 360, perSource: { music: tracks.length, podcasts: 0, audiobooks: 0 } },
    }
    const projection = deferred<BrowseView>()
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'browse') return Object.values(args?.sel as Record<string, string[]>).some(values => values.length) ? projection.promise : browse
      if (command === 'get_settings') return { ...defaultSettings, shuffle }
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return []
      if (command === 'play_tracks') return 'started'
      return null
    })
    const view = await render(<App />)
    await act(async () => view.querySelector<HTMLButtonElement>(`[data-facet="${facet}"] [data-row-index="1"]`)!.dispatchEvent(new MouseEvent('dblclick', { bubbles: true })))
    expect(invokeMock.mock.calls.some(([command]) => command === 'play_tracks')).toBe(false)
    await act(async () => projection.resolve({ ...browse, tracks: tracks.slice(1), counts: { ...browse.counts, tracks: 2, totalSecs: 360 } }))
    expect(view.querySelector('.status-library')?.textContent).toBe('2 songs, 0:06 hours')
    expect(invokeMock).toHaveBeenCalledWith('play_tracks', {
      resources: [{ id: tracks[2].id, uri: tracks[2].uri }], startIndex: null,
    })
  })

  it('reports unsupported fixture playback instead of simulating it', async () => {
    const tracks = [
      { ...track(1, 'Excluded'), uri: 'fixture:track:excluded', enabled: false },
      { ...track(2, 'Included'), uri: 'fixture:track:included', enabled: true },
    ]
    const browse: BrowseView = {
      facets: { genres: ['Rock'], artists: ['Artist'], albums: ['Album'] },
      tracks,
      albumRating: null,
      albumRatingArtist: null,
      albumRatingAmbiguous: false,
      counts: { tracks: tracks.length, totalSecs: 360, perSource: { music: tracks.length, podcasts: 0, audiobooks: 0 } },
    }
    const settings: Settings = { ...defaultSettings, theme: 'light' }
    const lastfm: LastFmState = { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null }
    const lastfmImport: LastFmImportState = {
      phase: null, username: null, spotifyAccountId: null, historyTo: null, downloadedThrough: null, nextPage: 1,
      totalPages: null, downloadedPages: 0, totalScrobbles: 0, includedScrobbles: 0, processedScrobbles: 0,
      defaults: { importContent: true, includeHistoricalPlayCounts: true, wholeAlbum: false }, remaining: 0,
      retryableError: null, searchTerms: true, syncing: false, lastSyncedAt: null, pendingReview: 0, pendingSpotifySaves: 0,
      syncProblem: null, applyingAll: false, spotifyLimit: null,
    }
    invokeMock.mockImplementation(async (command) => {
      if (command === 'browse') return browse
      if (command === 'get_settings') return settings
      if (command === 'connection_state') return { connected: false, needsReauth: false, playbackAuthorized: false }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return lastfm
      if (command === 'lastfm_import_state') return lastfmImport
      if (command === 'playlists_list') return []
      if (command === 'subscribe_main_events') return 1
      return null
    })
    const view = await render(<App />)
    await waitFor(() => expect(view.querySelector('[data-facet="cat"] [data-row-index="1"]')).not.toBeNull())

    await act(async () => view.querySelector<HTMLButtonElement>('[data-facet="cat"] [data-row-index="1"]')!.dispatchEvent(new MouseEvent('dblclick', { bubbles: true })))
    await waitFor(() => expect(view.querySelector('.error-banner')?.textContent).toBe('This track can’t be played because its source isn’t supported.'))
    expect(view.querySelector('.lcd-copy .marquee')?.textContent).not.toBe('Included')
    expect(invokeMock.mock.calls.some(([command]) => command === 'play_tracks')).toBe(false)
  })

  it.each([
    [['user-follow-read', 'user-follow-modify'], 'Spotify is connected and your library still syncs. Reconnect to allow following artists.'],
    [['playlist-read-private', 'user-follow-read'], 'Spotify is connected and your library still syncs. Reconnect to allow playlists and following artists.'],
    [['user-library-read', 'user-follow-read'], 'Some Spotify features need new permissions. Reconnect to allow them.'],
  ])('names what missing permissions %j block, but not during a sync', async (missingScopes, notice) => {
    let running = true
    const firstStatus = deferred<void>()
    invokeMock.mockImplementation(async (command) => {
      if (command === 'spotify_sync_status') await firstStatus.promise
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: true, playbackAuthorized: true, missingScopes }
      if (command === 'spotify_sync_status') return spotifyStatus({ running })
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return []
      return null
    })
    const view = await render(<App />)
    // The connection is known before anything says whether a sync runs.
    await waitFor(() => expect(view.querySelector('.status-spotify')?.textContent).toContain('Last sync'))
    expect(view.querySelector('.reauth-notice')).toBeNull()
    await act(async () => firstStatus.resolve())
    await waitFor(() => expect(view.querySelector('.sync-status')).not.toBeNull())
    expect(view.querySelector('.reauth-notice')).toBeNull()

    running = false
    await emitNativeEvent('spotify-sync-status-changed', null)
    await waitFor(() => expect(view.querySelector('.reauth-notice span')?.textContent).toBe(notice))
  })

  it('does not expose a raw browse transport failure in the global error banner', async () => {
    const settings: Settings = { ...defaultSettings, theme: 'light' }
    const lastfm: LastFmState = { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null }
    invokeMock.mockImplementation(async (command) => {
      if (command === 'browse') throw new Error('reqwest::Error: network blocked by policy')
      if (command === 'get_settings') return settings
      if (command === 'connection_state') return { connected: false, needsReauth: false, playbackAuthorized: false }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return lastfm
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return []
      if (command === 'subscribe_main_events') return 1
      return null
    })
    const view = await render(<App />)
    await waitFor(() => expect(view.querySelector('.error-banner')).not.toBeNull())
    expect(view.querySelector('.error-banner')?.textContent).toContain('Couldn’t load your library')
    expect(view.querySelector('.error-banner')?.textContent).not.toContain('reqwest')
    expect(view.querySelector('.error-banner')?.textContent).not.toContain('network blocked')
  })

  it('dismisses a typed Spotify sync error and can show a later error from the native event boundary', async () => {
    const tracks = [{ ...track(1, 'Included'), uri: 'spotify:track:included', enabled: true }]
    const browse: BrowseView = {
      facets: { genres: ['Rock'], artists: ['Artist'], albums: ['Album'] }, tracks,
      albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false,
      counts: { tracks: tracks.length, totalSecs: 180, perSource: { music: tracks.length, podcasts: 0, audiobooks: 0 } },
    }
    const settings: Settings = { ...defaultSettings, theme: 'light' }
    const lastfm: LastFmState = { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null }
    const lastfmImport = idleLastFmImport()
    let channel: { onmessage: (event: MainEvent) => void } | undefined
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'browse') return browse
      if (command === 'get_settings') return settings
      if (command === 'connection_state') return { connected: false, needsReauth: false, playbackAuthorized: false }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return lastfm
      if (command === 'lastfm_import_state') return lastfmImport
      if (command === 'playlists_list') return []
      if (command === 'subscribe_main_events') {
        channel = args?.channel as { onmessage: (event: MainEvent) => void }
        return 1
      }
      return null
    })
    const view = await render(<App />)
    await waitFor(() => expect(channel).toBeDefined())
    await act(async () => channel!.onmessage({ type: 'spotifySyncError' }))
    expect(view.querySelector('[role="alert"]')?.textContent).toContain('cached library is unchanged')
    expect(view.querySelector('[role="alert"] button[aria-label="Dismiss error"]')).not.toBeNull()

    await act(async () => view.querySelector<HTMLButtonElement>('[role="alert"] button[aria-label="Dismiss error"]')!.click())
    expect(view.querySelector('.error-banner')).toBeNull()

    await act(async () => channel!.onmessage({ type: 'spotifySyncError' }))
    expect(view.querySelector('.error-banner[role="alert"]')?.textContent).toContain('Try another network or VPN')
  })

  it('describes a failed native operation without leaking its raw error', async () => {
    let channel: { onmessage: (event: MainEvent) => void } | undefined
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'browse') return {
        facets: { genres: [], artists: [], albums: [] }, tracks: [],
        albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false,
        counts: { tracks: 0, totalSecs: 0, perSource: { music: 0, podcasts: 0, audiobooks: 0 } },
      }
      if (command === 'get_settings') return { ...defaultSettings, theme: 'light' }
      if (command === 'connection_state') return { connected: false, needsReauth: false, playbackAuthorized: false }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return []
      if (command === 'subscribe_main_events') {
        channel = args?.channel as { onmessage: (event: MainEvent) => void }
        return 1
      }
      return null
    })
    const view = await render(<App />)
    await waitFor(() => expect(channel).toBeDefined())
    await act(async () => channel!.onmessage({ type: 'operationError', payload: { code: 'other', message: 'HTTP 500 for /me' } }))
    const text = view.querySelector('.error-banner')?.textContent
    expect(text).toContain('Bug tab in Preferences')
    expect(text).not.toContain('/me')
    expect(text).not.toContain('app state')
  })

  it('does not let a late Spotify search retry replace results for a newer query', async () => {
    vi.useFakeTimers()
    const browse: BrowseView = {
      facets: { genres: [], artists: [], albums: [] }, tracks: [],
      albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false,
      counts: { tracks: 0, totalSecs: 0, perSource: { music: 0, podcasts: 0, audiobooks: 0 } },
    }
    const settings: Settings = { ...defaultSettings, theme: 'light' }
    const lastfm: LastFmState = { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null }
    const oldResults: SpotifyResults = {
      artists: { items: [{ id: 'old-artist', name: 'Old Artist', genre: 'Rock', followers: null, imageUrl: null }], total: 1, nextOffset: null },
      albums: { items: [], total: 0, nextOffset: null }, tracks: { items: [], total: 0, nextOffset: null },
    }
    const newResults: SpotifyResults = {
      artists: { items: [{ id: 'new-artist', name: 'New Artist', genre: 'Jazz', followers: null, imageUrl: null }], total: 1, nextOffset: null },
      albums: { items: [], total: 0, nextOffset: null }, tracks: { items: [], total: 0, nextOffset: null },
    }
    let searchCalls = 0
    const pendingSearches: Array<{ query: string; resolve: (results: SpotifyResults) => void }> = []
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'browse') return browse
      if (command === 'get_settings') return settings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return lastfm
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return []
      if (command === 'subscribe_main_events') return 1
      if (command === 'spotify_search') {
        searchCalls += 1
        if (searchCalls === 1) throw new Error('network blocked')
        const pending = deferred<SpotifyResults>()
        pendingSearches.push({ query: String(args?.query), resolve: pending.resolve })
        return pending.promise
      }
      return null
    })
    const view = await render(<App />)
    await act(async () => [...view.querySelectorAll<HTMLButtonElement>('.scope-pills button')].find((button) => button.textContent === 'Spotify')!.click())
    const input = view.querySelector<HTMLInputElement>('input.search')!
    await typeInput(input, 'old')
    await act(async () => { vi.advanceTimersByTime(100) })
    await act(async () => { vi.advanceTimersByTime(300); await Promise.resolve() })
    expect(searchCalls).toBe(1)
    expect(view.querySelector('.spotify-search-error[role="alert"]')).not.toBeNull()
    await act(async () => view.querySelector<HTMLButtonElement>('.spotify-search-error button:not([aria-label="Dismiss error"])')!.click())
    await act(async () => { vi.advanceTimersByTime(300); await Promise.resolve() })
    expect(searchCalls).toBe(2)

    await typeInput(input, 'new')
    await act(async () => { vi.advanceTimersByTime(100) })
    await act(async () => { vi.advanceTimersByTime(300); await Promise.resolve() })
    expect(searchCalls).toBe(3)
    await act(async () => pendingSearches[0].resolve(oldResults))
    expect(view.textContent).not.toContain('Old Artist')

    await act(async () => pendingSearches[1].resolve(newResults))
    expect(view.textContent).toContain('New Artist')
  })

  it('shows an artist without its follow state, retries that alone and rejects a late stale retry', async () => {
    const lateArtistA = deferred<boolean>()
    let artistACalls = 0
    const names: Record<string, string> = { 'artist-a': 'Artist A', 'artist-b': 'Artist B' }
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'spotify_artist_albums') return { albums: [], nextOffset: null, total: 0 }
      if (command === 'spotify_artist_page') return { id: args!.artistId, name: names[String(args!.artistId)], genre: 'Rock', followers: null, imageUrl: null }
      if (command !== 'spotify_artist_following') return null
      if (args?.artistId === 'artist-b') return true
      artistACalls += 1
      if (artistACalls === 1) throw new Error('follow state unavailable')
      return lateArtistA.promise
    })
    const navigationA: SpotifyNavEntry = { kind: 'artist', id: 'artist-a' }
    const navigationB: SpotifyNavEntry = { kind: 'artist', id: 'artist-b' }
    const props = {
      query: '', searching: false, results: null, playingUri: null,
      onAdd: vi.fn(async () => {}), onAddTrack: vi.fn(async () => {}), onRemoveTrack: vi.fn(async () => {}),
      onPlay: vi.fn(), onPlaylist: vi.fn(), onClose: vi.fn(), onError: vi.fn(),
    }
    const view = await render(<SpotifySearch {...props} navigation={navigationA} />)
    const button = (text: string) => [...view.querySelectorAll('button')].find((candidate) => candidate.textContent === text)
    await waitFor(() => expect(button('Retry follow status')).toBeDefined())
    expect(view.textContent).toContain('Artist A')
    expect(button('+ Follow')).toBeUndefined()

    await act(async () => button('Retry follow status')!.click())
    expect(view.textContent).toContain('Artist A')
    expect(button('Checking follow status…')!.disabled).toBe(true)
    expect(invokeMock.mock.calls.filter(([command]) => command === 'spotify_artist_page')).toHaveLength(1)

    await act(async () => show(<SpotifySearch {...props} navigation={navigationB} />))
    await waitFor(() => expect(button('✓ Following')).toBeDefined())
    expect(view.textContent).toContain('Artist B')

    await act(async () => lateArtistA.resolve(false))
    expect(view.textContent).toContain('Artist B')
    expect(button('✓ Following')).toBeDefined()
  })

  it('keeps a direct track choice ahead of a slower album play', async () => {
    const album = { uri: 'spotify:album:a', name: 'First', artist: 'Artist', year: null, imageUrl: null, albumType: 'album', inLibrary: false }
    const song = { uri: 'spotify:track:b', name: 'Second', artist: 'Artist', album: 'B', albumUri: null, durationSecs: 60, imageUrl: null, inLibrary: false }
    const group = { total: 1, nextOffset: null }
    const results = { artists: { ...group, total: 0, items: [] }, albums: { ...group, items: [album] }, tracks: { ...group, items: [song] } }
    const read = deferred<AlbumPageView>()
    invokeMock.mockImplementation(async command => command === 'spotify_album_page' ? read.promise : null)
    const onPlay = vi.fn()
    const view = await render(<SpotifySearch query="artist" searching={false} results={results} playingUri={null}
      onAdd={vi.fn()} onAddTrack={vi.fn()} onRemoveTrack={vi.fn()} onPlay={onPlay} onPlaylist={vi.fn()} onClose={vi.fn()} onError={vi.fn()} />)
    const play = (name: string) => view.querySelector<HTMLButtonElement>(`[aria-label="Play ${name}"]`)!
    await act(async () => play('First').click())
    expect(play('First').getAttribute('aria-pressed')).toBe('true')
    await act(async () => play('Second').click())
    expect(play('First').getAttribute('aria-pressed')).toBe('false')
    await act(async () => read.resolve({ ...album, artistId: 'artist', totalDurationSecs: 60, savedAlbum: false, contentComplete: false,
      addedAt: null, albumRating: null, tracks: [{ uri: 'spotify:track:t', name: 'T', durationSecs: 60, trackNo: 1, enabled: true, trackId: 1, savedIndividually: true, rating: null }] }))
    expect(onPlay).toHaveBeenCalledOnce()
    expect(onPlay.mock.calls[0][1][0].uri).toBe(song.uri)
  })

  it('retires pending playback and follow errors across account replacement', async () => {
    const album = { uri: 'spotify:album:a', name: 'First', artist: 'Artist', year: null, imageUrl: null, albumType: 'album', inLibrary: false }
    const empty = { items: [], total: 0, nextOffset: null }
    const results = { artists: empty, albums: { ...empty, items: [album], total: 1 }, tracks: empty }
    const read = deferred<AlbumPageView>()
    const follow = deferred<void>()
    invokeMock.mockImplementation(async (command) => {
      if (command === 'spotify_album_page') return read.promise
      if (command === 'spotify_artist_page') return { id: 'artist', name: 'Artist', genre: null, followers: null, imageUrl: null }
      if (command === 'spotify_artist_following') return false
      if (command === 'spotify_artist_albums') return { albums: [], nextOffset: null, total: 0 }
      if (command === 'spotify_follow_artist') { await follow.promise; throw new Error('retired') }
      return null
    })
    const onPlay = vi.fn()
    const onError = vi.fn()
    const search = (sessionRevision: number, artist = false) => <SpotifySearch sessionRevision={sessionRevision}
      query="first" navigation={artist ? { kind: 'artist', id: 'artist' } : undefined} searching={false} results={results} playingUri={null}
      onAdd={vi.fn()} onAddTrack={vi.fn()} onRemoveTrack={vi.fn()} onPlay={onPlay} onPlaylist={vi.fn()} onClose={vi.fn()} onError={onError} />
    const view = await render(search(1))
    await act(async () => view.querySelector<HTMLButtonElement>('[aria-label="Play First"]')!.click())
    await act(async () => show(search(2, true)))
    await act(async () => read.resolve({ ...album, artistId: 'artist', totalDurationSecs: 60, savedAlbum: false, contentComplete: false,
      addedAt: null, albumRating: null, tracks: [{ uri: 'spotify:track:t', name: 'T', durationSecs: 60, trackNo: 1, enabled: true, trackId: 1, savedIndividually: true, rating: null }] }))
    const button = [...view.querySelectorAll('button')].find((candidate) => candidate.textContent === '+ Follow')!
    await act(async () => button.click())
    expect(invokeMock.mock.calls.some(([cmd]) => cmd === 'spotify_follow_artist')).toBe(true)
    await act(async () => show(search(3)))
    await act(async () => follow.resolve())
    expect(onPlay).not.toHaveBeenCalled()
    expect(onError).not.toHaveBeenCalled()
  })

  it('returns to every loaded release and restores a follow change that failed', async () => {
    const albums = Array.from({ length: 12 }, (_, index) => ({ uri: `spotify:album:${index}`, name: `Release ${index}`, artist: 'Artist A', year: null, imageUrl: null, albumType: 'Album', trackCount: 1, inLibrary: false }))
    invokeMock.mockImplementation(async (command) => {
      if (command === 'spotify_artist_page') return { id: 'artist-a', name: 'Artist A', genre: 'Rock', followers: null, imageUrl: null }
      if (command === 'spotify_artist_following') return true
      if (command === 'spotify_artist_albums') return { albums, nextOffset: null, total: 12 }
      if (command === 'spotify_follow_artist') throw new Error('refused')
      return null
    })
    const onError = vi.fn()
    const view = await render(<SpotifySearch query="" searching={false} results={null} playingUri={null} navigation={{ kind: 'artist', id: 'artist-a' }}
      onAdd={vi.fn(async () => {})} onAddTrack={vi.fn(async () => {})} onRemoveTrack={vi.fn(async () => {})} onPlay={vi.fn()} onPlaylist={vi.fn()} onClose={vi.fn()} onError={onError} />)
    const button = (text: string) => [...view.querySelectorAll('button')].find((candidate) => candidate.textContent === text)
    await waitFor(() => expect(button('✓ Following')).toBeDefined())
    // The first page request can answer with everything loaded earlier.
    expect(view.textContent).toContain('Release 11')
    expect(view.textContent).toContain('12 of 12')
    expect(button('Load more')).toBeUndefined()

    await act(async () => button('✓ Following')!.click())
    await waitFor(() => expect(onError).toHaveBeenCalled())
    expect(button('✓ Following')).toBeDefined()
  })

  it('leaves unmodified button, link, and contenteditable keys to their native targets', async () => {
    const handled = vi.fn()
    const view = await render(<><button>Play</button><a href="#album">Album</a><div contentEditable>Rename</div></>)
    const listener = (event: KeyboardEvent) => { if (routeGlobalShortcut(event)) { event.preventDefault(); handled(event.key) } }
    document.addEventListener('keydown', listener)
    try {
      const buttonSpace = key(view.querySelector('button')!, ' ')
      const linkEnter = key(view.querySelector('a')!, 'Enter')
      const editableKey = key(view.querySelector('[contenteditable]')!, 'r')
      expect(handled).not.toHaveBeenCalled()
      expect([buttonSpace, linkEnter, editableKey].every((event) => !event.defaultPrevented)).toBe(true)

      key(view.querySelector('button')!, 'a', { ctrlKey: true })
      expect(handled).toHaveBeenCalledWith('a')
    } finally {
      document.removeEventListener('keydown', listener)
    }
  })

  it('hints on primary transport presses and seeks with native range semantics', async () => {
    const onPrepareStep = vi.fn()
    const onNext = vi.fn()
    const onPrev = vi.fn()
    const onSeek = vi.fn()
    const readTitle = vi.fn(() => 'One')
    const progress = createPlaybackProgress()
    const view = await render(<TransportBar
      progress={progress}
      playing={{ trackId: 1, uri: 'spotify:track:one', elapsed: 10, isPlaying: true, external: false, get name() { return readTitle() }, artist: 'Artist', album: 'Album', durationSecs: 7200, shuffle: false }}
      query=""
      scope="library"
      volume={50}
      searchRef={createRef<HTMLInputElement>()}
      onQuery={() => {}}
      onScope={() => {}}
      onPlay={() => {}}
      onPrev={onPrev}
      onNext={onNext}
      onVolume={() => {}}
      onSeek={onSeek}
      onPrepareStep={onPrepareStep}
      onOrigin={() => {}}
      onArtwork={() => {}}
    />)
    expect(readTitle).toHaveBeenCalled()
    readTitle.mockClear()
    const timeLabels = () => Array.from(view.querySelectorAll('.progress-row time'), time => time.getAttribute('aria-label'))
    const fill = view.querySelector<HTMLElement>('.seek-rail > span')!
    expect(timeLabels()).toEqual(['0:00', '-2:00:00'])
    expect(fill.style.transform).toBe('translate3d(-100%, 0, 0)')
    await act(async () => progress.update(3599))
    expect(timeLabels()).toEqual(['59:59', '-1:00:01'])
    const digit = view.querySelector<HTMLElement>('.time-digit > span')!
    expect(digit.style.transform).toBe('translate3d(0, -50%, 0)')
    await act(async () => progress.update(3600))
    expect(timeLabels()).toEqual(['1:00:00', '-1:00:00'])
    expect(view.querySelector('.time-digit > span')).toBe(digit)
    expect(digit.style.transform).toBe('translate3d(0, -10%, 0)')
    expect(fill.style.transform).toBe('translate3d(-50%, 0, 0)')
    await act(async () => progress.update(7201))
    expect(timeLabels()).toEqual(['2:00:01', '-0:00'])
    expect(fill.style.transform).toBe('translate3d(0%, 0, 0)')
    expect(readTitle).not.toHaveBeenCalled()
    const prev = view.querySelector('button[aria-label="Previous track"]')!
    const next = view.querySelector('button[aria-label="Next track"]')!
    prev.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, button: 2 }))
    next.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, ctrlKey: true }))
    expect(onPrepareStep).not.toHaveBeenCalled()
    for (const button of [next, prev]) button.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
    expect(onPrepareStep.mock.calls).toEqual([[1, 1], [1, -1]])
    expect(onNext).not.toHaveBeenCalled()
    expect(onPrev).not.toHaveBeenCalled()
    next.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    expect(onNext).toHaveBeenCalledTimes(1)
    expect(onPrev).not.toHaveBeenCalled()
    prev.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    expect(onNext).toHaveBeenCalledTimes(1)
    expect(onPrev).toHaveBeenCalledTimes(1)
    const range = view.querySelector<HTMLInputElement>('input[aria-label="Playback position"]')!
    expect(range.type).toBe('range')
    expect(range.disabled).toBe(false)
    range.value = '42'
    await act(async () => range.dispatchEvent(new Event('input', { bubbles: true })))
    expect(onSeek).toHaveBeenCalledWith(42)
  })

  it.each(['edit', 'playlist'])('returns to cached Spotify rows without another search and releases them on %s', async (next) => {
    vi.useFakeTimers()
    const song = { uri: 'spotify:track:one', name: 'First Song', artist: 'Band', album: 'Record', durationSecs: 120, albumUri: null, inLibrary: false, imageUrl: null }
    const empty = { items: [], total: 0, nextOffset: null }
    let channel: { onmessage: (event: MainEvent) => void }
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'browse') return { facets: { genres: [], artists: [], albums: [] }, tracks: [], counts: { tracks: 0, totalSecs: 0, perSource: {} } }
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return [{ id: 'list', name: 'List', owned: true, itemsAvailable: true, trackCount: 1 }]
      if (command === 'playlist_tracks') return { revision: 'r', rows: [track(1, 'Playlist Song')] }
      if (command === 'subscribe_main_events') { channel = args?.channel as typeof channel; return 1 }
      if (command === 'spotify_search') return { artists: empty, albums: empty, tracks: { items: [{ ...song, name: args?.query === 'first' ? song.name : 'Second Song' }], total: 1, nextOffset: null } }
      if (command === 'play_tracks') {
        channel.onmessage({ type: 'playerState', payload: { ...song, trackId: 1, elapsed: 0, isPlaying: true, external: false, shuffle: false } })
        return 'started'
      }
      if (command === 'resolve_spotify_route') return { navigation: [], backTo: 'results', close: false, reveal: song.uri }
      return null
    })
    const view = await render(<App />)
    const scope = (name: string) => act(async () => [...view.querySelectorAll<HTMLButtonElement>('.scope-pills button')].find(button => button.textContent === name)!.click())
    const search = async (query: string) => {
      await typeInput(view.querySelector<HTMLInputElement>('input.search')!, query)
      await act(async () => { vi.advanceTimersByTime(100) })
      await act(async () => { vi.advanceTimersByTime(300) })
    }
    await scope('Spotify')
    await search('first')
    await act(async () => view.querySelector<HTMLButtonElement>('.spotify-play-round')!.click())
    await scope('Library')
    await act(async () => view.querySelector<HTMLElement>('.lcd.returnable')!.click())
    await act(async () => { vi.advanceTimersByTime(500) })
    expect(view.querySelector('.spotify-results')?.textContent).toContain(song.name)
    expect(invokeMock.mock.calls.filter(([name]) => name === 'spotify_search')).toHaveLength(1)
    expect(invokeMock).toHaveBeenCalledWith('resolve_spotify_route', { route: { query: 'first', navigation: [], action: { kind: 'restore', uri: song.uri } } })
    if (next === 'playlist') {
      await act(async () => view.querySelector<HTMLButtonElement>('.playlist-row')!.click())
      await act(async () => { vi.advanceTimersByTime(500) })
      expect(view.querySelector('.spotify-results')).toBeNull()
      expect(view.textContent).toContain('Playlist Song')
      expect(invokeMock.mock.calls.filter(([name]) => name === 'spotify_search')).toHaveLength(1)
      return
    }
    await search('second')
    expect(view.querySelector('.spotify-results')?.textContent).toContain('Second Song')
    expect(invokeMock.mock.calls.filter(([name]) => name === 'spotify_search')).toHaveLength(2)
    expect(invokeMock.mock.calls.filter(([name]) => name === 'play_tracks')).toHaveLength(1)
  })

  it('opens only the latest Spotify route and returns to the same rows', async () => {
    const late = deferred<unknown>()
    const afterTab = deferred<unknown>()
    const empty = { items: [], total: 0, nextOffset: null }
    const artists = ['A', 'B'].map(id => ({ id, name: id, imageUrl: null, genre: null, followers: null }))
    const results = { artists: { ...empty, items: artists, total: 2 }, tracks: empty, albums: empty }
    const route = (id?: string) => ({ navigation: id ? [{ kind: 'artist', id }] : [], close: false, backTo: 'results', reveal: null })
    const calls: unknown[] = []
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'resolve_spotify_route') {
        calls.push(args?.route)
        if (calls.length === 4) return afterTab.promise
        if (calls.length === 1) return late.promise
        return calls.length === 2 ? route('B') : route()
      }
      if (command === 'spotify_artist_page') return artists[1]
      if (command === 'spotify_artist_following') return false
      if (command === 'spotify_artist_albums') return { albums: [], nextOffset: null, total: 0 }
      return null
    })
    const view = await render(<SpotifySearch query="jazz" searching={false} results={results} playingUri={null}
      onAdd={vi.fn()} onAddTrack={vi.fn()} onRemoveTrack={vi.fn()} onPlay={vi.fn()} onPlaylist={vi.fn()} onClose={vi.fn()} onError={vi.fn()} />)
    for (const id of ['A', 'B']) await act(async () => view.querySelector<HTMLButtonElement>(`[aria-label="View ${id}"]`)!.click())
    await act(async () => late.resolve(route('A')))
    expect(invokeMock.mock.calls.filter(([name]) => name === 'spotify_artist_page')).toEqual([['spotify_artist_page', { artistId: 'B' }]])
    await act(async () => view.querySelector<HTMLButtonElement>('.spotify-page-back')!.click())
    expect(view.querySelectorAll('.spotify-search-row')).toHaveLength(2)
    expect(calls).toEqual([
      ...['A', 'B'].map(id => ({ query: 'jazz', navigation: [], action: { kind: 'open', entry: { kind: 'artist', id } } })),
      { query: 'jazz', navigation: [{ kind: 'artist', id: 'B' }], action: { kind: 'back' } },
    ])
    await act(async () => view.querySelector<HTMLButtonElement>('[aria-label="View A"]')!.click())
    await act(async () => [...view.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find(tab => tab.textContent?.startsWith('Tracks'))!.click())
    await act(async () => afterTab.resolve(route('A')))
    expect(view.querySelector('[role="tab"][aria-selected="true"]')?.textContent).toContain('Tracks')
    expect(invokeMock.mock.calls.filter(([name]) => name === 'spotify_artist_page')).toHaveLength(1)
  })

  it('captures and restores the Spotify album launch view with its playing row', async () => {
    const page: AlbumPageView = {
      uri: 'spotify:album:origin', name: 'Origin Album', artist: 'Artist', artistId: 'artist', albumType: 'Album', year: '2026',
      imageUrl: null, totalDurationSecs: 180, savedAlbum: false, contentComplete: false, addedAt: null, albumRating: null,
      tracks: [{ uri: 'spotify:track:origin', name: 'Origin Track', trackNo: 1, durationSecs: 180, enabled: true, trackId: null, savedIndividually: false, rating: null }],
    }
    invokeMock.mockImplementation(async command => {
      if (command === 'spotify_album_page') return page
      if (command === 'resolve_spotify_route') return {
        navigation: [{ kind: 'album', uri: page.uri, highlight: page.tracks[0].uri }],
        backTo: 'library', reveal: null, close: false,
      }
      return null
    })
    const onPlay = vi.fn<(id: number, tracks: unknown, origin?: PlaybackOrigin) => void>()
    const props = { query: '', searching: false, results: null, playingUri: null, onAdd: vi.fn(async () => {}), onAddTrack: vi.fn(async () => {}), onRemoveTrack: vi.fn(async () => {}), onPlay, onPlaylist: vi.fn(), onClose: vi.fn(), onError: vi.fn() }
    const view = await render(<SpotifySearch {...props} navigation={{ kind: 'album', uri: page.uri }} />)
    await act(async () => view.querySelector<HTMLButtonElement>('.spotify-track-action')!.click())
    const origin = onPlay.mock.calls[0][2]!
    expect(origin.kind).toBe('spotify')
    expect(origin).toMatchObject({ navigation: [{ kind: 'album', uri: page.uri }] })
    await act(async () => show(<SpotifySearch key="restored" {...props} restore={{ uri: page.tracks[0].uri, origin }} />))
    expect(view.textContent).toContain('Origin Track')
    expect(HTMLElement.prototype.scrollIntoView).toHaveBeenCalled()
    expect(onPlay).toHaveBeenCalledTimes(1)
  })

  it.each([false, true])('coalesces completions during an album read with overlapping tracks = %s', async (overlap) => {
    const read = deferred<AlbumPageView>()
    const saves = [deferred<void>(), deferred<void>()]
    const empty = { items: [], total: 0, nextOffset: null }
    const album = { uri: 'spotify:album:b', name: 'B', artist: 'Artist', year: null, imageUrl: null, albumType: 'album', inLibrary: false }
    const tracks = ['One', 'Two'].map(name => ({
      uri: 'spotify:track:' + name, name, artist: 'Artist', album: 'A', durationSecs: 60, imageUrl: null, albumUri: null, inLibrary: false,
    }))
    const results = { artists: empty, tracks: { ...empty, items: tracks, total: 2 }, albums: { ...empty, items: [album], total: 1 } }
    let reads = 0
    invokeMock.mockImplementation(async (command) => {
      if (command === 'resolve_spotify_route') return { navigation: [{ kind: 'album', uri: album.uri }], close: false, backTo: 'results', reveal: null }
      if (command === 'spotify_album_page') { reads++; return read.promise }
      return null
    })
    const view = await render(<SpotifySearch query="artist" searching={false} results={results} playingUri={null}
      onAdd={vi.fn()} onAddTrack={(uri) => saves[tracks.findIndex(track => uri === track.uri)].promise}
      onRemoveTrack={vi.fn()} onPlay={vi.fn()} onPlaylist={vi.fn()} onClose={vi.fn()} onError={vi.fn()} />)
    for (const { name } of tracks) {
      await act(async () => view.querySelector<HTMLButtonElement>(`[aria-label="Add ${name} to Library"]`)!.click())
      expect(view.querySelector(`[aria-label="Adding… ${name}"]`)).not.toBeNull()
    }
    await act(async () => view.querySelector<HTMLButtonElement>('[aria-label="View B"]')!.click())
    for (const save of saves) await act(async () => save.resolve())
    expect(reads).toBe(1)
    await act(async () => read.resolve({
      ...album, artistId: 'artist', totalDurationSecs: 120, savedAlbum: false, contentComplete: false, addedAt: null, albumRating: null,
      tracks: tracks.map((track, index) => ({ ...track, uri: overlap ? track.uri : track.uri + 'other', trackNo: index + 1, enabled: true, trackId: null, savedIndividually: false, rating: null })),
    }))
    await waitFor(() => expect(view.querySelectorAll('.spotify-track-action.library')).toHaveLength(2))
    expect(reads).toBe(overlap ? 2 : 1)
  })

  it('patches confirmed Spotify membership without reopening a stable album or accepting a retired session', async () => {
    const { readFileSync } = await import('node:fs')
    const changes = createRef<(change: import('../src/spotifyGateway.ts').SpotifyChange) => void>()
    const emit = (update: typeof change) => act(async () => changes.current!(update))
    const change = JSON.parse(readFileSync('../../crates/retune-app/tests/fixtures/spotify-change.json', 'utf8')).data
    const page: AlbumPageView = {
      uri: 'spotify:album:live', name: 'Live', artist: 'Portishead', artistId: 'portishead', albumType: 'Album', year: '1998',
      imageUrl: null, totalDurationSecs: 351, savedAlbum: true, contentComplete: true, addedAt: null, albumRating: null,
      tracks: [{ uri: 'spotify:track:Roads', name: 'Roads', trackNo: 1, durationSecs: 351, enabled: true, trackId: 7, savedIndividually: true, rating: null }],
    }
    const removed = deferred<void>()
    const onPlay = vi.fn()
    let reads = 0
    invokeMock.mockImplementation(async (command) => {
      if (command === 'spotify_album_page') { reads++; return page }
      return null
    })
    const view = await render(<SpotifySearch query="" changes={changes} sessionRevision={7} searching={false} results={null} navigation={{ kind: 'album', uri: page.uri }}
      playingUri={null} onAdd={vi.fn()} onAddTrack={vi.fn()} onRemoveTrack={() => removed.promise} onPlay={onPlay} onPlaylist={vi.fn()} onClose={vi.fn()} onError={vi.fn()} />)
    const button = () => view.querySelector<HTMLButtonElement>('.spotify-track-action.library')!
    await waitFor(() => expect(button()?.title).toBe('Remove from Library'))
    await emit({ ...change, sessionRevision: 6 })
    expect(button().title).toBe('Remove from Library')
    await act(async () => button().click())
    expect(button().textContent).toBe('Removing…')
    await emit(change)
    await act(async () => removed.resolve())
    expect(button().title).toBe('Add to Library')
    expect(reads).toBe(1)
    await act(async () => view.querySelector<HTMLButtonElement>('[aria-label="Play Roads"]')!.click())
    expect(onPlay.mock.calls[0][1][0]).toMatchObject({ id: 7, enabled: false })
    await emit({ ...change, update: { ...change.update, trackId: null, removedId: 7 } })
    expect(reads).toBe(2)
  })

  it('keeps a pending Spotify track disabled across another save and rolls back only the failed track', async () => {
    const page: AlbumPageView = {
      uri: 'spotify:album:one', name: 'One', artist: 'Artist', artistId: 'artist', albumType: 'Album', year: '2026',
      imageUrl: 'https://example.test/art-640.jpg', totalDurationSecs: 180, savedAlbum: false, contentComplete: false,
      addedAt: null, albumRating: null,
      tracks: [{ uri: 'spotify:track:one', name: 'One', trackNo: 1, durationSecs: 180, enabled: true, trackId: null, savedIndividually: false, rating: null }],
    }
    page.tracks.push({ ...page.tracks[0], name: 'Two', uri: 'spotify:track:two' })
    const empty = { items: [], total: 0, nextOffset: null }
    const album = { uri: page.uri, name: page.name, artist: page.artist, year: null, imageUrl: null, albumType: 'album', inLibrary: false }
    const results = { artists: empty, tracks: empty, albums: { ...empty, items: [album], total: 1 } }
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'resolve_spotify_route') {
        const { action } = args!.route as { action: { entry?: unknown } }
        return { navigation: action.entry ? [action.entry] : [], close: false, backTo: 'results', reveal: null }
      }
      return command === 'spotify_album_page' ? page : null
    })
    const first = deferred<void>()
    const save = vi.fn(async () => {}).mockImplementationOnce(async () => {
      await first.promise
      throw new Error('offline')
    })
    const search = (query: string) => <SpotifySearch query={query} searching={false} results={results} playingUri={null}
      onAdd={vi.fn(async () => {})} onRemove={vi.fn(async () => {})} onAddTrack={save} onRemoveTrack={vi.fn(async () => {})}
      onPlay={vi.fn()} onPlaylist={vi.fn()} onClose={vi.fn()} onError={vi.fn()} />
    const view = await render(search('one'))
    const open = () => act(async () => view.querySelector<HTMLButtonElement>('[aria-label="View One"]')!.click())
    await open()
    const buttons = () => view.querySelectorAll<HTMLButtonElement>('.spotify-track-action.library')
    await waitFor(() => expect(buttons()).toHaveLength(2))
    await act(async () => { buttons()[0].click(); buttons()[0].click() })
    expect(save).toHaveBeenCalledOnce()
    expect(buttons()[0].disabled).toBe(true)
    await act(async () => view.querySelector<HTMLButtonElement>('.spotify-page-back')!.click())
    await open()
    await waitFor(() => expect(buttons()[0]?.disabled).toBe(true))
    expect(buttons()[0].textContent).toBe('Adding…')
    expect(buttons()[0].getAttribute('aria-label')).toBe('Adding… One')
    await act(async () => show(search('two')))
    await open()
    await waitFor(() => expect(buttons()[0]?.disabled).toBe(true))
    expect(buttons()[0].getAttribute('aria-label')).toBe('Adding… One')
    await act(async () => buttons()[1].click())
    await waitFor(() => expect(buttons()[1]?.title).toBe('Remove from Library'))
    expect(buttons()[0].disabled).toBe(true)
    await act(async () => first.resolve())
    expect(buttons()[0].disabled).toBe(false)
    expect(buttons()[0].title).toBe('Add to Library')
    expect(buttons()[1].title).toBe('Remove from Library')
    await act(async () => buttons()[0].click())
    await waitFor(() => expect(buttons()[0]?.title).toBe('Remove from Library'))
    expect(save).toHaveBeenCalledTimes(3)
  })

  it('opens album artwork in the shared lightbox without refetching and restores focus when dismissed', async () => {
    const page: AlbumPageView = {
      uri: 'spotify:album:one', name: 'One', artist: 'Artist', artistId: 'artist', albumType: 'Album', year: '2026',
      imageUrl: 'https://example.test/art-640.jpg', totalDurationSecs: 180, savedAlbum: false, contentComplete: false,
      addedAt: null, albumRating: null,
      tracks: [{ uri: 'spotify:track:one', name: 'One', trackNo: 1, durationSecs: 180, enabled: true, trackId: null, savedIndividually: false, rating: null }],
    }
    invokeMock.mockImplementation(async (command) => command === 'spotify_album_page' ? page : null)
    const view = await render(<SpotifySearch query="" searching={false} results={null} navigation={{ kind: 'album', uri: page.uri }} playingUri={null}
      onAdd={vi.fn(async () => {})} onRemove={vi.fn(async () => {})} onAddTrack={vi.fn(async () => {})} onRemoveTrack={vi.fn(async () => {})}
      onPlay={vi.fn()} onPlaylist={vi.fn()} onClose={vi.fn()} onError={vi.fn()} />)
    await waitFor(() => expect(view.querySelector('button[aria-label="Enlarge artwork for One"]')).not.toBeNull())
    const artwork = view.querySelector<HTMLButtonElement>('button[aria-label="Enlarge artwork for One"]')!
    expect(artwork.querySelector('img')?.src).toBe(page.imageUrl)
    artwork.focus()
    const before = invokeMock.mock.calls.length
    for (const dismissal of ['escape', 'button', 'backdrop']) {
      await act(async () => artwork.click())
      const dialog = view.querySelector<HTMLElement>('.artwork-lightbox[role="dialog"]')!
      expect(dialog.querySelector('img')?.src).toBe(page.imageUrl)
      expect(dialog.querySelector('img')?.alt).toBe('One album artwork')
      expect(document.activeElement).toBe(dialog.querySelector('button[aria-label="Close artwork"]'))
      await act(async () => {
        if (dismissal === 'escape') key(dialog, 'Escape')
        else if (dismissal === 'button') dialog.querySelector<HTMLButtonElement>('button[aria-label="Close artwork"]')!.click()
        else dialog.parentElement!.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
      })
      expect(view.querySelector('[role="dialog"]')).toBeNull()
      expect(document.activeElement).toBe(artwork)
    }
    expect(invokeMock.mock.calls).toHaveLength(before)
  })

  it('stops loading a rejected Spotify album and retries into the ready view', async () => {
    const page: AlbumPageView = {
      uri: 'spotify:album:retry', name: 'Retry Release', artist: 'Artist', artistId: 'artist', albumType: 'Album', year: '2026',
      imageUrl: null, totalDurationSecs: 180, savedAlbum: false, contentComplete: false, addedAt: null, albumRating: null,
      tracks: [{ uri: 'spotify:track:retry', name: 'Retry Track', trackNo: 1, durationSecs: 180, enabled: true, trackId: null, savedIndividually: false, rating: null }],
    }
    let albumCalls = 0
    invokeMock.mockImplementation(async (command) => {
      if (command !== 'spotify_album_page') return null
      albumCalls += 1
      if (albumCalls === 1) throw new Error('network blocked')
      return page
    })
    const view = await render(<SpotifySearch query="" searching={false} results={null} navigation={{ kind: 'album', uri: page.uri }} playingUri={null}
      onAdd={vi.fn(async () => {})} onAddTrack={vi.fn(async () => {})} onRemoveTrack={vi.fn(async () => {})} onPlay={vi.fn()} onPlaylist={vi.fn()} onClose={vi.fn()} onError={vi.fn()} />)
    await waitFor(() => expect(view.querySelector('.spotify-page-error[role="alert"]')).not.toBeNull())
    expect(view.textContent).toContain('Couldn’t load this Spotify album.')
    expect(view.textContent).toContain('cached library is unchanged')
    expect(view.textContent).not.toContain('Loading album…')
    expect([...view.querySelectorAll<HTMLButtonElement>('.spotify-page-error button')].map((button) => button.textContent)).toEqual(['Retry'])

    await act(async () => view.querySelector<HTMLButtonElement>('.spotify-page-error button')!.click())
    await waitFor(() => expect(view.querySelector('h1')?.textContent).toBe(page.name))
    expect(albumCalls).toBe(2)
  })

  it('keeps cached Spotify search rows while paging errors can be dismissed and retried', async () => {
    const artists = Array.from({ length: 10 }, (_, index) => ({ id: `artist-${index}`, name: `Artist ${index}`, genre: 'Rock', followers: null, imageUrl: null }))
    const initial: SpotifyResults = {
      artists: { items: artists, total: 20, nextOffset: 10 },
      albums: { items: [], total: 0, nextOffset: null },
      tracks: { items: [], total: 0, nextOffset: null },
    }
    const next: SpotifyResults = {
      ...initial,
      artists: { items: artists.slice(5).map((artist, index) => ({ ...artist, id: `artist-${index + 10}`, name: `Artist ${index + 10}` })), total: 20, nextOffset: null },
    }
    let pageCalls = 0
    invokeMock.mockImplementation(async (command) => {
      if (command !== 'spotify_search') return null
      pageCalls += 1
      if (pageCalls < 3) throw new Error('network blocked')
      return next
    })
    const view = await render(<SpotifySearch query="jazz" searching={false} results={initial} playingUri={null}
      onAdd={vi.fn(async () => {})} onAddTrack={vi.fn(async () => {})} onRemoveTrack={vi.fn(async () => {})} onPlay={vi.fn()} onPlaylist={vi.fn()} onClose={vi.fn()} onError={vi.fn()} />)
    const more = () => [...view.querySelectorAll<HTMLButtonElement>('.spotify-search-more button')].find((button) => button.textContent?.includes('more artists'))
    await waitFor(() => expect(more()).not.toBeUndefined())
    expect(view.querySelectorAll('.spotify-search-row')).toHaveLength(5)

    await act(async () => more()!.click())
    await waitFor(() => expect(view.querySelector('.spotify-search-error[role="alert"]')?.textContent).toContain('Cached artists results are unchanged'))
    expect(view.querySelectorAll('.spotify-search-row')).toHaveLength(5)
    await act(async () => view.querySelector<HTMLButtonElement>('.spotify-search-error button[aria-label="Dismiss error"]')!.click())
    expect(view.querySelector('.spotify-search-error[role="alert"]')).toBeNull()

    await act(async () => more()!.click())
    await waitFor(() => expect(view.querySelector('.spotify-search-error[role="alert"]')).not.toBeNull())
    await act(async () => view.querySelector<HTMLButtonElement>('.spotify-search-error button:not([aria-label="Dismiss error"])')!.click())
    await waitFor(() => expect(view.querySelectorAll('.spotify-search-row')).toHaveLength(15))
    expect(pageCalls).toBe(3)
  })

  it.each([['alb', false], ['art', false], ['alb', true]] as const)('opens the right-clicked %s above separated column options (local only: %s)', async (facet, localOnly) => {
    const tracks = [
      { ...track(1, 'Selected'), artist: 'Old Artist', album: 'Old Album' },
      { ...track(2, 'Local copy'), artist: 'Target Artist', album: 'Target Album', uri: 'file:///local.mp3', isLocal: true },
      { ...track(3, 'Spotify copy'), artist: 'Target Artist', album: 'Target Album' },
    ]
    const browse: BrowseView = {
      facets: { genres: ['Rock'], artists: ['Old Artist', 'Target Artist'], albums: ['Old Album', 'Target Album'] }, tracks,
      albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false,
      counts: { tracks: 3, totalSecs: 540, perSource: { music: 3, podcasts: 0, audiobooks: 0 } },
    }
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'browse') {
        const sel = args!.sel as { artists: string[]; albums: string[] }
        return { ...browse, tracks: tracks.filter((track) => (!localOnly || track.id !== 3) && (!sel.artists.length || sel.artists.includes(track.artist)) && (!sel.albums.length || sel.albums.includes(track.album))) }
      }
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return []
      if (command === 'resolve_spotify_track_destination') return facet === 'alb' ? { kind: 'album', uri: 'spotify:album:target' } : { kind: 'artist', id: 'target' }
      if (command === 'spotify_album_page') return { uri: 'spotify:album:target', name: 'Target Album', artist: 'Target Artist', artistId: 'target', albumType: 'Album', year: null, imageUrl: null, tracks: [], totalDurationSecs: 0, savedAlbum: false, contentComplete: false, addedAt: null, albumRating: null }
      if (command === 'spotify_artist_page') return { id: 'target', name: 'Target Artist', genre: null, followers: null, imageUrl: null }
      if (command === 'spotify_artist_following') return false
      if (command === 'spotify_artist_albums') return { albums: [], total: 0, nextOffset: null }
      return null
    })
    const view = await render(<App />)
    const facetRow = (column: string, title: string) => view.querySelector<HTMLButtonElement>(`[data-facet="${column}"] button[title="${title}"]`)!
    await waitFor(() => expect(facetRow('alb', 'Old Album')).not.toBeNull())
    await act(async () => facetRow('alb', 'Old Album').click())
    await waitFor(() => expect(view.querySelectorAll('.track-row[data-track-id]')).toHaveLength(1))
    const openMenu = async (target: HTMLElement) => act(async () => target.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 250, clientY: 170 })))
    for (const target of [view.querySelector<HTMLElement>(`[data-facet="${facet}"] .column-header`)!, view.querySelector<HTMLElement>(`[data-facet="${facet}"] button[data-row-index="0"]`)!, facetRow('cat', 'Rock')]) {
      await openMenu(target)
      expect(view.querySelector('[role="menu"] > [role="menuitem"]')).toBeNull()
      expect(view.querySelector('[role="menu"] hr')).toBeNull()
      await act(async () => key(view.querySelector('[role="menu"]')!, 'Escape'))
    }
    const clicked = facetRow(facet, facet === 'alb' ? 'Target Album' : 'Target Artist')
    const before = invokeMock.mock.calls.length
    await openMenu(clicked)
    expect(invokeMock.mock.calls).toHaveLength(before)
    expect(facetRow('alb', 'Old Album').classList.contains('active')).toBe(true)
    const menu = view.querySelector<HTMLElement>('[role="menu"]')!
    const actions = [...menu.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')]
    const navigation = actions.at(-1)!
    expect(actions.slice(0, -1).map((item) => item.textContent)).toEqual(facet === 'alb' ? ['Add to Playlist…'] : [])
    expect(navigation.textContent).toBe(facet === 'alb' ? 'View album in Spotify' : 'View artist albums in Spotify')
    expect(navigation.nextElementSibling?.tagName).toBe('HR')
    expect([...menu.querySelectorAll('[role="menuitemcheckbox"]')].map((item) => item.textContent)).toEqual(['Genre', 'Artist', 'Album'])
    expect(document.activeElement).toBe(actions[0])
    navigation.focus()
    await act(async () => key(navigation, 'ArrowDown'))
    const checkbox = menu.querySelector<HTMLButtonElement>('[role="menuitemcheckbox"]')!
    expect(document.activeElement).toBe(checkbox)
    checkbox.focus()
    await act(async () => {
      expect(key(checkbox, 'Enter').defaultPrevented).toBe(false)
      checkbox.click()
    })
    await waitFor(() => expect(menu.querySelector<HTMLButtonElement>('[role="menuitemcheckbox"]')?.getAttribute('aria-checked')).toBe('false'))
    if (process.env.RETUNE_FACET_PREVIEW) {
      const { writeFileSync, readFileSync } = await import('node:fs')
      writeFileSync(process.env.RETUNE_FACET_PREVIEW + '-' + facet + '.html', '<!doctype html><html data-theme="dark"><meta charset="utf-8"><style>' + ['src/index.css', 'src/App.css'].map((path) => readFileSync(path, 'utf8')).join('\n') + '</style><body>' + view.innerHTML + '</body></html>')
    }
    await act(async () => navigation.click())
    expect(view.querySelector('[role="menu"]')).toBeNull()
    if (localOnly) {
      expect(view.textContent).toContain('This album has no Spotify tracks to open.')
      expect(invokeMock.mock.calls.some(([command]) => command === 'resolve_spotify_track_destination')).toBe(false)
      return
    }
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('resolve_spotify_track_destination', { uri: 'spotify:track:3', destination: facet === 'alb' ? 'album' : 'artist' }))
    await waitFor(() => expect(invokeMock.mock.calls.some(([command]) => command === (facet === 'alb' ? 'spotify_album_page' : 'spotify_artist_page'))).toBe(true))
  })

  it('shares track-list actions with now playing and keeps the clicked track despite selection or playback changes', async () => {
    const tracks = [track(1, 'Playing'), track(2, 'Selected'), track(3, 'Also Selected'), { ...track(4, 'Local'), uri: 'file:///local.mp3', isLocal: true }]
    const readTracks = vi.fn(() => tracks)
    const browse: BrowseView = {
      facets: { genres: ['Rock'], artists: ['Artist'], albums: ['Album'] }, get tracks() { return readTracks() },
      albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false,
      counts: { tracks: tracks.length, totalSecs: 720, perSource: { music: tracks.length, podcasts: 0, audiobooks: 0 } },
    }
    let channel: { onmessage: (event: MainEvent) => void }
    const playerState = (index: number, overrides: Partial<PlayerState> = {}): PlayerState => ({
      trackId: tracks[index].id, uri: tracks[index].uri, elapsed: 10, isPlaying: true, external: false,
      name: tracks[index].name, artist: tracks[index].artist, album: tracks[index].album, durationSecs: tracks[index].durationSecs, shuffle: false, ...overrides,
    })
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'browse') return browse
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return []
      if (command === 'metadata_values') return { genres: [], artists: [], albums: [] }
      if (command === 'subscribe_main_events') { channel = args?.channel as typeof channel; return 1 }
      if (command === 'play_tracks') {
        channel.onmessage({ type: 'playerState', payload: playerState(Number(args?.startIndex)) })
        return 'started'
      }
      if (command === 'get_track') return info(tracks[Number(args?.id) - 1])
      if (command === 'get_track_merge') { const ids = args?.ids as number[]; const selected = mergeFixture().tracks.filter((track) => ids.includes(track.id!)); return { tracks: selected, target: selected[0], revision: 'selected' } }
      if (command === 'resolve_spotify_track_destination') return new Promise(() => {})
      return null
    })
    const view = await render(<App />)
    await waitFor(() => expect(view.querySelector('[data-track-id="1"]')).not.toBeNull())
    const contextMenu = async (selector: string) => act(async () => {
      view.querySelector<HTMLElement>(selector)!.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 250, clientY: 35 }))
    })
    const menuItems = () => [...view.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')]
    await contextMenu('.lcd')
    expect(menuItems()).toHaveLength(0)
    await act(async () => view.querySelector('[data-track-id="1"]')!.dispatchEvent(new MouseEvent('dblclick', { bubbles: true })))
    await waitFor(() => expect(view.querySelector('.lcd .marquee')?.textContent).toBe('Playing'))
    // The Rust session can advance or refresh independently of the launch rows.
    await act(async () => channel.onmessage({ type: 'playerState', payload: playerState(0, { name: 'Native title', artist: 'Native artist' }) }))
    expect(view.querySelector('.lcd .marquee')?.textContent).toBe('Native title')
    expect(view.querySelector('.lcd-artist')?.textContent).toBe('Native artist')
    await act(async () => channel.onmessage({ type: 'playerState', payload: playerState(0) }))
    readTracks.mockClear()
    await act(async () => channel.onmessage({ type: 'playerState', payload: playerState(0, { elapsed: 11 }) }))
    expect(view.querySelector<HTMLInputElement>('[aria-label="Playback position"]')?.value).toBe('11')
    expect(readTracks).not.toHaveBeenCalled()
    const visibility = Object.getOwnPropertyDescriptor(document, 'visibilityState')
    try {
      Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'hidden' })
      await act(async () => document.dispatchEvent(new Event('visibilitychange')))
      await act(async () => channel.onmessage({ type: 'playerState', payload: playerState(0, { elapsed: 42 }) }))
      expect(view.querySelector<HTMLInputElement>('[aria-label="Playback position"]')?.value).toBe('11')
      Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'visible' })
      await act(async () => document.dispatchEvent(new Event('visibilitychange')))
      expect(view.querySelector<HTMLInputElement>('[aria-label="Playback position"]')?.value).toBe('42')
      expect(readTracks).not.toHaveBeenCalled()
    } finally {
      if (visibility) Object.defineProperty(document, 'visibilityState', visibility)
      else Reflect.deleteProperty(document, 'visibilityState')
    }
    await act(async () => channel.onmessage({ type: 'playerState', payload: playerState(0, { elapsed: 12, isPlaying: false }) }))
    expect(view.querySelector('[aria-label="Play"]')).not.toBeNull()
    expect(readTracks).toHaveBeenCalled()
    await act(async () => channel.onmessage({ type: 'playerState', payload: playerState(0, { elapsed: 13 }) }))
    await act(async () => {
      view.querySelector('[data-track-id="2"]')!.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    })
    await act(async () => {
      view.querySelector('[data-track-id="3"]')!.dispatchEvent(new MouseEvent('click', { bubbles: true, metaKey: true }))
    })
    expect(view.querySelectorAll('.track-row.selected')).toHaveLength(2)
    expect(view.querySelector<HTMLInputElement>('[aria-label="Playback position"]')?.value).toBe('13')
    await contextMenu('[data-track-id="2"]')
    const listActions = menuItems().map((item) => item.textContent)
    await act(async () => menuItems()[4].click())
    expect(invokeMock).toHaveBeenLastCalledWith('get_track_merge', { ids: [2, 3], targetUri: null })
    expect(view.querySelector('#track-merge-title')?.textContent).toBe('Merge 2 tracks')
    await act(async () => key(view.querySelector('[role="dialog"]')!, 'Escape'))
    await contextMenu('[data-track-id="2"]')
    await act(async () => menuItems()[0].click())
    expect(invokeMock).toHaveBeenCalledWith('playlists_list', { uris: [tracks[1].uri, tracks[2].uri] })
    await act(async () => key(view.querySelector('[role="dialog"]')!, 'Escape'))
    await contextMenu('.lcd-artwork')
    expect(menuItems().map((item) => item.textContent).slice(0, 4)).toEqual(listActions.slice(0, 4))
    expect(listActions).toEqual(['Add to Playlist…', 'View album in Spotify', 'View artist albums in Spotify', 'Get Info', 'Merge tracks…', 'Remove from Retune…'])
    expect(menuItems().map((item) => item.textContent).slice(4)).toEqual(['Remove from Retune…', 'Remove from Spotify…'])
    await act(async () => channel.onmessage({ type: 'playerState', payload: playerState(1) }))
    await act(async () => menuItems()[3].click())
    expect(invokeMock).toHaveBeenCalledWith('get_track', { id: 1 })
    await waitFor(() => expect([...view.querySelectorAll<HTMLLabelElement>('.get-info label')].find((label) => label.textContent === 'Name')?.querySelector('input')?.value).toBe('Playing'))
    expect(view.querySelector('#multiple-item-information-title')).toBeNull()
    await act(async () => key(view.querySelector('[role="dialog"]')!, 'Escape'))

    await act(async () => channel.onmessage({ type: 'playerState', payload: playerState(0) }))
    await contextMenu('.lcd-copy')
    await act(async () => menuItems()[0].click())
    expect(invokeMock).toHaveBeenCalledWith('playlists_list', { uris: [tracks[0].uri] })
    await act(async () => key(view.querySelector('[role="dialog"]')!, 'Escape'))
    for (const [index, destination] of [[1, 'album'], [2, 'artist']] as const) {
      await contextMenu('.lcd')
      await act(async () => menuItems()[index].click())
      expect(invokeMock).toHaveBeenCalledWith('resolve_spotify_track_destination', { uri: tracks[0].uri, destination })
    }
    await act(async () => channel.onmessage({ type: 'playerState', payload: playerState(3) }))
    await contextMenu('.lcd')
    expect(menuItems().map((item) => item.disabled)).toEqual([false, true, true, false, false])
    await act(async () => key(menuItems()[0], 'Escape'))
    await act(async () => channel.onmessage({ type: 'playerState', payload: playerState(0, { external: true, uri: 'spotify:track:external', name: 'External' }) }))
    await contextMenu('.lcd')
    expect(menuItems().map((item) => [item.textContent, item.disabled])).toEqual([['Add to Library', false], ['Add to Playlist…', false], ['View album in Spotify', false], ['View artist albums in Spotify', false], ['Get Info', true]])
    await act(async () => menuItems()[0].click())
    expect(invokeMock).toHaveBeenCalledWith('add_spotify_track', { uri: 'spotify:track:external' })
    await contextMenu('.lcd')
    await act(async () => menuItems()[1].click())
    expect(invokeMock).toHaveBeenCalledWith('playlists_list', { uris: ['spotify:track:external'] })
    await act(async () => channel.onmessage({ type: 'playerState', payload: playerState(0, { trackId: null, uri: null, elapsed: 0, name: null, isPlaying: false }) }))
    expect(view.querySelector<HTMLInputElement>('[aria-label="Playback position"]')?.value).toBe('0')
    expect(view.querySelector<HTMLInputElement>('[aria-label="Playback position"]')?.disabled).toBe(true)
  })

  it('clears whole-album mode when a release loses its album selection, including stale saved options', async () => {
    const fixtures = importerFixtures()
    let page = { ...fixtures.pages.get(1)!, options: { ...fixtures.pages.get(1)!.options, wholeAlbum: true } }
    invokeMock.mockImplementation(async (command) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [fixtures.queue[0]], total: 1, nextCursor: null }
      if (command === 'lastfm_import_page') return page
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    const wholeAlbum = () => view.querySelector<HTMLInputElement>('input[aria-label="Import whole album"]')!
    await waitFor(() => expect(wholeAlbum()?.checked).toBe(true))
    page = { ...page, rows: page.rows.map((row) => ({ ...row, matchResult: { ...row.matchResult, selectedUri: 'spotify:track:one', trackMatches: {}, candidates: row.matchResult.candidates.map((candidate) => ({ ...candidate, uri: 'spotify:track:one', trackUris: ['spotify:track:one'] })) } })) }
    await emitNativeEvent('lastfm-import-changed', fixtures.state)
    await waitFor(() => expect(wholeAlbum().checked).toBe(false))
    expect(wholeAlbum().disabled).toBe(true)
    expect(view.querySelector('.import-exclusion-note')).toBeNull()
    const before = invokeMock.mock.calls.filter(([command]) => command === 'lastfm_import_options').length
    await act(async () => key(view.querySelector('[data-import-nav="source"][data-import-row="0"]')!, ' '))
    expect(wholeAlbum().checked).toBe(false)
    expect(invokeMock.mock.calls.filter(([command]) => command === 'lastfm_import_options')).toHaveLength(before)
    await act(async () => [...view.querySelectorAll<HTMLButtonElement>('button')].find((button) => button.textContent === 'Accept')!.click())
    expect(invokeMock.mock.calls.find(([command]) => command === 'lastfm_import_apply')?.[1]).toMatchObject({ options: { wholeAlbum: false } })
  })

  it('accepts every mapped track without resolving the long tail or exposing row rejection controls', async () => {
    const fixtures = importerFixtures()
    const base = fixtures.pages.get(1)!.rows[0]
    const target = base.matchResult.candidates[0].trackUris[0]
    const rows = ['single-a', 'single-b', 'long-tail', 'done', 'mapped-later'].map((id) => ({
      ...structuredClone(base),
      source: { ...base.source, stableId: id, track: id, playCount: id.startsWith('single') ? 450 : 2 },
      decision: { status: id === 'done' ? 'done' as const : 'pending' as const },
      matchResult: { ...base.matchResult, selectedUri: null, trackMatches: {} as Record<string, string> },
    }))
    let page = { ...fixtures.pages.get(1)!, rows, options: { ...fixtures.pages.get(1)!.options, selectedTrackIds: ['long-tail', 'done', 'mapped-later'] } }
    let accepted = false
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: accepted ? [fixtures.queue[1], { ...fixtures.queue[0], importedPlayCount: 902, remainingPlayCount: 1 }] : fixtures.queue, total: 2, nextCursor: null }
      if (command === 'lastfm_import_page') return args?.batchId === 1 ? page : fixtures.pages.get(2)
      if (command === 'lastfm_import_apply') { accepted = true; return 'stay' }
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    const button = (text: string) => [...view.querySelectorAll<HTMLButtonElement>('button')].find((entry) => entry.textContent === text)!
    await waitFor(() => expect(button('Accept')?.disabled).toBe(true))
    page = { ...page, rows: rows.map((row) => row.source.stableId === 'long-tail' ? row : { ...row, matchResult: { ...row.matchResult, selectedUri: base.matchResult.selectedUri, trackMatches: { [row.source.stableId]: target } } }) }
    await emitNativeEvent('lastfm-import-changed', null)
    await waitFor(() => expect(button('Accept').disabled).toBe(false))
    expect(view.querySelector('.import-review-footer')?.textContent).toContain('3 mapped · 1 unmapped')
    expect([...view.querySelectorAll<HTMLButtonElement>('.import-review-footer button')].filter((entry) => ['Archive Batch', 'Accept', 'Accept & Archive remainder'].includes(entry.textContent ?? '')).map((entry) => entry.textContent)).toEqual(['Archive Batch', 'Accept', 'Accept & Archive remainder'])
    expect([...view.querySelectorAll<HTMLButtonElement>('.import-review-footer button.primary')].map((entry) => entry.textContent)).toEqual(['Accept & Archive remainder'])
    expect(view.querySelectorAll('.import-track-list input[type="checkbox"]')).toHaveLength(rows.length)
    expect(view.querySelector<HTMLInputElement>('[data-import-source-id="long-tail"] input[type="checkbox"]')?.checked).toBe(false)
    expect(view.querySelector<HTMLInputElement>('[data-import-source-id="single-a"] input[type="checkbox"]')?.checked).toBe(true)
    expect([...view.querySelectorAll('button')].some((entry) => entry.textContent?.startsWith('Reject'))).toBe(false)
    const visibleSourceIds = () => [...view.querySelectorAll<HTMLElement>('.import-track-row')].map((entry) => entry.dataset.importSourceId)
    const trackOrder = view.querySelector<HTMLSelectElement>('select[aria-label="Track order"]')!
    expect(trackOrder.value).toBe('plays')
    expect(visibleSourceIds()).toEqual(['long-tail', 'single-a', 'single-b', 'done', 'mapped-later'])
    await selectValue(trackOrder, 'track')
    expect(visibleSourceIds()).toEqual(['long-tail', 'done', 'mapped-later', 'single-a', 'single-b'])
    await selectValue(trackOrder, 'plays')
    if (process.env.RETUNE_MAPPED_PREVIEW) {
      const { writeFileSync, readFileSync } = await import('node:fs')
      writeFileSync(process.env.RETUNE_MAPPED_PREVIEW, '<!doctype html><html data-theme="light"><meta charset="utf-8"><style>' + ['src/index.css', 'src/App.css', 'src/lastfmImporter.css'].map((path) => readFileSync(path, 'utf8')).join('\n') + '</style><body>' + view.innerHTML + '</body></html>')
    }
    await act(async () => button('Accept').click())
    const applied = invokeMock.mock.calls.findLast(([command]) => command === 'lastfm_import_apply')?.[1]
    expect(applied?.options).not.toHaveProperty('selectedTrackIds')
    expect(applied).toMatchObject({
      selectedIds: ['single-a', 'single-b', 'mapped-later'], archiveBatch: true, archiveRemainder: false,
      options: { scope: JSON.stringify([page.batchId, page.rows.map(row => row.source.stableId).sort()]) },
    })
    expect(invokeMock.mock.calls.some(([command]) => command === 'lastfm_import_review')).toBe(false)
    expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One')
    await emitNativeEvent('lastfm-import-apply-finished', { status: 'succeeded', batchId: 1 })
    await waitFor(() => expect(view.querySelector('.import-review-footer')?.textContent).not.toContain('Loading accepted changes'))
    expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One')
    expect(view.querySelector('[data-import-nav="queue"][aria-current="true"]')?.getAttribute('aria-label')).toContain('Release One')
    expect([...view.querySelectorAll('[data-import-nav="queue"]')].findIndex((entry) => entry.getAttribute('aria-current') === 'true')).toBe(1)
  })

  it('accepts mapped rows and archives the remainder with the primary action', async () => {
    const fixtures = importerFixtures()
    const base = fixtures.pages.get(1)!.rows[0]
    const other = structuredClone(base)
    other.source = { ...other.source, stableId: 'other', track: 'Other' }
    other.matchResult = { ...other.matchResult!, sourceId: 'other', trackMatches: { other: base.matchResult!.candidates[0].trackUris[0] } }
    const page = {
      ...structuredClone(fixtures.pages.get(1)!),
      rows: [base, other, {
        ...structuredClone(base),
        source: { ...base.source, stableId: 'unmapped', track: 'Unmapped' },
        matchResult: { ...base.matchResult!, selectedUri: null, trackMatches: {}, candidates: [] },
      }],
    }
    const acknowledgement = deferred<void>()
    let archived = false
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: fixtures.queue.map((item) => item.page === 1 ? { ...item, archived, remaining: !archived } : item), total: 2, nextCursor: null }
      if (command === 'lastfm_import_page') return args?.batchId === 1 ? page : fixtures.pages.get(2)
      if (command === 'lastfm_import_apply') { await acknowledgement.promise; archived = true; return 'archive-remainder' }
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One'))
    const button = (text: string) => [...view.querySelectorAll<HTMLButtonElement>('button')].find((entry) => entry.textContent === text)!
    expect(view.querySelector<HTMLInputElement>('[data-import-source-id="source-1"] input[type="checkbox"]')?.checked).toBe(true)
    expect(view.querySelector<HTMLInputElement>('[data-import-source-id="other"] input[type="checkbox"]')?.checked).toBe(true)
    await act(async () => button('Select all rows').click())
    await act(async () => button('Clear selection').click())
    expect(button('Accept & Archive remainder').disabled).toBe(true)
    await act(async () => view.querySelector<HTMLInputElement>('[data-import-source-id="source-1"] input[type="checkbox"]')!.click())
    expect(view.querySelector<HTMLInputElement>('[data-import-source-id="source-1"] input[type="checkbox"]')?.checked).toBe(true)
    expect(view.querySelector<HTMLInputElement>('[data-import-source-id="other"] input[type="checkbox"]')?.checked).toBe(false)
    await act(async () => button('Accept & Archive remainder').click())
    const applied = invokeMock.mock.calls.findLast(([command]) => command === 'lastfm_import_apply')?.[1]
    expect(applied?.options).not.toHaveProperty('selectedTrackIds')
    expect(applied).toMatchObject({ selectedIds: ['source-1'], archiveBatch: true, archiveRemainder: true, options: { scope: JSON.stringify([page.batchId, page.rows.map(row => row.source.stableId).sort()]) } })
    await act(async () => acknowledgement.resolve())
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release Two'))
    expect([...view.querySelector<HTMLSelectElement>('select[aria-label="Queue view"]')!.options].find((option) => option.value === 'archives')?.textContent).toBe('Archives (1)')
  })

  it.each([['Command', { metaKey: true }], ['Control', { ctrlKey: true }]] as const)('%s+Enter accepts and archives the remainder while the rating control has focus', async (_name, modifier) => {
    const fixtures = importerFixtures()
    const page = structuredClone(fixtures.pages.get(1)!)
    page.rows.push({
      ...structuredClone(page.rows[0]),
      source: { ...page.rows[0].source, stableId: 'unmapped', track: 'Unmapped' },
      matchResult: { ...page.rows[0].matchResult, sourceId: 'unmapped', selectedUri: null, trackMatches: {}, candidates: [] },
    })
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: fixtures.queue, total: 2, nextCursor: null }
      if (command === 'lastfm_import_page') return args?.batchId === 1 ? page : fixtures.pages.get(2)
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('select[aria-label="Import rating"]')).not.toBeNull())
    const rating = view.querySelector<HTMLSelectElement>('select[aria-label="Import rating"]')!
    rating.focus()
    const event = key(rating, 'Enter', modifier)
    expect(event.defaultPrevented).toBe(true)
    await waitFor(() => expect(invokeMock.mock.calls.findLast(([command]) => command === 'lastfm_import_apply')?.[1]).toMatchObject({ selectedIds: ['source-1'], archiveRemainder: true }))
  })

  it('does not archive a fully accepted batch', async () => {
    const fixtures = importerFixtures()
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: fixtures.queue, total: 2, nextCursor: null }
      if (command === 'lastfm_import_page') return fixtures.pages.get(Number(args?.batchId))
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One'))
    await act(async () => [...view.querySelectorAll<HTMLButtonElement>('button')].find((button) => button.textContent === 'Accept & Archive remainder')!.click())
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release Two'))
    expect([...view.querySelector<HTMLSelectElement>('select[aria-label="Queue view"]')!.options].find((option) => option.value === 'archives')?.textContent).toBe('Archives (0)')
  })

  it.each([
    ['Archive Batch', 'before'], ['Ignore batch', 'before'], ['Archive Batch', 'after'], ['Ignore batch', 'other'],
  ])('reconciles %s with notification delivered %s', async (button, timing) => {
    const { state, queue, pages } = importerFixtures()
    const save = deferred<void>()
    const archive = button === 'Archive Batch'
    let saved = false
    const window = () => ({
      revision: saved ? 2 : 1, index: saved ? [[2, 1], [1, 3, 0, 0, archive ? null : 'ignored-album', archive, false]] : [[1, 3], [2, 1]],
      items: queue,
    })
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return state
      if (command === 'lastfm_import_queue') return window()
      if (command === 'lastfm_import_page') return pages.get(Number(args?.batchId))
      if (command === 'lastfm_import_review') {
        await save.promise
        saved = true
        return args?.view ? { revision: 17, state, queue: window() } : state
      }
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One'))
    const start = invokeMock.mock.calls.length
    await clickText(view, button)
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release Two'))
    if (timing === 'other') pages.set(2, { ...pages.get(2)!, album: 'Edited elsewhere' })
    if (timing !== 'after') await emitNativeEvent('lastfm-import-changed', { revision: timing === 'other' ? 18 : 17 })
    await act(async () => save.resolve())
    if (timing === 'other') await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Edited elsewhere'))
    if (timing === 'after') await emitNativeEvent('lastfm-import-changed', { revision: 17 })
    const calls = invokeMock.mock.calls.slice(start)
    expect(calls.filter(([name]) => name === 'lastfm_import_review')).toHaveLength(1)
    expect(calls.filter(([name]) => name === 'lastfm_import_state' || name === 'lastfm_import_queue')).toHaveLength(timing === 'other' ? 2 : 0)
    expect(view.querySelectorAll('[data-import-nav="queue"]')).toHaveLength(1)
  })

  it.each(['Archive Batch', 'Ignore batch'])('uses the current queue if %s finishes before Accept', async button => {
    const { state, queue, pages } = importerFixtures()
    const decision = deferred<void>()
    const apply = deferred<void>()
    const rejected = button === 'Archive Batch'
    let deciding = false
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return state
      if (command === 'lastfm_import_queue') {
        if (deciding) throw new Error('read failed')
        return { cursor: 0, items: queue, total: 2, nextCursor: null }
      }
      if (command === 'lastfm_import_page') return pages.get(Number(args?.batchId))
      if (command === 'lastfm_import_review') {
        deciding = true
        await decision.promise
        if (rejected) throw new Error('archive failed')
        return state
      }
      if (command === 'lastfm_import_apply') {
        await apply.promise
        return { step: 'advance', prepared: null }
      }
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    const title = () => view.querySelector('#import-review-title')?.textContent
    await waitFor(() => expect(title()).toContain('Release One'))
    await clickText(view, button)
    await waitFor(() => expect(title()).toContain('Release Two'))
    await clickText(view, 'Accept')
    await waitFor(() => expect(invokeMock.mock.calls.some(([name]) => name === 'lastfm_import_apply')).toBe(true))
    await act(async () => decision.resolve())
    await act(async () => apply.resolve())
    if (rejected) expect(title()).toContain('Release One')
    else expect(title()).toBeUndefined()
    expect(view.querySelectorAll('[data-import-nav="queue"]')).toHaveLength(rejected ? 1 : 0)
  })

  it('keeps a pending archive out of another batch’s accepted projection when recovery fails', async () => {
    const { state, queue, pages } = importerFixtures()
    const archive = deferred<void>()
    let accepted = false
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return state
      if (command === 'lastfm_import_queue') {
        if (accepted) throw new Error('read failed')
        return { cursor: 0, items: queue, total: 2, nextCursor: null }
      }
      if (command === 'lastfm_import_page') return pages.get(Number(args?.batchId))
      if (command === 'lastfm_import_review') { await archive.promise; throw new Error('archive failed') }
      if (command === 'lastfm_import_apply') {
        accepted = true
        return { step: 'advance', prepared: null }
      }
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One'))
    await clickText(view, 'Archive Batch')
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release Two'))
    await clickText(view, 'Accept')
    await waitFor(() => expect(view.querySelectorAll('[data-import-nav="queue"]')).toHaveLength(0))
    expect(accepted).toBe(true)
    await act(async () => archive.resolve())
    const rows = view.querySelectorAll('[data-import-nav="queue"]')
    expect(rows).toHaveLength(1)
    expect(rows[0].textContent).toContain('Release One')
  })

  it('rolls back the optimistic archive even when both save and recovery read fail', async () => {
    const { state, queue, pages } = importerFixtures()
    let failed = false
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return state
      if (command === 'lastfm_import_queue') {
        if (failed) throw new Error('offline')
        return { cursor: 0, items: queue, total: 2, nextCursor: null }
      }
      if (command === 'lastfm_import_page') return pages.get(Number(args?.batchId))
      if (command === 'lastfm_import_review') { failed = true; throw new Error('save failed') }
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One'))
    await clickText(view, 'Archive Batch')
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release Two'))
    expect(view.querySelectorAll('[data-import-nav="queue"]')).toHaveLength(2)
  })

  it('archives a batch outside import work and restores it from the queue view menu', async () => {
    const fixtures = importerFixtures()
    let archived = false
    const archiveAcknowledgement = deferred<void>()
    const queue = () => fixtures.queue.map((item) => item.page === 1
      ? { ...item, archived, remaining: !archived, remainingPlayCount: archived ? 0 : item.remainingPlayCount }
      : item)
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: queue(), total: 2, nextCursor: null }
      if (command === 'lastfm_import_page') return { ...fixtures.pages.get(Number(args?.batchId))!, archived: Number(args?.batchId) === 1 && archived }
      if (command === 'lastfm_import_review') {
        if (args?.action === 'archive-batch') {
          await archiveAcknowledgement.promise
          archived = true
        } else archived = false
        return fixtures.state
      }
      if (command === 'genre_values' || command === 'artist_values' || command === 'album_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One'))
    const archiveButton = [...view.querySelectorAll<HTMLButtonElement>('button')].find((button) => button.textContent === 'Archive Batch')!
    expect(archiveButton.closest('.import-review-footer')).not.toBeNull()
    await act(async () => archiveButton.click())
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release Two'))
    const queueView = view.querySelector<HTMLSelectElement>('select[aria-label="Queue view"]')!
    expect([...queueView.options].find((option) => option.value === 'archives')?.textContent).toBe('Archives (1)')
    expect(view.querySelector<HTMLButtonElement>('[data-import-nav="queue"]')?.disabled).toBe(false)
    await act(async () => archiveAcknowledgement.resolve())
    await selectValue(queueView, 'archives')
    await waitFor(() => expect(view.textContent).toContain('Archived batch'))
    expect(view.querySelector('input[aria-label="Select Release One"]')).toBeNull()
    await act(async () => [...view.querySelectorAll<HTMLButtonElement>('button')].find((button) => button.textContent === 'Unarchive Batch')!.click())
    await waitFor(() => expect(view.textContent).toContain('No archived batches'))
    expect(invokeMock.mock.calls.filter(([command]) => command === 'lastfm_import_review').map(([, args]) => args?.action)).toEqual(['archive-batch', 'unarchive-batch'])
  })

  it('keeps partially accepted choices frozen until the worker publishes the page', async () => {
    const fixtures = importerFixtures()
    invokeMock.mockImplementation(async (command) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: fixtures.queue, total: 2, nextCursor: null }
      if (command === 'lastfm_import_page') return structuredClone(fixtures.pages.get(1))
      if (command === 'lastfm_import_apply') return { step: 'stay', prepared: null }
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    const accept = () => [...view.querySelectorAll('button')].find(button => button.textContent === 'Accept')!
    await waitFor(() => expect(accept()?.disabled).toBe(false))
    const button = accept()
    await act(async () => button.click())
    expect(button.disabled).toBe(true)
    expect(view.querySelector<HTMLSelectElement>('[aria-label="Import rating"]')!.disabled).toBe(true)
    await emitNativeEvent('lastfm-import-apply-finished', { status: 'succeeded', batchId: 1 })
    await waitFor(() => expect(accept().disabled).toBe(false))
  })

  it.each(['match', 'empty', 'expired', 'changed again'])('waits for a newer snapshot filter before advancing (%s)', async (scenario) => {
    const match = scenario !== 'empty'
    const fixtures = importerFixtures()
    const third = { ...fixtures.queue[1], page: 3, album: 'Release Three' }
    const filter = deferred<void>()
    const ack = deferred<void>()
    let filtered = false
    const opened = deferred<void>()
    const queries: string[] = []
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') {
        const request = args?.view as { kind: string; query?: string }
        if (request.kind === 'filter') {
          await filter.promise
          filtered = true
          if (scenario === 'expired') return { revision: 2, items: [] }
          return { revision: 1, items: [third], matches: match ? [3] : [], cursor: { selected: match ? 3 : null, next: null, previous: null } }
        }
        if (request.kind === 'open' && filtered) {
          queries.push(request.query!)
          if (scenario === 'changed again' && request.query === 'Three') await opened.promise
        }
        if (request.query === 'absent') return { revision: 3, items: [], matches: [], index: [[3, 1]], cursor: { selected: null, next: null, previous: null } }
        return filtered && request.query === 'Three'
          ? { revision: 2, items: [third], matches: match ? [3] : [], index: [[3, 1]], cursor: { selected: match ? 3 : null, next: null, previous: null } }
          : { revision: 1, items: [...fixtures.queue, third], index: [[1, 3], [2, 2], [3, 1]], cursor: { selected: 1, next: 2, previous: 3 } }
      }
      if (command === 'lastfm_import_page') return args?.batchId === 3
        ? { ...fixtures.pages.get(2)!, batchId: 3, album: third.album } : fixtures.pages.get(Number(args?.batchId))
      if (command === 'lastfm_import_apply') {
        await ack.promise
        return { step: 'advance', advance: { revision: 1, applied: 1, next: fixtures.queue[1] }, prepared: withFixtureDraft(fixtures.pages.get(2)) }
      }
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    const title = () => view.querySelector('#import-review-title')?.textContent
    await waitFor(() => expect(title()).toContain('Release One'))
    await act(async () => [...view.querySelectorAll('button')].find(button => button.textContent === 'Accept')!.click())
    const input = view.querySelector<HTMLInputElement>('input[aria-label="Filter import queue"]')!
    await typeInput(input, 'Three')
    await act(async () => key(input, 'Enter'))
    await act(async () => ack.resolve())
    expect(title()).toContain('Release One')
    await act(async () => filter.resolve())
    if (scenario === 'changed again') {
      await typeInput(input, 'absent')
      await act(async () => key(input, 'Enter'))
      await act(async () => opened.resolve())
      await waitFor(() => expect(title()).toBeUndefined())
      expect(queries).toEqual(['Three', 'absent'])
      return
    }
    expect(queries).toEqual(['Three'])
    if (match) await waitFor(() => expect(title()).toContain('Release Three'))
    else await waitFor(() => expect(title()).toBeUndefined())
  })

  it.each([false, true])('uses only the prepared neighbor that matches the destination (stale=%s)', async (stale) => {
    const fixtures = importerFixtures()
    const requests: unknown[] = []
    let applied = false
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') {
        if ((args?.view as { kind: string } | undefined)?.kind === 'rows' && !applied) {
          // Viewport hydration has not caught up with keyboard navigation.
          return { revision: 1, items: [] }
        }
        requests.push(args?.view)
        return applied
          ? { revision: 2, items: fixtures.queue.slice(1), index: [[2, 2]], cursor: { selected: 2, previous: null, next: null } }
          : { revision: 1, items: fixtures.queue.slice(0, 1), index: [[1, 3], [2, 2]], cursor: { selected: 1, previous: null, next: 2 } }
      }
      if (command === 'lastfm_import_page') return fixtures.pages.get(Number(args?.batchId))
      if (command === 'lastfm_import_apply') {
        applied = true
        const page = fixtures.pages.get(2)!
        return { step: 'advance', advance: { revision: 1, applied: 1, next: fixtures.queue[1] }, prepared: withFixtureDraft(stale ? { ...page, artist: 'Another artist' } : page) }
      }
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One'))
    await act(async () => [...view.querySelectorAll('button')].find(button => button.textContent === 'Accept')!.click())
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release Two'))
    expect(invokeMock.mock.calls.find(([command]) => command === 'lastfm_import_apply')?.[1]?.next)
      .toMatchObject({ revision: 1, sort: 'plays', query: '' })
    expect(invokeMock.mock.calls.filter(([command, args]) => command === 'lastfm_import_page' && args?.batchId === 2 && !args.prepareOnly)).toHaveLength(stale ? 1 : 0)
    expect(requests).toMatchObject([{ kind: 'open' }, { kind: 'open', base: 1, selected: 2 }])
    expect(view.textContent).not.toContain('Another artist')
  })

  it.each([false, true])('archives the accepted batch and keeps failure recoverable (failure=%s)', async (fail) => {
    const fixtures = importerFixtures()
    const page = structuredClone(fixtures.pages.get(1)!)
    const acknowledgement = deferred<unknown>()
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: fixtures.queue, total: 2, nextCursor: null }
      if (command === 'lastfm_import_page') return args?.batchId === 1 ? page : fixtures.pages.get(2)
      if (command === 'lastfm_import_apply') { await acknowledgement.promise; if (fail) throw new Error('Disk is full') }
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One'))
    await act(async () => [...view.querySelectorAll<HTMLButtonElement>('button')].find((button) => button.textContent === 'Accept')!.click())
    expect(invokeMock.mock.calls.findLast(([command]) => command === 'lastfm_import_apply')?.[1]).toMatchObject({ archiveBatch: true, archiveRemainder: false, selectedIds: ['source-1'] })
    expect(view.textContent).toContain('Saving accepted batch…')
    expect(view.querySelector<HTMLButtonElement>('[data-import-nav="queue"]')!.disabled).toBe(true)
    await act(async () => acknowledgement.resolve(null))
    if (fail) {
      await waitFor(() => expect(view.querySelector('[role="alert"]')?.textContent).toContain('Your import queue is unchanged'))
      expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One')
      expect([...view.querySelectorAll<HTMLButtonElement>('button')].find((button) => button.textContent === 'Accept')?.disabled).toBe(false)
    } else {
      expect(view.querySelector('#import-review-title')?.textContent).toContain('Release Two')
      expect(view.querySelector<HTMLButtonElement>('[data-import-nav="queue"]')!.disabled).toBe(false)
      await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release Two'))
    }
  })

  it.each([true, false])('keeps review interactive and coalesces option saves (accept before save: %s)', async (acceptBeforeSave) => {
    const fixtures = importerFixtures()
    const page = { ...fixtures.pages.get(1)!, options: { ...fixtures.pages.get(1)!.options, wholeAlbum: true } }
    const saves = [deferred<void>(), deferred<void>(), deferred<void>()]
    let saveIndex = 0
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: fixtures.queue, total: 2, nextCursor: null }
      if (command === 'lastfm_import_page') {
        const draft = args?.edits as { controls: { wholeAlbum: boolean } } | undefined
        return draft ? { ...page, options: { ...page.options, wholeAlbum: draft.controls.wholeAlbum } } : page
      }
      if (command === 'lastfm_import_options') return saves[saveIndex++].promise
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector<HTMLInputElement>('input[aria-label="Import whole album"]')?.checked).toBe(true))
    const checkbox = view.querySelector<HTMLInputElement>('input[aria-label="Import whole album"]')!
    const pageReads = () => invokeMock.mock.calls.filter(([command]) => command === 'lastfm_import_page').length
    const before = pageReads()
    for (const expected of [false, true, false]) {
      await act(async () => checkbox.click())
      expect(checkbox.checked).toBe(expected)
      expect(checkbox.disabled).toBe(false)
      expect([...view.querySelectorAll<HTMLButtonElement>('[data-import-nav="queue"]')].every((button) => !button.disabled)).toBe(true)
      expect(view.querySelector('.import-workspace')?.getAttribute('aria-busy')).toBe('false')
    }
    expect(saveIndex).toBe(1)
    const accept = () => [...view.querySelectorAll<HTMLButtonElement>('button')].find((button) => button.textContent === 'Accept')!.click()
    if (acceptBeforeSave) await act(async () => accept())
    expect(invokeMock.mock.calls.some(([command]) => command === 'lastfm_import_apply')).toBe(false)
    await act(async () => saves[0].resolve())
    if (acceptBeforeSave) expect(pageReads()).toBeGreaterThan(before)
    else {
      await act(async () => saves[1].resolve())
      expect(pageReads()).toBeGreaterThan(before)
      await act(async () => accept())
    }
    expect(checkbox.checked).toBe(false)
    expect(invokeMock.mock.calls.filter(([command]) => command === 'lastfm_import_options').map(([, args]) => (args!.options as { wholeAlbum: boolean }).wholeAlbum)).toEqual(acceptBeforeSave ? [false] : [false, false])
    expect(invokeMock.mock.calls.find(([command]) => command === 'lastfm_import_apply')?.[1]).toMatchObject({ options: { wholeAlbum: false } })
  })

  it.each([2, 1000])('moves and activates library rows across a %i-track window and recovers focus after refresh', async (size) => {
    const tracks = Array.from({ length: size }, (_, index) => track(index + 1, `Track ${index + 1}`))
    const onSelect = vi.fn()
    const onPlay = vi.fn()
    const props = {
      label: labels().music,
      selectedIds: new Set<number>(),
      playing: null,
      columnOrder: ['name'] as const,
      columnWidths: {},
      hiddenColumns: [],
      sortColumn: null,
      sortDesc: false,
      empty: false,
      onActivate: () => {}, onSetup: () => {}, onClearSelection: () => {}, onSelect, onPlay,
      onEnabled: () => {}, onRate: () => {}, onInfo: () => {}, onPlaylist: () => {},
      onGoToAlbum: () => {}, onGoToArtist: () => {}, onReorder: () => {}, onColumnWidths: () => {},
      onHiddenColumns: () => {}, onSort: () => {},
    }
    const onPreparePlay = vi.fn()
    const view = await render(<TrackList {...props} onPreparePlay={onPreparePlay} columnOrder={[...props.columnOrder]} tracks={tracks} />)
    const rows = [...view.querySelectorAll<HTMLElement>('[data-track-id]')]
    expect(rows.length).toBeLessThan(100)
    expect(rows[0].getAttribute('aria-setsize')).toBe(String(size))
    const press = (target: Element, options: MouseEventInit = {}) =>
      target.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, detail: 2, ...options }))
    press(rows[0], { detail: 1 })
    press(rows[0], { shiftKey: true })
    press(rows[0], { button: 2 })
    press(rows[0].querySelector('input')!)
    expect(onPreparePlay).not.toHaveBeenCalled()
    press(rows[0])
    expect(onPreparePlay).toHaveBeenCalledExactlyOnceWith(1)
    expect(onPlay).not.toHaveBeenCalled()
    const globalHandler = vi.fn()
    const listener = (event: KeyboardEvent) => { if (routeGlobalShortcut(event)) globalHandler(event.key) }
    document.addEventListener('keydown', listener)
    try {
      rows[0].focus()
      await act(async () => { key(rows[0], 'ArrowDown'); await new Promise(requestAnimationFrame) })
      expect(onSelect).toHaveBeenLastCalledWith(2, expect.anything())
      expect(document.activeElement).toBe(rows[1])
      key(rows[1], 'Enter')
      expect(onPlay).toHaveBeenCalledWith(2)
      key(rows[1], ' ')
      expect(onSelect).toHaveBeenLastCalledWith(2, expect.anything())
      const checkbox = rows[1].querySelector<HTMLInputElement>('input[type="checkbox"]')!
      expect(key(checkbox, ' ').defaultPrevented).toBe(false)
      expect(key(checkbox, 'r').defaultPrevented).toBe(false)
      expect(globalHandler).not.toHaveBeenCalled()
      await act(async () => { key(rows[1], 'End'); await new Promise(requestAnimationFrame) })
      expect(document.activeElement?.getAttribute('data-track-id')).toBe(String(size))
      expect(document.activeElement?.getAttribute('aria-posinset')).toBe(String(size))
      key(document.activeElement!, 'Enter')
      expect(onPlay).toHaveBeenLastCalledWith(size)
      await act(async () => { key(document.activeElement!, 'ArrowUp'); await new Promise(requestAnimationFrame) })
      expect(document.activeElement?.getAttribute('data-track-id')).toBe(String(size - 1))
      expect(view.querySelectorAll('[data-track-id]').length).toBeLessThan(100)
    } finally {
      document.removeEventListener('keydown', listener)
    }

    if (size > 2) {
      const scroll = view.querySelector<HTMLElement>('.track-scroll')!
      Object.defineProperty(scroll.firstElementChild!, 'offsetHeight', { configurable: true, value: size * 18 + 20 })
      Object.defineProperty(scroll.querySelector('.track-header')!, 'offsetHeight', { configurable: true, value: 20 })
      await act(async () => { scroll.scrollTop = 0; scroll.dispatchEvent(new Event('scroll')) })
      await act(async () => show(<TrackList {...props} columnOrder={[...props.columnOrder]} tracks={tracks} selectedIds={new Set([10])} selectionAnchor={10} />))
      expect(scroll.scrollTop).toBe(0)
      // Main-window prefix search selects a row before its requestAnimationFrame focuses it.
      await act(async () => show(<TrackList {...props} columnOrder={[...props.columnOrder]} tracks={tracks} selectionAnchor={750} />))
      expect(view.querySelector<HTMLElement>('[data-track-id="750"]')?.tabIndex).toBe(0)
      expect(scroll.scrollTop).toBeGreaterThan(0)
      await act(async () => { scroll.scrollTop = 0; scroll.dispatchEvent(new Event('scroll')) })
      expect(view.querySelector('[data-track-id="1"]')).not.toBeNull()
      expect(view.querySelector('[data-track-id="750"]')).not.toBeNull()
      expect(view.querySelectorAll('[data-track-id]').length).toBeLessThan(100)
    }
    await act(async () => show(<TrackList {...props} columnOrder={[...props.columnOrder]} tracks={[tracks[0]]} />))
    expect(view.querySelector<HTMLElement>('[data-track-id="1"]')?.tabIndex).toBe(0)
  })

  it('asks for each new sort once and keeps the old rows until its order arrives', async () => {
    const tracks = [track(1, 'Beta'), track(2, 'Alpha')]
    const sorts: unknown[] = []
    let settings = defaultSettings
    let reply: Promise<unknown> | undefined
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'browse') {
        const view = args?.view as { sort?: TrackSort } | undefined
        sorts.push(view?.sort)
        await reply
        const { column, desc } = view?.sort ?? { column: null, desc: false }
        const ordered = column !== null && !desc ? [tracks[1], tracks[0]] : tracks
        return {
          facets: { genres: [], artists: [], albums: [] }, tracks: ordered,
          albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false,
          counts: { tracks: 2, totalSecs: 360, perSource: { music: 2, podcasts: 0, audiobooks: 0 } },
        }
      }
      if (command === 'get_settings') return settings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return []
      return null
    })
    const view = await render(<App />)
    // The first request goes out before the settings are known.
    expect(sorts).toEqual([undefined])
    const header = view.querySelector<HTMLButtonElement>('.track-header [data-column="name"]')!
    const first = () => view.querySelector<HTMLElement>('.track-list [data-track-id]')?.dataset.trackId
    const pending = deferred<void>()
    reply = pending.promise
    await act(async () => header.click())
    expect(header.textContent).toContain('▲')
    expect(first()).toBe('1')
    expect(view.querySelector('.content')?.getAttribute('aria-busy')).toBe('false')
    await act(async () => header.click())
    await act(async () => header.click())
    expect(sorts).toHaveLength(2)
    await act(async () => pending.resolve())
    expect(first()).toBe('2')
    expect(sorts.slice(1)).toEqual([false, false].map(desc => ({ column: 'name', desc, ignoreLeadingThe: false })))
    // After a failure the header matches the rows, and the same click asks again.
    let fail = () => {}
    reply = new Promise((_, reject) => { fail = () => reject(new Error('offline')) })
    await act(async () => header.click())
    expect(header.textContent).toContain('▼')
    await act(async () => fail())
    expect(header.textContent).toContain('▲')
    expect(first()).toBe('2')
    expect(sorts).toHaveLength(4)
    reply = undefined
    await act(async () => header.click())
    expect(header.textContent).toContain('▼')
    expect(first()).toBe('1')
    expect(sorts).toHaveLength(5)
    // So does the preference that changes how names sort.
    reply = Promise.reject(new Error('offline'))
    settings = { ...defaultSettings, sortColumn: 'name', sortDesc: true, ignoreLeadingThe: true }
    await emitNativeEvent('settings-changed', null)
    expect(sorts.slice(5)).toEqual([{ column: 'name', desc: true, ignoreLeadingThe: true }])
    expect(invokeMock).toHaveBeenLastCalledWith('update_settings', {
      patch: { sortColumn: 'name', sortDesc: true, ignoreLeadingThe: false },
    })
  })

  it('saves a new Client ID before it syncs, also after a failed save', async () => {
    const calls: string[] = []
    let save = Promise.withResolvers<null>()
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'get_settings') return { ...defaultSettings, spotifyClientId: 'old' }
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return []
      if (command === 'connect_spotify' || command === 'sync_from_spotify') calls.push(command)
      if (command === 'update_settings') {
        calls.push((args as { patch: Partial<Settings> }).patch.spotifyClientId!)
        return save.promise
      }
      return null
    })
    const view = await render(<App />)
    await emitNativeEvent('open-setup', null)
    await typeInput(view.querySelector<HTMLInputElement>('.setup-library input')!, 'new')
    const sync = () => view.querySelector<HTMLButtonElement>('.setup-library button.primary')!
    sync().focus()
    await act(async () => sync().click())
    expect(sync().disabled).toBe(true)
    // Closed now, the save would still sign in, or close the dialog opened next.
    const dialog = view.querySelector<HTMLFormElement>('.setup-library')!
    expect([...dialog.querySelectorAll<HTMLInputElement | HTMLButtonElement>('input, button')].every((control) => control.disabled)).toBe(true)
    await act(async () => dialog.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })))
    expect(view.querySelector('.setup-library')).toBe(dialog)
    expect(document.activeElement).toBe(dialog)
    for (const shiftKey of [false, true]) {
      const tab = new KeyboardEvent('keydown', { key: 'Tab', shiftKey, bubbles: true, cancelable: true })
      await act(async () => dialog.dispatchEvent(tab))
      expect(tab.defaultPrevented).toBe(true)
    }
    await act(async () => save.reject(new Error('disk full')))
    expect(document.activeElement).toBe(sync())
    expect(calls).toEqual(['new'])
    save = Promise.withResolvers<null>()
    // A browser that takes the focus away by itself.
    await act(async () => {
      sync().click()
      sync().blur()
    })
    expect(document.activeElement).toBe(dialog)
    expect(calls).toEqual(['new', 'new'])
    await act(async () => save.resolve(null))
    expect(calls).toEqual(['new', 'new', 'connect_spotify'])
    expect(view.querySelector('.setup-library')).toBeNull()
  })

  it('asks for each playlist sort once when a newer click overtakes it', async () => {
    const sorts: string[] = []
    const replies = [deferred<number[]>(), deferred<number[]>()]
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return [{ id: 'list', name: 'List', owned: true, itemsAvailable: true, trackCount: 2 }]
      if (command === 'playlist_tracks') return { revision: 'r', rows: [track(1, 'Zulu'), track(2, 'Alpha')], queue: { id: 'list', generation: 3, metadata: 5 } }
      if (command === 'playlist_order') return replies[sorts.push((args as { sort: TrackSort }).sort.column!) - 1].promise
      return null
    })
    const view = await render(<App />)
    await act(async () => view.querySelector<HTMLButtonElement>('.playlist-row')!.click())
    const header = (column: string) => view.querySelector<HTMLButtonElement>(`.playlist-track-header [data-column="${column}"]`)!
    await act(async () => header('name').click())
    await act(async () => header('artist').click())
    await act(async () => replies[0].resolve([0, 1]))
    expect(header('name').textContent).not.toContain('▲')
    await act(async () => replies[1].resolve([1, 0]))
    expect(header('artist').textContent).toContain('▲')
    expect(view.querySelector<HTMLElement>('[data-upstream-index]')?.dataset.upstreamIndex).toBe('1')
    expect(sorts).toEqual(['name', 'artist'])
  })

  it.each(['playlist', 'shadow', 'library', 'cat', 'art', 'alb'].flatMap(scope => [0.8, 1].map(zoom => ({ scope, zoom }))))('jumps to an offscreen title in $scope at zoom $zoom', async ({ scope, zoom }) => {
    const tracks = Array.from({ length: 200 }, (_, index) => track(index + 1, index === 179 ? 'Man of Stone' : index === 99 ? 'May It Be' : `Song ${index + 1}`))
    const browse: BrowseView = {
      facets: { genres: ['Rock'], artists: ['Artist'], albums: ['Album'] }, tracks,
      albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false,
      counts: { tracks: 200, totalSecs: 36000, perSource: { music: 200, podcasts: 0, audiobooks: 0 } },
    }
    invokeMock.mockImplementation(async command => {
      if (command === 'browse') return browse
      if (command === 'get_settings') return { ...defaultSettings, zoom }
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return [{ id: 'fixture', name: 'Fixture', owned: scope !== 'shadow', itemsAvailable: true, trackCount: tracks.length, ...(scope === 'shadow' ? { shadow: { account: 'me', refreshedAt: 100, attemptedAt: 100, error: null } } : {}) }]
      if (command === 'playlist_tracks') return { revision: 'fixture', rows: tracks }
      return null
    })
    const view = await render(<App />)
    const playlist = scope === 'playlist' || scope === 'shadow'
    if (playlist) await act(async () => view.querySelector<HTMLButtonElement>('.playlist-row')!.click())
    else if (scope !== 'library') await act(async () => view.querySelector<HTMLButtonElement>(`[data-facet="${scope}"] [data-row-index="1"]`)!.click())
    const targetSelector = playlist ? '[data-upstream-index="179"]' : '[data-track-id="180"]'
    expect(view.querySelector(targetSelector)).toBeNull()
    await act(async () => view.querySelector<HTMLElement>('.track-row[data-keyboard-row]')!.focus())
    for (const character of 'man of') {
      await act(async () => { key(document.activeElement!, character) })
    }
    // Prefix navigation schedules focus after mounting the offscreen row.
    await act(async () => { await new Promise(requestAnimationFrame) })
    const target = view.querySelector<HTMLElement>(targetSelector)!
    expect(target.classList.contains('selected')).toBe(true)
    expect(document.activeElement === target).toBe(true)
    const scroll = view.querySelector<HTMLElement>(playlist ? '.playlist-track-scroll' : '.track-scroll')
    expect(scroll!.scrollTop).toBeGreaterThan(0)
    expect(invokeMock.mock.calls.some(([command]) => command === 'play_tracks')).toBe(false)
  })

  it.each([false, true])('jumps to playlist names from sidebar focus, row focus=%s', async rowFocus => {
    const playlists = [
      { id: 'metal', name: 'Metal', owned: true, itemsAvailable: true, trackCount: 1 },
      { id: 'metalcore', name: 'Metalcore', owned: true, itemsAvailable: true, trackCount: 1 },
      { id: 'shadow', name: 'Shadow Metal', owned: false, itemsAvailable: true, trackCount: 1, shadow: { account: 'me', refreshedAt: 100, attemptedAt: 100, error: null } },
    ]
    invokeMock.mockImplementation(async command => {
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return playlists
      if (command === 'playlist_tracks') return { revision: 'fixture', rows: [track(1, 'Song')] }
      return null
    })
    const view = await render(<App />)
    const sidebar = view.querySelector<HTMLElement>('.sidebar')!
    const rows = [...view.querySelectorAll<HTMLButtonElement>('.playlist-row')]
    await act(async () => (rowFocus ? rows[0] : sidebar).focus())
    for (const char of 'metalco') await act(async () => { key(document.activeElement!, char) })
    expect(rows[1].classList.contains('active')).toBe(true)
    expect(document.activeElement).toBe(rows[1])
    expect(rows[1].scrollIntoView).toHaveBeenCalledWith({ block: 'nearest' })
    await act(async () => { key(rows[1], 'z') })
    expect(rows[1].classList.contains('active')).toBe(true)
    await act(async () => { key(rows[1], 'ArrowDown') })
    expect(document.activeElement).toBe(rows[2])
    for (const char of 'shadow m') await act(async () => { key(document.activeElement!, char) })
    expect(rows[2].classList.contains('active')).toBe(true)
    expect(invokeMock.mock.calls.some(([command]) => command === 'play_tracks')).toBe(false)
    await act(async () => view.querySelector<HTMLButtonElement>('[aria-label="New playlist"]')!.click())
    const input = view.querySelector<HTMLInputElement>('[aria-label="Playlist name"]')!
    await act(async () => { input.focus() })
    expect(key(input, 'm').defaultPrevented).toBe(false)
  })

  it.each(['library', 'playlist', 'shadow'])('returns to the %s launch view and reveals the current track without replaying', async scope => {
    const tracks = Array.from({ length: 200 }, (_, index) => ({ ...track(index + 1, index === 179 ? 'Target song' : `Song ${index + 1}`), uri: `spotify:track:${index + 1}` }))
    const browse: BrowseView = {
      facets: { genres: ['Rock'], artists: ['Artist'], albums: ['Album'] }, tracks,
      albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false,
      counts: { tracks: 200, totalSecs: 36000, perSource: { music: 200, podcasts: 0, audiobooks: 0 } },
    }
    let channel: { onmessage: (event: MainEvent) => void }
    let delayBrowse = false
    const delayed = deferred<BrowseView>()
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'browse') return delayBrowse ? delayed.promise : browse
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return [{ id: 'fixture', name: 'Fixture', owned: scope !== 'shadow', itemsAvailable: true, trackCount: tracks.length, ...(scope === 'shadow' ? { shadow: { account: 'me', refreshedAt: 100, attemptedAt: 100, error: null } } : {}) }]
      if (command === 'playlist_tracks') return { revision: 'fixture', rows: tracks }
      if (command === 'subscribe_main_events') { channel = args?.channel as typeof channel; return 1 }
      if (command === 'play_tracks') {
        const resource = (args!.resources as { id: number; uri: string }[])[Number(args!.startIndex)]
        channel.onmessage({ type: 'playerState', payload: { trackId: resource.id, uri: resource.uri, elapsed: 17, isPlaying: true, external: false, name: null, artist: null, album: null, durationSecs: 180, shuffle: false } })
        return 'started'
      }
      return null
    })
    const view = await render(<App />)
    if (scope !== 'library') await act(async () => view.querySelector<HTMLButtonElement>('.playlist-row')!.click())
    else for (const facet of ['cat', 'art', 'alb']) await act(async () => view.querySelector<HTMLButtonElement>(`[data-facet="${facet}"] [data-row-index="1"]`)!.click())
    const row = view.querySelector<HTMLElement>('.track-row[data-keyboard-row]')!
    await act(async () => row.dispatchEvent(new MouseEvent('dblclick', { bubbles: true })))
    // Queue advancement must reveal the current URI, not the track originally clicked.
    await act(async () => channel.onmessage({ type: 'playerState', payload: { trackId: 180, uri: tracks[179].uri, elapsed: 25, isPlaying: true, external: false, name: null, artist: null, album: null, durationSecs: 180, shuffle: false } }))
    const playCount = invokeMock.mock.calls.filter(([command]) => command === 'play_tracks').length
    await act(async () => view.querySelector<HTMLButtonElement>('.source-row')!.click())
    if (scope === 'library') {
      for (const facet of ['cat', 'art', 'alb']) await act(async () => view.querySelector<HTMLButtonElement>(`[data-facet="${facet}"] [data-row-index="0"]`)!.click())
      delayBrowse = true
    }
    await act(async () => view.querySelector<HTMLElement>('[aria-label="Show playing source"]')!.click())
    if (scope === 'library') await act(async () => delayed.resolve(browse))
    const selector = scope === 'library' ? '[data-track-id="180"]' : '[data-upstream-index="179"]'
    await waitFor(() => expect(view.querySelector(selector)?.classList.contains('selected')).toBe(true))
    if (scope === 'library') {
      for (const facet of ['cat', 'art', 'alb']) expect(view.querySelector(`[data-facet="${facet}"] [data-row-index="1"]`)?.classList.contains('active')).toBe(true)
    }
    const scroll = view.querySelector<HTMLElement>(scope === 'library' ? '.track-scroll' : '.playlist-track-scroll')!
    expect(scroll.scrollTop).toBeGreaterThan(0)
    await act(async () => { scroll.scrollTop = 0; scroll.dispatchEvent(new Event('scroll')) })
    await act(async () => view.querySelector<HTMLElement>('[aria-label="Show playing source"]')!.click())
    expect(scroll.scrollTop).toBeGreaterThan(0)
    expect(invokeMock.mock.calls.filter(([command]) => command === 'play_tracks')).toHaveLength(playCount)
  })

  it('publishes play counts in place and replaces the summary when the library grows', async () => {
    let songs = [track(1, 'First')]
    invokeMock.mockImplementation(async command => {
      if (command === 'get_settings') return defaultSettings
      if (command === 'browse') return {
        facets: { genres: [], artists: [], albums: [] }, tracks: songs,
        albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false,
        counts: { tracks: songs.length, totalSecs: songs.length * 180, perSource: { music: songs.length, podcasts: 0, audiobooks: 0 } },
      }
      if (command === 'connection_state') return { connected: false, needsReauth: false, playbackAuthorized: false }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return []
      return null
    })
    const view = await render(<App />)
    const first = view.querySelector<HTMLElement>('[data-track-id="1"]')!
    songs = [{ ...songs[0], playCount: 12345 }]
    await emitNativeEvent('library-changed', null)
    expect(first.textContent).toContain('12345')
    expect(view.querySelector('[data-track-id="1"]')).toBe(first)
    songs = [...songs, track(2, 'Second')]
    await emitNativeEvent('library-changed', null)
    expect(view.querySelector('.source-count')?.textContent).toBe('2')
    expect(view.querySelector('[data-track-id="2"]')).not.toBeNull()
  })

  it('drops superseded row refreshes and plays the current enabled rows after an isolated edit', async () => {
    const first = track(1, 'First')
    const second = track(2, 'Second')
    const snapshot = (row: Track): BrowseView => ({
      facets: { genres: [], artists: [], albums: [] }, tracks: [first, row],
      albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false,
      counts: { tracks: 2, totalSecs: 360, perSource: { music: 2, podcasts: 0, audiobooks: 0 } },
    })
    const stale = deferred<BrowseView>()
    const latest = deferred<BrowseView>()
    const replies = [snapshot(second), stale.promise, latest.promise]
    invokeMock.mockImplementation(async command => {
      if (command === 'get_settings') return defaultSettings
      if (command === 'browse') return replies.shift()
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return []
      if (command === 'play_tracks') return 'started'
      return null
    })
    const view = await render(<App />)
    const row = view.querySelector<HTMLElement>('[data-track-id="2"]')!
    const enabled = row.querySelector<HTMLInputElement>('input')!
    await act(async () => row.querySelector<HTMLButtonElement>('[aria-label="4 stars"]')!.click())
    await act(async () => enabled.click())
    expect(view.querySelector('.content')?.getAttribute('aria-busy')).toBe('false')
    const rated = { ...second, rating: { stars: 4, explicit: true } }
    await act(async () => stale.resolve(snapshot(rated)))
    expect(row.querySelector('[aria-label="Unrated"]')).not.toBeNull()
    await act(async () => latest.resolve(snapshot({ ...rated, enabled: false })))
    expect(row.querySelector('[aria-label="4 out of 5 stars"]')).not.toBeNull()
    expect(enabled.checked).toBe(false)
    await act(async () => { view.querySelector('[data-track-id="1"]')!.dispatchEvent(new MouseEvent('dblclick', { bubbles: true })) })
    expect(invokeMock).toHaveBeenCalledWith('play_tracks', { resources: [{ id: 1, uri: first.uri }], startIndex: 0 })
  })

  it('keeps selection on the right library row when rating reorders its cells', async () => {
    const first = { ...track(1, 'First'), rating: { stars: 3, explicit: true } }
    let second = track(2, 'Second')
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'get_settings') return { ...defaultSettings, sortColumn: 'rating', sortDesc: false }
      if (command === 'browse') return {
        facets: { genres: [], artists: [], albums: [] }, tracks: second.rating?.stars === 1 ? [second, first] : [first, second],
        albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false,
        counts: { tracks: 2, totalSecs: 360, perSource: { music: 2, podcasts: 0, audiobooks: 0 } },
      }
      if (command === 'click_track_star') second = { ...second, rating: { stars: args?.stars as number, explicit: true } }
      if (command === 'connection_state') return { connected: false, needsReauth: false, playbackAuthorized: false }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return []
      return null
    })
    const view = await render(<App />)
    const row = view.querySelector<HTMLElement>('[data-track-id="2"]')!
    expect(row.getAttribute('aria-posinset')).toBe('2')
    await act(async () => row.click())
    await act(async () => row.querySelector<HTMLButtonElement>('[aria-label="1 star"]')!.click())
    expect(invokeMock).toHaveBeenCalledWith('click_track_star', { id: 2, stars: 1 })
    expect(view.querySelector('[data-track-id]')).toBe(row)
    expect(row.classList.contains('selected')).toBe(true)
    expect(row.querySelector('[aria-label="1 out of 5 stars"]')).not.toBeNull()
    expect(row.querySelector('[aria-label="Get info for Second"]')).not.toBeNull()
  })

  it('keeps playlist Get Info independent of a multi-track library selection', async () => {
    const tracks = [track(1, 'A'), track(2, 'B'), track(3, 'Playlist Song')]
    invokeMock.mockImplementation(async (command) => {
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return [{ id: 'fixture', name: 'Fixture', owned: true, itemsAvailable: true, trackCount: 1 }]
      if (command === 'playlist_tracks') return { revision: 'fixture', rows: [tracks[2]] }
      if (command === 'browse') return {
        tracks, facets: { genres: ['Rock'], artists: ['Artist'], albums: ['Album'] },
        albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false,
        counts: { tracks: 3, totalSecs: 540, perSource: { music: 3, podcasts: 0, audiobooks: 0 } },
      }
      if (command === 'get_track') return info(tracks[2])
      if (command === 'metadata_values') return { revision: 0, artists: [], albums: [], genres: [] }
      return null
    })
    const view = await render(<App />)
    await waitFor(() => expect(view.querySelector('[data-track-id="1"]')).not.toBeNull())
    await act(async () => view.querySelector<HTMLElement>('[data-track-id="1"]')!.click())
    await act(async () => view.querySelector('[data-track-id="2"]')!.dispatchEvent(new MouseEvent('click', { bubbles: true, metaKey: true })))
    expect(view.querySelectorAll('.track-row.selected')).toHaveLength(2)
    await act(async () => view.querySelector<HTMLButtonElement>('.playlist-row')!.click())
    await act(async () => view.querySelector('.playlist-track-row')!.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true })))
    await clickText(document.body, 'Get Info')
    expect(invokeMock).toHaveBeenCalledWith('get_track', { id: 3 })
    const name = [...view.querySelectorAll('.get-info label')].find((label) => label.textContent === 'Name')
    expect(name?.querySelector('input')?.value).toBe('Playlist Song')
  })

  it('rates a playlist track without capturing the star click for reordering', async () => {
    let song = track(1, 'Man of Stone')
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return [{ id: 'fixture', name: 'Fixture', owned: true, itemsAvailable: true, trackCount: 1 }]
      if (command === 'playlist_tracks') return { revision: 'fixture', rows: [song] }
      if (command === 'click_track_star') song = { ...song, rating: { stars: args?.stars as number, explicit: true } }
      return null
    })
    const view = await render(<App />)
    await act(async () => view.querySelector<HTMLButtonElement>('.playlist-row')!.click())
    const row = view.querySelector<HTMLElement>('.playlist-track-row')!
    const capture = vi.fn()
    row.setPointerCapture = capture
    const star = row.querySelector<HTMLButtonElement>('[aria-label="4 stars"]')!
    await act(async () => {
      star.dispatchEvent(new MouseEvent('pointerdown', { bubbles: true, button: 0 }))
      star.dispatchEvent(new MouseEvent('pointerup', { bubbles: true, button: 0 }))
      star.click()
    })
    expect(capture).not.toHaveBeenCalled()
    expect(invokeMock).toHaveBeenCalledWith('click_track_star', { id: 1, stars: 4 })
    expect(row.querySelector('.rating-stars')?.getAttribute('aria-label')).toBe('4 out of 5 stars')
    expect(invokeMock.mock.calls.some(([command]) => command === 'playlist_reorder' || command === 'play_tracks')).toBe(false)
  })

  it('keeps playlist rows and selection mounted while metadata refreshes', async () => {
    const tracks = Array.from({ length: 115 }, (_, index) => track(index + 1, `Song ${index + 1}`))
    const refreshed = deferred<typeof tracks>()
    let refreshing = false
    invokeMock.mockImplementation(async command => {
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return [{ id: 'fixture', name: 'Fixture', owned: true, itemsAvailable: true, trackCount: tracks.length }]
      if (command === 'playlist_tracks') return { revision: 'fixture', rows: refreshing ? await refreshed.promise : tracks }
      return null
    })
    const view = await render(<App />)
    await act(async () => view.querySelector<HTMLButtonElement>('.playlist-row')!.click())
    expect(view.querySelector('.status-library')?.textContent).toBe('115 tracks, 5:45 hours')
    const scroll = view.querySelector<HTMLDivElement>('.playlist-track-scroll')!
    await act(async () => {
      scroll.scrollTop = 1700
      scroll.dispatchEvent(new Event('scroll', { bubbles: true }))
    })
    const row = [...view.querySelectorAll<HTMLElement>('.playlist-track-row')].find(row => row.textContent?.includes('Song 112'))!
    await act(async () => row.click())
    refreshing = true
    await emitNativeEvent('library-changed', null)
    // Keeping the spacer height prevents the browser from clamping scrollTop to zero.
    expect(view.querySelector<HTMLElement>('.playlist-track-window')!.style.height).toBe('2300px')
    expect(row.isConnected).toBe(true)
    expect(row.classList.contains('selected')).toBe(true)
    await act(async () => refreshed.resolve(tracks.map(track => track.id === 112 ? { ...track, genre: 'Covers', durationSecs: 240 } : track)))
    expect(view.querySelector('.status-library')?.textContent).toBe('115 tracks, 5:46 hours')
    expect(row.textContent).toContain('Covers')
    expect(row.classList.contains('selected')).toBe(true)
    expect(scroll.scrollTop).toBe(1700)
  })

  it.each([false, true])('double-clicking a playlist starts the complete collection with shuffle=%s', async shuffle => {
    const tracks = [track(1, 'First'), { ...track(2, 'Disabled'), enabled: false }, track(3, 'Last')]
    invokeMock.mockImplementation(async command => {
      if (command === 'get_settings') return { ...defaultSettings, shuffle }
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return [{ id: 'fixture', name: 'Fixture', owned: true, itemsAvailable: true, trackCount: tracks.length }]
      if (command === 'playlist_tracks') return { revision: 'fixture', rows: tracks }
      if (command === 'play_tracks') return 'started'
      return null
    })
    const view = await render(<App />)
    const playlist = view.querySelector<HTMLButtonElement>('.playlist-row')!
    await act(async () => playlist.click())
    expect(invokeMock.mock.calls.some(([command]) => command === 'play_tracks')).toBe(false)
    await act(async () => playlist.dispatchEvent(new MouseEvent('dblclick', { bubbles: true })))
    expect(invokeMock).toHaveBeenCalledWith('play_tracks', {
      resources: [tracks[0], tracks[2]].map(({ uri }) => ({ id: expect.any(Number), uri })),
      startIndex: null,
    })
  })

  it('shows real shadow progress until saving finishes and keeps failures visible', async () => {
    const finished = deferred<void>()
    let sendProgress: (value: { completed: number; total: number }) => void = () => {}
    let fail = false
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'playlists_list') return [{ id: 'large', name: 'Large playlist', owned: false, itemsAvailable: false, trackCount: 2189 }]
      if (command === 'shadow_playlist') {
        sendProgress = (args!.progress as { onmessage: typeof sendProgress }).onmessage
        await finished.promise
        if (fail) throw new Error('Spotify rate limited this request')
      }
      return null
    })
    const view = await render(<App />)
    await act(async () => view.querySelector<HTMLButtonElement>('.playlist-row')!.click())
    const shadow = [...view.querySelectorAll('button')].find(b => b.textContent === 'Shadow playlist')!
    await act(async () => shadow.click())
    expect(view.textContent).toContain('Connecting to Spotify')
    expect(shadow.disabled).toBe(true)
    await act(async () => sendProgress({ completed: 50, total: 2189 }))
    expect(view.textContent).toContain('Loaded details for 50 of 2,189 songs')
    expect(view.querySelector('progress')?.value).toBe(50)
    await act(async () => sendProgress({ completed: 2189, total: 2189 }))
    expect(view.textContent).toContain('Saving shadow…')
    expect(shadow.disabled).toBe(true)
    fail = true
    await act(async () => finished.resolve())
    expect(shadow.disabled).toBe(false)
    expect(view.querySelector('.shadow-error')?.textContent).toContain('Spotify rate limited this request')
    expect(view.querySelector('progress')).toBeNull()
  })

  it('discovers and shadows personalized playlists without a URL, then refreshes without replacing playback', async () => {
    const tracks = [{ ...track(1, 'Weekly song'), id: null }]
    let shadowed = false
    let refreshFailed = false
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'discover_shadow_playlists') return [{ id: 'weekly', name: 'Discover Weekly', owner: 'spotify', account: 'me' }]
      if (command === 'shadow_playlist') { shadowed = true; return null }
      if (command === 'playlists_list') return shadowed ? [{ id: 'weekly', name: 'Discover Weekly', owned: false, owner: 'spotify', itemsAvailable: true, trackCount: 1, shadow: { account: 'me', refreshedAt: 100, attemptedAt: 100, error: refreshFailed ? { code: 'other', message: 'offline' } : null } }] : []
      if (command === 'playlist_tracks') return { revision: 'fixture', rows: tracks }
      if (command === 'refresh_shadow_playlists' && args?.force) { refreshFailed = true; throw new Error('offline') }
      if (command === 'play_tracks') return 'started'
      return null
    })
    const view = await render(<App />)
    await act(async () => [...view.querySelectorAll('button')].find(b => b.textContent === 'Shadow playlists…')!.click())
    expect(invokeMock).toHaveBeenCalledWith('discover_shadow_playlists', undefined)
    expect(document.querySelector('input[placeholder*="http"]')).toBeNull()
    await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="Shadow Discover Weekly"]')!.click())
    expect(invokeMock).toHaveBeenCalledWith('shadow_playlist', { id: 'weekly', account: 'me', progress: expect.anything() })
    await emitNativeEvent('playlists-changed', null)
    await act(async () => [...document.querySelectorAll('button')].find(b => b.textContent === 'Done')!.click())
    expect(view.textContent).toContain('Shadowed playlists')
    const row = view.querySelector<HTMLButtonElement>('.playlist-row')!
    await act(async () => row.click())
    expect(view.textContent).toContain('Shadow · read-only')
    expect(view.querySelector('.playlist-track-row.reorderable')).toBeNull()
    const song = view.querySelector<HTMLElement>('.playlist-track-row')!
    const press = (init: MouseEventInit) => song.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, detail: 2, ...init }))
    await act(async () => { press({ detail: 1 }); press({ button: 2 }); press({ shiftKey: true }) })
    expect(invokeMock.mock.calls.some(([command]) => command === 'preload_playlist_track')).toBe(false)
    await act(async () => { press({}) })
    expect(invokeMock).toHaveBeenCalledWith('preload_playlist_track', { id: 'weekly', index: 0, uri: tracks[0].uri })
    expect(invokeMock.mock.calls.some(([command]) => command === 'play_tracks')).toBe(false)
    await act(async () => song.dispatchEvent(new MouseEvent('dblclick', { bubbles: true })))
    expect(invokeMock.mock.calls.filter(([command]) => command === 'play_tracks')).toHaveLength(1)
    await act(async () => [...view.querySelectorAll('button')].find(b => b.textContent === 'Refresh shadow')!.click())
    await emitNativeEvent('playlists-changed', null)
    expect(view.textContent).toContain('Cached tracks kept')
    expect(view.textContent).toContain('Weekly song')
    expect(invokeMock.mock.calls.filter(([command]) => command === 'play_tracks')).toHaveLength(1)
    expect(invokeMock.mock.calls.some(([command]) => ['playlist_add', 'playlist_remove', 'playlist_reorder'].includes(command))).toBe(false)
  })

  describe('adding from a shadowed playlist', () => {
    const songs = ['One', 'Two', 'Three'].map((name, index) => ({ ...track(index + 1, name), id: null }))
    const openShadow = async (rows: () => unknown) => {
      invokeMock.mockImplementation(async (command) => {
        if (command === 'get_settings') return defaultSettings
        if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
        if (command === 'spotify_sync_status') return spotifyStatus()
        if (command === 'lastfm_state') return { available: false, connected: false }
        if (command === 'lastfm_import_state') return idleLastFmImport()
        if (command === 'playlists_list') return [
          { id: 'weekly', name: 'Weekly', owned: false, owner: 'spotify', itemsAvailable: true, trackCount: 3, shadow: { account: 'me', refreshedAt: 100, attemptedAt: 100, error: null } },
          { id: 'mine', name: 'Mine', owned: true, owner: 'me', contains: false, itemsAvailable: true, trackCount: 3 },
        ]
        if (command === 'playlist_tracks') return rows()
        return null
      })
      const view = await render(<App />)
      await act(async () => [...view.querySelectorAll<HTMLButtonElement>('.playlist-row')].find((row) => row.textContent?.includes('Weekly'))!.click())
      const row = (name: string) => [...view.querySelectorAll<HTMLElement>('.playlist-track-row')].find((item) => item.getAttribute('aria-label')?.startsWith(name))!
      await waitFor(() => expect(row('One')).toBeTruthy())
      await act(async () => row('One').click())
      await act(async () => row('Three').dispatchEvent(new MouseEvent('click', { bubbles: true, metaKey: true })))
      const openMenu = async (name: string) => act(async () => row(name).dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true })))
      const names = () => [...view.querySelectorAll('.playlist-track-row.selected')].map((item) => item.getAttribute('aria-label')?.split(' by ')[0])
      return { view, row, openMenu, names }
    }

    it('adds the selection to an owned playlist and keeps it selected', async () => {
      const { view, openMenu, names } = await openShadow(() => ({ revision: 'a', rows: songs }))
      await openMenu('Three')
      await clickText(document.body, 'Add to Playlist…')
      const target = [...document.querySelectorAll<HTMLButtonElement>('.playlist-popover-list button')].find((item) => item.textContent?.includes('Mine'))!
      await act(async () => target.click())
      expect(invokeMock).toHaveBeenCalledWith('playlist_add', { id: 'mine', uris: [songs[0].uri, songs[2].uri] })
      await emitNativeEvent('playlists-changed', null)
      await clickText(document.body, 'Done')
      expect(names()).toEqual(['One', 'Three'])
      expect(view.querySelector('.playlist-popover')).toBeNull()
    })

    it('keeps an open menu on its tracks when a background refresh moves them', async () => {
      const refreshed = deferred<unknown>()
      let refreshing = false
      const { openMenu, names } = await openShadow(() => refreshing ? refreshed.promise : { revision: 'a', rows: songs })
      await openMenu('Three')
      refreshing = true
      await emitNativeEvent('playlists-changed', null)
      expect(names()).toEqual(['One', 'Three'])
      const added = { ...track(9, 'New'), id: null }
      await act(async () => refreshed.resolve({ revision: 'b', rows: [added, songs[2], songs[1], songs[0]] }))
      expect(names()).toEqual(['Three', 'One'])
      await clickText(document.body, 'Add to Library')
      expect(invokeMock).toHaveBeenCalledWith('add_spotify_tracks', { uris: [songs[2].uri, songs[0].uri] })
    })

    describe('dragging onto the sidebar', () => {
      const pointer = (target: EventTarget, type: string, x: number, y: number) => act(async () => { target.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, button: 0, buttons: type === 'pointerup' ? 0 : 1, clientX: x, clientY: y })) })
      const over = (element: Element | null) => { document.elementFromPoint = () => element }
      const playlistRow = (view: Element, name: string) => [...view.querySelectorAll('.playlist-row')].find((item) => item.textContent?.includes(name))!
      const added = () => invokeMock.mock.calls.filter(([command]) => command === 'playlist_add')
      afterEach(() => { Reflect.deleteProperty(document, 'elementFromPoint') })

      it('adds the selection to an owned playlist without opening it', async () => {
        const { view, row, names } = await openShadow(() => ({ revision: 'a', rows: songs }))
        const mine = playlistRow(view, 'Mine')
        await pointer(row('Three'), 'pointerdown', 300, 100)
        over(mine)
        await pointer(window, 'pointermove', 40, 200)
        expect(mine.classList.contains('active')).toBe(true)
        expect(view.querySelector('.playlist-drag-label')?.textContent).toBe('2 tracks')
        // The release and the click it causes arrive together.
        await act(async () => {
          window.dispatchEvent(new MouseEvent('pointerup', { clientX: 40, clientY: 200 }))
          ;(mine as HTMLButtonElement).click()
          row('Three').dispatchEvent(new MouseEvent('dblclick', { bubbles: true }))
        })
        expect(added()).toEqual([['playlist_add', { id: 'mine', uris: [songs[0].uri, songs[2].uri] }]])
        expect(names()).toEqual(['One', 'Three'])
        expect(view.querySelector('.playlist-drag-label')).toBeNull()
        expect(invokeMock.mock.calls.some(([command]) => command === 'play_tracks')).toBe(false)
      })

      it('adds from a reorderable playlist without reordering it, even when the selection is split', async () => {
        const { view, row } = await openShadow(() => ({ revision: 'a', rows: songs }))
        const mine = playlistRow(view, 'Mine')
        await act(async () => (mine as HTMLButtonElement).click())
        await waitFor(() => expect(row('One').classList.contains('reorderable')).toBe(true))
        await act(async () => row('One').click())
        await act(async () => row('Three').dispatchEvent(new MouseEvent('click', { bubbles: true, metaKey: true })))
        row('Three').setPointerCapture = vi.fn()
        over(row('Two'))
        await pointer(row('Three'), 'pointerdown', 300, 100)
        await pointer(row('Three'), 'pointermove', 300, 80)
        expect(view.querySelector('.playlist-drag-label')).toBeNull()
        over(mine)
        await pointer(row('Three'), 'pointermove', -40, 200)
        expect(view.querySelector('.playlist-drag-label')?.textContent).toBe('2 tracks')
        await pointer(row('Three'), 'pointerup', -40, 200)
        expect(added()).toEqual([['playlist_add', { id: 'mine', uris: [songs[0].uri, songs[2].uri] }]])
        expect(invokeMock.mock.calls.some(([command]) => command === 'playlist_reorder')).toBe(false)
        expect(view.textContent).not.toContain('contiguous')
      })

      it('ignores small movements, Escape, and playlists that cannot be edited', async () => {
        const { view, row } = await openShadow(() => ({ revision: 'a', rows: songs }))
        const mine = playlistRow(view, 'Mine')
        over(mine)
        await pointer(row('Three'), 'pointerdown', 300, 100)
        await pointer(window, 'pointermove', 301, 101)
        await pointer(window, 'pointerup', 301, 101)
        await pointer(row('Three'), 'pointerdown', 300, 100)
        await pointer(window, 'pointermove', 40, 200)
        await act(async () => { window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true })) })
        expect(view.querySelector('.playlist-drag-label')).toBeNull()
        await pointer(window, 'pointerup', 40, 200)
        const shadow = view.querySelector('.playlist-row.active')!
        over(shadow)
        await pointer(row('Three'), 'pointerdown', 300, 100)
        await pointer(window, 'pointermove', 40, 200)
        await pointer(window, 'pointerup', 40, 200)
        expect(added()).toEqual([])
      })
    })

    it('closes the menu when a refresh removes its track', async () => {
      let rows = songs
      const { view, openMenu, names } = await openShadow(() => ({ revision: String(rows.length), rows }))
      await openMenu('Three')
      rows = songs.slice(0, 2)
      await emitNativeEvent('playlists-changed', null)
      expect(view.querySelector('[role="menu"]')).toBeNull()
      expect(names()).toEqual(['One'])
    })
  })

  it('adds Spotify search albums and tracks to the library from their menus', async () => {
    const onAdd = vi.fn(async () => {})
    const onAddTrack = vi.fn(async () => {})
    const results = {
      artists: { items: [], total: 0, nextOffset: null },
      albums: { items: [{ uri: 'spotify:album:a', name: 'Album A', artist: 'Artist', year: null, imageUrl: null, albumType: 'album', inLibrary: false }], total: 1, nextOffset: null },
      tracks: { items: [{ uri: 'spotify:track:t', name: 'Track T', artist: 'Artist', album: 'Album A', albumUri: null, imageUrl: null, durationSecs: 60, inLibrary: false }], total: 1, nextOffset: null },
    } as unknown as React.ComponentProps<typeof SpotifySearch>['results']
    const view = await render(<SpotifySearch query="a" searching={false} results={results} playingUri={null} onAdd={onAdd} onAddTrack={onAddTrack} onRemoveTrack={async () => {}} onPlay={() => {}} onPlaylist={() => {}} onClose={() => {}} onError={() => {}} />)
    const add = async (name: string) => {
      const row = [...view.querySelectorAll('.spotify-row')].find((item) => item.querySelector('strong')?.textContent === name)!
      await act(async () => row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true })))
      const item = [...view.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')].find((button) => button.textContent === 'Add to Library')!
      const { disabled } = item
      await act(async () => item.click())
      return disabled
    }
    expect(await add('Album A')).toBe(false)
    expect(onAdd).toHaveBeenCalledOnce()
    expect(await add('Track T')).toBe(false)
    expect(onAddTrack).toHaveBeenCalledWith('spotify:track:t')
    expect(await add('Track T')).toBe(true)
  })

  it('blocks position edits until a changed playlist has reloaded', async () => {
    const rows = ['One', 'Two'].map((name, index) => track(index + 1, name))
    const reloaded = deferred<unknown>()
    let changed = false
    invokeMock.mockImplementation(async (command) => {
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return [{ id: 'mine', name: 'Mine', owned: true, itemsAvailable: true, trackCount: 2 }]
      if (command === 'playlist_tracks') return changed ? reloaded.promise : { revision: 'a', rows }
      return null
    })
    const view = await render(<App />)
    await act(async () => view.querySelector<HTMLButtonElement>('.playlist-row')!.click())
    await act(async () => view.querySelector<HTMLElement>('.playlist-track-row')!.click())
    const remove = () => view.querySelector<HTMLButtonElement>('.playlist-header button')!.disabled
    expect(remove()).toBe(false)
    changed = true
    await emitNativeEvent('playlists-changed', null)
    expect(view.querySelectorAll('.playlist-track-row')).toHaveLength(2)
    expect(remove()).toBe(true)
    expect(view.querySelector('.playlist-track-row.reorderable')).toBeNull()
    await act(async () => reloaded.resolve({ revision: 'b', rows: [rows[1], rows[0]] }))
    expect(remove()).toBe(false)
    expect(view.querySelector('.playlist-track-row.selected')?.getAttribute('aria-label')).toContain('One')
  })

  it('deletes the open playlist without reporting a load error', async () => {
    const mine = { id: 'mine', name: 'Mine', owned: true, itemsAvailable: true, trackCount: 1 }
    const sidebar = deferred<typeof mine[]>()
    let deleted = false
    let lists = 0
    invokeMock.mockImplementation(async (command) => {
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return !deleted ? [mine] : lists++ ? [] : sidebar.promise
      if (command === 'playlist_tracks') {
        if (deleted) throw 'Unknown playlist mine'
        return { revision: 'a', rows: [track(1, 'One')] }
      }
      return null
    })
    const view = await render(<App />)
    await act(async () => view.querySelector<HTMLButtonElement>('.playlist-row')!.click())
    expect(view.querySelectorAll('.playlist-track-row')).toHaveLength(1)
    deleted = true
    await emitNativeEvent('playlists-changed', null)
    expect(view.textContent).not.toContain('Couldn’t load this playlist')
    expect(lists).toBeGreaterThan(1)
    await act(async () => sidebar.resolve([]))
    expect(view.querySelector('.playlist-header')).toBeNull()
    expect(view.textContent).not.toContain('Couldn’t load this playlist')
  })

  it('offers an album or several selected albums to a playlist from the browser', async () => {
    const tracks = [{ ...track(1, 'A1'), album: 'A' }, { ...track(2, 'B1'), album: 'B' }, { ...track(3, 'C1'), album: 'C' }]
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'browse') {
        const { albums } = (args as { sel: { albums: string[] } }).sel
        const shown = tracks.filter((item) => !albums.length || albums.includes(item.album))
        return { facets: { genres: ['Rock'], artists: ['Artist'], albums: ['A', 'B', 'C'] }, tracks: shown, albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false, counts: { tracks: shown.length, totalSecs: 1, perSource: { music: 3, podcasts: 0, audiobooks: 0 } } }
      }
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return [{ id: 'mine', name: 'Mine', owned: true, itemsAvailable: true, trackCount: 0 }]
      return null
    })
    const view = await render(<App />)
    const album = (name: string) => view.querySelector<HTMLButtonElement>(`[data-facet="alb"] button[title="${name}"]`)!
    await waitFor(() => expect(album('A')).not.toBeNull())
    const add = async (name: string) => {
      await act(async () => album(name).dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true })))
      await clickText(view, 'Add to Playlist…')
      await act(async () => document.querySelector<HTMLButtonElement>('.playlist-popover-list button')!.click())
      await clickText(document.body, 'Done')
    }
    await act(async () => album('A').click())
    await add('C')
    expect(invokeMock).toHaveBeenCalledWith('playlist_add', { id: 'mine', uris: [tracks[2].uri] })
    await act(async () => album('B').dispatchEvent(new MouseEvent('click', { bubbles: true, metaKey: true })))
    await add('A')
    expect(invokeMock).toHaveBeenCalledWith('playlist_add', { id: 'mine', uris: [tracks[0].uri, tracks[1].uri] })
  })

  it('starts one read per playlist click and ignores a superseded response', async () => {
    const first = deferred<Track[]>()
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return ['first', 'second'].map(id => ({ id, name: id, owned: true, itemsAvailable: true, trackCount: 1 }))
      if (command === 'playlist_tracks') return { revision: 'fixture', rows: args?.id === 'first' ? await first.promise : [track(2, 'Second')] }
      if (command === 'play_tracks') return 'started'
      return null
    })
    const view = await render(<App />)
    const buttons = view.querySelectorAll<HTMLButtonElement>('.playlist-row')
    const reads = () => invokeMock.mock.calls.filter(([command]) => command === 'playlist_tracks')
    await act(async () => {
      buttons[0].click()
      expect(reads()).toHaveLength(1)
    })
    await act(async () => buttons[1].click())
    expect(reads()).toHaveLength(2)
    const title = () => view.querySelector('.playlist-track-row')?.getAttribute('aria-label')
    expect(title()).toContain('Second')
    await act(async () => first.resolve([track(1, 'First')]))
    expect(title()).toContain('Second')
  })

  it('keeps playlist previews noninteractive until the complete list arrives', async () => {
    const full = deferred<Track[]>()
    let preview!: { onmessage: (rows: Track[]) => void }
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return [{ id: 'large', name: 'Large', owned: true, itemsAvailable: true, trackCount: 10000 }]
      if (command === 'playlist_tracks') {
        preview = args?.preview as typeof preview
        return { revision: 'large', rows: await full.promise }
      }
      return null
    })
    const view = await render(<App />)
    await act(async () => view.querySelector<HTMLButtonElement>('.playlist-row')!.click())
    await act(async () => preview.onmessage([track(1, 'First')]))
    const list = view.querySelector('.playlist-track-window')!
    expect(list.hasAttribute('inert')).toBe(true)
    expect(list.querySelector('.playlist-track-row')?.getAttribute('aria-setsize')).toBe('10000')
    expect(view.querySelector('.playlist-end-drop')).toBeNull()
    await act(async () => full.resolve(Array(10000).fill(track(1, 'First'))))
    expect(list.hasAttribute('inert')).toBe(false)
    expect(view.querySelector('.playlist-end-drop')).not.toBeNull()
    await act(async () => preview.onmessage([track(2, 'Late')]))
    expect(list.querySelector('.playlist-track-row')?.getAttribute('aria-label')).toContain('First')
  })

  it('uses native positions for duplicate playlist occurrences before and after sorting', async () => {
    const queue = { id: 'list', generation: 3, metadata: 5 }
    const rows = [track(1, 'Zulu'), track(2, 'Alpha'), track(1, 'Zulu')]
    invokeMock.mockImplementation(async (command) => {
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return [{ id: 'list', name: 'List', owned: true, itemsAvailable: true, trackCount: 3 }]
      if (command === 'playlist_tracks') return { revision: 'r', rows, queue }
      if (command === 'playlist_order') return [1, 0, 2]
      if (command === 'play_tracks') return 'started'
      return null
    })
    const view = await render(<App />)
    const sidebar = view.querySelector<HTMLButtonElement>('.playlist-row')!
    const play = async (element: Element) => {
      await act(async () => element.dispatchEvent(new MouseEvent('dblclick', { bubbles: true })))
      return invokeMock.mock.calls.filter(([command]) => command === 'play_tracks').at(-1)?.[1]
    }
    await act(async () => sidebar.click())
    expect(await play(view.querySelector('[data-upstream-index="2"]')!)).toEqual({ playlistQueue: queue, startIndex: 2 })
    expect(await play(sidebar)).toEqual({ playlistQueue: queue, startIndex: null })
    await act(async () => view.querySelector<HTMLButtonElement>('.playlist-track-header [data-column="name"]')!.click())
    expect(invokeMock).toHaveBeenCalledWith('playlist_order', { queue, sort: { column: 'name', desc: false, ignoreLeadingThe: false } })
    expect(await play(view.querySelector('[data-upstream-index="1"]')!)).toEqual({
      playlistQueue: { ...queue, positions: [1, 0, 2] }, startIndex: 0,
    })
    expect(await play(view.querySelector('[data-upstream-index="2"]')!)).toEqual({
      playlistQueue: { ...queue, positions: [1, 0, 2] }, startIndex: 2,
    })
  })

  it.each(['direct', 'advanced', 'superseded', 'replaced', 'cancel', 'step', 'remount'])('guards sorted playlist authorization retries (%s)', async scenario => {
    const advanced = scenario !== 'direct'
    const delayed = scenario === 'superseded' || scenario === 'replaced' || scenario === 'step'
    const lookup = deferred<typeof prompt | null>()
    let reads = 0
    const queue = { id: 'list', generation: 3, metadata: 5 }
    const rows = [track(1, 'Zulu'), track(2, 'Alpha'), track(1, 'Zulu')]
    let authorized = false
    let channel: { onmessage: (event: MainEvent) => void }
    const target = rows[advanced ? 1 : 2]
    const prompt = { reason: 'missing' as const, message: 'Authorize playback', targetTrackId: target.id, targetTrackUri: target.uri }
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'subscribe_main_events') { channel = args?.channel as typeof channel; return 1 }
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: authorized }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return [{ id: 'list', name: 'List', owned: true, itemsAvailable: true, trackCount: 3 }]
      if (command === 'playlist_tracks') { ++reads; return { revision: 'r', rows, queue } }
      if (command === 'playlist_order') return [1, 0, 2]
      if (command === 'pending_playback') return args?.cancel || (!reads && scenario !== 'remount') ? null : delayed ? lookup.promise : prompt
      if (command === 'play_tracks') return authorized || advanced ? 'started' : { playbackAuthorizationRequired: prompt }
      return null
    })
    const view = await render(<App />)
    if (scenario === 'remount') {
      await waitFor(() => expect(view.querySelector('.playback-authorization')).not.toBeNull())
      expect(reads).toBe(0)
      return
    }
    await act(async () => view.querySelector<HTMLButtonElement>('.playlist-row')!.click())
    await act(async () => view.querySelector<HTMLButtonElement>('.playlist-track-header [data-column="name"]')!.click())
    await act(async () => view.querySelector('[data-upstream-index="2"]')!.dispatchEvent(new MouseEvent('dblclick', { bubbles: true })))
    if (advanced) await act(async () => channel.onmessage({ type: 'playbackAuthorizationRequired', payload: prompt }))
    if (delayed) {
      expect(reads).toBe(1)
      if (scenario === 'step') {
        const playing = (row: Track) => channel.onmessage({ type: 'playerState', payload: {
          trackId: row.id, uri: row.uri, name: row.name, artist: row.artist, album: row.album,
          elapsed: 0, durationSecs: 180, external: false, isPlaying: true, shuffle: false,
        } })
        await act(async () => playing(rows[0]))
        await act(async () => view.querySelector<HTMLButtonElement>('button[aria-label="Next track"]')!.click())
        expect(invokeMock.mock.calls.some(([command]) => command === 'player_next')).toBe(true)
        await act(async () => playing(rows[1]))
      }
      if (scenario === 'superseded') {
        await act(async () => view.querySelector('[data-upstream-index="1"]')!.dispatchEvent(new MouseEvent('dblclick', { bubbles: true })))
      }
      await act(async () => lookup.resolve(scenario === 'replaced' ? null : prompt))
      expect(view.querySelector('.playback-authorization')).toBeNull()
      authorized = true
      await emitNativeEvent('connection-changed', null)
      expect(invokeMock.mock.calls.filter(([command]) => command === 'play_tracks')).toHaveLength(scenario === 'superseded' ? 2 : 1)
      return
    }
    await waitFor(() => expect(view.querySelector('.playback-authorization')).not.toBeNull())
    if (scenario === 'cancel') {
      await act(async () => view.querySelector<HTMLButtonElement>('.playback-authorization button[type="button"]')!.click())
      expect(invokeMock).toHaveBeenCalledWith('pending_playback', { cancel: true })
      expect(view.querySelector('.playback-authorization')).toBeNull()
    }
    authorized = true
    await emitNativeEvent('connection-changed', null)
    const calls = invokeMock.mock.calls.filter(([command]) => command === 'play_tracks')
    expect(calls).toHaveLength(1)
    expect(reads).toBe(1)
    expect(calls[0][1]).toEqual({ playlistQueue: { ...queue, positions: [1, 0, 2] }, startIndex: 2 })
  })

  it('ignores a late playlist start after a newer double-click', async () => {
    const first = deferred<Track[]>()
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return ['first', 'second'].map(id => ({ id, name: id, owned: true, itemsAvailable: true, trackCount: 1 }))
      if (command === 'playlist_tracks') return { revision: 'fixture', rows: args?.id === 'first' ? await first.promise : [track(2, 'Second')] }
      if (command === 'play_tracks') return 'started'
      return null
    })
    const view = await render(<App />)
    const playlists = view.querySelectorAll('.playlist-row')
    await act(async () => playlists[0].dispatchEvent(new MouseEvent('dblclick', { bubbles: true })))
    await act(async () => playlists[1].dispatchEvent(new MouseEvent('dblclick', { bubbles: true })))
    await act(async () => first.resolve([track(1, 'First')]))
    const plays = invokeMock.mock.calls.filter(([command]) => command === 'play_tracks')
    expect(plays).toHaveLength(1)
    expect(plays[0][1]).toEqual({ resources: [{ id: 2, uri: track(2, 'Second').uri }], startIndex: null })
  })

  it('windows playlist rows while retaining duplicate positions, range selection, playback, and drag indices', async () => {
    let reads = 0
    const tracks = Array.from({ length: 4000 }, (_, index) => ({ ...track(index, `Track ${index % 100}`), id: null, uri: `spotify:track:${index % 100}` }))
    invokeMock.mockImplementation(async command => {
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: true, needsReauth: false, playbackAuthorized: true }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return [{ id: 'fixture', name: 'Fixture', owned: true, itemsAvailable: true, trackCount: tracks.length }]
      if (command === 'playlist_tracks') return { revision: 'fixture', rows: tracks, queue: ++reads === 1 ? undefined : { id: 'fixture', generation: 5, metadata: 0 } }
      if (command === 'play_tracks') return 'started'
      return null
    })
    const view = await render(<App />)
    await act(async () => view.querySelector<HTMLButtonElement>('.playlist-row')!.click())
    const row = (index: number) => view.querySelector<HTMLElement>(`[data-upstream-index="${index}"]`)!
    expect(view.querySelectorAll('.playlist-track-row').length).toBeLessThan(100)
    expect(row(0).getAttribute('aria-setsize')).toBe('4000')
    await act(async () => { row(0).focus(); key(row(0), 'End'); await new Promise(requestAnimationFrame) })
    expect(document.activeElement).toBe(row(3999))
    expect(row(3999).getAttribute('aria-posinset')).toBe('4000')
    await act(async () => key(row(3999), 'Enter'))
    const play = invokeMock.mock.calls.find(([command]) => command === 'play_tracks')![1]!
    expect(play.startIndex).toBe(3999)
    expect(play.resources).toHaveLength(4000)
    const resources = play.resources as { id: number; uri: string }[]
    expect(resources[3999].uri).toBe(resources[99].uri)
    expect(resources[3999].id).not.toBe(resources[99].id)
    await act(async () => { key(row(3999), 'Home', { shiftKey: true }); await new Promise(requestAnimationFrame) })
    expect(document.activeElement).toBe(row(0))
    const confirm = vi.spyOn(window, 'confirm').mockReturnValue(true)
    try {
      await act(async () => view.querySelector<HTMLButtonElement>('.playlist-header button')!.click())
      expect(reads).toBe(2)
      expect(invokeMock.mock.calls.some(([command]) => command === 'playlist_remove')).toBe(false)
      await act(async () => view.querySelector<HTMLButtonElement>('.playlist-header button')!.click())
      expect(invokeMock).toHaveBeenCalledWith('playlist_remove', { id: 'fixture', generation: 5, indices: Array.from({ length: 4000 }, (_, index) => index) })
    } finally { confirm.mockRestore() }
    const scroll = view.querySelector<HTMLElement>('.playlist-track-scroll')!
    await act(async () => { scroll.scrollTop = 40_000; scroll.dispatchEvent(new Event('scroll')) })
    const dragged = row(2000)
    dragged.setPointerCapture = vi.fn()
    view.querySelector<HTMLElement>('.playlist-track-window')!.getBoundingClientRect = () => ({ top: -40_000, height: 80_000 }) as DOMRect
    const pointer = (type: string, clientY: number) => dragged.dispatchEvent(new MouseEvent(type, { bubbles: true, button: 0, clientY }))
    await act(async () => pointer('pointerdown', 0))
    await act(async () => pointer('pointermove', 40))
    await act(async () => pointer('pointerup', 40))
    expect(invokeMock).toHaveBeenCalledWith('playlist_reorder', { id: 'fixture', generation: 5, rangeStart: 2000, insertBefore: 2002, rangeLength: 1 })
    expect(view.querySelectorAll('.playlist-track-row').length).toBeLessThan(100)
  })

  it('hides only the keys of an input method', async () => {
    const seen: string[] = []
    const view = await render(<input onKeyDown={({ key }) => seen.push(key)} />)
    const input = view.querySelector('input')!
    // Typing a word, confirming it as WebKit does, and going on.
    for (const composing of [{ isComposing: true }, { keyCode: 229 }]) for (const value of ['a', ' ', 'Enter', 'Escape']) key(input, value, composing)
    expect(seen).toEqual([])
    for (const value of ['Enter', 'Escape', ' ', 's']) key(input, value)
    expect(seen).toEqual(['Enter', 'Escape', ' ', 's'])
  })

  it('focuses menu items and restores the trigger on Escape', async () => {
    function Harness() {
      const [open, setOpen] = useState(false)
      return <><button onClick={() => setOpen(true)}>Actions</button>{open && <ContextMenu x={0} y={0} onClose={() => setOpen(false)}><button>Open album</button><button>Remove</button></ContextMenu>}</>
    }
    const view = await render(<Harness />)
    const trigger = view.querySelector('button')!
    trigger.focus()
    await act(async () => trigger.click())
    const menu = view.querySelector<HTMLElement>('[role="menu"]')!
    const item = menu.querySelector<HTMLElement>('[role="menuitem"]')!
    expect(document.activeElement).toBe(item)
    await act(async () => { key(item, 'Escape') })
    expect(view.querySelector('[role="menu"]')).toBeNull()
    expect(document.activeElement).toBe(trigger)
  })

  it('renders the virtual import queue as named buttons and moves Tab into the loaded mapping', async () => {
    const { state, queue, pages } = importerFixtures()
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: queue.map((item) => item.page === 2 ? { ...item, status: 'skipped' } : item), total: queue.length, nextCursor: null }
      if (command === 'lastfm_import_page') return pages.get(Number(args?.batchId))
      if (command === 'metadata_values') return { genres: [], artists: [], albums: [] }
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelectorAll<HTMLButtonElement>('[data-import-nav="queue"]')).toHaveLength(2))
    await waitFor(() => expect(view.textContent).toContain('Release One'))

    let queueRows = [...view.querySelectorAll<HTMLButtonElement>('[data-import-nav="queue"]')]
    expect(queueRows[0].getAttribute('aria-label')).toContain('Batch 1 of 2')
    expect(queueRows[0].getAttribute('aria-current')).toBe('true')
    expect(queueRows[1].getAttribute('aria-label')).toContain('skipped')
    expect(queueRows[1].querySelector('.import-queue-copy small')?.textContent).toBe('Artist · 1 track · skipped')
    expect(view.querySelectorAll('.import-queue-select input[type="checkbox"]')).toHaveLength(2)
    expect(view.querySelector('.import-status-dot')).toBeNull()
    expect(invokeMock.mock.calls.some(([command, args]) => command === 'lastfm_import_page' && args?.batchId === 2 && args.prepareOnly === true)).toBe(true)

    const filter = view.querySelector<HTMLInputElement>('input[aria-label="Filter import queue"]')!
    expect(filter.placeholder).toBe('Filter')
    const reviewRow = view.querySelector('[data-import-nav="source"][data-import-row="1"]')
    // Hold the next task until we have inspected the input-only render.
    vi.useFakeTimers()
    try {
      await typeInput(filter, 'Release Two')
      expect(view.querySelectorAll<HTMLButtonElement>('[data-import-nav="queue"]')).toHaveLength(2)
      expect(view.querySelector('[data-import-nav="source"][data-import-row="1"]')).toBe(reviewRow)
      await act(async () => { vi.advanceTimersByTime(0) })
    } finally {
      vi.useRealTimers()
    }
    await waitFor(() => expect(view.querySelectorAll<HTMLButtonElement>('[data-import-nav="queue"]')).toHaveLength(1))
    expect(view.querySelector<HTMLButtonElement>('[data-import-nav="queue"]')?.textContent).toContain('Release Two')
    await typeInput(filter, '')
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 110)) })
    await waitFor(() => expect(view.querySelectorAll<HTMLButtonElement>('[data-import-nav="queue"]')).toHaveLength(2))
    queueRows = [...view.querySelectorAll<HTMLButtonElement>('[data-import-nav="queue"]')]

    queueRows[0].focus()
    const tab = key(queueRows[0], 'Tab')
    expect(tab.defaultPrevented).toBe(true)
    expect(document.activeElement).toBe(view.querySelector('[data-import-nav="source"][data-import-row="0"]'))

    await act(async () => queueRows[1].click())
    await waitFor(() => expect(view.textContent).toContain('Release Two'))
    expect(queueRows[1].getAttribute('aria-current')).toBe('true')
    expect(document.activeElement).toBe(queueRows[1])

    await typeInput(filter, 'Release Two')
    await act(async () => key(filter, 'Enter'))
    await waitFor(() => expect(view.querySelectorAll<HTMLButtonElement>('[data-import-nav="queue"]')).toHaveLength(1))
    const releaseOneLoads = () => invokeMock.mock.calls.filter(([command, args]) => command === 'lastfm_import_page' && args?.batchId === 1).length
    const beforeApply = releaseOneLoads()
    await act(async () => [...view.querySelectorAll('button')].find((button) => button.textContent === 'Accept')!.click())
    await waitFor(() => expect(invokeMock.mock.calls.some(([command, args]) => command === 'lastfm_import_apply' && args?.batchId === 2)).toBe(true))
    expect(releaseOneLoads()).toBe(beforeApply)
  })

  it('shows preparation progress until the initial queue and batch finish loading', async () => {
    const fixtures = importerFixtures()
    const state = deferred<unknown>()
    const page = deferred<unknown>()
    invokeMock.mockImplementation(async (command) => {
      if (command === 'lastfm_import_state') return state.promise
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [fixtures.queue[0]], total: 1, nextCursor: null }
      if (command === 'lastfm_import_page') return page.promise
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    expect(view.textContent).toContain('Loading Last.fm tracks and preparing batches…')
    expect(view.querySelector('.import-intent-checks')).toBeNull()
    await act(async () => state.resolve(fixtures.state))
    expect(view.querySelector('.import-spinner')).not.toBeNull()
    expect(view.textContent).not.toContain('Import your complete Last.fm history')
    await act(async () => page.resolve(fixtures.pages.get(1)))
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One'))
    expect(view.querySelector('.import-spinner')).toBeNull()
    expect(invokeMock.mock.calls.some(([command]) => command === 'start_lastfm_import')).toBe(false)
  })

  it.each(['downloading', 'aggregating', 'disconnected', 'error'])('keeps setup controls out of the %s state', async (phase) => {
    const fixtures = importerFixtures()
    let fail = phase === 'error'
    invokeMock.mockImplementation(async (command) => {
      if (command === 'lastfm_import_state') {
        if (fail) throw new Error('Could not read import state')
        return { ...fixtures.state, phase: phase === 'disconnected' ? null : phase === 'error' ? 'done' : phase, username: phase === 'disconnected' ? null : fixtures.state.username }
      }
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [], total: 0, nextCursor: null }
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    const title = phase === 'downloading' ? 'Importing Last.fm tracks…' : phase === 'aggregating' ? 'Preparing Last.fm review batches…' : phase === 'disconnected' ? 'Last.fm isn’t connected' : 'Couldn’t load Last.fm batches'
    await waitFor(() => expect(view.textContent).toContain(title))
    expect(view.querySelector('.import-intent-checks')).toBeNull()
    expect(view.textContent).not.toContain('Start import')
    if (phase === 'error') {
      fail = false
      await act(async () => [...view.querySelectorAll('button')].find((button) => button.textContent === 'Try again')!.click())
      await waitFor(() => expect(view.querySelector('.import-empty')?.textContent).toContain('Import complete'))
    }
  })

  it('loads offscreen queue labels by revision and keeps selection global across racing searches', async () => {
    const { state, queue, pages } = importerFixtures()
    const rows = Array.from({ length: 500 }, (_, i) => ({ ...queue[0], page: i + 1, album: 'Release ' + (i + 1) }))
    const earlier = deferred<unknown>()
    const windows: number[][] = []
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return state
      if (command === 'lastfm_import_queue') {
        const request = args?.view as { kind: string; revision: number; query: string; pages: number[] }
        if (request.kind === 'focus') return { revision: 4, items: [], cursor: { selected: 1, previous: null, next: 2 } }
        if (request.kind === 'open') return { revision: 4, cursor: { selected: 1, previous: 500, next: 2 }, index: rows.map(item => [item.page, 3]), items: rows.slice(0, 64) }
        expect(request.revision).toBe(4)
        if (request.kind === 'sort') return { revision: 4, order: rows.map(row => row.page).reverse(), items: [] }
        if (request.kind === 'filter') {
          if (request.query === 'old') return earlier.promise
          expect(request).toMatchObject({ selected: 1 })
          return { revision: 4, cursor: { selected: 499, previous: 400, next: 499 }, matches: [400, 499], items: [rows[399], rows[498]] }
        }
        windows.push(request.pages)
        return { revision: 4, items: request.pages.map(id => rows[id - 1]) }
      }
      if (command === 'lastfm_import_page') return { ...pages.get(1)!, batchId: args?.batchId }
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    const all = () => view.querySelector<HTMLInputElement>('input[aria-label="Select all filtered batches"]')!
    await waitFor(() => expect(all()?.parentElement?.textContent).toContain('500 results'))
    await act(async () => all().click())
    expect(view.textContent).toContain('Combine selected (500)')
    const list = view.querySelector<HTMLElement>('.import-queue-list')!
    await act(async () => { list.scrollTop = 57 * 300; list.dispatchEvent(new Event('scroll')) })
    await waitFor(() => expect(list.textContent).toContain('Release 301'))
    expect(windows[0].length).toBeLessThanOrEqual(96)
    const sort = [...view.querySelectorAll<HTMLButtonElement>('[aria-label="Queue sort"] button')]
    await act(async () => sort[1].click())
    await waitFor(() => expect(list.querySelector('[aria-current="true"]')?.getAttribute('aria-label')).toContain('Batch 500 of 500'))
    const input = view.querySelector<HTMLInputElement>('input[aria-label="Filter import queue"]')!
    const search = async (text: string) => {
      await typeInput(input, text)
      await act(async () => key(input, 'Enter'))
    }
    await search('old')
    await search('new')
    expect(invokeMock.mock.calls.some(([cmd, args]) => cmd === 'lastfm_import_queue' && args?.view?.kind === 'focus' && args.view.query === 'new')).toBe(false)
    await act(async () => earlier.resolve({ revision: 4, matches: [1], items: [rows[0]] }))
    await waitFor(() => expect(all().parentElement?.textContent).toContain('2 results'))
    expect(all().checked).toBe(true)
    await act(async () => all().click())
    expect(view.textContent).toContain('Combine selected (498)')
    await act(async () => list.querySelector<HTMLButtonElement>('[data-import-nav="queue"]')!.click())
    expect(invokeMock.mock.calls.some(([command, args]) => command === 'lastfm_import_page' && args?.album === 'Release 499' && args?.batchId === 499)).toBe(true)
  })

  it('filters by the states as they are on screen, again after a change of language', async () => {
    const { state, queue, pages } = importerFixtures()
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return state
      if (command === 'lastfm_import_queue') {
        const { kind, states } = args!.view as { kind: string; states: Record<string, string> }
        const cursor = { selected: 1, previous: null, next: null }
        if (kind === 'open') return { revision: 1, cursor, index: queue.map(({ page }) => [page, 3]), items: queue }
        return { revision: 1, cursor, items: [], ...(kind === 'filter' && { matches: states.skipped === 'übersprungen' ? [2] : [] }) }
      }
      if (command === 'lastfm_import_page') return pages.get(1)
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    const input = view.querySelector<HTMLInputElement>('input[type="search"]')!
    await waitFor(() => expect(view.querySelectorAll('[data-import-nav="queue"]')).toHaveLength(2))
    await typeInput(input, 'übersp')
    await act(async () => key(input, 'Enter'))
    await waitFor(() => expect(view.querySelector('.import-queue-empty')).not.toBeNull())
    try {
      await act(() => showLanguage('de'))
      await waitFor(() => expect(view.querySelector('[data-import-nav="queue"]')?.getAttribute('aria-label')).toContain('Release Two'))
      const { states } = invokeMock.mock.calls.findLast(([, args]) => args?.view?.kind === 'filter')![1]!.view
      expect(Object.keys(states).sort()).toEqual(['archived', 'done', 'failed', 'ignored-album', 'ignored-artist', 'skipped'])
    } finally { await act(() => showLanguage('en')) }
  })

  it('retries queue pagination once when an apply changes the queue mid-load', async () => {
    const { state, queue, pages } = importerFixtures()
    const largeQueue = Array.from({ length: 1001 }, (_, index) => ({ ...queue[0], page: index + 1, album: `Release ${index + 1}` }))
    let queueCalls = 0
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return state
      if (command === 'lastfm_import_queue') {
        queueCalls += 1
        const cursor = Number(args?.cursor)
        if (queueCalls === 2) return { cursor, items: [], total: 1000, nextCursor: null }
        return { cursor, items: largeQueue.slice(cursor, cursor + 1000), total: largeQueue.length, nextCursor: cursor + 1000 < largeQueue.length ? cursor + 1000 : null }
      }
      if (command === 'lastfm_import_page') return pages.get(1)
      if (command === 'metadata_values') return { genres: [], artists: [], albums: [] }
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(queueCalls).toBe(4))
    expect(view.querySelector('[role="alert"]')).toBeNull()
  })

  it('advances immediately while ignored batches save and restores only a failed batch', async () => {
    const fixtures = importerFixtures()
    let queue = [...fixtures.queue, { ...fixtures.queue[1], page: 3, album: 'Release Three', playCount: 1, remainingPlayCount: 1 }]
    const pages = new Map(fixtures.pages)
    pages.set(3, { ...fixtures.pages.get(2)!, batchId: 3, album: 'Release Three', pageNumber: 3, pageCount: 3 })
    const firstSave = deferred<unknown>()
    const secondSave = deferred<void>()
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: queue, total: queue.length, nextCursor: null }
      if (command === 'lastfm_import_page') return pages.get(Number(args?.batchId))
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      if (command === 'lastfm_import_review') {
        if (args?.batchId === 1) return firstSave.promise
        return secondSave.promise.then(() => { throw new Error('Disk unavailable') })
      }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One'))
    const queueReads = () => invokeMock.mock.calls.filter(([command]) => command === 'lastfm_import_queue').length
    const initialReads = queueReads()
    const ignore = () => [...view.querySelectorAll<HTMLButtonElement>('button')].find((button) => button.textContent === 'Ignore batch')!
    await act(async () => ignore().click())
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release Two'))
    expect(view.textContent).toContain('Saving 1 ignored batch')
    expect(ignore().disabled).toBe(false)
    expect(view.querySelector('[data-import-nav="queue"]')?.textContent).not.toContain('Release One')
    await act(async () => ignore().click())
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release Three'))
    expect(invokeMock.mock.calls.filter(([command]) => command === 'genre_values')).toHaveLength(1)
    expect(view.textContent).toContain('Saving 2 ignored batches')
    expect([...view.querySelectorAll<HTMLButtonElement>('[data-import-nav="queue"]')].every((button) => !button.disabled)).toBe(true)
    await emitNativeEvent('lastfm-import-changed', null)
    expect(queueReads()).toBe(initialReads)
    queue = queue.map((item) => item.page === 1 ? { ...item, remaining: false, remainingPlayCount: 0 } : item)
    await act(async () => firstSave.resolve(fixtures.state))
    expect(view.querySelector('#import-review-title')?.textContent).toContain('Release Three')
    expect(view.querySelectorAll('[data-import-nav="queue"]')).toHaveLength(1)
    await act(async () => secondSave.resolve())
    expect(view.querySelector('[role="alert"]')?.textContent).toContain('Your import queue is unchanged')
    expect(view.querySelector('#import-review-title')?.textContent).toContain('Release Three')
    expect([...view.querySelectorAll('[data-import-nav="queue"]')].map((row) => row.textContent)).toEqual([expect.stringContaining('Release Two'), expect.stringContaining('Release Three')])
    expect(queueReads()).toBe(initialReads + 1)
    expect(invokeMock.mock.calls.filter(([command]) => command === 'lastfm_import_review').map(([, args]) => args)).toEqual([
      { batchId: 1, action: 'ignore-album', artist: 'Artist', album: 'Release One' },
      { batchId: 2, action: 'ignore-album', artist: 'Artist', album: 'Release Two' },
    ])
  })

  it('scopes batch rename editing to the detail surface and commits with Enter', async () => {
    const fixtures = importerFixtures()
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: fixtures.queue, total: fixtures.queue.length, nextCursor: null }
      if (command === 'lastfm_import_page') return fixtures.pages.get(Number(args?.batchId))
      if (command === 'metadata_values') return { genres: [], artists: [], albums: [] }
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One'))

    await act(async () => view.querySelector<HTMLButtonElement>('.import-batch-name-pencil')!.click())
    const editor = view.querySelector<HTMLTextAreaElement>('textarea[aria-label="Batch name"]')!
    expect(view.querySelectorAll('textarea[aria-label="Batch name"]')).toHaveLength(1)
    expect(document.activeElement).toBe(editor)
    await typeTextArea(editor, 'Renamed release')
    await act(async () => key(editor, 'Enter'))
    await waitFor(() => expect(view.querySelectorAll('textarea[aria-label="Batch name"]')).toHaveLength(0))
    expect(invokeMock).toHaveBeenLastCalledWith('lastfm_import_rename_batch', { batchId: 1, artist: 'Artist', album: 'Release One', name: 'Renamed release' })
  })

  it('combines the selected filtered queue results into one collection batch', async () => {
    const fixtures = importerFixtures()
    let currentQueue = fixtures.queue
    const combinedPage = {
      ...fixtures.pages.get(1)!,
      album: '',
      customBatch: true,
      albumLabelCount: 2,
      rows: [...fixtures.pages.get(1)!.rows, ...fixtures.pages.get(2)!.rows],
      collection: { cachedAlbums: [], selectedAlbumUris: [], fullAlbumUris: [], wholeAlbumReady: false, coverage: { matched: 0, ambiguous: 0, unresolved: 2, selectedAlbums: [], previews: [] } },
    }
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: currentQueue, total: currentQueue.length, nextCursor: null }
      if (command === 'lastfm_import_page') return fixtures.pages.get(Number(args?.batchId))
      if (command === 'lastfm_import_combine_batches') {
        currentQueue = [{ ...fixtures.queue[0], album: '', customBatch: true, sourceCount: 2 }]
        return combinedPage
      }
      if (command === 'metadata_values') return { genres: [], artists: [], albums: [] }
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelectorAll('[data-import-nav="queue"]')).toHaveLength(2))

    await typeInput(view.querySelector<HTMLInputElement>('input[aria-label="Filter import queue"]')!, 'Release')
    await act(async () => key(view.querySelector('input[aria-label="Filter import queue"]')!, 'Enter'))
    const selectAll = view.querySelector<HTMLInputElement>('input[aria-label="Select all filtered batches"]')!
    const firstBatch = view.querySelector<HTMLInputElement>('input[aria-label="Select Release One by Artist"]')!
    await act(async () => firstBatch.click())
    expect(selectAll.indeterminate).toBe(true)
    expect(selectAll.parentElement?.textContent).toContain('Select all 2 results')
    await act(async () => selectAll.click())
    const combine = [...view.querySelectorAll('button')].find((button) => button.textContent === 'Combine selected (2)')!
    expect(combine.disabled).toBe(false)
    await act(async () => combine.click())

    await waitFor(() => {
      expect(view.querySelector('input[aria-label="Select Custom batch by Artist"]')).not.toBeNull()
      expect(view.querySelectorAll('textarea[aria-label="Batch name"]')).toHaveLength(1)
    })
    const editor = view.querySelector<HTMLTextAreaElement>('textarea[aria-label="Batch name"]')!
    expect(document.activeElement).toBe(editor)
    expect(editor.selectionStart).toBe(0)
    expect(editor.selectionEnd).toBe(editor.value.length)
    expect(invokeMock).toHaveBeenCalledWith('lastfm_import_combine_batches', { batchIds: [1, 2] })
    expect(view.textContent).toContain('You combined these Last.fm batches.')
    expect(view.querySelector<HTMLInputElement>('input[aria-label="Filter import queue"]')?.value).toBe('')
    expect(view.textContent).toContain('Add albums…')
    expect([...view.querySelectorAll('button')].some((button) => button.textContent === 'Skip Batch')).toBe(true)
    expect([...view.querySelectorAll('button')].some((button) => button.textContent?.startsWith('Ignore '))).toBe(false)
    await act(async () => key(editor, 'Enter'))
    await waitFor(() => expect(view.querySelectorAll('textarea[aria-label="Batch name"]')).toHaveLength(0))
    expect(invokeMock).toHaveBeenLastCalledWith('lastfm_import_rename_batch', { batchId: 1, artist: 'Artist', album: '', name: 'Custom batch' })
  })

  it('refreshes only the selected batch for a valid apply success and cleans up native listeners', async () => {
    const { state, queue, pages } = importerFixtures()
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: queue, total: queue.length, nextCursor: null }
      if (command === 'lastfm_import_page') return pages.get(Number(args?.batchId))
      if (command === 'metadata_values') return { genres: [], artists: [], albums: [] }
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.textContent).toContain('Release One'))
    await waitFor(() => expect(nativeEventHandlers.has('lastfm-import-apply-finished')).toBe(true))
    const stateCalls = () => invokeMock.mock.calls.filter(([command]) => command === 'lastfm_import_state').length
    const before = stateCalls()

    await emitNativeEvent('lastfm-import-apply-finished', { status: 'succeeded', batchId: 2 })
    expect(stateCalls()).toBe(before)

    await emitNativeEvent('lastfm-import-apply-finished', { status: 'succeeded', batchId: 1 })
    await waitFor(() => expect(stateCalls()).toBeGreaterThan(before))
    expect(view.querySelector('[role="alert"]')).toBeNull()

    await act(async () => root?.unmount())
    root = undefined
    expect(nativeEventHandlers.has('lastfm-import-apply-finished')).toBe(false)
  })

  it('classifies every apply failure from code and never from display prose', async () => {
    const { state, queue, pages } = importerFixtures()
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: queue, total: queue.length, nextCursor: null }
      if (command === 'lastfm_import_page') return pages.get(Number(args?.batchId))
      if (command === 'metadata_values') return { genres: [], artists: [], albums: [] }
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.textContent).toContain('Release One'))
    const retryAt = Math.ceil(Date.now() / 1000) + 60

    await emitNativeEvent('lastfm-import-apply-finished', { status: 'failed', batchId: 1, problem: { code: 'spotify-limited', args: { quotaExhausted: false, resumeAt: retryAt }, message: 'Attendez avant de réessayer.' } })
    await waitFor(() => expect(view.querySelector('[role="alert"]')?.textContent).toContain('Spotify allows no more requests until'))
    expect(view.querySelector('.import-limit-reset')).not.toBeNull()

    await emitNativeEvent('lastfm-import-apply-finished', { status: 'failed', batchId: 1, problem: { code: 'spotify-limited', args: { quotaExhausted: true, resumeAt: null }, message: 'La capacité est temporairement épuisée.' } })
    await waitFor(() => expect(view.querySelector('[role="alert"]')?.textContent).toContain('quota is used up'))
    expect(view.querySelector('.import-limit-reset')?.textContent).toContain('did not provide a reset time')

    await emitNativeEvent('lastfm-import-apply-finished', { status: 'failed', batchId: 1, problem: { code: 'other', message: 'Spotify rate limited until tomorrow.' } })
    await waitFor(() => expect(view.querySelector('[role="alert"]')?.textContent).toContain('Your import queue is unchanged'))
    expect(view.querySelector('.import-limit-reset')).toBeNull()
  })

  it('shows why a batch could not be accepted, once', async () => {
    const fixtures = importerFixtures()
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: fixtures.queue, total: fixtures.queue.length, nextCursor: null }
      if (command === 'lastfm_import_page') return fixtures.pages.get(Number(args?.batchId))
      if (command === 'lastfm_import_apply') throw 'Accept All is already applying this Last.fm review.'
      if (command === 'metadata_values') return { genres: [], artists: [], albums: [] }
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One'))
    await clickText(view, 'Accept')
    await waitFor(() => expect(view.textContent).toContain('Couldn’t accept this batch. Accept All is already applying this Last.fm review.'))
    expect(view.textContent).not.toContain('Couldn’t complete that Last.fm operation')
  })

  it('dismisses a transient Last.fm apply alert while retaining the durable failed batch', async () => {
    const fixtures = importerFixtures()
    let queue: ImportQueueItem[] = fixtures.queue
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: queue, total: queue.length, nextCursor: null }
      if (command === 'lastfm_import_page') return fixtures.pages.get(Number(args?.batchId))
      if (command === 'metadata_values') return { genres: [], artists: [], albums: [] }
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One'))
    queue = fixtures.queue.map((item) => item.page === 1
      ? { ...item, status: 'failed' as const, problem: { code: 'other', message: 'Disk full' } }
      : item)
    await emitNativeEvent('lastfm-import-apply-finished', { status: 'failed', batchId: 1, problem: { code: 'other', message: 'provider response body: secret' } })
    await waitFor(() => expect(view.querySelector('[role="alert"]')?.textContent).toContain('Your import queue is unchanged'))
    expect(view.querySelector('[role="alert"]')?.textContent).not.toContain('provider response body: secret')

    await act(async () => view.querySelector<HTMLButtonElement>('[role="alert"] button[aria-label="Dismiss error"]')!.click())
    await waitFor(() => expect(view.querySelector('[role="alert"]')).toBeNull())
    expect(view.textContent).toContain('Apply failed: Disk full')
    expect(view.querySelector('.import-review-footer')?.textContent).toContain('This batch failed and its choices are frozen.')
    expect(view.querySelector('.import-review-footer button')?.textContent).toBe('Retry Apply')
  })

  it('rejects malformed apply events, clears limit metadata, and refreshes the durable queue', async () => {
    const fixtures = importerFixtures()
    let queue = [{ ...fixtures.queue[0], status: 'failed' as const, problem: { code: 'unknown-code', message: 'Spotify rate limited legacy prose' } }]
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: queue, total: queue.length, nextCursor: null }
      if (command === 'lastfm_import_page') return fixtures.pages.get(Number(args?.batchId))
      if (command === 'metadata_values') return { genres: [], artists: [], albums: [] }
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.textContent).toContain('Spotify rate limited legacy prose'))
    expect(view.querySelector('.import-limit-reset')).toBeNull()
    const queueCalls = () => invokeMock.mock.calls.filter(([command]) => command === 'lastfm_import_queue').length
    const before = queueCalls()
    queue = [{ ...fixtures.queue[0], album: 'Durably Refreshed Release' }]

    await emitNativeEvent('lastfm-import-apply-finished', { status: 'failed', batchId: 1, problem: 'missing code' })
    await waitFor(() => expect(queueCalls()).toBeGreaterThan(before))
    await waitFor(() => expect(view.textContent).toContain('Durably Refreshed Release'))
    expect(view.querySelector('[role="alert"]')?.textContent).toContain('Retune received an invalid Last.fm import result.')
    expect(view.querySelector('.import-limit-reset')).toBeNull()
  })

  it('distinguishes same-title album choices by duration and performer without selecting a match', async () => {
    const fixtures = importerFixtures()
    const base = fixtures.collectionPage.rows[0]
    const album = {
      ...fixtures.collectionPage.collection.cachedAlbums[0],
      artist: 'Various Artists',
      trackUris: ['spotify:track:original', 'spotify:track:cover', 'spotify:track:zero', 'spotify:track:legacy'],
      trackNames: Array(4).fill('This Is Halloween') as string[],
      trackArtists: ['Cast', 'Cover Artist', '', 'Demo Artist'],
      trackDurations: [196, 217, 0],
    }
    const page = {
      ...fixtures.collectionPage,
      rows: [{ ...base, ambiguousChoices: album.trackUris.map((_, track) => ({ album: 0, track, projectedMatches: 2, recommended: false })), source: { ...base.source, track: 'This is Halloween' }, matchResult: { ...base.matchResult, selectedUri: null, trackMatches: {}, candidates: album.trackUris.map((uri) => ({ ...album, uri })) } }],
      collection: { ...fixtures.collectionPage.collection, cachedAlbums: [album] },
    }
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [fixtures.queue[0]], total: 1, nextCursor: null }
      if (command === 'lastfm_import_page') return page
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      if (command === 'lastfm_import_select_match') return { ...page, rows: [{ ...page.rows[0], ambiguousChoices: [], matchResult: { ...page.rows[0].matchResult, trackMatches: { 'source-1': args?.uri } } }] }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('.import-ambiguity-select')).not.toBeNull())
    const select = view.querySelector<HTMLSelectElement>('select[aria-label="Choose track match for This is Halloween"]')!
    expect([...select.options].slice(1).map((option) => option.text)).toEqual([
      'This Is Halloween · 3:16 — Cast — Selected Release',
      'This Is Halloween · 3:37 — Cover Artist — Selected Release',
      'This Is Halloween · — — Various Artists — Selected Release',
      'This Is Halloween · — — Demo Artist — Selected Release',
    ])
    expect(select.value).toBe('')
    expect(invokeMock.mock.calls.some(([command]) => /select_match|spotify_search|collection_search/.test(command))).toBe(false)
    if (process.env.RETUNE_DURATION_PREVIEW) {
      const { writeFileSync, readFileSync } = await import('node:fs')
      writeFileSync(process.env.RETUNE_DURATION_PREVIEW, '<!doctype html><html data-theme="light"><meta charset="utf-8"><style>' + ['src/index.css', 'src/App.css', 'src/lastfmImporter.css'].map((path) => readFileSync(path, 'utf8')).join('\n') + '</style><body>' + view.innerHTML + '</body></html>')
    }
    await selectValue(select, 'spotify:track:cover')
    expect(invokeMock).toHaveBeenCalledWith('lastfm_import_select_match', { batchId: 1, id: 'source-1', uri: 'spotify:track:cover' })
    await waitFor(() => expect(view.querySelector('.import-play-button')).not.toBeNull())
  })

  it('renders an album search from the picker reply without reopening the queue', async () => {
    const fixtures = importerFixtures()
    const initial = fixtures.pages.get(1)!
    const updated = structuredClone(initial)
    updated.rows[0].matchResult.candidates.push(albumCandidate('spotify:album:new', 'Alternate Master'))
    const result = deferred<typeof updated>()
    let preview!: { onmessage: (event: unknown) => void }
    let searched = false
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [fixtures.queue[0]], total: 1, nextCursor: null }
      if (command === 'lastfm_import_page') return searched ? updated : initial
      if (command === 'lastfm_import_change_album') {
        preview = args?.preview as typeof preview
        searched = true
        return result.promise
      }
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.textContent).toContain('Change Album…'))
    await act(async () => [...view.querySelectorAll('button')].find(button => button.textContent === 'Change Album…')!.click())
    expect(view.querySelector('.import-picker-results input:checked')).not.toBeNull()
    const start = invokeMock.mock.calls.length
    await act(async () => view.querySelector<HTMLButtonElement>('.import-picker-search button')!.click())
    const summaries = [{ uri: 'spotify:album:new', name: 'Provisional', artist: 'Artist', trackCount: 3 }]
    await act(async () => preview.onmessage(summaries))
    expect(view.querySelector('.import-picker-results')?.textContent).toContain('Provisional')
    expect(view.querySelector('.import-picker-results input')).toBeNull()
    expect(view.querySelector<HTMLButtonElement>('.import-picker-dialog button[type=submit]')?.disabled).toBe(true)
    await act(async () => {
      view.querySelector('form.import-picker-dialog')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    })
    expect(invokeMock.mock.calls.slice(start).some(([command]) => command.startsWith('lastfm_import_select_match'))).toBe(false)
    await act(async () => result.resolve(updated))
    await act(async () => preview.onmessage(summaries))
    expect(view.textContent).not.toContain('Provisional')
    await waitFor(() => expect(view.querySelector('.import-picker-results')?.textContent).toContain('Alternate Master'))
    expect(invokeMock.mock.calls.slice(start).map(([command]) => command).filter(command => command.startsWith('lastfm_import_')))
      .toEqual(['lastfm_import_change_album'])
  })

  it('shows track-picker duration and assessments in provider order', async () => {
    const fixtures = importerFixtures()
    const base = fixtures.collectionPage.rows[0]
    const candidates = [
      { name: 'Miracle - Original Mix', uri: 'spotify:track:z', relation: 'same-songs', trackDurations: [368] },
      { name: 'Miracle', uri: 'spotify:track:y', relation: 'best-match', trackDurations: [218] },
      { name: 'Miracle (Other release)', uri: 'spotify:track:a', relation: null, trackDurations: [] },
    ].map((candidate) => ({ ...base.matchResult.candidates[0], artist: 'Cascada', trackAlbums: ['Album'], ...candidate }))
    const page = { ...fixtures.collectionPage, rows: [{ ...base, source: { ...base.source, artist: 'Cascada', track: 'Miracle' }, matchResult: { ...base.matchResult, selectedUri: null, trackMatches: {}, candidates } }] }
    invokeMock.mockImplementation(async (command) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [fixtures.queue[0]], total: 1, nextCursor: null }
      if (command === 'lastfm_import_page') return page
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.textContent).toContain('Change Track…'))
    await act(async () => [...view.querySelectorAll('button')].find((button) => button.textContent === 'Change Track…')!.click())
    const results = [...view.querySelectorAll('.import-picker-track')]
    expect(results.map((row) => row.querySelector('strong')?.textContent)).toEqual(candidates.map((candidate) => candidate.name))
    expect(results.map((row) => row.querySelector('time')?.textContent)).toEqual(['6:08', '3:38', '—'])
    expect(results.map((row) => row.querySelector('em')?.textContent)).toEqual(['Likely', 'EXACT TRACK MATCH', 'Low'])
    expect(results[2].querySelector('time')?.getAttribute('aria-label')).toBe('Duration unavailable')
    if (process.env.RETUNE_PICKER_PREVIEW) {
      const { writeFileSync, readFileSync } = await import('node:fs')
      writeFileSync(process.env.RETUNE_PICKER_PREVIEW, '<!doctype html><html data-theme="light"><meta charset="utf-8"><style>' + ['src/index.css', 'src/App.css', 'src/lastfmImporter.css'].map((path) => readFileSync(path, 'utf8')).join('\n') + '</style><body>' + document.body.innerHTML + '</body></html>')
    }
  })

  it('executes release conversion, collection result actions, and track-picker native controls', async () => {
    const fixtures = importerFixtures()
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [fixtures.queue[0]], total: 1, nextCursor: null }
      if (command === 'lastfm_import_page') return fixtures.pages.get(Number(args?.batchId))
      if (command === 'metadata_values') return { genres: [], artists: [], albums: [] }
      if (command === 'get_appearance') return { theme: 'light' }
      if (command === 'lastfm_import_activate_collection') return fixtures.collectionPage
      if (command === 'lastfm_import_collection_search_albums') return [fixtures.searchCandidate]
      if (command === 'lastfm_import_collection_preview_album') return fixtures.collectionPage
      if (command === 'lastfm_import_collection_add_album') return fixtures.collectionPage
      if (command === 'lastfm_import_collection_set_album_import') return { ...fixtures.collectionPage, collection: { ...fixtures.collectionPage.collection, fullAlbumUris: [fixtures.collectionPage.collection.selectedAlbumUris[0]] } }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.textContent).toContain('Release One'))

    const changeTrack = [...view.querySelectorAll('button')].find((button) => button.textContent === 'Change Track…')!
    await act(async () => changeTrack.click())
    expect(view.querySelector<HTMLSelectElement>('label.import-picker-album-tracks select')?.options.length).toBeGreaterThan(1)
    expect(view.querySelector('label[for="import-picker-query"]')?.textContent).toBe('Search all Spotify')
    await act(async () => [...view.querySelectorAll('button')].find((button) => button.textContent === 'Cancel')!.click())

    const addAlbum = [...view.querySelectorAll('button')].find((button) => button.textContent === 'Add Album…')!
    await act(async () => addAlbum.click())
    await waitFor(() => expect(view.textContent).toContain('Manage Albums…'))
    const manageAlbums = [...view.querySelectorAll<HTMLButtonElement>('button')].filter((button) => button.textContent === 'Manage Albums…')
    expect(manageAlbums).toHaveLength(1)
    expect(manageAlbums[0].closest('.import-album-strip')).not.toBeNull()
    expect(invokeMock).toHaveBeenCalledWith('lastfm_import_activate_collection', expect.objectContaining({ batchId: 1 }))
    expect(view.querySelector<HTMLInputElement>('input[aria-label="Import whole album"]')).toBeNull()
    const importFullAlbum = view.querySelector<HTMLInputElement>('input[aria-label="Import full album: Selected Release"]')!
    const albumCard = importFullAlbum.closest('article')!
    expect(importFullAlbum.checked).toBe(false)
    expect(albumCard.textContent).toContain('MATCH SET')
    expect(albumCard.textContent).toContain('Matched tracks only')
    await act(async () => importFullAlbum.click())
    await waitFor(() => expect(importFullAlbum.checked).toBe(true))
    expect(albumCard.textContent).toContain('Full album')
    expect(invokeMock).toHaveBeenCalledWith('lastfm_import_collection_set_album_import', expect.objectContaining({ uri: 'spotify:album:selected', enabled: true }))

    await act(async () => [...view.querySelectorAll('button')].find((button) => button.textContent === 'Manage Albums…')!.click())
    const resizeHandle = view.querySelector<HTMLElement>('[aria-label="Resize Spotify search results"]')!
    resizeHandle.setPointerCapture = vi.fn()
    const resizeStart = new MouseEvent('pointerdown', { bubbles: true, cancelable: true, clientY: 400 })
    await act(async () => { resizeHandle.dispatchEvent(resizeStart) })
    expect(resizeStart.defaultPrevented).toBe(true)
    const query = view.querySelector<HTMLInputElement>('#collection-album-query')!
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(query, 'alternate release')
    await act(async () => query.dispatchEvent(new Event('input', { bubbles: true })))
    await act(async () => view.querySelector<HTMLButtonElement>('.import-collection-dialog button[type="submit"]')!.click())
    await waitFor(() => expect(view.textContent).toContain('Alternate Release'))

    const result = [...view.querySelectorAll<HTMLElement>('article.import-picker-option')].find((row) => row.textContent?.includes('Alternate Release'))!
    const actions = [...result.querySelectorAll('button')]
    expect(actions.map((button) => button.textContent)).toEqual(['Preview', 'Add to album matches'])
    await act(async () => actions[1].click())
    expect(invokeMock).toHaveBeenCalledWith('lastfm_import_collection_add_album', expect.objectContaining({ uri: fixtures.searchCandidate.uri }))
  })

  it('maps selected Last.fm rows to one Spotify track', async () => {
    const fixtures = importerFixtures()
    const base = fixtures.collectionPage.rows[0]
    const trackUri = 'spotify:track:one-recording'
    const trackCandidate = { ...base.matchResult.candidates[0], uri: trackUri, name: 'One recording', relation: null, trackUris: [trackUri] }
    const rows = ['source-a', 'source-b', 'source-c'].map((stableId, index) => ({
      ...base,
      source: { ...base.source, stableId, track: `Source spelling ${index + 1}` },
      matchResult: index < 2 ? null : { ...base.matchResult, sourceId: stableId, selectedUri: trackUri, candidates: [trackCandidate], trackMatches: { [stableId]: trackUri } },
    }))
    const page = {
      ...fixtures.collectionPage,
      rows,
      collection: { ...fixtures.collectionPage.collection, cachedAlbums: [], selectedAlbumUris: [], coverage: { ...fixtures.collectionPage.collection.coverage, selectedAlbums: [] } },
      options: { ...fixtures.collectionPage.options, selectedTrackIds: rows.map((item) => item.source.stableId) },
    }
    invokeMock.mockImplementation(async (command) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [fixtures.queue[0]], total: 1, nextCursor: null }
      if (command === 'lastfm_import_page') return page
      if (command === 'lastfm_import_select_matches') return page
      if (command === 'metadata_values') return { genres: [], artists: [], albums: [] }
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.textContent).toContain('Source spelling 3'))

    await act(async () => [...view.querySelectorAll('button')].find((button) => button.textContent === 'Select all rows')!.click())
    const map = [...view.querySelectorAll('button')].find((button) => button.textContent === 'Map selected (3)…')!
    expect(map.disabled).toBe(false)
    await act(async () => map.click())
    expect(view.textContent).toContain('Choose one Spotify track for 3 Last.fm rows')

    const choice = view.querySelector<HTMLInputElement>('input[type="radio"]')!
    expect(choice.closest('label')?.textContent).toContain('One recording')
    await act(async () => choice.click())
    await act(async () => [...view.querySelectorAll('button')].find((button) => button.textContent === 'Use This Track')!.click())
    expect(invokeMock).toHaveBeenCalledWith('lastfm_import_select_matches', {
      batchId: 1,
      selections: rows.map((item) => ({ id: item.source.stableId, uri: trackUri })),
    })
  })

  it('maps selected source rows from a row-level track picker', async () => {
    const fixtures = importerFixtures()
    const base = fixtures.pages.get(1)!.rows[0]
    const album = {
      ...base.matchResult.candidates[0],
      trackUris: ['spotify:track:face', 'spotify:track:fine'],
      trackNames: ['Face To Face', 'Fine Without You'],
      trackArtists: ['Armin van Buuren', 'Armin van Buuren'],
      trackAlbums: ['Imagine', 'Imagine'],
    }
    const rows = [
      { ...base, source: { ...base.source, stableId: 'face', track: 'Face To Face' }, matchResult: { ...base.matchResult, sourceId: 'face', candidates: [album], trackMatches: { face: album.trackUris[0] } } },
      { ...base, source: { ...base.source, stableId: 'fine', track: 'Fine Without You' }, matchResult: { ...base.matchResult, sourceId: 'fine', candidates: [album], trackMatches: { fine: album.trackUris[1] } } },
    ]
    const page = { ...fixtures.pages.get(1)!, rows, options: { ...fixtures.pages.get(1)!.options, selectedTrackIds: ['face', 'fine'] } }
    invokeMock.mockImplementation(async (command) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [fixtures.queue[0]], total: 1, nextCursor: null }
      if (command === 'lastfm_import_page' || command === 'lastfm_import_select_matches') return page
      if (command === 'metadata_values') return { genres: [], artists: [], albums: [] }
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.textContent).toContain('Fine Without You'))

    await act(async () => view.querySelector<HTMLElement>('[data-import-source-id="fine"] .import-source-cell')!.click())
    await act(async () => view.querySelector<HTMLButtonElement>('[data-import-source-id="face"] .text-button')!.click())
    expect(view.querySelector<HTMLSelectElement>('.import-picker-album-tracks select')!.value).toBe(album.trackUris[0])
    await act(async () => [...view.querySelectorAll('button')].find((button) => button.textContent === 'Use This Track')!.click())
    expect(invokeMock).toHaveBeenCalledWith('lastfm_import_select_matches', {
      batchId: 1,
      selections: [{ id: 'fine', uri: album.trackUris[0] }],
    })
  })

  it('keeps genre typing local and includes the draft in later option writes and Apply', async () => {
    const fixtures = importerFixtures()
    invokeMock.mockImplementation(async (command) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [fixtures.queue[0]], total: 1, nextCursor: null }
      if (command === 'lastfm_import_page') return fixtures.pages.get(1)
      if (command === 'genre_values') return []
      if (command === 'lastfm_import_options' || command === 'lastfm_import_apply') return null
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector<HTMLInputElement>('input[aria-label="Import genre"]')).not.toBeNull())
    const genre = view.querySelector<HTMLInputElement>('input[aria-label="Import genre"]')!
    const optionCalls = () => invokeMock.mock.calls.filter(([command]) => command === 'lastfm_import_options')

    const sorts = vi.spyOn(reviewState, 'sortImportRows')
    await typeInput(genre, 'Dream Pop')
    expect(optionCalls()).toHaveLength(0)
    const rating = view.querySelector<HTMLSelectElement>('select[aria-label="Import rating"]')!
    Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value')!.set!.call(rating, '4')
    await act(async () => rating.dispatchEvent(new Event('change', { bubbles: true })))
    await waitFor(() => expect(optionCalls()).toHaveLength(1))
    expect(optionCalls()[0][1]?.options).not.toHaveProperty('selectedTrackIds')
    expect(optionCalls()[0][1]?.options).toEqual(expect.objectContaining({ genre: 'Dream Pop', rating: 4 }))

    await typeInput(genre, 'Post Rock')
    genre.focus()
    const beforeEnter = optionCalls().length
    await act(async () => key(genre, 'Enter', { isComposing: true }))
    await act(async () => key(genre, 'Enter', { keyCode: 229 }))
    expect(optionCalls()).toHaveLength(beforeEnter)
    await act(async () => key(genre, 'Enter'))
    await waitFor(() => expect(optionCalls().length).toBe(beforeEnter + 1))
    expect(optionCalls().at(-1)?.[1]?.options).toEqual(expect.objectContaining({ genre: 'Post Rock' }))

    const count = sorts.mock.calls.length
    sorts.mockRestore()
    expect(count).toBe(0)
    await typeInput(genre, 'Shoegaze')
    await act(async () => [...view.querySelectorAll<HTMLButtonElement>('button')].find((button) => button.textContent === 'Accept')!.click())
    await waitFor(() => expect(invokeMock.mock.calls.some(([command]) => command === 'lastfm_import_apply')).toBe(true))
    expect(invokeMock.mock.calls.findLast(([command]) => command === 'lastfm_import_apply')?.[1]?.options).toEqual(expect.objectContaining({ genre: 'Shoegaze' }))
  })

  it.each([true, false])('shows live library metadata and preserves genre edits (collection=%s)', async (collection) => {
    const fixtures = importerFixtures()
    const base = fixtures.collectionPage
    const album = base.collection.cachedAlbums[0]
    const target = album.trackUris[0]
    let page = { ...base, collection: collection ? base.collection : null,
      rows: base.rows.map((item) => ({ ...item, matchResult: { ...item.matchResult, selectedUri: collection ? null : album.uri, candidates: [album] } })),
      suggestedGenre: 'Christmas',
      libraryMatches: {
        [target]: { inLibrary: true, albumInLibrary: true, genres: ['Christmas'], playCount: 42, rating: 4 },
        [album.uri]: { inLibrary: true, albumInLibrary: false, genres: ['Christmas'], playCount: 137, rating: 5 },
      },
    }
    invokeMock.mockImplementation(async (command) => {
      if (command === 'lastfm_import_state' || command === 'lastfm_import_apply') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [fixtures.queue[0]], total: 1, nextCursor: null }
      if (command === 'lastfm_import_page') return page
      if (command === 'genre_values') return ['Christmas', 'Rock']
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    const genre = () => view.querySelector<HTMLInputElement>('input[aria-label="Import genre"]')!
    await waitFor(() => expect(genre()?.value).toBe('Christmas'))
    const metadata = view.querySelector('.import-match-cell [aria-label="Track library metadata"]')!
    expect(metadata.textContent).toContain('Track + album in library')
    expect(metadata.textContent).toContain('Genre: Christmas')
    expect(metadata.textContent).toContain('Plays: 42')
    expect(metadata.textContent).toContain('Rating: ★★★★')
    expect(metadata.querySelector('[aria-label="4 out of 5 stars"]')).not.toBeNull()
    expect(view.querySelector('.import-match-cell')?.textContent).toContain('Artist: Artist · Album: Selected Release · Length: 3:00')
    const albumMetadata = view.querySelector('[aria-label="Album library metadata"]')!
    expect(albumMetadata.textContent).toContain('Track plays: 137')
    expect(albumMetadata.querySelector('[aria-label="5 out of 5 stars"]')).not.toBeNull()
    expect(view.querySelector('.import-source-cell')?.textContent).not.toContain('Plays: 42')
    if (process.env.RETUNE_LIBRARY_PREVIEW && collection) {
      const { writeFileSync, readFileSync } = await import('node:fs')
      writeFileSync(process.env.RETUNE_LIBRARY_PREVIEW, '<!doctype html><html data-theme="light"><meta charset="utf-8"><style>' + ['src/index.css', 'src/App.css', 'src/lastfmImporter.css'].map((path) => readFileSync(path, 'utf8')).join('\n') + '</style><body>' + view.innerHTML + '</body></html>')
    }
    album.trackDurations[0] = 0
    page = { ...page, suggestedGenre: 'Rock', libraryMatches: { ...page.libraryMatches, [target]: { ...page.libraryMatches[target], albumInLibrary: false, rating: null, playCount: 43, genres: ['Rock'] } } }
    await emitNativeEvent('lastfm-import-changed', null)
    await waitFor(() => expect(genre().value).toBe('Rock'))
    expect(view.querySelector('.import-match-cell [aria-label="Track library metadata"]')?.textContent).toContain('Track in library')
    expect(view.querySelector('.import-match-cell [aria-label="4 out of 5 stars"]')).toBeNull()
    expect(view.querySelector('.import-match-cell [aria-label="Track library metadata"]')?.textContent).not.toContain('Rating:')
    expect(view.querySelector('.import-match-cell')?.textContent).not.toContain('Length:')
    await typeInput(genre(), 'Holiday')
    page = { ...page, suggestedGenre: 'Jazz' }
    await emitNativeEvent('lastfm-import-changed', null)
    expect(genre().value).toBe('Holiday')
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(genre(), '')
    await act(async () => genre().dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'deleteContentBackward' })))
    page = { ...page, suggestedGenre: 'Country' }
    await emitNativeEvent('lastfm-import-changed', null)
    expect(genre().value).toBe('')
  })

  it('collapses count merges into one entry and applies mapping actions to every contributor', async () => {
    const fixtures = importerFixtures()
    const base = fixtures.collectionPage.rows[0]
    const target = base.matchResult.candidates[0].trackUris[0]
    const rows = [111, 3, 7].map((playCount, index) => {
      const source = { ...base.source, stableId: `merge-${index}`, track: ['Live To Love', 'Live to Love', 'Live To Love (Original)'][index], playCount }
      return { ...base, source: { ...source, variants: [{ artist: source.artist, album: source.album, track: source.track, playCount, earliest: 10, latest: 30 }] }, matchResult: { ...base.matchResult, trackMatches: { [source.stableId]: target } } }
    })
    const sortedRows = [rows[0], rows[2], rows[1]]
    const other = { ...base, source: { ...base.source, stableId: 'other', track: 'Another song' }, matchResult: { ...base.matchResult, trackMatches: { other: target } } }
    let page = { ...fixtures.collectionPage, rows: [...rows, other], options: { ...fixtures.collectionPage.options, selectedTrackIds: [...rows, other].map(({ source }) => source.stableId) }, fuzzyGroups: { [target]: rows.map(({ source }) => source.stableId) }, resolvedCounts: { [target]: 121 } }
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [fixtures.queue[0]], total: 1, nextCursor: null }
      if (command === 'lastfm_import_page') return page
      if (command === 'lastfm_import_select_matches') return page
      if (command === 'lastfm_import_options') {
        const options = { ...page.options, ...args?.options as typeof page.options }
        page = { ...page, options, fuzzyGroups: options.selectedTrackIds.length === 4 ? { [target]: rows.map(({ source }) => source.stableId) } : {} }
        return null
      }
      if (command === 'lastfm_import_review') return fixtures.state
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    const button = (text: string) => [...view.querySelectorAll<HTMLButtonElement>('button')].find((entry) => entry.textContent === text)!
    await waitFor(() => expect(view.querySelector('.import-fuzzy-panel')).not.toBeNull())
    expect(view.querySelectorAll('.import-track-row')).toHaveLength(2)
    expect(view.querySelectorAll('.import-track-check input')).toHaveLength(0)
    expect(view.querySelector('.import-fuzzy-panel .import-track-copy')?.textContent).toContain('121 plays')
    const details = view.querySelector<HTMLElement>('.import-fuzzy-merge')!
    expect(details.hidden).toBe(false)
    expect(details.querySelector('output')?.textContent).toContain('121 plays')
    expect([...details.querySelectorAll('li > span:first-child')].map((entry) => entry.textContent)).toEqual(sortedRows.map((row) => row.source.track))
    await act(async () => button('Hide flow').click())
    expect(details.hidden).toBe(true)
    expect(button('Show flow').getAttribute('aria-expanded')).toBe('false')
    expect(view.querySelectorAll('.import-track-row')).toHaveLength(2)
    await act(async () => button('Show flow').click())
    if (process.env.RETUNE_MERGE_PREVIEW) {
      const { writeFileSync, readFileSync } = await import('node:fs')
      writeFileSync(process.env.RETUNE_MERGE_PREVIEW, '<!doctype html><html data-theme="light"><meta charset="utf-8"><style>' + ['src/index.css', 'src/App.css', 'src/lastfmImporter.css'].map((path) => readFileSync(path, 'utf8')).join('\n') + '</style><body>' + view.innerHTML + '</body></html>')
    }
    const beforeUnmerge = invokeMock.mock.calls.length
    const unmerge = view.querySelector<HTMLButtonElement>('[aria-label="Unmerge Live to Love"]')!
    unmerge.focus()
    await act(async () => unmerge.click())
    expect(view.querySelectorAll('.import-track-row')).toHaveLength(3)
    expect(view.querySelector('.import-fuzzy-heading')?.textContent).toContain('2 Last.fm names')
    expect(document.activeElement?.getAttribute('aria-label')).toBe('Unmerge Live To Love (Original)')
    await act(async () => button('Merge matching rows').click())
    await act(async () => button('Unmerge all').click())
    expect(view.querySelectorAll('.import-track-row')).toHaveLength(4)
    expect(view.querySelector('.import-fuzzy-panel')).toBeNull()
    expect(invokeMock.mock.calls).toHaveLength(beforeUnmerge)
    await act(async () => button('Merge matching rows').click())
    const sourceCell = () => view.querySelector<HTMLElement>('.import-fuzzy-panel .import-source-cell')!
    sourceCell().focus()
    await act(async () => key(sourceCell(), 'ArrowDown'))
    expect(document.activeElement?.getAttribute('aria-label')).toBe('Last.fm source Another song')
    await act(async () => sourceCell().click())
    expect(button('Map selected (3)…').disabled).toBe(false)
    await act(async () => key(sourceCell(), 'e'))
    expect(view.querySelector('[role="dialog"]')?.textContent).toContain('3')
    await act(async () => button('Use This Track').click())
    await waitFor(() => expect(invokeMock.mock.calls.some(([command]) => command === 'lastfm_import_select_matches')).toBe(true))
    expect(invokeMock.mock.calls.findLast(([command]) => command === 'lastfm_import_select_matches')?.[1]).toEqual({ batchId: 1, selections: sortedRows.map((row) => ({ id: row.source.stableId, uri: target })) })
    const beforeSelection = invokeMock.mock.calls.length
    await act(async () => key(sourceCell(), ' '))
    expect(button('Map selected (0)…').disabled).toBe(true)
    await act(async () => key(sourceCell(), ' '))
    expect(button('Map selected (3)…').disabled).toBe(false)
    expect(invokeMock.mock.calls).toHaveLength(beforeSelection)
    await act(async () => key(sourceCell(), 'x'))
    expect(invokeMock.mock.calls).toHaveLength(beforeSelection)
    expect([...view.querySelectorAll('button')].some((entry) => entry.textContent?.startsWith('Reject'))).toBe(false)
  })

  it('keeps completed and ignored sources outside a mapped merged row', async () => {
    const fixtures = importerFixtures()
    const base = fixtures.collectionPage.rows[0]
    const target = base.matchResult.candidates[0].trackUris[0]
    const rows = ['pending-a', 'pending-b', 'done', 'ignored', 'unchecked'].map((id) => ({
      ...base,
      source: { ...base.source, stableId: id, track: id, variants: [{ artist: 'Artist', album: 'Album', track: id, playCount: 3, earliest: 10, latest: 30 }] },
      decision: { status: id === 'done' ? 'done' as const : id === 'ignored' ? 'ignored-album' as const : 'pending' as const },
      matchResult: { ...base.matchResult, trackMatches: { [id]: target } },
    }))
    const page = { ...fixtures.collectionPage, rows, options: { ...fixtures.collectionPage.options, selectedTrackIds: ['pending-a', 'pending-b'] }, fuzzyGroups: { [target]: rows.filter((row) => !['ignored-album', 'ignored-artist'].includes(row.decision.status)).map(({ source }) => source.stableId) }, resolvedCounts: { [target]: 12 } }
    invokeMock.mockImplementation(async (command) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [fixtures.queue[0]], total: 1, nextCursor: null }
      if (command === 'lastfm_import_page') return page
      if (command === 'get_appearance') return { theme: 'light' }
      if (command === 'genre_values') return []
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelectorAll('.import-track-row')).toHaveLength(3))
    expect(view.querySelectorAll('.import-fuzzy-panel')).toHaveLength(1)
    expect(view.querySelector('.import-fuzzy-heading')?.textContent).toContain('3 Last.fm names')
    expect(view.querySelector('[data-review-status="done"]')).not.toBeNull()
    expect(view.querySelector<HTMLButtonElement>('[data-import-source-id="done"] .text-button')?.disabled).toBe(true)
    expect(view.querySelector('[data-review-status="ignored-album"]')).not.toBeNull()
    expect(view.querySelector<HTMLButtonElement>('[data-import-source-id="ignored"] .text-button')?.disabled).toBe(true)
    expect(view.querySelector('.import-review-footer')?.textContent).toContain('3 mapped')
  })

  it.each([true, false])('offers a chosen track as a suggestion without selecting the other row (collection=%s)', async (collection) => {
    const fixtures = importerFixtures()
    const base = fixtures.collectionPage.rows[0]
    const target = 'spotify:track:chosen'
    const candidate = { ...base.matchResult.candidates[0], uri: target, name: 'Song', artist: 'Artist', inLibrary: false, trackUris: [target], trackNames: ['Song'], trackArtists: ['Artist'], trackAlbums: ['Album'], relation: 'same-songs' }
    const rows = ['chosen', 'near'].map((id) => ({
      ...base,
      suggestion: id === 'near' ? 1 : undefined,
      source: { ...base.source, stableId: id, artist: 'Artist', track: id === 'near' ? 'Song Live' : 'Song', variants: [] },
      matchResult: { ...base.matchResult, sourceId: id, selectedUri: id === 'chosen' ? target : null, confidence: id === 'chosen' ? 'exact' : null, trackMatches: id === 'chosen' ? { [id]: target } : {}, candidates: [{ ...candidate, uri: 'spotify:track:decoy', name: 'Other Song', trackUris: ['spotify:track:decoy'] }, { ...candidate, relation: id === 'chosen' ? 'best-match' : 'same-songs' }] },
    }))
    let page = { ...fixtures.collectionPage, rows, options: { ...fixtures.collectionPage.options, selectedTrackIds: ['chosen', 'near'] }, collection: collection ? { ...fixtures.collectionPage.collection, cachedAlbums: [], selectedAlbumUris: [] } : null }
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [fixtures.queue[0]], total: 1, nextCursor: null }
      if (command === 'lastfm_import_page') return page
      if (command === 'lastfm_import_select_match') {
        expect(args).toEqual({ batchId: 1, id: 'near', uri: target })
        page = { ...page, rows: page.rows.map((item) => item.source.stableId === 'near' ? { ...item, suggestion: undefined, matchResult: { ...item.matchResult, selectedUri: target, trackMatches: { near: target } } } : item) }
        return page
      }
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.textContent).toContain('SUGGESTED'))
    expect(view.querySelectorAll('.import-match-cell.needs-action')).toHaveLength(1)
    expect(invokeMock.mock.calls.some(([command]) => command === 'lastfm_import_select_match')).toBe(false)
    await act(async () => [...view.querySelectorAll('button')].find((button) => button.textContent === 'Use This Track')!.click())
    await waitFor(() => expect(view.textContent).not.toContain('SUGGESTED'))
    expect(view.querySelectorAll('.import-match-cell.needs-action')).toHaveLength(0)
  })

  it.each(['none', 'before', 'during'])('accepts from the middle and respects the visible queue (filter=%s)', async (filterTiming) => {
    const acknowledgement = deferred<void>()
    const fixtures = importerFixtures()
    const batches = ['Release A', 'Release B', 'Unrelated', 'Release C'].map((album, index) => ({
      ...fixtures.queue[0], page: index + 1, album, remainingPlayCount: 4 - index,
    }))
    let currentQueue = batches
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: currentQueue, total: currentQueue.length, nextCursor: null }
      if (command === 'lastfm_import_page') {
        const batch = batches.find((item) => item.page === args?.batchId)!
        return { ...fixtures.pages.get(1)!, batchId: batch.page, album: batch.album }
      }
      if (command === 'lastfm_import_apply') {
        if (filterTiming === 'during') await acknowledgement.promise
        currentQueue = currentQueue.filter((item) => item.page !== args?.batchId)
        return fixtures.state
      }
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release A'))
    if (filterTiming === 'before') {
      const filter = view.querySelector<HTMLInputElement>('input[aria-label="Filter import queue"]')!
      await typeInput(filter, 'Release')
      await act(async () => key(filter, 'Enter'))
    }
    const openBatch = (title: string) => [...view.querySelectorAll<HTMLButtonElement>('[data-import-nav="queue"]')].find((button) => button.textContent?.includes(title))!
    await act(async () => openBatch('Release B').click())
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release B'))
    await act(async () => [...view.querySelectorAll('button')].find((button) => button.textContent === 'Accept')!.click())
    if (filterTiming === 'during') {
      const filter = view.querySelector<HTMLInputElement>('input[aria-label="Filter import queue"]')!
      await typeInput(filter, 'Release C')
      await act(async () => key(filter, 'Enter'))
      await act(async () => acknowledgement.resolve())
      expect(invokeMock.mock.calls.some(([command, args]) => command === 'lastfm_import_page' && args?.batchId === 3 && !args?.prepareOnly)).toBe(false)
    }
    const expected = filterTiming !== 'none' ? 'Release C' : 'Unrelated'
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain(expected))
    expect(openBatch(expected).getAttribute('aria-current')).toBe('true')
    if (filterTiming !== 'during') expect(document.activeElement).toBe(openBatch(expected))
    expect(view.querySelector('.import-queue-list')?.textContent).not.toContain('Release B')
  })

  it.each([false, true])('keeps acceptance safe and unlocks navigation before the next page loads (failure=%s)', async (fail) => {
    const fixtures = importerFixtures()
    const acknowledgement = deferred<unknown>()
    const nextPage = deferred<unknown>()
    let applying = false
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: fixtures.queue, total: 2, nextCursor: null }
      if (command === 'lastfm_import_page' && args?.prepareOnly) return null
      if (command === 'lastfm_import_page') return applying && args?.batchId === 2 ? nextPage.promise : fixtures.pages.get(Number(args?.batchId))
      if (command === 'lastfm_import_apply') { applying = true; await acknowledgement.promise; if (fail) throw new Error('Disk is full'); return fixtures.state }
      if (command === 'genre_values') return []
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One'))
    await act(async () => [...view.querySelectorAll('button')].find((button) => button.textContent === 'Accept')!.click())
    expect(view.textContent).toContain('Saving accepted batch…')
    expect(view.querySelector<HTMLButtonElement>('[data-import-nav="queue"]')!.disabled).toBe(true)
    if (fail) {
      await act(async () => acknowledgement.resolve(null))
      expect(view.querySelector('#import-review-title')?.textContent).toContain('Release One')
      expect(view.textContent).toContain('Your import queue is unchanged')
    } else {
      await act(async () => acknowledgement.resolve(fixtures.state))
      expect(view.querySelector('#import-review-title')).toBeNull()
      expect(view.querySelector<HTMLButtonElement>('[data-import-nav="queue"]')!.disabled).toBe(false)
      await act(async () => nextPage.resolve(fixtures.pages.get(2)))
      await waitFor(() => expect(view.querySelector('#import-review-title')?.textContent).toContain('Release Two'))
    }
    expect(view.querySelector<HTMLButtonElement>('[data-import-nav="queue"]')!.disabled).toBe(false)
  })
})

describe('Last.fm detail notifications', () => {
  it('keeps the picker reply when an older detail refresh finishes last', async () => {
    const fixtures = importerFixtures()
    const stale = deferred<unknown>()
    let reads = 0
    invokeMock.mockImplementation(async (command) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [fixtures.queue[0]], total: 1, nextCursor: null }
      if (command === 'lastfm_import_page') return ++reads === 1 ? fixtures.collectionPage : stale.promise
      if (command === 'lastfm_import_collection_preview_album') return fixtures.collectionPage
      if (command === 'metadata_values') return { genres: [], artists: [], albums: [] }
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('.import-selected-album-card')).not.toBeNull())
    await act(async () => [...view.querySelectorAll('button')].find((button) => button.textContent === 'Manage Albums…')!.click())
    await emitNativeEvent('lastfm-import-changed', null)
    await waitFor(() => expect(reads).toBe(2))
    await act(async () => view.querySelector<HTMLButtonElement>('.import-collection-dialog .import-selected-album button')!.click())
    expect(invokeMock.mock.calls.some(([command]) => command === 'lastfm_import_collection_preview_album')).toBe(true)
    await act(async () => stale.resolve({ ...fixtures.collectionPage, collection: null }))
    expect(view.querySelector('.import-selected-album-card')).not.toBeNull()
  })

  it.each([null, 1, 2])('only reuses the reply addressed to this batch (returned=%s)', async (returned) => {
    const fixtures = importerFixtures()
    const preview = deferred<unknown>()
    invokeMock.mockImplementation(async (command) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [fixtures.queue[0]], total: 1, nextCursor: null }
      if (command === 'lastfm_import_page') return fixtures.collectionPage
      if (command === 'lastfm_import_collection_preview_album') return preview.promise
      if (command === 'metadata_values') return { genres: [], artists: [], albums: [] }
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    await waitFor(() => expect(view.querySelector('.import-selected-album-card')).not.toBeNull())
    await act(async () => [...view.querySelectorAll('button')].find((button) => button.textContent === 'Manage Albums…')!.click())
    const before = invokeMock.mock.calls.length
    await act(async () => view.querySelector<HTMLButtonElement>('.import-collection-dialog .import-selected-album button')!.click())
    await emitNativeEvent('lastfm-import-changed', returned)
    await waitFor(() => expect(invokeMock.mock.calls.slice(before).map(([command]) => command)).toContain('lastfm_import_queue'))
    const calls = invokeMock.mock.calls.slice(before).map(([command]) => command)
    expect(calls).toContain('lastfm_import_state')
    expect(calls).toContain('lastfm_import_queue')
    await act(async () => preview.resolve(fixtures.collectionPage))
    expect(calls.filter(command => command === 'lastfm_import_page')).toHaveLength(returned === 1 ? 0 : 1)
  })

})

describe.skipIf(!process.env.RETUNE_TYPEAHEAD_AUDIT)('type-ahead audit', () => {
  it.each(process.env.RETUNE_WINDOW_FIRST ? [true, false] : [false, true])('measures settled edits through matching queue DOM (windowed %s)', async (windowed) => {
    const { state, queue, pages } = importerFixtures()
    const rows = Array.from({ length: 20000 }, (_, i) => ({
      ...queue[0], page: i + 1, artist: 'Artist', album: i % 2 ? 'Evening' : 'Morning',
      sourceSearch: i % 2 ? 'artist evening night' : 'artist morning dawn',
    }))
    const opened = JSON.stringify({ revision: 1, items: rows.slice(0, 64), index: rows.map(row => [row.page, 3]) })
    const chunks = Array.from({ length: rows.length / 1000 }, (_, i) => {
      const cursor = i * 1000
      return JSON.stringify({ cursor, items: rows.slice(cursor, cursor + 1000), total: rows.length, nextCursor: cursor + 1000 < rows.length ? cursor + 1000 : null })
    })
    const filters = new Map(['Morning', 'Evening'].map(query => {
      const matches = rows.filter(row => row.album === query)
      return [query, JSON.stringify({ revision: 1, items: matches.slice(0, 64), matches: matches.map(row => row.page) })]
    }))
    let openedAt = 0
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'lastfm_import_state') return state
      if (command === 'lastfm_import_queue') {
        openedAt ||= performance.now()
        if (!windowed) return JSON.parse(chunks[Number(args?.cursor ?? 0) / 1000])
        const request = args?.view as { kind: string; query: string }
        return JSON.parse(request.kind === 'open' ? opened : filters.get(request.query)!)
      }
      if (command === 'lastfm_import_page') return { ...pages.get(1)!, batchId: args?.batchId }
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const view = await render(<LastFmImporter />)
    const first = () => view.querySelector('[data-import-nav="queue"]')?.getAttribute('aria-label')
    await waitFor(() => expect(first()).toContain('Morning'))
    console.log('QUEUE_OPEN', windowed, (performance.now() - openedAt).toFixed(2))
    const input = view.querySelector<HTMLInputElement>('input[aria-label="Filter import queue"]')!
    const samples: number[] = []
    for (let i = 0; i < 10; i++) {
      await new Promise(resolve => setTimeout(resolve, 24))
      const query = i % 2 ? 'Morning' : 'Evening'
      const start = performance.now()
      await typeInput(input, query)
      while (!first()?.includes(query) && performance.now() - start < 500) {
        await act(async () => { await new Promise(resolve => setTimeout(resolve, 1)) })
      }
      samples.push(performance.now() - start)
      expect(first()).toContain(query)
    }
    console.log('QUEUE_DOM', windowed, samples.map(n => n.toFixed(2)).join(' '))
  })
  it('measures queue filtering without rendering or IPC', () => {
    const fixture = importerFixtures().queue[0]
    for (const size of [1000, 10000, 50000]) {
      const rows = Array.from({ length: size }, (_, index) => ({ ...fixture, page: index, artist: `Artist ${index}`, album: `Album ${index}` }))
      const samples: number[] = []
      for (let iteration = 0; iteration < 6; iteration++) {
        const start = performance.now()
        const result = filterImportQueue(rows, 'artist')
        const elapsed = performance.now() - start
        expect(result).toHaveLength(size)
        if (iteration > 0) samples.push(elapsed)
      }
      samples.sort((a, b) => a - b)
      console.log(`TYPEAHEAD filter rows=${size} median-ms=${samples[2].toFixed(2)} min=${samples[0].toFixed(2)} max=${samples[4].toFixed(2)}`)
    }
  })
  it.each([25, 250, 1000])('profiles importer genre typing with %i visible source rows', async (size) => {
    const fixtures = importerFixtures()
    const base = fixtures.pages.get(1)!
    const rows = Array.from({ length: size }, (_, index) => ({
      ...base.rows[0],
      source: { ...base.rows[0].source, stableId: `source-${index}`, track: `Track ${index}` },
      matchResult: null,
    }))
    const page = { ...base, rows, options: { ...base.options, selectedTrackIds: rows.map((row) => row.source.stableId) } }
    invokeMock.mockImplementation(async (command) => {
      if (command === 'lastfm_import_state') return fixtures.state
      if (command === 'lastfm_import_queue') return { cursor: 0, items: [fixtures.queue[0]], total: 1, nextCursor: null }
      if (command === 'lastfm_import_page') return page
      if (command === 'genre_values') return Array.from({ length: 200 }, (_, index) => `Genre ${index}`)
      if (command === 'get_appearance') return { theme: 'light' }
      return null
    })
    const durations: number[] = []
    const view = await render(<Profiler id="importer" onRender={(_, __, duration) => durations.push(duration)}><LastFmImporter /></Profiler>)
    await waitFor(() => expect(view.querySelectorAll('.import-track-row')).toHaveLength(size))
    const input = view.querySelector<HTMLInputElement>('input[aria-label="Import genre"]')!
    input.focus()
    const before = invokeMock.mock.calls.length
    const samples: number[] = []
    for (let index = 1; index <= 6; index++) {
      durations.length = 0
      await typeInput(input, 'z'.repeat(index))
      if (index > 1) samples.push(durations.reduce((sum, duration) => sum + duration, 0))
    }
    expect(invokeMock.mock.calls.length).toBe(before)
    samples.sort((a, b) => a - b)
    console.log(`TYPEAHEAD importer rows=${size} React-render-ms median=${samples[2].toFixed(2)} min=${samples[0].toFixed(2)} max=${samples[4].toFixed(2)} IPC=0`)
  })
  it('profiles main Get Info autocomplete with 20000 artist suggestions', async () => {
    invokeMock.mockImplementation(async (command) => command === 'metadata_values'
      ? { artists: Array.from({ length: 20000 }, (_, index) => `Artist ${index}`).sort(), albums: [], genres: [] } : null)
    const durations: number[] = []
    const view = await render(<Profiler id="info" onRender={(_, __, duration) => durations.push(duration)}><GetInfo
      track={info({ ...track(1, 'Track'), artist: '', album: '', genre: '' })}
      onCancel={() => {}} onSaved={() => {}} onError={() => {}}
    /></Profiler>)
    const input = [...view.querySelectorAll('label')].find((label) => label.textContent === 'Artist')!.querySelector('input')!
    const elapsed: number[] = []
    const renders: number[] = []
    for (let index = 1; index <= 6; index++) {
      durations.length = 0
      const start = performance.now()
      await typeInput(input, 'z'.repeat(index))
      if (index > 1) { elapsed.push(performance.now() - start); renders.push(durations.reduce((a, b) => a + b, 0)) }
    }
    elapsed.sort((a, b) => a - b); renders.sort((a, b) => a - b)
    expect(invokeMock.mock.calls.filter(([command]) => command === 'metadata_values')).toHaveLength(1)
    console.log(`TYPEAHEAD GetInfo artists=20000 event-to-DOM-ms median=${elapsed[2].toFixed(2)} range=${elapsed[0].toFixed(2)}..${elapsed[4].toFixed(2)} render-median=${renders[2].toFixed(2)}`)
  })

})

describe('type-ahead behavior', () => {
  it.each(['importer', 'main'].flatMap((surface) => ['harry', 'harry p', 'harry pot'].map((prefix) => ({ surface, prefix }))))('preserves newer typing when $surface acknowledges an older "$prefix" filter', async ({ surface, prefix }) => {
    vi.useFakeTimers()
    const commits: string[] = []
    let acknowledge!: (value: string) => void
    function SearchHarness() {
      const [query, setQuery] = useState('')
      acknowledge = setQuery
      const onQuery = (value: string) => { commits.push(value) }
      return surface === 'importer' ? <ImportQueueFilter value={query} onValue={onQuery} /> : <TransportBar
        playing={null} query={query} queryReset={0} scope="library" volume={50} searchRef={createRef<HTMLInputElement>()}
        onQuery={onQuery} onScope={() => {}} onPlay={() => {}} onPrev={() => {}} onNext={() => {}} onVolume={() => {}} onSeek={() => {}} onOrigin={() => {}} onArtwork={() => {}}
      />
    }
    const view = await render(<StrictMode><SearchHarness /></StrictMode>)
    const input = view.querySelector<HTMLInputElement>('input[type="search"]')!
    await typeInput(input, prefix)
    expect(commits).toEqual([])
    await act(async () => { vi.advanceTimersByTime(0) })
    expect(commits).toEqual([prefix])
    const newer = `${prefix}x`
    await typeInput(input, newer)
    input.setSelectionRange(2, 2)
    await act(async () => acknowledge(prefix))
    expect(input.value).toBe(newer)
    expect(input.selectionStart).toBe(2)
    await act(async () => { vi.advanceTimersByTime(11) })
    expect(commits).toEqual([prefix])
    await act(async () => { vi.advanceTimersByTime(1) })
    expect(commits).toEqual([prefix, newer])
  })

  it.each(['library', 'spotify'] as const)('expedites settled library edits and preserves remote timing in %s', async scope => {
    vi.useFakeTimers()
    const commits: string[] = []
    const view = await render(<TransportBar
      playing={null} query="eag" queryReset={0} scope={scope} volume={50} searchRef={createRef<HTMLInputElement>()}
      onQuery={value => commits.push(value)} onScope={() => {}} onPlay={() => {}} onPrev={() => {}} onNext={() => {}} onVolume={() => {}} onSeek={() => {}} onOrigin={() => {}} onArtwork={() => {}}
    />)
    const input = view.querySelector<HTMLInputElement>('input[type="search"]')!
    await typeInput(input, 'z')
    expect(commits).toEqual([])
    await act(async () => { vi.advanceTimersByTime(0) })
    const immediate = scope === 'library' ? ['z'] : []
    expect(commits).toEqual(immediate)
    await typeInput(input, 'eag')
    await act(async () => { vi.advanceTimersByTime(5) })
    await typeInput(input, 'eagle')
    await act(async () => { vi.advanceTimersByTime(scope === 'library' ? 11 : 79) })
    expect(commits).toEqual(immediate)
    await act(async () => { vi.advanceTimersByTime(1) })
    expect(commits).toEqual([...immediate, 'eagle'])
    if (scope === 'library') {
      // At 16 ms between edits the previous burst must no longer delay typing.
      await act(async () => { vi.advanceTimersByTime(4) })
      await typeInput(input, 'eagles')
      await act(async () => { vi.advanceTimersByTime(0) })
      expect(commits).toEqual(['z', 'eagle', 'eagles'])
      await act(async () => { vi.advanceTimersByTime(32) })
      await typeInput(input, '')
      await act(async () => { vi.advanceTimersByTime(0) })
      expect(commits).toEqual(['z', 'eagle', 'eagles', ''])
    }
  })

  it('keeps offscreen artist prefix matches, Tab neighbours and range selection in the full order', async () => {
    const names = Array.from({ length: 5000 }, (_, index) => index === 4000 ? 'Zebra' : `Artist ${index}`)
    const browse: BrowseView = {
      facets: { genres: ['Rock'], artists: names, albums: ['Album'] }, tracks: [track(1, 'Song')],
      albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false,
      counts: { tracks: 1, totalSecs: 180, perSource: { music: 1, podcasts: 0, audiobooks: 0 } },
    }
    invokeMock.mockImplementation(async command => {
      if (command === 'browse') return browse
      if (command === 'get_settings') return defaultSettings
      if (command === 'playlists_list') return []
      if (command === 'connection_state') return { connected: false, needsReauth: false, playbackAuthorized: false }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      return null
    })
    const view = await render(<App />)
    const artists = view.querySelector<HTMLElement>('[data-facet="art"]')!
    const row = (index: number) => artists.querySelector<HTMLButtonElement>(`[data-row-index="${index}"]`)
    expect(row(4001)).toBeNull()
    await act(async () => { row(0)!.focus(); key(row(0)!, 'z') })
    await waitFor(() => expect(document.activeElement).toBe(row(4001)))
    expect(row(4000)?.textContent).toBe('Artist 3999')
    expect(row(4002)?.textContent).toBe('Artist 4001')
    expect(artists.querySelectorAll('button').length).toBeLessThan(100)
    await act(async () => { row(5000)!.dispatchEvent(new MouseEvent('click', { bubbles: true, shiftKey: true })) })
    expect(invokeMock).toHaveBeenCalledWith('browse', expect.objectContaining({ sel: { genres: [], artists: names.slice(4000), albums: [] } }))
  })

  it('coalesces local queries behind one active browse, retains compatible rows, and skips Spotify typing', async () => {
    const initial: BrowseView = { facets: { genres: ['Classic Metal', 'Classic Rock'], artists: ['Artist'], albums: ['Album'] }, tracks: [track(1, 'Alpha One'), track(2, 'Alpha Two')], albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false, counts: { tracks: 2, totalSecs: 360, perSource: { music: 2, podcasts: 0, audiobooks: 0 } } }
    const held: ReturnType<typeof deferred<BrowseView>>[] = []
    let holdBrowse = false
    invokeMock.mockImplementation(async (command) => {
      if (command === 'browse') {
        if (!holdBrowse) return initial
        const request = deferred<BrowseView>()
        held.push(request)
        return request.promise
      }
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: false, needsReauth: false, playbackAuthorized: false }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return []
      if (command === 'subscribe_main_events') return 1
      return null
    })
    const view = await render(<StrictMode><App /></StrictMode>)
    await waitFor(() => expect(view.querySelectorAll('[data-track-id]')).toHaveLength(2))

    let row = view.querySelector<HTMLElement>('[data-track-id="1"]')!
    row.focus()
    for (const character of 'alpha tw') {
      await act(async () => { key(document.activeElement!, character) })
    }
    expect(view.querySelector('[data-track-id="2"]')?.classList.contains('selected')).toBe(true)

    holdBrowse = true
    const facet = view.querySelector<HTMLButtonElement>('[data-facet="cat"] [data-row-index="0"]')!
    facet.focus()
    expect(key(facet, ' ').defaultPrevented).toBe(false)
    for (const character of 'classic r') {
      await act(async () => { key(document.activeElement!, character) })
    }
    expect(view.querySelector('[data-facet="cat"] [data-row-index="2"]')?.classList.contains('active')).toBe(true)
    expect(held).toHaveLength(1)
    await act(async () => held[0].resolve(initial))
    await waitFor(() => expect(held).toHaveLength(2))
    await act(async () => held[1].resolve(initial))
    await waitFor(() => expect(view.textContent).not.toContain('Filtering library…'))

    const input = view.querySelector<HTMLInputElement>('input.search')!
    input.focus()
    input.setSelectionRange(0, input.value.length)
    expect(key(input, 'a', { metaKey: true }).defaultPrevented).toBe(false)
    expect(view.querySelectorAll('.track-row.selected')).toHaveLength(0)
    const browseCount = () => invokeMock.mock.calls.filter(([command]) => command === 'browse').length
    const before = browseCount()
    await typeInput(input, 'r')
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 130)) })
    expect(browseCount()).toBe(before + 1)
    expect(view.querySelector('[data-track-id="1"]')).not.toBeNull()
    expect(view.textContent).toContain('Filtering library…')

    await typeInput(input, 'ro')
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 130)) })
    await typeInput(input, 'roc')
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 130)) })
    expect(browseCount()).toBe(before + 1)

    const stale = { ...initial, tracks: [track(9, 'Stale')] }
    await act(async () => held[2].resolve(stale))
    await waitFor(() => expect(browseCount()).toBe(before + 2))
    expect(invokeMock.mock.calls.filter(([command]) => command === 'browse').at(-1)?.[1]?.query).toBe('roc')
    expect(view.querySelector('[data-track-id="9"]')).toBeNull()
    const latest = { ...initial, tracks: [track(3, 'Rock')] }
    await act(async () => held[3].resolve(latest))
    await waitFor(() => expect(view.querySelector('[data-track-id="3"]')).not.toBeNull())
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 1_010)) })
    const rockRow = view.querySelector<HTMLElement>('[data-track-id="3"]')!
    rockRow.focus()
    await act(async () => { key(rockRow, 'r'); await new Promise(requestAnimationFrame) })
    expect(rockRow.classList.contains('selected')).toBe(true)

    holdBrowse = false
    await act(async () => [...view.querySelectorAll<HTMLButtonElement>('.scope-pills button')].find((button) => button.textContent === 'Spotify')!.click())
    await waitFor(() => expect(view.textContent).not.toContain('Filtering library…'))
    const spotifyBefore = browseCount()
    for (const value of ['p', 'po', 'pop']) await typeInput(input, value)
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 140)) })
    expect(browseCount()).toBe(spotifyBefore)

    await typeInput(input, 'orphaned query')
    const podcasts = [...view.querySelectorAll<HTMLButtonElement>('.source-row')].find((button) => button.textContent?.includes('Podcasts'))!
    await act(async () => podcasts.click())
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 100)) })
    expect(input.value).toBe('')
    expect(invokeMock.mock.calls.filter(([command, args]) => command === 'browse' && args?.query === 'orphaned query')).toHaveLength(0)
  })

  it('ignores a late browse response after StrictMode unmount', async () => {
    const pending = deferred<BrowseView>()
    invokeMock.mockImplementation(async (command) => {
      if (command === 'browse') return pending.promise
      if (command === 'get_settings') return defaultSettings
      if (command === 'connection_state') return { connected: false, needsReauth: false, playbackAuthorized: false }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      if (command === 'playlists_list') return []
      if (command === 'subscribe_main_events') return 1
      return null
    })
    await render(<StrictMode><App /></StrictMode>)
    await waitFor(() => expect(invokeMock.mock.calls.some(([command]) => command === 'browse')).toBe(true))
    await act(async () => root?.unmount())
    await act(async () => pending.resolve({ facets: { genres: [], artists: [], albums: [] }, tracks: [], albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false, counts: { tracks: 0, totalSecs: 0, perSource: { music: 0, podcasts: 0, audiobooks: 0 } } }))
    expect(container?.textContent).toBe('')
  })
})

function mergeFixture(): TrackMergePreview {
  const tracks: DecisionTrack[] = [114, 0, 18].map((playCount, index) => ({
    ...track(index + 1, ['Chasing Fire', 'Chasing Fire (Single)', 'Chasing Fire (Remix)'][index]),
    artist: 'Lauv', album: index === 0 ? 'I met you when I was 18' : 'Chasing Fire', genre: index === 1 ? 'Pop' : 'Rock',
    rating: index === 1 ? 2 : 4, playCount, sources: sources({ savedTrack: true, savedAlbums: index === 0 ? ['I met you when I was 18'] : [], wholeAlbum: index === 0 }),
    addedAt: 1_600_000_000 + index, lastPlayedAt: 1_700_000_000 + index,
  }))
  return { tracks, target: tracks[0], revision: 'current' }
}

async function clickText(view: Element, text: string) {
  const button = [...view.querySelectorAll<HTMLButtonElement>('button')].find((button) => button.textContent === text)
  expect(button, `button ${text}`).toBeDefined()
  await act(async () => button!.click())
}

async function selectValue(select: HTMLSelectElement, value: string) {
  await act(async () => { select.value = value; select.dispatchEvent(new Event('change', { bubbles: true })) })
}

describe('library track decisions', () => {
  it('completes a late artist and selects only the suffix in Get Info', async () => {
    const artists = [...Array.from({ length: 200 }, (_, i) => 'Artist ' + i).sort(), 'Zebra']
    invokeMock.mockImplementation(async () => ({ revision: 1, artists, albums: [], genres: ['ROCK'], sourceGenres: { music: ['Rock'] } }))
    const view = await render(<GetInfo track={info(track(1, 'Song'))} onCancel={vi.fn()} onSaved={vi.fn()} onError={vi.fn()} />)
    const field = (label: string) => [...view.querySelectorAll('label')].find((node) => node.textContent === label)!.querySelector('input')!
    const artist = field('Artist')
    await typeInput(artist, 'ze')
    expect([artist.value, artist.selectionStart, artist.selectionEnd]).toEqual(['Zebra', 2, 5])
    await typeInput(field('Genre'), 'ro')
    expect(field('Genre').value).toBe('Rock')
  })

  it('reports an uncertain metadata save after adding missing tracks succeeds', async () => {
    invokeMock.mockImplementation(async (command) => {
      if (command === 'metadata_values') return { artists: [], albums: [], genres: [] }
      if (command === 'add_spotify_tracks') return [2]
      if (command === 'set_track_infos') throw new Error('Sync failed')
      return null
    })
    const onError = vi.fn()
    const onSaved = vi.fn()
    const tracks = [track(1, 'Existing'), { ...track(2, 'Missing'), id: null }]
    const view = await render(<MultipleItemInformation tracks={tracks} onCancel={vi.fn()} onSaved={onSaved} onError={onError} />)
    await clickText(view, 'Clear')
    await clickText(view, 'Save Overlay')
    await clickText(view, 'Yes')
    expect(invokeMock).toHaveBeenCalledWith('set_track_infos', { ids: [1, 2], edit: { ratingChange: { stars: null } } })
    expect(onError).toHaveBeenCalledWith('Couldn’t confirm this save. Check the selected tracks before trying again.')
    expect(onSaved).not.toHaveBeenCalled()
  })

  it('requires explicit conflict choices, validates custom totals, and retries and undoes a three-track merge', async () => {
    const fixture = mergeFixture()
    let attempts = 0
    invokeMock.mockImplementation(async (command) => {
      if (command === 'get_track_merge') return fixture
      if (command === 'merge_library_tracks') { if (++attempts === 1) throw new Error('Disk unavailable'); return 1 }
      return null
    })
    const changed = vi.fn()
    const closed = vi.fn()
    const view = await render(<StrictMode><TrackMergeDialog ids={[1, 2, 3]} onClose={closed} onChanged={changed} /></StrictMode>)
    await waitFor(() => expect(view.querySelectorAll('.merge-recording')).toHaveLength(3))
    expect(view.querySelector<HTMLInputElement>('.merge-recording input')?.checked).toBe(true)
    expect(view.querySelector('.merge-fields')).not.toBeNull()
    expect(view.querySelector('.merge-preview')).not.toBeNull()
    expect(view.querySelector('.merge-steps')).toBeNull()
    expect(view.querySelector('.merge-recording.chosen')?.textContent).toContain('Saved album')
    expect(view.querySelector('.merge-recording.chosen')?.textContent).toContain('Most plays')
    if (process.env.RETUNE_DECISIONS_PREVIEW) {
      const { writeFileSync, readFileSync } = await import('node:fs')
      writeFileSync(`${process.env.RETUNE_DECISIONS_PREVIEW}-recording.html`, '<!doctype html><html data-theme="light"><meta charset="utf-8"><style>' + ['src/index.css', 'src/App.css', 'src/trackDecisions.css'].map((path) => readFileSync(path, 'utf8')).join('\n') + '</style><body>' + view.innerHTML + '</body></html>')
    }
    const proceed = () => [...view.querySelectorAll<HTMLButtonElement>('button')].find((button) => button.textContent === 'Merge tracks')!
    expect(proceed().disabled).toBe(true)
    await typeInput(view.querySelector<HTMLInputElement>('input[list="merge-genres"]')!, 'Rock')
    expect(proceed().disabled).toBe(true)
    await selectValue(view.querySelector('select')!, '4')
    expect(proceed().disabled).toBe(false)
    expect([...view.querySelectorAll('.merge-count-options > label')].map((label) => label.textContent)).toEqual(['Sum (recommended)', 'Keep highest', 'Set a custom total'])
    expect(view.querySelector<HTMLInputElement>('input[name="play-count"]')?.checked).toBe(true)
    expect(view.querySelector('.merge-total')?.textContent).toContain('132 plays')
    await act(async () => view.querySelectorAll<HTMLInputElement>('input[name="play-count"]')[1].click())
    expect(view.querySelector('.merge-total')?.textContent).toContain('114 plays')
    await act(async () => view.querySelectorAll<HTMLInputElement>('input[name="play-count"]')[2].click())
    const number = view.querySelector<HTMLInputElement>('input[type="number"]')!
    for (const value of ['-1', '1.5', '4294967296', '25']) {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(number, value)
      await act(async () => number.dispatchEvent(new InputEvent('input', { bubbles: true })))
      expect(proceed().disabled).toBe(value !== '25')
    }
    expect(view.querySelector('.merge-result')?.textContent).toContain('25 plays')
    await typeInput(view.querySelector<HTMLInputElement>('.merge-title-field input')!, 'My merged recording')
    expect(view.querySelector('.merge-result > strong')?.textContent).toBe('My merged recording')
    expect(invokeMock.mock.calls.some(([command]) => command === 'merge_library_tracks')).toBe(false)
    if (process.env.RETUNE_DECISIONS_PREVIEW) {
      const { writeFileSync, readFileSync } = await import('node:fs')
      const copy = view.cloneNode(true) as HTMLElement
      view.querySelectorAll<HTMLInputElement>('input').forEach((input, index) => {
        const clone = copy.querySelectorAll('input')[index]
        clone.setAttribute('value', input.value)
        clone.toggleAttribute('checked', input.checked)
      })
      view.querySelectorAll('select').forEach((select, index) => {
        for (const option of copy.querySelectorAll('select')[index].options) option.toggleAttribute('selected', option.value === select.value)
      })
      writeFileSync(`${process.env.RETUNE_DECISIONS_PREVIEW}-review.html`, '<!doctype html><html data-theme="light"><meta charset="utf-8"><style>' + ['src/index.css', 'src/App.css', 'src/trackDecisions.css'].map((path) => readFileSync(path, 'utf8')).join('\n') + '</style><body>' + copy.innerHTML + '</body></html>')
    }
    await clickText(view, 'Merge tracks')
    expect(view.querySelector('[role="alert"]')?.textContent).toContain('Couldn’t merge these tracks. Your library is unchanged. Try again.')
    expect(view.querySelector('[role="alert"]')?.textContent).not.toContain('Disk unavailable')
    expect(changed).not.toHaveBeenCalled()
    await clickText(view, 'Merge tracks')
    expect(invokeMock).toHaveBeenLastCalledWith('merge_library_tracks', { ids: [1, 2, 3], targetUri: fixture.target!.uri, edit: { name: 'My merged recording', artist: 'Lauv', album: fixture.target!.album, genre: 'Rock', rating: 4, playCount: { mode: 'custom', value: 25 } }, expectedRevision: 'current' })
    expect(changed).toHaveBeenCalledWith(1)
    await clickText(view, 'Undo merge')
    expect(invokeMock).toHaveBeenLastCalledWith('undo_track_merge', { id: 1 })
    expect(closed).toHaveBeenCalledOnce()
    expect(invokeMock.mock.calls.some(([command]) => /^(add|remove)_spotify/.test(command))).toBe(false)
  })

  it('includes an existing different recording in the preview and ignores obsolete search responses', async () => {
    const fixture = mergeFixture()
    fixture.tracks.forEach((track) => { track.genre = 'Rock'; track.rating = 4 })
    const external = { ...fixture.tracks[0], id: 99, uri: 'spotify:track:acoustic', name: 'Chasing Fire (Acoustic)', playCount: 9 }
    const stale = deferred<unknown>()
    const targetPreview = deferred<TrackMergePreview>()
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'get_track_merge') return args?.targetUri ? targetPreview.promise : fixture
      if (command === 'spotify_search') return args?.query === 'old' ? stale.promise : { tracks: { items: [{ ...external, artist: 'Lauv' }], total: 1, nextOffset: null } }
      return null
    })
    const view = await render(<TrackMergeDialog ids={[1, 2, 3]} onClose={vi.fn()} onChanged={vi.fn()} />)
    const query = view.querySelector<HTMLInputElement>('input[aria-label="Search recordings"]')!
    await typeInput(query, 'old'); await clickText(view, 'Search')
    await typeInput(query, 'new'); await clickText(view, 'Search')
    await act(async () => stale.resolve({ tracks: { items: [], nextOffset: null } }))
    expect(view.querySelector('.merge-search-results')?.textContent).toContain('Acoustic')
    await act(async () => view.querySelector<HTMLButtonElement>('.merge-search-results button')!.click())
    expect(invokeMock).toHaveBeenLastCalledWith('get_track_merge', { ids: [1, 2, 3], targetUri: external.uri })
    expect(view.querySelector('.merge-editor')?.matches(':disabled')).toBe(true)
    expect(view.querySelector('.merge-title-field input')?.matches(':disabled')).toBe(true)
    expect(view.querySelector('input[name="play-count"]')?.matches(':disabled')).toBe(true)
    await act(async () => targetPreview.resolve({ ...fixture, target: external, revision: 'external' }))
    expect(view.querySelector<HTMLInputElement>('.merge-title-field input')?.value).toBe(external.name)
    expect(view.querySelector('.merge-editor')?.matches(':disabled')).toBe(false)
    expect(view.querySelector('.merge-total')?.textContent).toContain('141 plays')
    expect(view.textContent).toContain('Its existing history is included above.')
    await clickText(view, 'Merge tracks')
    expect(invokeMock.mock.calls.findLast(([command]) => command === 'merge_library_tracks')?.[1]?.edit).toMatchObject({ playCount: { mode: 'sum' } })
  })

  it.each([
    ['track', sources({ savedTrack: true }), true, 'move its Retune entry'],
    ['both', sources({ savedTrack: true, savedAlbums: ['Album'] }), true, 'excluded from sequential playback'],
    ['album', sources({ savedAlbums: ['Album'] }), false, 'not individually saved'],
    ['unknown', sources({ savedTrack: null, membershipKnown: false }), false, 'Sync Spotify'],
  ] as const)('handles %s membership before offering a Spotify removal', async (_, membership, enabled, explanation) => {
    invokeMock.mockImplementation(async (command) => command === 'get_track' ? info(track(1, 'Song'), { sources: membership }) : null)
    const changed = vi.fn()
    const view = await render(<RemoveTrackDialog tracks={[track(1, 'Song')]} spotify onClose={vi.fn()} onChanged={changed} />)
    expect(view.textContent).toContain(explanation)
    const remove = [...view.querySelectorAll<HTMLButtonElement>('button')].find((button) => button.textContent === 'Remove from Spotify')!
    expect(remove.disabled).toBe(!enabled)
    expect(invokeMock.mock.calls.some(([command]) => command === 'remove_spotify_track')).toBe(false)
    await act(async () => remove.click())
    if (enabled) { expect(invokeMock).toHaveBeenLastCalledWith('remove_spotify_track', { uri: 'spotify:track:1' }); expect(changed).toHaveBeenCalledOnce() }
    else { expect(changed).not.toHaveBeenCalled(); await clickText(view, 'Exclude from playback'); expect(invokeMock).toHaveBeenLastCalledWith('set_track_enabled', { id: 1, enabled: false }) }
  })

  it('removes locally with retry and restores through the dedicated list without Spotify writes', async () => {
    let attempts = 0
    invokeMock.mockImplementation(async (command) => {
      if (command === 'remove_retune_tracks' && ++attempts === 1) throw new Error('Write failed')
      if (command === 'removed_retune_tracks') return [mergeFixture().tracks[0]]
      return null
    })
    const changed = vi.fn()
    const view = await render(<RemoveTrackDialog tracks={[track(1, 'Song'), track(2, 'Other')]} spotify={false} onClose={vi.fn()} onChanged={changed} />)
    await clickText(view, 'Remove from Retune')
    expect(view.querySelector('[role="alert"]')?.textContent).toContain('Couldn’t remove these tracks from Retune. Your library is unchanged. Try again.')
    expect(view.querySelector('[role="alert"]')?.textContent).not.toContain('Write failed')
    await clickText(view, 'Remove from Retune')
    expect(invokeMock).toHaveBeenLastCalledWith('remove_retune_tracks', { ids: [1, 2] })
    await act(async () => show(<RemovedTracksManager onBack={vi.fn()} onChanged={changed} />))
    expect(view.textContent).toContain('114 plays')
    await clickText(view, 'Add to Retune')
    expect(invokeMock).toHaveBeenLastCalledWith('restore_retune_track', { uri: 'spotify:track:1' })
    expect(view.textContent).toContain('No removed tracks')
    expect(invokeMock.mock.calls.some(([command]) => command.includes('spotify'))).toBe(false)
  })

  it('opens removed tracks from Library preferences and returns to the Library tab', async () => {
    const settings: Settings = { ...defaultSettings, theme: 'light' }
    const lastfm: LastFmState = { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null }
    const changed = vi.fn()
    invokeMock.mockImplementation(async (command) => command === 'removed_retune_tracks' ? [] : null)
    const view = await render(<Preferences settings={settings} lastfm={lastfm} lastfmImport={idleLastFmImport()} onZoom={vi.fn()} onCancel={vi.fn()} onLastfm={vi.fn()} onImport={vi.fn()} onLibraryChanged={changed} onSave={vi.fn()} />)

    await act(async () => view.querySelector<HTMLButtonElement>('#preferences-library-tab')!.click())
    expect(view.textContent).toContain('Removed tracks')
    await clickText(view, 'Manage…')
    await waitFor(() => expect(view.querySelector('#removed-tracks-title')).not.toBeNull())
    expect(invokeMock).toHaveBeenCalledWith('removed_retune_tracks', undefined)
    await clickText(view, '‹ Library preferences')
    expect(view.querySelector('#removed-tracks-title')).toBeNull()
    expect(view.textContent).toContain('Recover tracks removed from Retune')
    expect(changed).not.toHaveBeenCalled()
  })

  it('shows sources and merge lineage in Get Info while protecting unsaved fields from undo', async () => {
    invokeMock.mockImplementation(async (command) => command === 'metadata_values' ? { artists: [], albums: [], genres: [] } : null)
    const value = info({ ...track(1, 'Chosen'), playCount: 114 }, { sources: sources({ savedAlbums: ['Album'] }), mergedSources: mergeFixture().tracks, latestMergeAt: 1_700_000_000 })
    const view = await render(<GetInfo track={value} onCancel={vi.fn()} onSaved={vi.fn()} onError={vi.fn()} />)
    expect(view.textContent).toContain('Saved Spotify album · Album')
    expect(view.textContent).toContain('Play history · 114 plays')
    expect(view.textContent).toContain('Merged recordings (3)')
    const name = [...view.querySelectorAll('label')].find((label) => label.textContent === 'Name')!.querySelector('input')!
    await typeInput(name, 'Edited')
    const undo = [...view.querySelectorAll<HTMLButtonElement>('button')].find((button) => button.textContent === 'Undo last merge')!
    expect(undo.disabled).toBe(true)
    await act(async () => view.querySelector<HTMLInputElement>('.info-enabled input')!.click())
    expect(name.value).toBe('Edited')
    expect(invokeMock).toHaveBeenLastCalledWith('set_track_enabled', { id: 1, enabled: false })
    await typeInput(name, 'Chosen')
    expect(undo.disabled).toBe(false)
    await act(async () => undo.click())
    expect(invokeMock).toHaveBeenLastCalledWith('undo_track_merge', { id: 1 })
  })
})

function track(id: number, name: string): Track {
  return {
    id, uri: `spotify:track:${id}`, name, artist: 'Artist', album: 'Album', genre: 'Rock', discNo: 1, trackNo: id,
    durationSecs: 180, enabled: true, playCount: 0, lastPlayedAt: null, addedAt: null, releaseDate: null,
    kind: null, bitrateKbps: null, overridden: false, isLocal: false, rating: null,
  }
}

function importerFixtures() {
  const state = {
    phase: 'review', username: 'listener', spotifyAccountId: 'spotify-user', historyTo: 100, downloadedThrough: 100,
    nextPage: 1, totalPages: 1, downloadedPages: 1, totalScrobbles: 5, includedScrobbles: 5, processedScrobbles: 5,
    defaults: { importContent: true, includeHistoricalPlayCounts: true, wholeAlbum: false }, remaining: 5,
    retryableError: null, searchTerms: true, syncing: false, lastSyncedAt: null, pendingReview: 2, syncProblem: null,
    applyingAll: false, spotifyLimit: null,
  }
  const queue = [
    { page: 1, artist: 'Artist', album: 'Release One', playCount: 3, importedPlayCount: 0, remainingPlayCount: 3, latest: 30, sourceCount: 1, remaining: true, albumEntities: 1, trackEntities: 0 },
    { page: 2, artist: 'Artist', album: 'Release Two', playCount: 2, importedPlayCount: 0, remainingPlayCount: 2, latest: 20, sourceCount: 1, remaining: true, albumEntities: 1, trackEntities: 0 },
  ]
  const selectedCandidate = albumCandidate('spotify:album:selected', 'Selected Release')
  const searchCandidate = albumCandidate('spotify:album:alternate', 'Alternate Release')
  const page = (batchId: number, album: string) => ({
    state, batchId, artist: 'Artist', album, pageNumber: batchId, pageCount: 2,
    rows: [{
      source: { stableId: `source-${batchId}`, artist: 'Artist', album, track: `Track ${batchId}`, playCount: batchId === 1 ? 3 : 2, earliest: 10, latest: 30, variants: [] },
      decision: { status: 'pending' },
      matchResult: { sourceId: `source-${batchId}`, searchTerm: 'query', confidence: 'exact', selectedUri: selectedCandidate.uri, candidates: [selectedCandidate], trackMatches: { [`source-${batchId}`]: selectedCandidate.trackUris[0] } },
    }],
    options: { importContent: true, includeHistoricalPlayCounts: true, wholeAlbum: false, genre: null, rating: null, selectedTrackIds: [`source-${batchId}`] },
    fuzzyGroups: {}, countModes: {}, resolvedCounts: {}, lockedCountModes: [], collection: null,
  })
  const pages = new Map([[1, page(1, 'Release One')], [2, page(2, 'Release Two')]])
  const collection = {
    cachedAlbums: [selectedCandidate], selectedAlbumUris: [selectedCandidate.uri], fullAlbumUris: [], wholeAlbumReady: false,
    coverage: { matched: 1, ambiguous: 0, unresolved: 0, selectedAlbums: [{ uri: selectedCandidate.uri, matched: 1, uniqueCoverage: 1 }], previews: [] },
  }
  const collectionPage = { ...pages.get(1)!, collection }
  return { state, queue, pages, collectionPage, searchCandidate }
}

function albumCandidate(uri: string, name: string) {
  return {
    uri, name, artist: 'Artist', inLibrary: false, relation: 'best-match', trackUris: [`${uri}:track:1`],
    trackNames: ['Track 1'], trackArtists: ['Artist'], trackAlbums: [name], imageUrl: null, releaseDate: '2020',
    albumType: 'album', totalTracks: 1, trackNumbers: [1], trackDurations: [180],
  }
}


describe('native Preferences window', () => {
  const preferencesFixture = () => {
    invokeMock.mockImplementation(async command => {
      if (command === 'get_settings') return defaultSettings
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      return null
    })
  }

  it('uses the saved preference for browser ordering and keeps selection identities', async () => {
    let settings = { ...defaultSettings }
    const tracks = [
      { ...track(1, 'Queen song'), artist: 'Queen', album: 'Queen' },
      { ...track(2, 'Beatles song'), artist: 'The Beatles', album: 'The Abbey Road' },
    ]
    const browse: BrowseView = {
      facets: { genres: ['Rock'], artists: ['Queen', 'The Beatles'], albums: ['Queen', 'The Abbey Road'] }, tracks,
      albumRating: null, albumRatingArtist: null, albumRatingAmbiguous: false,
      counts: { tracks: 2, totalSecs: 360, perSource: { music: 2, podcasts: 0, audiobooks: 0 } },
    }
    invokeMock.mockImplementation(async command => {
      if (command === 'get_settings') return settings
      // Rust lists artists, albums and rows in the preferred order.
      if (command === 'browse') return settings.ignoreLeadingThe
        ? { ...browse, facets: { ...browse.facets, artists: ['The Beatles', 'Queen'] }, tracks: [tracks[1], tracks[0]] } : browse
      if (command === 'playlists_list') return []
      if (command === 'connection_state') return { connected: false, needsReauth: false, playbackAuthorized: false }
      if (command === 'spotify_sync_status') return spotifyStatus()
      if (command === 'lastfm_state') return { available: false, connected: false }
      if (command === 'lastfm_import_state') return idleLastFmImport()
      return null
    })
    const view = await render(<App />)
    const artists = () => [...view.querySelectorAll('[data-facet="art"] [data-row-index]')].slice(1).map(row => row.textContent)
    expect(artists()).toEqual(['Queen', 'The Beatles'])
    settings = { ...settings, ignoreLeadingThe: true }
    await emitNativeEvent('settings-changed', null)
    expect(artists()).toEqual(['The Beatles', 'Queen'])
    expect(view.querySelector('.track-window [data-track-id]')?.getAttribute('data-track-id')).toBe('2')
    const artist = view.querySelector<HTMLButtonElement>('[data-facet="art"] [data-row-index="1"]')!
    await act(async () => artist.click())
    expect(invokeMock).toHaveBeenCalledWith('browse', expect.objectContaining({
      sel: { genres: [], artists: ['The Beatles'], albums: [] }, view: { sort: { column: null, desc: false, ignoreLeadingThe: true } },
    }))
    await act(async () => { key(document.body, ',', { metaKey: true }) })
    expect(invokeMock).toHaveBeenCalledWith('open_preferences', undefined)
    expect(view.querySelector('.preferences')).toBeNull()
  })

  it('discards local settings and text size changes on Cancel', async () => {
    preferencesFixture()
    const view = await render(<PreferencesWindow />)
    const range = view.querySelector<HTMLInputElement>('[aria-label="Text size"]')!
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(range, '1.3')
    await act(async () => range.dispatchEvent(new Event('input', { bubbles: true })))
    await act(async () => view.querySelector<HTMLButtonElement>('#preferences-library-tab')!.click())
    await act(async () => view.querySelector<HTMLInputElement>('.preference-content input[type="checkbox"]')!.click())
    await clickText(view, 'Cancel')
    expect(closeWindowMock).toHaveBeenCalledOnce()
    expect(invokeMock.mock.calls.some(([command]) => command === 'update_settings')).toBe(false)
  })

  it('saves a custom audio cache size, rejects an invalid one, and clears immediately', async () => {
    let usage = cacheUsage(2)
    invokeMock.mockImplementation(async (command) => {
      if (command === 'audio_cache_usage') return usage
      if (command === 'clear_audio_cache') return usage = cacheUsage(0)
      return null
    })
    const save = vi.fn()
    const lastfm: LastFmState = { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null }
    const view = await render(<Preferences settings={{ ...defaultSettings, playbackBackend: 'local' }} lastfm={lastfm} lastfmImport={idleLastFmImport()} onZoom={vi.fn()} onCancel={vi.fn()} onLastfm={vi.fn()} onImport={vi.fn()} onSave={save} />)
    const openTab = (name: string) => act(async () => view.querySelector<HTMLButtonElement>(`#preferences-${name}-tab`)!.click())
    const enter = async (value: string) => {
      const input = view.querySelector<HTMLInputElement>('[aria-label="Other audio cache size in GB"]')!
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(input, value)
      await act(async () => input.dispatchEvent(new Event('input', { bubbles: true })))
    }
    await openTab('audio')
    await waitFor(() => expect(view.textContent).toContain('2.0 of 2 GB used'))

    await enter('1')
    expect(view.textContent).toContain('Least recently played tracks are removed when you click OK.')
    for (const invalid of ['', '0', '2.5', '501', 'lots']) {
      await enter(invalid)
      expect(view.textContent).toContain('Enter a whole number from 1 to 500.')
    }
    await openTab('library')
    await clickText(view, 'OK')
    expect(save).not.toHaveBeenCalled()
    expect(view.textContent).toContain('Enter a whole number from 1 to 500.')
    expect(document.activeElement?.getAttribute('aria-label')).toBe('Other audio cache size in GB')

    await clickText(view, 'Clear all')
    await waitFor(() => expect(view.textContent).toContain('Empty'))
    expect(save).not.toHaveBeenCalled()

    await enter('50')
    await clickText(view, 'OK')
    expect(save).toHaveBeenCalledWith(expect.objectContaining({ audioCacheGb: 50 }))
  })

  it('clears other qualities only when there are some for the saved quality', async () => {
    let usage = cacheUsage(2, 0.75)
    invokeMock.mockImplementation(async (command) => {
      if (command === 'clear_audio_cache') return usage = cacheUsage(1.25)
      return command === 'audio_cache_usage' ? usage : null
    })
    const lastfm: LastFmState = { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null }
    const view = await render(<Preferences settings={{ ...defaultSettings, playbackBackend: 'local', streamingBitrate: 320 }} lastfm={lastfm} lastfmImport={idleLastFmImport()} onZoom={vi.fn()} onCancel={vi.fn()} onLastfm={vi.fn()} onImport={vi.fn()} onSave={vi.fn()} />)
    await act(async () => view.querySelector<HTMLButtonElement>('#preferences-audio-tab')!.click())
    const button = (label: string) => [...view.querySelectorAll('button')].find((item) => item.textContent === label)!
    const pick = (label: string) => act(async () => view.querySelector<HTMLInputElement>(`[aria-label="${label}"]`)!.click())
    await waitFor(() => expect(view.textContent).toContain('2.0 of 2 GB used, 0.8 GB at other qualities'))
    expect(button('Clear other qualities').disabled).toBe(false)

    await pick('High, 160 kbps')
    expect(view.textContent).not.toContain('at other qualities')
    expect(button('Clear other qualities').disabled).toBe(true)
    expect(button('Clear all').disabled).toBe(false)
    await pick('Very High, 320 kbps')

    await clickText(view, 'Clear other qualities')
    expect(invokeMock).toHaveBeenCalledWith('clear_audio_cache', { bitrate: 320, onlyOtherQualities: true })
    await waitFor(() => expect(view.textContent).toContain('1.3 of 2 GB used'))
    expect(view.textContent).not.toContain('at other qualities')
    expect(button('Clear other qualities').disabled).toBe(true)
    expect(button('Clear all').disabled).toBe(false)
  })

  it('measures other qualities again when the saved quality changes', async () => {
    let finish!: (usage: AudioCacheUsage) => void
    let finishClear!: (usage: AudioCacheUsage) => void
    invokeMock.mockImplementation(async (command, args) => {
      if (command === 'clear_audio_cache') return new Promise<AudioCacheUsage>((resolve) => { finishClear = resolve })
      if (command !== 'audio_cache_usage') return null
      return (args as { bitrate: number }).bitrate === 160 ? cacheUsage(2, 0.5) : new Promise<AudioCacheUsage>((resolve) => { finish = resolve })
    })
    const lastfm: LastFmState = { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null }
    const preferences = (streamingBitrate: number) => <Preferences settings={{ ...defaultSettings, playbackBackend: 'local', streamingBitrate }} lastfm={lastfm} lastfmImport={idleLastFmImport()} onZoom={vi.fn()} onCancel={vi.fn()} onLastfm={vi.fn()} onImport={vi.fn()} onSave={vi.fn()} />
    const view = await render(preferences(160))
    await act(async () => view.querySelector<HTMLButtonElement>('#preferences-audio-tab')!.click())
    const button = () => [...view.querySelectorAll('button')].find((item) => item.textContent === 'Clear other qualities')!
    await waitFor(() => expect(button().disabled).toBe(false))

    await act(async () => view.querySelector<HTMLInputElement>('[aria-label="Very High, 320 kbps"]')!.click())
    await act(async () => show(preferences(320)))
    expect(button().disabled).toBe(true)
    await act(async () => finish(cacheUsage(2, 1.5)))
    expect(view.textContent).toContain('1.5 GB at other qualities')
    expect(button().disabled).toBe(false)

    const measurements = () => invokeMock.mock.calls.filter(([command]) => command === 'audio_cache_usage').length
    const before = measurements()
    await clickText(view, 'Clear other qualities')
    await act(async () => finishClear(cacheUsage(2, 1)))
    expect(measurements()).toBe(before)

    await clickText(view, 'Clear other qualities')
    await act(async () => view.querySelector<HTMLInputElement>('[aria-label="High, 160 kbps"]')!.click())
    await act(async () => show(preferences(160)))
    expect(measurements()).toBe(before)
    await act(async () => finishClear(cacheUsage(1)))
    expect(measurements()).toBe(before + 1)
    expect(view.textContent).toContain('0.5 GB at other qualities')
  })

  it('keeps a preset size when the custom field is only focused, and a clear across tab changes', async () => {
    let failMeasuring!: (error: Error) => void
    let failClearing!: (error: Error) => void
    const measured = new Promise<AudioCacheUsage>((_, reject) => { failMeasuring = reject })
    const cleared = new Promise<AudioCacheUsage>((_, reject) => { failClearing = reject })
    let measurements = 0
    invokeMock.mockImplementation(async (command) => {
      if (command === 'audio_cache_usage') return measurements++ ? cacheUsage(2) : measured
      if (command === 'clear_audio_cache') return cleared
      return null
    })
    const save = vi.fn()
    const lastfm: LastFmState = { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null }
    const view = await render(<Preferences settings={{ ...defaultSettings, playbackBackend: 'local' }} lastfm={lastfm} lastfmImport={idleLastFmImport()} onZoom={vi.fn()} onCancel={vi.fn()} onLastfm={vi.fn()} onImport={vi.fn()} onSave={save} />)
    const openTab = (name: string) => act(async () => view.querySelector<HTMLButtonElement>(`#preferences-${name}-tab`)!.click())
    await openTab('audio')
    const input = view.querySelector<HTMLInputElement>('[aria-label="Other audio cache size in GB"]')!
    await act(async () => { input.focus(); input.blur() })

    await clickText(view, 'Clear all')
    await act(async () => failMeasuring(new Error('stale')))
    expect(view.textContent).not.toContain('Couldn’t measure')
    await openTab('library')
    await openTab('audio')
    expect(view.textContent).toContain('Clearing…')
    expect(measurements).toBe(1)
    await openTab('library')
    await act(async () => failClearing(new Error('busy')))
    await openTab('audio')
    expect(view.textContent).toContain('Couldn’t clear the audio cache. Try again.')
    expect(view.textContent).toContain('2.0 of 2 GB used')

    await clickText(view, 'OK')
    expect(save).toHaveBeenCalledWith(expect.objectContaining({ audioCacheGb: 2 }))
  })

  it('drops a failed cache measurement once a later one succeeds', async () => {
    let measurements = 0
    invokeMock.mockImplementation(async (command) => {
      if (command !== 'audio_cache_usage') return null
      if (++measurements % 2) return cacheUsage(measurements === 1 ? 0 : 2)
      throw new Error('busy')
    })
    const lastfm: LastFmState = { available: false, connected: false, username: null, pending: false, reconnectRequired: false, problem: null }
    const view = await render(<Preferences settings={defaultSettings} lastfm={lastfm} lastfmImport={idleLastFmImport()} onZoom={vi.fn()} onCancel={vi.fn()} onLastfm={vi.fn()} onImport={vi.fn()} onSave={vi.fn()} />)
    const openTab = (name: string) => act(async () => view.querySelector<HTMLButtonElement>(`#preferences-${name}-tab`)!.click())
    await openTab('audio')
    const clear = () => [...view.querySelectorAll('button')].find((button) => button.textContent === 'Clear all')!
    expect(view.textContent).toContain('Empty')
    expect(clear().disabled).toBe(true)
    await openTab('library')
    await openTab('audio')
    expect(view.textContent).not.toContain('Empty')
    expect(clear().disabled).toBe(false)
    expect(view.textContent).toContain('Couldn’t measure the audio cache.')
    await openTab('library')
    await openTab('audio')
    expect(view.textContent).toContain('2.0 of 2 GB used')
    expect(view.textContent).not.toContain('Couldn’t measure')
  })

  it('signs in to Spotify after a new Client ID, and only then', async () => {
    preferencesFixture()
    const view = await render(<PreferencesWindow />)
    await act(async () => view.querySelector<HTMLButtonElement>('#preferences-library-tab')!.click())
    const save = async (clientId: string) => {
      const input = view.querySelector<HTMLInputElement>('[aria-label="Spotify client ID"]')!
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(input, clientId)
      await act(async () => input.dispatchEvent(new Event('input', { bubbles: true })))
      invokeMock.mockClear()
      await clickText(view, 'OK')
      return invokeMock.mock.calls.map(([command]) => command).filter((command) => command === 'update_settings' || command === 'start_spotify_sign_in')
    }
    expect(await save('')).toEqual(['update_settings'])
    expect(view.textContent).not.toContain('OK opens Spotify')
    expect(await save(' new-client ')).toEqual(['update_settings', 'start_spotify_sign_in'])
    expect(view.textContent).toContain('OK opens Spotify')
    expect(closeWindowMock).toHaveBeenCalledTimes(2)
  })

  it('saves the alphabetizing preference and only closes after a successful save', async () => {
    preferencesFixture()
    const view = await render(<PreferencesWindow />)
    await act(async () => view.querySelector<HTMLButtonElement>('#preferences-library-tab')!.click())
    const checkbox = view.querySelector<HTMLInputElement>('.preference-content input[type="checkbox"]')!
    expect(checkbox.checked).toBe(false)
    await act(async () => checkbox.click())
    invokeMock.mockImplementation(async command => {
      if (command === 'update_settings') throw new Error('disk full')
      return null
    })
    const submit = () => view.querySelector('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    await act(async () => { submit() })
    expect(closeWindowMock).not.toHaveBeenCalled()
    expect(view.querySelector('[role="alert"]')?.textContent).toContain('Couldn’t finish saving')
    expect(checkbox.checked).toBe(true)
    const pending = deferred<null>()
    invokeMock.mockImplementation(async () => pending.promise)
    await act(async () => { submit(); submit() })
    expect(view.querySelector<HTMLButtonElement>('button[type="submit"]')?.disabled).toBe(true)
    expect(invokeMock.mock.calls.filter(([command]) => command === 'update_settings')).toHaveLength(2)
    expect(invokeMock).toHaveBeenLastCalledWith('update_settings', { patch: expect.objectContaining({ ignoreLeadingThe: true, zoom: 1 }) })
    expect(closeWindowMock).not.toHaveBeenCalled()
    await act(async () => pending.resolve(null))
    expect(closeWindowMock).toHaveBeenCalledOnce()
  })
})


describe('Last.fm sync footer', () => {
  it('shows incremental progress, preserves the failure reason, and allows retry', async () => {
    let state = idleLastFmImport({ syncing: true, syncProgress: { downloadedPages: 2, totalPages: 5 } })
    invokeMock.mockImplementation(async (command) => {
      if (command === 'lastfm_state') return { available: true, connected: true, username: 'user', pending: false, reconnectRequired: false, problem: null }
      if (command === 'lastfm_sync_status') return state
      if (command === 'sync_lastfm_plays') throw 'Spotify account could not be verified. Reconnect Spotify.'
      return null
    })
    const view = await render(<LastFmSync state={state} />)
    expect(view.textContent).toContain('Downloaded 2 of 5 pages')
    expect(view.querySelector('progress')?.value).toBe(2)
    state = idleLastFmImport()
    await act(async () => show(<LastFmSync state={state} />))
    await clickText(view, 'Sync now')
    expect(view.textContent).toContain('Spotify account could not be verified. Reconnect Spotify.')
    expect(view.querySelector('progress')).toBeNull()
    expect([...view.querySelectorAll('button')].find((button) => button.textContent === 'Retry sync')?.disabled).toBe(false)
  })

  it('offers Last.fm reconnection and finish authorization in the footer', async () => {
    const account = { available: true, connected: false, username: 'user', pending: false, reconnectRequired: true, problem: { code: 'lastfm-session-expired', message: 'Last.fm session expired.' } }
    invokeMock.mockImplementation(async (command) => {
      if (command === 'lastfm_state') return account
      if (command === 'connect_lastfm') return { ...account, pending: true }
      if (command === 'lastfm_sync_status') return idleLastFmImport()
      return null
    })
    const view = await render(<LastFmSync state={idleLastFmImport()} />)
    await clickText(view, 'Reconnect Last.fm')
    expect(view.textContent).toContain('Finish connecting')
    expect(invokeMock).toHaveBeenCalledWith('connect_lastfm', undefined)
  })
})


describe('Last.fm cross-window recovery', () => {
  const connected = { available: true, connected: true, username: 'user', pending: false, reconnectRequired: false, problem: null }
  it('refreshes the footer after connection changes in another window', async () => {
    let account = connected
    invokeMock.mockImplementation(async command => command === 'lastfm_state' ? account : null)
    const view = await render(<LastFmSync state={idleLastFmImport()} />)
    expect(view.textContent).toContain('Sync now')
    account = { ...connected, connected: false, reconnectRequired: true }
    await emitNativeEvent('lastfm-changed', undefined)
    expect(view.textContent).toContain('Reconnect Last.fm')
    account = connected
    await emitNativeEvent('lastfm-changed', undefined)
    expect(view.textContent).toContain('Sync now')
    expect(view.textContent).not.toContain('Reconnect Last.fm')
  })

  it('clears a transient status error after a successful poll', async () => {
    vi.useFakeTimers()
    let polls = 0
    invokeMock.mockImplementation(async command => {
      if (command === 'lastfm_state') return connected
      if (command === 'lastfm_sync_status') {
        if (++polls === 1) throw 'Temporary status failure'
        return idleLastFmImport({ syncing: true, syncProgress: { downloadedPages: 3, totalPages: 7 } })
      }
      return null
    })
    const view = await render(<LastFmSync state={idleLastFmImport({ syncing: true })} />)
    expect(view.textContent).toContain('Temporary status failure')
    await act(async () => vi.advanceTimersByTimeAsync(750))
    expect(view.textContent).not.toContain('Temporary status failure')
    expect(view.textContent).toContain('Downloaded 3 of 7 pages')
  })

  it('ignores an old operation poll after the next sync starts', async () => {
    const oldPoll = deferred<LastFmImportState>()
    const firstRun = deferred<LastFmImportState>()
    const secondRun = deferred<LastFmImportState>()
    let polls = 0
    let runs = 0
    invokeMock.mockImplementation(async command => {
      if (command === 'lastfm_state') return connected
      if (command === 'sync_lastfm_plays') return ++runs === 1 ? firstRun.promise : secondRun.promise
      if (command === 'lastfm_sync_status') return ++polls === 1 ? oldPoll.promise : idleLastFmImport({ syncing: true, syncProgress: { downloadedPages: 4, totalPages: 8 } })
      return null
    })
    const view = await render(<LastFmSync state={idleLastFmImport()} />)
    await clickText(view, 'Sync now')
    await act(async () => firstRun.resolve(idleLastFmImport()))
    await clickText(view, 'Sync now')
    expect(view.textContent).toContain('Downloaded 4 of 8 pages')
    await act(async () => oldPoll.resolve(idleLastFmImport({ syncing: true, syncProgress: { downloadedPages: 1, totalPages: 99 } })))
    expect(view.textContent).toContain('Downloaded 4 of 8 pages')
    expect(polls).toBe(2)
    await act(async () => secondRun.resolve(idleLastFmImport()))
  })

  it.each([false, true])('reconciles external scrobbling settings while preserving an intentional edit (edited=%s)', async edited => {
    const save = vi.fn()
    const props = { lastfm: connected, lastfmImport: idleLastFmImport(), onZoom: vi.fn(), onCancel: vi.fn(), onLastfm: vi.fn(), onImport: vi.fn(), onSave: save }
    const view = await render(<Preferences {...props} settings={{ ...defaultSettings, lastfmScrobbling: false }} />)
    await act(async () => view.querySelector<HTMLButtonElement>('#preferences-library-tab')!.click())
    const checkbox = [...view.querySelectorAll('label')].find(label => label.textContent?.includes('Scrobble tracks to Last.fm'))!.querySelector<HTMLInputElement>('input')!
    if (edited) await act(async () => { checkbox.click(); checkbox.click() })
    await act(async () => show(<Preferences {...props} settings={{ ...defaultSettings, lastfmScrobbling: true }} />))
    expect(checkbox.checked).toBe(!edited)
    await act(async () => view.querySelector('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true })))
    expect(save).toHaveBeenCalledWith(expect.objectContaining({ lastfmScrobbling: !edited }))
  })

  it('clears recovered diagnostics load errors without clearing an email failure', async () => {
    vi.useFakeTimers()
    let loads = 0
    invokeMock.mockImplementation(async command => {
      if (command === 'load_diagnostics') {
        if (++loads === 1) throw 'temporary read failure'
        return { emailAvailable: true, entries: [{ date: '2026-11-09', time: '12:00:00', level: 'ERROR', target: 'retune::diagnostics', message: 'Last.fm sync failed' }] }
      }
      if (command === 'email_diagnostics') throw 'mail unavailable'
      return null
    })
    const view = await render(<Preferences settings={defaultSettings} lastfm={connected} lastfmImport={idleLastFmImport()} onZoom={vi.fn()} onCancel={vi.fn()} onLastfm={vi.fn()} onImport={vi.fn()} onSave={vi.fn()} />)
    await act(async () => view.querySelector<HTMLButtonElement>('#preferences-bug-tab')!.click())
    expect(view.textContent).toContain('Couldn’t load diagnostics')
    await act(async () => vi.advanceTimersByTimeAsync(3000))
    expect(view.textContent).not.toContain('Couldn’t load diagnostics')
    expect(view.textContent).toContain('1 entry this session · 0 warnings · 1 error')
    expect(view.textContent).toContain('Copies 1 entry —')
    await clickText(view, 'Email…')
    await act(async () => vi.advanceTimersByTimeAsync(3000))
    expect(view.textContent).toContain('Couldn’t email diagnostics')
  })
})
