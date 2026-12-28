import { plural, select, t } from '@lingui/core/macro'
import { formatList, formatNumber, formatUpcoming } from './formats.ts'

/** What the backend has to say. `code` names it, for translations; `message` is the English text. */
export type UserMessage = { code: string; args?: unknown; message: string }

type Section = 'tracks' | 'albums' | 'shows' | 'episodes' | 'audiobooks'
type SectionProgress = { section: Section; done: number; total: number | null }
type PartialSync = { progress: SectionProgress[]; quotaExhausted: boolean; resumeAt: number | null }

/** The codes from `crates/retune-app/src/message.rs` that need no values. */
const plainTexts = {
  'nothing-to-review': () => t`There is nothing to review.`,
  'import-queue-expired': () => t`This revision of the review list has expired.`,
  'spotify-sync-failed': () => t`Retune couldn’t sync Spotify; your cached library is unchanged. The network may be blocking Spotify. Try another network or VPN, then sync again.`,
  'saving-library': () => t`Saving library…`,
  'synced-without-genres': () => t`Imported without genres (Spotify rate limit) — genres will fill in on a later sync.`,
  'spotify-client-id-missing': () => t`Spotify Client ID is missing. Add it in Preferences, then try again.`,
  'spotify-not-connected': () => t`Connect to Spotify first.`,
  'spotify-connection-changed': () => t`The Spotify connection changed. Try again.`,
  'spotify-sign-in-running': () => t`Spotify authorization is already in progress.`,
  'spotify-sign-in-timed-out': () => t`Spotify authorization timed out.`,
  'spotify-sign-in-denied': () => t`Spotify authorization was denied.`,
  'spotify-sign-in-failed': () => t`Spotify authorization failed.`,
  'spotify-sign-in-expired': () => t`The Spotify sign-in has expired. Connect again.`,
  'spotify-account-mismatch': () => t`Playback authorization used a different Spotify account. Try again with the account connected to Retune.`,
  'spotify-permissions-missing': () => t`Some Spotify features need new permissions. Reconnect to allow them.`,
  'browser-not-opened': () => t`The browser could not be opened.`,
  'spotify-tokens-inaccessible': () => t`The Spotify sign-in could not be read or saved.`,
  'spotify-unreachable': () => t`Spotify could not be reached.`,
  'spotify-unavailable': () => t`Spotify has a problem. Try again later.`,
  'spotify-change-uncertain': () => t`The change may have reached Spotify. Check before trying again.`,
  'playback-not-authorized': () => t`Spotify playback needs one-time authorization before this track can play.`,
  'playback-rejected': () => t`Spotify rejected playback authorization. Spotify Premium is required; authorize playback again before retrying this track.`,
  'playback-reauthorized': () => t`Spotify playback was reauthorized. Try again.`,
  'built-in-playback-unavailable': () => t`Local playback is unavailable`,
  'built-in-playback-restarting': () => t`Restarting built-in playback…`,
  'built-in-playback-stopped': () => t`Built-in playback stopped unexpectedly.`,
  'file-playback-unavailable': () => t`File playback is unavailable`,
  'no-spotify-device': () => t`Open Spotify on your desktop`,
  'no-audio-device': () => t`Playback paused because no audio device can be used.`,
  'audiobooks-unsupported': () => t`Audiobook playback isn't supported yet.`,
  'nothing-playing': () => t`Nothing is playing`,
  'no-track-chosen': () => t`Choose a track to play`,
  'nothing-to-play': () => t`Playback queue is empty.`,
  'no-enabled-track': () => t`Choose an enabled track to play.`,
  'file-not-in-library': () => t`Local playback resource is not in the library.`,
  'queue-changed': () => t`The queue has changed. Try again.`,
  'playlist-changed': () => t`Playlist changed before playback. Select the track again.`,
  'library-changed': () => t`Library changed before playback. Select the track again.`,
  'playlist-not-found': () => t`Unknown playlist.`,
  'playback-replaced': () => t`Something else was played instead.`,
  'playback-stopped': () => t`Playback was stopped.`,
  'spotify-disconnected': () => t`Spotify was disconnected.`,
  'playback-not-started': () => t`Playback has not started.`,
  'change-not-saved': () => t`The change could not be saved.`,
  'recovery-required': () => t`Restore recovery is required before changes can be saved. Restart Retune to recover.`,
  'library-busy': () => t`Another library transaction is already applying.`,
  'track-not-in-library': () => t`Choose tracks that are still in the Retune library.`,
  'too-few-tracks-to-merge': () => t`Select at least two distinct tracks to merge.`,
  'mixed-media-to-merge': () => t`Choose tracks of the same media type.`,
  'merge-target-gone': () => t`The chosen recording is no longer available.`,
  'merge-target-invalid': () => t`Choose an existing library entry or a Spotify track.`,
  'merge-preview-outdated': () => t`These tracks changed while the dialog was open. Reload the merge preview and review the updated history.`,
  'track-removed': () => t`Restore this track before undoing its merge.`,
  'track-not-removed': () => t`This track is no longer in Removed tracks.`,
  'track-not-merged': () => t`This track has no merge to undo.`,
  'text-too-long': () => t`The text is too long.`,
  'import-running': () => t`A local import is already running.`,
  'not-from-spotify': () => t`This track is not from Spotify.`,
  'spotify-item-unavailable': () => t`Spotify has no page for this.`,
  'spotify-not-synced': () => t`Sync Spotify before removing a saved track so Retune can preserve tracks supplied by saved albums.`,
  'playlist-name-invalid': () => t`Playlist name is required and must not be too long.`,
  'playlist-not-owned': () => t`Only your playlists can be changed.`,
  'playlist-items-unsupported': () => t`This playlist contains items Retune does not support.`,
  'playlist-duplicates-not-chosen': () => t`Select every occurrence of a duplicate track before removing it.`,
  'playlist-reloaded': () => t`Playlist changed elsewhere — reloaded.`,
  'playlists-outdated': () => t`Playlist data must be refreshed from Spotify before another change.`,
  'playlist-already-synced': () => t`Your own playlists already sync with Retune.`,
  'shadowing-not-authorized': () => t`Connect to Spotify and allow built-in playback to shadow playlists.`,
  'shadow-of-other-account': () => t`This shadow belongs to another Spotify account.`,
  'lastfm-not-connected': () => t`Connect Last.fm before importing its history.`,
  'lastfm-loading': () => t`Retune is still loading Last.fm import state.`,
  'lastfm-not-configured': () => t`Last.fm is unavailable in this build because its app credentials are not configured.`,
  'lastfm-app-rejected': () => t`This Retune build cannot use Last.fm because its app identity was rejected.`,
  'lastfm-session-expired': () => t`Your Last.fm session expired. Reconnect Last.fm to resume scrobbling.`,
  'lastfm-unavailable': () => t`Last.fm is temporarily unavailable. Try again later.`,
  'lastfm-pro-required': () => t`Last.fm requires an active Pro subscription on the account that owns Retune’s API key for this request (error 33).`,
  'lastfm-refused': () => t`Last.fm could not complete that request.`,
  'lastfm-sign-in-not-started': () => t`Start Last.fm authorization first.`,
  'lastfm-sign-in-not-allowed': () => t`Allow Retune on Last.fm first.`,
  'lastfm-sign-in-expired': () => t`That Last.fm sign-in expired. Connect again.`,
  'lastfm-sign-in-replaced': () => t`That Last.fm sign-in was cancelled or replaced.`,
  'lastfm-sign-in-failed': () => t`Last.fm authorization failed.`,
  'import-account-mismatch': () => t`The saved Last.fm import belongs to a different account; it is suspended for safety.`,
  'import-not-loaded': () => t`Retune could not load your Last.fm import. Nothing in it was changed. Quit and reopen Retune to try again.`,
  'lastfm-storage-failed': () => t`Retune could not read or save its Last.fm data, so Last.fm stays off. Restart Retune to try again.`,
  'lastfm-data-repaired': () => t`Some saved Last.fm data could not be read. Retune kept the rest.`,
  'import-batch-unverified': () => t`Retune could not check the original batch. Retry Apply imports only the selected tracks and leaves the others unchanged.`,
  'import-not-active': () => t`No Last.fm import session is active.`,
  'import-batch-not-found': () => t`Unknown Last.fm import review batch.`,
  'import-review-changed': () => t`The Last.fm review batch changed. Refresh before editing.`,
  'import-batch-busy': () => t`This Last.fm review batch is already queued for application.`,
  'import-accept-all-running': () => t`Accept All is already applying this Last.fm review.`,
  'import-choices-frozen': () => t`Apply choices are frozen; retry the failed batch with the same choices.`,
  'import-play-counts-locked': () => t`This Spotify target's play-count strategy is locked after import.`,
  'import-options-empty': () => t`Select content or historical play counts before starting the import.`,
  'import-match-needed': () => t`Every selected source track needs a supported Spotify match before this batch can be accepted. Map it before accepting.`,
  'import-album-needed': () => t`Choose one supported Spotify album match before importing a collection as a whole album.`,
  'import-uses-album-matches': () => t`This is unavailable after switching to album matches.`,
  'import-not-for-this-batch': () => t`This is unavailable for this kind of batch.`,
  'import-match-unsupported': () => t`That Spotify match is not supported by the source track set.`,
  'import-name-invalid': () => t`The batch name is invalid.`,
  'import-too-few-batches': () => t`Choose at least two distinct Last.fm batches to combine.`,
  'import-options-differ': () => t`Selected batches have different import options; make them match before combining.`,
  'importer-not-responding': () => t`The importer does not respond. Close its window first.`,
  'importer-not-opened': () => t`Could not open the importer.`,
  'player-already-opening': () => t`Another player is already opening.`,
  'data-not-loaded': () => t`Retune could not read its data.`,
  'spotify-library-not-loaded': () => t`What was synced from Spotify could not be loaded.`,
  'backup-not-written': () => t`The backup could not be written.`,
  'backup-not-read': () => t`The backup could not be read.`,
  'backup-invalid': () => t`This file is not a Retune backup, or it is damaged.`,
  'backup-unsupported': () => t`This backup was made by another version of Retune, which this one cannot read.`,
  'audio-cache-not-measured': () => t`Could not measure the audio cache.`,
  'audio-cache-not-cleared': () => t`Could not clear the audio cache.`,
  'streaming-quality-changed': () => t`The streaming quality has changed. Nothing was deleted.`,
}

