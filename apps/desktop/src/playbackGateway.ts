import type { PlaylistQueue } from './spotifyGateway.ts'
import type { LibraryQueue } from './libraryGateway.ts'
import { tauriInvoker, type Invoker } from './ipc.ts'
import type { PlaybackAuthorizationPrompt, PlaybackTrack, PlayOutcome, RepeatMode } from './types.ts'

export const playbackEvents = { action: 'player-action' } as const

export function createPlaybackGateway(invoke: Invoker) {
  return {
    preloadStep: (currentId: number, direction: -1 | 1) => invoke<void>('preload_player_step', { currentId, direction }).catch(() => undefined),
    preloadPlaylistTrack: (id: string, index: number, uri: string) => invoke<void>('preload_playlist_track', { id, index, uri }).catch(() => undefined),
    preloadLibraryTrack: (id: number) => invoke<void>('preload_library_track', { id }).catch(() => undefined),
    pending: (cancel: boolean) => invoke<PlaybackAuthorizationPrompt | null>('pending_playback', { cancel }),
    play: (snapshot: readonly PlaybackTrack[], startIndex: number | null, libraryQueue?: LibraryQueue, playlistQueue?: PlaylistQueue, disconnectedTarget?: string) => invoke<PlayOutcome>('play_tracks', {
      ...(playlistQueue ? { playlistQueue } : libraryQueue ? { libraryQueue } : { resources: snapshot.map(({ id, uri }) => ({ id, uri })) }),
      startIndex,
      ...(disconnectedTarget ? { disconnectedTarget } : {}),
    }),
    toggle: () => invoke<void>('player_toggle'),
    previous: () => invoke<void>('player_prev'),
    next: () => invoke<void>('player_next'),
    setVolume: (volume: number) => invoke<void>('player_set_volume', { volume }),
    seek: (seconds: number) => invoke<void>('player_seek', { seconds }),
    setRepeat: (mode: RepeatMode) => invoke<void>('set_repeat', { mode }),
    setShuffle: (shuffle: boolean) => invoke<void>('set_shuffle', { shuffle }),
  }
}

export const playbackGateway = createPlaybackGateway(tauriInvoker)
