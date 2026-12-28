import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { i18n } from '@lingui/core'
import { I18nProvider } from '@lingui/react'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { ignoreInputMethodKeys } from './inputMethod.ts'
import { showLanguage } from './language.ts'
import './index.css'
// Theme and shared dialogs are used by every window.
import './App.css'

const label = getCurrentWindow().label
ignoreInputMethodKeys()

const root = createRoot(document.getElementById('root')!)
// Shown before any language is loaded.
root.render(<main role="status">Retune…</main>)
// Keep separate loader functions so Vite associates each chunk with its own CSS.
const entries = { main: () => import('./App.tsx'), importer: () => import('./LastFmImporter.tsx'), preferences: () => import('./PreferencesWindow.tsx') }
const view = entries[label === 'lastfm-importer' ? 'importer' : label === 'preferences' ? 'preferences' : 'main']()
Promise.all([view, showLanguage()])
  .then(([{ default: WindowView }]) => root.render(<StrictMode><I18nProvider i18n={i18n}><WindowView /></I18nProvider></StrictMode>))
  .catch(error => {
    console.error('Could not load Retune window', error)
    root.render(<main role="alert">Couldn’t load Retune. <button onClick={() => location.reload()}>Try again</button></main>)
  })
