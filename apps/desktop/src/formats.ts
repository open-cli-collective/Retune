import { i18n } from '@lingui/core'

/** Keeps what `make` returns until the language changes. For formatters, which cost far more to make than to use,
 * and for texts that every row shows. The same language gives the same object, so memoized rows stay as they are. */
export function perLanguage<Kept>(make: (language: string) => Kept): () => Kept {
  let kept: { language: string; value: Kept } | undefined
  return () => {
    const language = [i18n.locales ?? i18n.locale].flat()[0]
    if (kept?.language !== language) kept = { language, value: make(language) }
    return kept.value
  }
}

/** Looks up a text with names in it once, so that rows only have to put the names in. */
export function filledIn(make: (...names: string[]) => string) {
  const marks = ['\uE000', '\uE001', '\uE002', '\uE003']
  const parts = make(...marks).split(/([\uE000-\uE003])/).map((part) => marks.includes(part) ? marks.indexOf(part) : part)
  return (...names: string[]) => parts.map((part) => typeof part === 'number' ? names[part] : part).join('')
}

const numbers = perLanguage((language) => new Intl.NumberFormat(language))
const lists = perLanguage((language) => new Intl.ListFormat(language, { type: 'unit', style: 'short' }))
const times = perLanguage((language) => new Intl.DateTimeFormat(language, { timeStyle: 'short' }))
const moments = perLanguage((language) => new Intl.DateTimeFormat(language, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' }))

const tenths = perLanguage((language) => new Intl.NumberFormat(language, { minimumFractionDigits: 1, maximumFractionDigits: 1 }))
const percents = perLanguage((language) => new Intl.NumberFormat(language, { style: 'percent' }))
const compact = perLanguage((language) => new Intl.NumberFormat(language, { notation: 'compact' }))
const signed = perLanguage((language) => new Intl.NumberFormat(language, { signDisplay: 'always' }))
const dates = perLanguage((language) => new Intl.DateTimeFormat(language))
const months = perLanguage((language) => new Intl.DateTimeFormat(language, { month: 'long', year: 'numeric', timeZone: 'UTC' }))
const shortTimes = perLanguage((language) => new Intl.DateTimeFormat(language, { dateStyle: 'short', timeStyle: 'short' }))
const mediumTimes = perLanguage((language) => new Intl.DateTimeFormat(language, { dateStyle: 'medium', timeStyle: 'short' }))

export const formatNumber = (value: number) => numbers().format(value)
export const formatList = (items: readonly string[]) => lists().format(items)

/** When something will happen, in Unix seconds. The day is left out if it is today. */
export function formatUpcoming(seconds: number, now = new Date()) {
  const moment = new Date(seconds * 1000)
  return (moment.toDateString() === now.toDateString() ? times() : moments()).format(moment)
}

/** `1.2M`, where the exact number does not matter. */
export const formatCompact = (value: number) => compact().format(value)
/** Always with one decimal: `2.0`. */
export const formatTenths = (value: number) => tenths().format(value)
/** For a change: `+2`, `-1`, `+0`. */
export const formatSigned = (value: number) => signed().format(value)
/** `0.5` as `50%`. */
export const formatPercent = (value: number) => percents().format(value)

// Moments are in Unix seconds, as the backend sends them.
export const formatDate = (seconds: number) => dates().format(seconds * 1000)
/** `July 2025`, in UTC. */
export const formatMonth = (seconds: number) => months().format(seconds * 1000)
/** For columns. */
export const formatShortTime = (seconds: number) => shortTimes().format(seconds * 1000)
/** For sentences. */
export const formatMoment = (seconds: number) => mediumTimes().format(seconds * 1000)

// The narrow form is everyday English, but not everyday German: `2 W 2 T`.
const spans = perLanguage((language) => (['week', 'day', 'hour', 'minute', 'second'] as const).map((unit) =>
  new Intl.NumberFormat(language, { style: 'unit', unit, unitDisplay: language.startsWith('en') ? 'narrow' : 'short' })))
const SPAN_SECONDS = [604_800, 86_400, 3_600, 60]

/** `1w 2d 3h`, in whole minutes, with at most three units. Less than a minute is `<1m`. */
export function formatDuration(totalSeconds: number) {
  let seconds = Math.max(0, totalSeconds)
  const parts: string[] = []
  SPAN_SECONDS.forEach((span, index) => {
    const count = Math.floor(seconds / span)
    seconds %= span
    if (count) parts.push(spans()[index].format(count))
  })
  return parts.slice(0, 3).join(' ') || `<${spans()[3].format(1)}`
}

/** `1h 1m 1s`, for a time that runs down on the screen. */
export function formatCountdown(totalSeconds: number) {
  const [, , hour, minute, second] = spans()
  const hours = Math.floor(totalSeconds / 3600)
  const minutes = Math.floor((totalSeconds % 3600) / 60)
  return [hours && hour.format(hours), (hours || minutes) && minute.format(minutes), second.format(totalSeconds % 60)].filter(Boolean).join(' ')
}
