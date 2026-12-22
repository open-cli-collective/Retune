import type { DiagnosticReport } from './diagnostics.ts'
import { tauriInvoker, type Invoker } from './ipc.ts'
import type { Appearance, AudioCacheUsage, Settings, SettingsPatch } from './types.ts'

export function createAppGateway(invoke: Invoker) {
  return {
    settings: () => invoke<Settings>('get_settings'),
    updateSettings: (patch: SettingsPatch) => invoke<void>('update_settings', { patch }),
    appearance: () => invoke<Appearance>('get_appearance'),
    audioCacheUsage: (bitrate: number) => invoke<AudioCacheUsage>('audio_cache_usage', { bitrate }),
    clearAudioCache: (bitrate: number, onlyOtherQualities: boolean) => invoke<AudioCacheUsage>('clear_audio_cache', { bitrate, onlyOtherQualities }),
    openPreferences: () => invoke<void>('open_preferences'),
    openLastFmImporter: () => invoke<void>('open_lastfm_importer'),
    diagnostics: () => invoke<DiagnosticReport>('load_diagnostics'),
    emailDiagnostics: (body: string) => invoke<void>('email_diagnostics', { body }),
  }
}

export const appGateway = createAppGateway(tauriInvoker)
