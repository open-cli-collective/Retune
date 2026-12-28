//! Tauri commands for the connected Last.fm account.
use retune_app::api::{LastFmState, UserMessage};

#[tauri::command]
pub(crate) async fn lastfm_state(
    state: tauri::State<'_, crate::AppState>,
) -> Result<LastFmState, UserMessage> {
    Ok(state.services.lastfm().await)
}

#[tauri::command]
pub(crate) async fn connect_lastfm(
    state: tauri::State<'_, crate::AppState>,
) -> Result<LastFmState, UserMessage> {
    state.services.connect_lastfm().await
}

#[tauri::command]
pub(crate) async fn finish_lastfm(
    state: tauri::State<'_, crate::AppState>,
) -> Result<LastFmState, UserMessage> {
    state.services.finish_lastfm().await
}

#[tauri::command]
pub(crate) async fn disconnect_lastfm(
    state: tauri::State<'_, crate::AppState>,
) -> Result<LastFmState, UserMessage> {
    state.services.disconnect_lastfm().await
}