type KnownMessage =
  | { code: 'syncing-saved'; args: { section: Section } }
  | { code: 'sync-partial'; args: PartialSync }
  | { code: 'spotify-limited'; args: SpotifyLimit }
  | { code: 'spotify-sign-in-port-taken'; args: { port: number } }
  | { code: 'spotify-refused'; args: { status: number } }
  | { code: 'files-not-imported'; args: { count: number } }
  | { code: 'files-not-for-spotify'; args: { count: number; names: string[] } }
  | { code: 'player-not-installed' | 'player-not-started'; args: { program: string } }
  | { code: 'folder-in-use'; args: { folder: string } }
  | { code: 'library-damaged' | 'spotify-sign-in-damaged'; args: { movedTo: string } }
  | { code: 'spotify-link-invalid'; args: { expected: string } }
  | { code: 'spotify-link-of-other-kind'; args: { found: string; expected: string } }
  | { code: 'track-unavailable'; args: { name: string } }
  | { code: 'volume-not-applied' | 'repeat-not-applied' | 'playback-not-resumed'; args: { cause: UserMessage } }

const isPlain = (code: string): code is keyof typeof plainTexts => Object.hasOwn(plainTexts, code)

/** The one place that turns a message of the backend into words. A `cause` is a message itself. */
export function messageText(message: UserMessage): string {
  if (isPlain(message.code)) return plainTexts[message.code]()
  const known = message as KnownMessage
  switch (known.code) {
    case 'syncing-saved': return syncingSaved(known.args.section)
    case 'sync-partial': return partialSync(known.args)
    case 'spotify-limited': return spotifyLimited(known.args)
    case 'spotify-sign-in-port-taken': {
      const port = String(known.args.port)
      return t`Port ${port} is in use, so Spotify cannot answer.`
    }
    case 'spotify-refused': {
      const status = String(known.args.status)
      return t`Spotify refused the request (HTTP ${status}).`
    }
    case 'files-not-imported': return plural(known.args.count, { one: '# file could not be imported.', other: '# files could not be imported.' })
    case 'files-not-for-spotify': return filesNotForSpotify(known.args)
    case 'player-not-installed': {
      const { program } = known.args
      return t`${program} is not installed next to this program.`
    }
    case 'player-not-started': {
      const { program } = known.args
      return t`Could not start ${program}.`
    }
    case 'folder-in-use': {
      const { folder } = known.args
      return t`Another Retune is using ${folder}. Close it and try again.`
    }
    case 'library-damaged': {
      const { movedTo } = known.args
      return t`Retune could not load your library and started with an empty one. The damaged file is now at ${movedTo}.`
    }
    case 'spotify-sign-in-damaged': {
      const { movedTo } = known.args
      return t`Retune could not load your Spotify sign-in. Connect Spotify again. The damaged file is now at ${movedTo}.`
    }
    case 'spotify-link-invalid': return linkWanted(known.args.expected)
    case 'spotify-link-of-other-kind': return otherLinkWanted(known.args)
    case 'track-unavailable': {
      const { name } = known.args
      return t`${name} is unavailable.`
    }
    case 'volume-not-applied': {
      const cause = messageText(known.args.cause)
      return t`Volume was saved, but could not be applied: ${cause}`
    }
    case 'repeat-not-applied': {
      const cause = messageText(known.args.cause)
      return t`Repeat mode was saved, but could not be applied: ${cause}`
    }
    case 'playback-not-resumed': {
      const cause = messageText(known.args.cause)
      return t`Could not go on with what was playing: ${cause}`
    }
    default: return message.message
  }
}

