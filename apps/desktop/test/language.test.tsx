// @vitest-environment jsdom
import { i18n } from '@lingui/core'
import { I18nProvider } from '@lingui/react'
import { readdirSync } from 'node:fs'
import { act } from 'react'
import { createRoot } from 'react-dom/client'
import { afterEach, describe, expect, it, vi } from 'vitest'

const invoke = vi.hoisted(() => vi.fn<(command: string, args?: unknown) => Promise<unknown>>())
const events = vi.hoisted(() => new Map<string, () => void>())
vi.mock('@tauri-apps/api/core', () => ({ invoke, Channel: class {} }))
vi.mock('@tauri-apps/api/event', () => ({ listen: async (name: string, handler: () => void) => { events.set(name, handler); return () => {} } }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ close: async () => {} }) }))

import { defaultSettings, initialState } from '../src/appState.ts'
import { formatNumber, formatUpcoming } from '../src/formats.ts'
import { languageFor, languages, resolveLanguage, showLanguage } from '../src/language.ts'
import { filterImportQueue, queueSearchTexts } from '../src/lastfmImportState.ts'
import { messageText, type UserMessage } from '../src/messages.ts'
import PreferencesWindow from '../src/PreferencesWindow.tsx'
import { pseudo } from '../src/locales/pseudo.ts'
import { ShadowProgress } from '../src/ShadowProgress.tsx'

;(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true
Object.defineProperty(window, 'matchMedia', { value: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }) })

const unmounts: (() => void)[] = []
async function render(element: React.ReactNode) {
  const container = document.body.appendChild(document.createElement('div'))
  const root = createRoot(container)
  unmounts.push(() => { root.unmount(); container.remove() })
  await act(async () => root.render(<I18nProvider i18n={i18n}>{element}</I18nProvider>))
  return container
}

afterEach(async () => {
  await act(async () => unmounts.splice(0).forEach((unmount) => unmount()))
  await showLanguage('en')
})

describe('the language', () => {
  it.each([
    [null, ['de-AT', 'en-US'], 'de', 'de-AT'],
    [null, ['pl-PL', 'de-DE'], 'de', 'de-DE'],
    [null, ['pl-PL'], 'en', 'en'],
    ['de', ['en-GB'], 'de', 'de'],
    ['de', ['en-GB', 'de-CH'], 'de', 'de-CH'],
    ['en', ['en-GB'], 'en', 'en-GB'],
    ['pt-BR', ['de-DE'], 'de', 'de-DE'],
    ['pt-BR', [], 'en', 'en'],
  ])('of choice %s on a system with %j is %s, with the formats of %s', (chosen, system, language, region) => {
    expect(resolveLanguage({ chosen, system })).toEqual({ language, region })
  })

  it('is one that has a catalog, and each catalog is offered', () => {
    const catalogs = readdirSync('src/locales').filter((file) => file.endsWith('.po')).map((file) => file.slice(0, -3))
    expect(Object.keys(languages).filter((tag) => tag !== 'en-XA').sort()).toEqual(catalogs.sort())
    expect(languageFor('en-XA')).toBe('en-XA')
    expect(languageFor('constructor')).toBeUndefined()
  })

  it('is the last one asked for, whichever loads first', async () => {
    await Promise.all([showLanguage('de'), showLanguage('en-XA')])
    expect(i18n.locale).toBe('en-XA')
    expect(document.documentElement.lang).toBe('en-XA')
  })

  it('changes what is on screen, and numbers with it', async () => {
    const view = await render(<ShadowProgress progress={{ completed: 1000, total: 2500 }} />)
    expect(view.querySelector('span')!.textContent).toBe('Loaded details for 1,000 of 2,500 songs')
    await act(() => showLanguage('en-XA'))
    expect(view.querySelector('span')!.textContent).toMatch(/^\[.*1,000.*2,500.*\]$/)
    expect(view.textContent).not.toContain('Large playlists')
    await act(() => showLanguage('de'))
    expect(formatNumber(2500)).toBe('2.500')
  })
})

it('the importer finds the state of a batch by the word on screen', async () => {
  const batch = { artist: '', album: '', playCount: 1, importedPlayCount: 0, remainingPlayCount: 1, latest: 1, sourceCount: 1, remaining: true, albumEntities: 0, trackEntities: 0 }
  const queue = [{ ...batch, page: 1, status: 'skipped' as const }, { ...batch, page: 2, archived: true }]
  const found = (query: string) => filterImportQueue(queue, query, queueSearchTexts()).map(({ page }) => page)
  expect([found('skipped'), found('archived')]).toEqual([[1], [2]])
  await showLanguage('de')
  expect([found('übersprungen'), found('archiviert'), found('skipped')]).toEqual([[1], [2], []])
})

it('the pseudo-language keeps placeholders, tags and choices', () => {
  expect(pseudo(['Settings'])).toEqual(['[', 'Šéţţîñĝš', '····]'])
  expect(pseudo(['<0>by</0> ', ['owner'], ['n', 'plural', { offset: 1, one: ['#', ' song'], other: ['#', ' songs'] }]]))
    .toEqual(['[', '<0>bý</0> ', ['owner'], ['n', 'plural', { offset: 1, one: ['#', ' šôñĝ'], other: ['#', ' šôñĝš'] }], '·······]'])
})

