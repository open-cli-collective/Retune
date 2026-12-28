use serde::Serialize;
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::{emit_main, AppState};
use retune_app::api::{AudioCacheUsage, SettingsPatch, SettingsView, Theme, UserMessage};

#[tauri::command]
pub(super) fn get_settings(state: tauri::State<'_, AppState>) -> SettingsView {
    state.settings()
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
        theme: state.settings().theme,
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
) -> Result<AudioCacheUsage, UserMessage> {
    state.services.audio_cache_usage(Some(bitrate)).await
}

#[tauri::command]
pub(super) async fn clear_audio_cache(
    state: tauri::State<'_, AppState>,
    bitrate: u16,
    only_other_qualities: bool,
) -> Result<AudioCacheUsage, UserMessage> {
    state
        .services
        .clear_audio_cache(Some(bitrate), only_other_qualities)
        .await
}

#[tauri::command]
pub(super) async fn update_settings(
    state: tauri::State<'_, AppState>,
    patch: SettingsPatch,
) -> Result<(), UserMessage> {
    state.services.update_settings(patch).await?;
    // A clicked check item has already toggled itself, even if nothing changed.
    match &state.menu_checks {
        Some(menu_checks) => menu_checks.sync(&state.settings()).map_err(|error| {
            format!("Settings were saved, but menu state could not be updated: {error}").into()
        }),
        None => Ok(()),
    }
}
