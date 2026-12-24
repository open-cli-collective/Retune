pub(super) use retune_app::settings::reconcile_lastfm_scrobbling_profile;
#[cfg(test)]
use retune_app::settings::LastFmScrobblingProfile;
use retune_app::settings_session::SettingsCommit;
use std::sync::Arc;

use serde::Serialize;
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::{
    emit_main,
    playback::{AudioSettings, PlaybackBackend},
    provider_from,
    store::{Settings, SettingsPatch, SettingsState, SettingsView, Theme},
    unix_now, AppState,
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
    previous: &Settings,
    current: &Settings,
) -> Result<(), String> {
    emit_main(app, "settings-changed", ()).map_err(|error| error.to_string())?;
    app.emit_to("preferences", "settings-changed", ())
        .map_err(|error| error.to_string())?;
    if previous.theme != current.theme {
        app.emit_to(
            "lastfm-importer",
            "appearance-changed",
            Appearance {
                theme: current.theme,
            },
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
    app: tauri::AppHandle,
    patch: SettingsPatch,
) -> Result<(), String> {
    patch.validate()?;
    let state = app.state::<AppState>();
    let lastfm_username = if patch.lastfm_scrobbling == Some(true) {
        state.lastfm.state().await.username
    } else {
        None
    };
    let SettingsCommit {
        client_id_changed,
        audio_changed,
        backend_changed,
        settings,
    } = state
        .settings
        .patch(
            patch,
            lastfm_username.as_deref(),
            unix_now,
            |previous, current| emit_settings_changed(&app, previous, current),
        )
        .await?;
    if backend_changed {
        state
            .playback
            .set_requested_backend(settings.playback_backend);
    }
    // Local activation is intentionally lazy: playback owns authorization
    // prompts, and unrelated preference saves must remain offline-safe.
    match settings.playback_backend {
        PlaybackBackend::Connect if state.playback.is_local_active().await => {
            state.playback.switch_to_connect().await;
        }
        PlaybackBackend::Connect | PlaybackBackend::Local => {}
    }
    state.lastfm.set_enabled(settings.lastfm_scrobbling).await;
    state
        .playback
        .set_play_threshold_percent(settings.play_threshold_percent)
        .await;
    // Reported last, so that the saved settings always take effect.
    let menu_synced = match &state.menu_checks {
        Some(menu_checks) => menu_checks.sync(&settings).map_err(|error| {
            format!("Settings were saved, but menu state could not be updated: {error}")
        }),
        None => Ok(()),
    };
    if audio_changed {
        let cache_limit_lowered = state
            .playback
            .set_audio(AudioSettings {
                bitrate: settings.streaming_bitrate,
                normalize: settings.normalize_volume,
                gapless: settings.gapless,
                cache_gb: settings.audio_cache_gb,
            })
            .await;
        if state.playback.is_local_active().await {
            state.playback.invalidate_local().await;
            if let Ok(client) = provider_from(&state) {
                if let Err(error) = state.playback.revalidate(client.as_ref()).await {
                    log::warn!("Audio settings applied; session recreation deferred: {error}");
                }
            }
        }
        // After any old session is gone, so it cannot refill past the new limit.
        if cache_limit_lowered {
            state.playback.trim_audio_cache().await;
        }
    }
    if client_id_changed {
        state.playback.begin_play_intent();
        state
            .spotify_session
            .reconfigure(
                &settings.spotify_client_id,
                Arc::clone(&state.token_store),
                Arc::clone(&state.spotify_catalog),
            )
            .await;
    }
    menu_synced
}

pub(super) async fn set_lastfm_scrobbling(
    app: &tauri::AppHandle,
    enabled: bool,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    let username = if enabled {
        state.lastfm.state().await.username
    } else {
        None
    };
    state
        .settings
        .mutate(
            |settings| {
                settings.lastfm_scrobbling = enabled;
                if let Some(username) = username.as_deref() {
                    reconcile_lastfm_scrobbling_profile(settings, username, unix_now());
                }
                Ok(())
            },
            |previous, current| emit_settings_changed(app, previous, current),
        )
        .await?;
    Ok(())
}

pub(crate) async fn set_auto_connect(
    app: &tauri::AppHandle,
    auto_connect: bool,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    state
        .settings
        .mutate(
            |settings| {
                settings.auto_connect = auto_connect;
                Ok(())
            },
            |previous, current| emit_settings_changed(app, previous, current),
        )
        .await?;
    Ok(())
}

pub(crate) async fn history_cutoff_for_import(
    settings: &SettingsState,
    username: &str,
) -> Result<u64, String> {
    let (cutoff, _) = settings
        .mutate(
            |settings| {
                reconcile_lastfm_scrobbling_profile(settings, username, unix_now());
                settings
                    .lastfm_scrobbling_profile
                    .as_ref()
                    .map(|profile| profile.started_at)
                    .ok_or_else(|| "Could not establish the Last.fm history cutoff.".to_string())
            },
            |_, _| Ok(()),
        )
        .await?;
    Ok(cutoff)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{FsSettingsStore, SaveHook};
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

    #[test]
    fn history_cutoff_is_persisted_for_the_account() {
        let temp = tempfile::tempdir().unwrap();
        let settings = SettingsState::new(Settings::default(), FsSettingsStore::new(temp.path()));

        let cutoff =
            tauri::async_runtime::block_on(history_cutoff_for_import(&settings, "listener"))
                .unwrap();

        assert!(cutoff > 0);
        assert_eq!(
            tauri::async_runtime::block_on(history_cutoff_for_import(&settings, "listener")),
            Ok(cutoff)
        );
        assert_eq!(
            settings.snapshot().lastfm_scrobbling_profile,
            Some(LastFmScrobblingProfile {
                username: "listener".into(),
                started_at: cutoff,
            })
        );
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
                .patch(patch, None, unix_now, |_, _| Ok(()))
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
                unix_now,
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
                    .patch(patch, None, unix_now, move |_, _| {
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