it('a choice in Preferences is saved at once and keeps the unsaved text size', async () => {
  let settings = { ...defaultSettings, language: null as string | null }
  invoke.mockImplementation(async (command, args) => {
    if (command === 'get_settings') return settings
    if (command === 'lastfm_state') return initialState.lastfm
    if (command === 'lastfm_import_state') return initialState.lastfmImport
    if (command === 'update_settings') settings = { ...settings, ...(args as { patch: object }).patch }
  })
  const change = (element: HTMLInputElement | HTMLSelectElement, value: string) => act(async () => {
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(element), 'value')!.set!.call(element, value)
    element.dispatchEvent(new Event(element instanceof HTMLSelectElement ? 'change' : 'input', { bubbles: true }))
  })
  const view = await render(<PreferencesWindow />)
  await change(view.querySelector('input[type="range"]')!, '1.3')
  await change(view.querySelector('select')!, 'de')
  expect(invoke).toHaveBeenCalledWith('update_settings', { patch: { language: 'de' } })
  await act(async () => events.get('settings-changed')!())
  await act(() => showLanguage('de'))
  expect(view.querySelector('select')!.value).toBe('de')
  expect(view.querySelector<HTMLInputElement>('input[type="range"]')!.value).toBe('1.3')
})

describe('messages of the backend', () => {
  const text = (code: string, args?: unknown) => messageText({ code, args, message: 'from the backend' } satisfies UserMessage)

  it('have words for the codes we know, and keep the text of others', () => {
    for (const code of ['nothing-to-review', 'import-queue-expired', 'spotify-sync-failed', 'playlist-not-found', 'no-audio-device']) {
      expect(text(code)).not.toBe('from the backend')
    }
    expect(text('syncing-saved', { section: 'albums' })).toBe('Syncing saved albums…')
    expect(text('syncing-saved', { section: 'new' })).toBe('Syncing your Spotify library…')
    expect(text('other')).toBe('from the backend')
    expect(text('newer-code', {})).toBe('from the backend')
    expect(text('constructor')).toBe('from the backend')
  })

  it('put a cause that is a message itself into words, too', () => {
    const cause = { code: 'spotify-limited', args: { quotaExhausted: false, resumeAt: null }, message: 'no' }
    expect(text('volume-not-applied', { cause })).toBe('Volume was saved, but could not be applied: Spotify allows no more requests for now.')
    expect(text('repeat-not-applied', { cause: { code: 'newer', message: 'Ask again.' } })).toBe('Repeat mode was saved, but could not be applied: Ask again.')
    expect(text('spotify-refused', { status: 1403 })).toBe('Spotify refused the request (HTTP 1403).')
  })

  it('count files and name the first of them', () => {
    expect(text('files-not-imported', { count: 1, paths: ['a'] })).toBe('1 file could not be imported.')
    expect(text('files-not-for-spotify', { count: 1, names: ['One'] })).toBe('1 local file can’t be added to Spotify: One. Local files stay local.')
    expect(text('files-not-for-spotify', { count: 5, names: ['One', 'Two', 'Three'] })).toBe('5 local files can’t be added to Spotify: One, Two, Three, 2 more. Local files stay local.')
  })

  it('say which Spotify link is wanted', () => {
    expect(text('spotify-link-invalid', { expected: 'album' })).toBe('Paste a valid Spotify album link or URI.')
    expect(text('spotify-link-of-other-kind', { found: 'album', expected: 'track' })).toBe('That Spotify link points to an album, not to a track.')
    expect(text('spotify-link-of-other-kind', { found: 'playlist', expected: 'album' })).toBe('That Spotify link does not point to an album.')
  })

  it('say how far a partial sync came', () => {
    const progress = [{ section: 'albums', done: 1200, total: 5000 }, { section: 'tracks', done: 0, total: 1 }, { section: 'shows', done: 0, total: null }]
    const partial = (args: object) => text('sync-partial', { progress: [], quotaExhausted: false, resumeAt: null, ...args })
    expect(partial({})).toBe('Partial import (Spotify rate limit) — choose “Sync from Spotify” in the menu later to finish.')
    expect(partial({ progress })).toBe('Partial import (1,200 of 5,000 albums, 0 of 1 track, podcasts pending) — choose “Sync from Spotify” in the menu later to finish.')
    expect(partial({ quotaExhausted: true })).toContain('quota is exhausted')
    const time = formatUpcoming(90)
    expect(partial({ resumeAt: 90 })).toBe(`Partial import — will finish automatically after ${time}.`)
    expect(partial({ progress: progress.slice(1, 2), quotaExhausted: true, resumeAt: 90 }))
      .toBe(`Partial import (Spotify Development Mode quota) — 0 of 1 track — will finish automatically after ${time}.`)
  })

  it('name the day of something that is not today', () => {
    const now = new Date(2026, 0, 5, 12)
    const at = (day: number) => formatUpcoming(new Date(2026, 0, day, 14, 30).getTime() / 1000, now)
    expect(at(5)).not.toContain('Jan')
    expect(at(6)).toContain('Jan 6')
  })
})
