//! Tauri commands for the connected Last.fm account.
use retune_app::api::LastFmState;

#[tauri::command]
pub(crate) async fn lastfm_state(
    state: tauri::State<'_, crate::AppState>,
) -> Result<LastFmState, String> {
    Ok(state.services.lastfm().await)
}

#[tauri::command]
pub(crate) async fn connect_lastfm(
    state: tauri::State<'_, crate::AppState>,
) -> Result<LastFmState, String> {
    state.services.connect_lastfm().await
}

#[tauri::command]
pub(crate) async fn finish_lastfm(
    state: tauri::State<'_, crate::AppState>,
) -> Result<LastFmState, String> {
    state.services.finish_lastfm().await
}

#[tauri::command]
pub(crate) async fn disconnect_lastfm(
    state: tauri::State<'_, crate::AppState>,
) -> Result<LastFmState, String> {
    state.services.disconnect_lastfm().await
}
