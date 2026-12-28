import { t } from '@lingui/core/macro'
import { Trans } from '@lingui/react/macro'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { useEffect, useRef, useState } from 'react'
import { appGateway } from './appGateway.ts'
import { initialState } from './appState.ts'
import { Preferences } from './dialogViews.tsx'
import { showLanguage } from './language.ts'
import { lastfmGateway } from './lastfmGateway.ts'
import { spotifyGateway } from './spotifyGateway.ts'
import type { Settings, SettingsPatch } from './types.ts'
import { useTauriInvalidationSnapshot } from './useTauriInvalidationSnapshot.ts'
import { ErrorNotice } from './viewShared.tsx'

export default function PreferencesWindow() {
  const [settings, setSettings] = useState<Settings>()
  /** Not saved until OK. */
  const [zoomDraft, setZoomDraft] = useState<number>()
  const zoom = zoomDraft ?? settings?.zoom ?? 1
  const [lastfm, setLastfm] = useState(initialState.lastfm)
  const [lastfmImport, setLastfmImport] = useState(initialState.lastfmImport)
  const [error, setError] = useState<string>()
  const [saving, setSaving] = useState(false)
  const savePending = useRef(false)
  const loadError = () => setError(t`Couldn’t load preferences. Close this window and try again.`)
  useTauriInvalidationSnapshot('settings-changed', appGateway.settings, (next) => {
    setSettings(next)
    showLanguage(next.language).catch(loadError)
  }, loadError)
  useTauriInvalidationSnapshot('lastfm-changed', lastfmGateway.accountState, setLastfm, loadError)
  useTauriInvalidationSnapshot('lastfm-import-changed', lastfmGateway.state, setLastfmImport, loadError)
  const theme = settings?.theme ?? 'system'
  useEffect(() => {
    const media = window.matchMedia('(prefers-color-scheme: dark)')
    const apply = () => { document.documentElement.dataset.theme = theme === 'system' ? media.matches ? 'dark' : 'light' : theme }
    apply()
    media.addEventListener('change', apply)
    return () => media.removeEventListener('change', apply)
  }, [theme])
  const close = () => {
    if (savePending.current) return
    void getCurrentWindow().close().catch(() => setError(t`Couldn’t close Preferences. Try again.`))
  }
  const chooseLanguage = (language: string | null) => {
    setError(undefined)
    // Every window, this one too, follows the setting.
    appGateway.updateSettings({ language }).catch(() => setError(t`Couldn’t change the language. Try again.`))
  }
  const save = async (patch: SettingsPatch) => {
    if (savePending.current) return
    savePending.current = true
    setSaving(true)
    setError(undefined)
    try {
      await appGateway.updateSettings({ ...patch, zoom })
      if (patch.spotifyClientId && patch.spotifyClientId !== settings!.spotifyClientId) await spotifyGateway.startSignIn()
      await getCurrentWindow().close()
    } catch {
      setError(t`Couldn’t finish saving preferences. Check your settings and try again.`)
    } finally {
      savePending.current = false
      setSaving(false)
    }
  }
  return <main className="preferences-window" style={{ zoom: zoom * 1.15 }}>
    {error && <ErrorNotice onDismiss={() => setError(undefined)}>{error}</ErrorNotice>}
    {settings ? <Preferences settings={{ ...settings, zoom }} lastfm={lastfm} lastfmImport={lastfmImport} saving={saving}
      onZoom={setZoomDraft} onLanguage={chooseLanguage} onCancel={close} onLastfm={setLastfm}
      onImport={() => { void appGateway.openLastFmImporter().catch(() => setError(t`Couldn’t open the Last.fm importer. Try again.`)) }}
      onSave={save} /> : <p role="status"><Trans>Loading preferences…</Trans></p>}
  </main>
}
