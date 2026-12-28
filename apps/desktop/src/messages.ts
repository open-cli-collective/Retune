/** What the backend has to say. `code` names it, for translations; `message` is the English text. */
export type UserMessage = { code: string; args?: unknown; message: string }

/** The one place that turns a message of the backend into words. */
export const messageText = (message: UserMessage) => message.message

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
