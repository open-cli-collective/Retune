import { plural, select, t } from '@lingui/core/macro'
import { formatList, formatNumber, formatUpcoming } from './formats.ts'

/** What the backend has to say. `code` names it, for translations; `message` is the English text. */
export type UserMessage = { code: string; args?: unknown; message: string }

type Section = 'tracks' | 'albums' | 'shows' | 'episodes' | 'audiobooks'
type SectionProgress = { section: Section; done: number; total: number | null }
type PartialSync = { progress: SectionProgress[]; quotaExhausted: boolean; resumeAt: number | null }

/** The codes that have a translation, from `crates/retune-app/src/message.rs`. */
type KnownMessage =
  | { code: 'nothing-to-review' | 'import-queue-expired' | 'spotify-sync-failed' | 'saving-library' | 'synced-without-genres' }
  | { code: 'syncing-saved'; args: { section: Section } }
  | { code: 'sync-partial'; args: PartialSync }

/** The one place that turns a message of the backend into words. */
export function messageText(message: UserMessage): string {
  const known = message as KnownMessage
  switch (known.code) {
    case 'nothing-to-review': return t`There is nothing to review.`
    case 'import-queue-expired': return t`This revision of the review list has expired.`
    case 'spotify-sync-failed': return t`Retune couldn’t sync Spotify; your cached library is unchanged. The network may be blocking Spotify. Try another network or VPN, then sync again.`
    case 'saving-library': return t`Saving library…`
    case 'synced-without-genres': return t`Imported without genres (Spotify rate limit) — genres will fill in on a later sync.`
    case 'syncing-saved': return syncingSaved(known.args.section)
    case 'sync-partial': return partialSync(known.args)
    default: return message.message
  }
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

const isUserMessage = (reason: unknown): reason is UserMessage =>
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