const linkWanted = (expected: string) => select(expected, {
  album: 'Paste a valid Spotify album link or URI.',
  track: 'Paste a valid Spotify track link or URI.',
  other: 'Paste a valid Spotify link or URI.',
})

/** What Spotify links can point to, such as `playlist`, is more than Retune asks for. */
function otherLinkWanted({ found, expected }: { found: string; expected: string }) {
  if (expected === 'album' && found === 'track') return t`That Spotify link points to a track, not to an album.`
  if (expected === 'track' && found === 'album') return t`That Spotify link points to an album, not to a track.`
  return expected === 'album' ? t`That Spotify link does not point to an album.`
    : expected === 'track' ? t`That Spotify link does not point to a track.`
      : t`That Spotify link points to something else.`
}

/** `names` has only the first of them. */
function filesNotForSpotify({ count, names }: { count: number; names: string[] }) {
  const more = count - names.length
  const list = formatList(more > 0 ? [...names, t({ message: `${more} more`, comment: 'Last entry of a list of names' })] : names)
  return t`${plural(count, { one: '# local file can’t be added to Spotify', other: '# local files can’t be added to Spotify' })}: ${list}. Local files stay local.`
}

type SpotifyLimit = { quotaExhausted: boolean; resumeAt: number | null }

/** Set if Spotify refused something because of a limit. */
export const spotifyLimitOf = (message: UserMessage | null | undefined) => message?.code === 'spotify-limited' ? message.args as SpotifyLimit : null

