import { i18n } from '@lingui/core'

/** Making a formatter costs far more than using it, so each is kept until the language changes. */
function perLanguage<Formatter>(make: (language: string) => Formatter): () => Formatter {
  let kept: { language: string; formatter: Formatter } | undefined
  return () => {
    const language = [i18n.locales ?? i18n.locale].flat()[0]
    if (kept?.language !== language) kept = { language, formatter: make(language) }
    return kept.formatter
  }
}

const numbers = perLanguage((language) => new Intl.NumberFormat(language))
const lists = perLanguage((language) => new Intl.ListFormat(language, { type: 'unit', style: 'short' }))
const times = perLanguage((language) => new Intl.DateTimeFormat(language, { timeStyle: 'short' }))
const moments = perLanguage((language) => new Intl.DateTimeFormat(language, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' }))

export const formatNumber = (value: number) => numbers().format(value)
export const formatList = (items: readonly string[]) => lists().format(items)

/** When something will happen, in Unix seconds. The day is left out if it is today. */
export function formatUpcoming(seconds: number, now = new Date()) {
  const moment = new Date(seconds * 1000)
  return (moment.toDateString() === now.toDateString() ? times() : moments()).format(moment)
}
