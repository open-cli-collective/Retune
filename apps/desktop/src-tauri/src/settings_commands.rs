use serde::Serialize;
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::{
    emit_main,
    store::{SettingsPatch, SettingsView, Theme},
    AppState,
};

#[tauri::command]
pub(super) fn get_settings(
    state: tauri::State<'_, AppState>,
) -> Result<tauri::ipc::Response, String> {
    let settings = state.settings.shared();
    serde_json::to_string(&SettingsView::from(settings.as_ref()))
        .map(tauri::ipc::Response::new)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(super) async fn open_preferences(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("preferences") {
        window.show().map_err(|error| error.to_string())?;
        window.unminimize().map_err(|error| error.to_string())?;
        return window.set_focus().map_err(|error| error.to_string());
    }
    WebviewWindowBuilder::new(&app, "preferences", WebviewUrl::App("index.html".into()))
        .title("Preferences")
        .inner_size(680.0, 560.0)
        .min_inner_size(480.0, 360.0)
        .resizable(true)
        .build()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Appearance {
    theme: Theme,
}

#[tauri::command]
pub(super) fn get_appearance(state: tauri::State<'_, AppState>) -> Appearance {
    Appearance {
        theme: state.settings.shared().theme,
    }
}

pub(crate) fn emit_settings_changed(
    app: &tauri::AppHandle,
    theme: Option<Theme>,
) -> Result<(), String> {
    emit_main(app, "settings-changed", ()).map_err(|error| error.to_string())?;
    app.emit_to("preferences", "settings-changed", ())
        .map_err(|error| error.to_string())?;
    if let Some(theme) = theme {
        app.emit_to(
            "lastfm-importer",
            "appearance-changed",
            Appearance { theme },
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub(super) async fn audio_cache_usage(
    state: tauri::State<'_, AppState>,
    bitrate: u16,
) -> Result<retune_app::playback::AudioCacheUsage, String> {
    state.playback.audio_cache_usage(bitrate).await
}

#[tauri::command]
pub(super) async fn clear_audio_cache(
    state: tauri::State<'_, AppState>,
    bitrate: u16,
    only_other_qualities: bool,
) -> Result<retune_app::playback::AudioCacheUsage, String> {
    state
        .playback
        .clear_audio_cache(bitrate, only_other_qualities, || {
            state.settings.shared().streaming_bitrate
        })
        .await
}

#[tauri::command]
pub(super) async fn update_settings(
    state: tauri::State<'_, AppState>,
    patch: SettingsPatch,
) -> Result<(), String> {
    state.services.update_settings(patch).await?;
    // A clicked check item has already toggled itself, even if nothing changed.
    match &state.menu_checks {
        Some(menu_checks) => menu_checks.sync(&state.settings.shared()).map_err(|error| {
            format!("Settings were saved, but menu state could not be updated: {error}")
        }),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{FsSettingsStore, SaveHook, SettingsState};
    use crate::{playback::PlaybackBackend, store::Settings};
    use std::{
        collections::BTreeMap,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
    };

    #[test]
    fn settings_patch_matches_the_shared_frontend_fixture() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../test/fixtures/ipc-contracts.json")).unwrap();
        let patch: SettingsPatch =
            serde_json::from_value(fixture["settingsPatch"].clone()).unwrap();

        assert_eq!(patch.theme, Some(Theme::Dark));
        assert_eq!(patch.sort_column, Some(None));
        assert_eq!(patch.spotify_client_id.as_deref(), Some("fixture-client"));
        assert_eq!(
            patch.playback_backend,
            Some(retune_app::playback::PlaybackBackend::Local)
        );
        assert_eq!(patch.streaming_bitrate, Some(320));
        assert_eq!(patch.audio_cache_gb, Some(50));
        assert_eq!(patch.play_threshold_percent, Some(90));
        assert_eq!(patch.lastfm_scrobbling, Some(false));
    }

    #[tokio::test]
    async fn unrelated_settings_do_not_request_a_backend_switch() {
        let temp = tempfile::tempdir().unwrap();
        let state = SettingsState::new(Settings::default(), FsSettingsStore::new(temp.path()));
        let original = state.snapshot().playback_backend;
        for patch in [
            SettingsPatch {
                ignore_leading_the: Some(true),
                ..SettingsPatch::default()
            },
            SettingsPatch {
                playback_backend: Some(original),
                ..SettingsPatch::default()
            },
        ] {
            let result = state
                .patch(patch, None, crate::unix_now, |_, _| Ok(()))
                .await
                .unwrap();
            assert!(!result.backend_changed);
        }
        let other = match original {
            PlaybackBackend::Local => PlaybackBackend::Connect,
            PlaybackBackend::Connect => PlaybackBackend::Local,
        };
        let result = state
            .patch(
                SettingsPatch {
                    playback_backend: Some(other),
                    ..SettingsPatch::default()
                },
                None,
                crate::unix_now,
                |_, _| Ok(()),
            )
            .await
            .unwrap();
        assert!(result.backend_changed);
    }

    #[test]
    fn oversized_settings_patch_is_rejected_before_store_or_memory_changes() {
        fn assert_rejected_without_store(patch: SettingsPatch) {
            let temp = tempfile::tempdir().unwrap();
            let store = FsSettingsStore::new(temp.path());
            let state = SettingsState::new(Settings::default(), store.clone());
            let result = tauri::async_runtime::block_on(state.mutate(
                move |settings| {
                    patch.validate()?;
                    patch.apply(settings);
                    Ok(())
                },
                |_, _| Ok(()),
            ));
            assert!(result.is_err());
            assert_eq!(state.snapshot(), Settings::default());
            assert_eq!(store.load().unwrap(), None);
        }

        assert_rejected_without_store(SettingsPatch {
            spotify_client_id: Some("x".repeat(4 * 1024 + 1)),
            ..SettingsPatch::default()
        });
        assert_rejected_without_store(SettingsPatch {
            column_widths: Some(BTreeMap::from([("x".repeat(4 * 1024 + 1), 1)])),
            ..SettingsPatch::default()
        });
    }

    #[test]
    fn invalid_or_failed_settings_patch_has_no_memory_event_or_runtime_effects() {
        fn assert_no_effects(patch: SettingsPatch, fail_store: bool) {
            let temp = tempfile::tempdir().unwrap();
            let store = FsSettingsStore::new(temp.path());
            store.save(&Settings::default()).unwrap();
            let state = SettingsState::new(Settings::default(), store.clone());
            let events = Arc::new(AtomicUsize::new(0));
            let runtime = Arc::new(AtomicUsize::new(0));
            let release = fail_store.then(|| {
                let hook = SaveHook::new(true);
                store.arm_save(Arc::clone(&hook));
                std::thread::spawn(move || {
                    hook.wait_until_reached();
                    hook.release();
                })
            });
            let event_count = Arc::clone(&events);
            let runtime_count = Arc::clone(&runtime);

            let result = tauri::async_runtime::block_on(async {
                state
                    .patch(patch, None, crate::unix_now, move |_, _| {
                        event_count.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    })
                    .await?;
                runtime_count.fetch_add(1, Ordering::SeqCst);
                Ok::<_, String>(())
            });
            if let Some(release) = release {
                release.join().unwrap();
            }

            assert!(result.is_err());
            assert_eq!(state.snapshot(), Settings::default());
            assert_eq!(store.load().unwrap(), Some(Settings::default()));
            assert_eq!(events.load(Ordering::SeqCst), 0);
            assert_eq!(runtime.load(Ordering::SeqCst), 0);
        }

        assert_no_effects(
            SettingsPatch {
                spotify_client_id: Some("x".repeat(4 * 1024 + 1)),
                ..SettingsPatch::default()
            },
            false,
        );
        assert_no_effects(
            SettingsPatch {
                theme: Some(Theme::Dark),
                ..SettingsPatch::default()
            },
            true,
        );
    }
}