function spotifyLimited({ quotaExhausted, resumeAt }: SpotifyLimit) {
  const time = resumeAt !== null && formatUpcoming(resumeAt)
  if (quotaExhausted) return time
    ? t`The Spotify Development Mode quota is used up. Try again after ${time}.`
    : t`The Spotify Development Mode quota is used up. Try again after Spotify resets it.`
  return time ? t`Spotify allows no more requests until ${time}.` : t`Spotify allows no more requests for now.`
}

const syncingSaved = (section: Section) => select(section, {
  tracks: 'Syncing saved tracks…',
  albums: 'Syncing saved albums…',
  shows: 'Syncing saved shows…',
  episodes: 'Syncing saved episodes…',
  audiobooks: 'Syncing saved audiobooks…',
  other: 'Syncing your Spotify library…',
})

function sectionProgress({ section, done: read, total }: SectionProgress) {
  if (total === null) return select(section, {
    tracks: 'tracks pending',
    albums: 'albums pending',
    shows: 'podcasts pending',
    episodes: 'episodes pending',
    audiobooks: 'audiobooks pending',
    other: 'more pending',
  })
  const done = formatNumber(read)
  switch (section) {
    case 'tracks': return t`${done} of ${plural(total, { one: '# track', other: '# tracks' })}`
    case 'albums': return t`${done} of ${plural(total, { one: '# album', other: '# albums' })}`
    case 'shows': return t`${done} of ${plural(total, { one: '# podcast', other: '# podcasts' })}`
    case 'episodes': return t`${done} of ${plural(total, { one: '# episode', other: '# episodes' })}`
    case 'audiobooks': return t`${done} of ${plural(total, { one: '# audiobook', other: '# audiobooks' })}`
    default: return t`${done} of ${plural(total, { one: '# item', other: '# items' })}`
  }
}

