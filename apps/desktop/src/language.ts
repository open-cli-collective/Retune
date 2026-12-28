import { i18n, type Messages } from '@lingui/core'

/** `chosen` is the `language` setting. `system` has what the computer prefers, best first. */
export type Languages = { chosen: string | null; system: readonly string[] }

declare global {
  interface Window {
    /** The shell sets this before any script runs. A browser has no shell. */
    __RETUNE_LANGUAGES__?: Languages
  }
}

/** Each catalog is a file of its own, so only the language in use is loaded. */
const catalogs: Record<string, () => Promise<{ messages: Messages }>> = {
  en: () => import('./locales/en.po'),
  de: () => import('./locales/de.po'),
  ...(import.meta.env.DEV ? { 'en-XA': () => import('./locales/pseudo.ts') } : {}),
}

/** What the picker offers. A language is always written in itself. */
export const languageNames: readonly (readonly [tag: string, name: string])[] = [
  ['en', 'English'],
  ['de', 'Deutsch'],
  ...(import.meta.env.DEV ? [['en-XA', 'Pseudo (en-XA)'] as const] : []),
]

/** The language of ours that serves a tag: `de` serves `de-AT`. */
export const languageFor = (tag: string): string | undefined =>
  [tag, tag.split('-')[0].toLowerCase()].find((name) => Object.hasOwn(catalogs, name))

/** `region` formats dates and numbers. British English stays British, whether it is chosen or the system's. */
export function resolveLanguage({ chosen, system }: Languages): { language: string; region: string } {
  const wanted = [...(chosen ? [chosen] : []), ...system].find(languageFor) ?? 'en'
  const language = languageFor(wanted)!
  const region = wanted === language ? system.find((tag) => languageFor(tag) === language) : wanted
  return { language, region: region ?? language }
}

const initial = window.__RETUNE_LANGUAGES__ ?? { chosen: null, system: navigator.languages }
let latest = 0

/** Shows this window in another language. Without an argument, in the one it was opened with. */
export async function showLanguage(chosen: string | null = initial.chosen) {
  const { language, region } = resolveLanguage({ chosen, system: initial.system })
  const turn = ++latest
  const { messages } = await catalogs[language]()
  if (turn !== latest || (i18n.locale === language && i18n.locales === region)) return
  i18n.loadAndActivate({ locale: language, locales: region, messages })
  document.documentElement.lang = language
}
