import { i18n, type Messages } from '@lingui/core'

/** `chosen` is the `language` setting. `system` has what the computer prefers, best first. */
export type Languages = { chosen: string | null; system: readonly string[] }

declare global {
  interface Window {
    /** The shell sets this before any script runs. A browser has no shell. */
    __RETUNE_LANGUAGES__?: Languages
  }
}

type Catalog = () => Promise<{ messages: Messages }>

/** In the order of the picker, where each is written in itself. Catalogs are files of their own, so only the
 * language in use is loaded. The shell has the same languages in `language.rs`. */
export const languages: Readonly<Record<string, readonly [name: string, catalog: Catalog]>> = {
  en: ['English', () => import('./locales/en.po')],
  de: ['Deutsch', () => import('./locales/de.po')],
  fr: ['Français', () => import('./locales/fr.po')],
  es: ['Español', () => import('./locales/es.po')],
  it: ['Italiano', () => import('./locales/it.po')],
  ja: ['日本語', () => import('./locales/ja.po')],
  ko: ['한국어', () => import('./locales/ko.po')],
  ...(import.meta.env.DEV && { 'en-XA': ['Pseudo (en-XA)', () => import('./locales/pseudo.ts')] }),
}

/** The language of ours that serves a tag: `de` serves `de-AT`. */
export const languageFor = (tag: string): string | undefined =>
  [tag, tag.split('-')[0].toLowerCase()].find((name) => Object.hasOwn(languages, name))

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
  const { messages } = await languages[language][1]()
  if (turn !== latest || (i18n.locale === language && i18n.locales === region)) return
  i18n.loadAndActivate({ locale: language, locales: region, messages })
  document.documentElement.lang = language
}