function partialSync({ progress, quotaExhausted, resumeAt }: PartialSync) {
  const detail = formatList(progress.map(sectionProgress))
  if (resumeAt === null) {
    if (quotaExhausted) return detail
      ? t`Partial import (${detail}) — Spotify Development Mode quota is exhausted; sync again after Spotify resets it.`
      : t`Partial import — Spotify Development Mode quota is exhausted; sync again after Spotify resets it.`
    // The item of the menu, by the name it has there. A test of the shell compares them.
    const command = t`Sync from Spotify`
    return detail
      ? t`Partial import (${detail}) — choose “${command}” in the menu later to finish.`
      : t`Partial import (Spotify rate limit) — choose “${command}” in the menu later to finish.`
  }
  const time = formatUpcoming(resumeAt)
  if (quotaExhausted) return detail
    ? t`Partial import (Spotify Development Mode quota) — ${detail} — will finish automatically after ${time}.`
    : t`Partial import (Spotify Development Mode quota) — will finish automatically after ${time}.`
  return detail
    ? t`Partial import — ${detail} — will finish automatically after ${time}.`
    : t`Partial import — will finish automatically after ${time}.`
}

/** A refused command. Its text is ready to show, and its code tells what happened. */
export class CommandError extends Error {
  readonly code: string
  constructor(message: UserMessage) {
    super(messageText(message))
    this.name = 'CommandError'
    this.code = message.code
  }
  toString() { return this.message }
}

export const isUserMessage = (reason: unknown): reason is UserMessage =>
  typeof reason === 'object' && reason !== null
    && typeof (reason as UserMessage).code === 'string' && typeof (reason as UserMessage).message === 'string'

/** Commands reject with a message as plain data. Tauri's own refusals are text. */
export const commandError = (reason: unknown) =>
  reason instanceof Error ? reason
    : isUserMessage(reason) ? new CommandError(reason)
    : typeof reason === 'string' ? new CommandError({ code: 'other', message: reason })
    : reason

/** The importer's list has changed since the revision that was asked for. */
export const QUEUE_EXPIRED = 'import-queue-expired'

export const queueExpired = () => new CommandError({ code: QUEUE_EXPIRED, message: 'This revision of the review list has expired.' })

export const hasCode = (reason: unknown, code: string) => reason instanceof CommandError && reason.code === code
