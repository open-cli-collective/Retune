//! Tauri commands for the connected Last.fm account.
pub(crate) use retune_app::lastfm::connection::*;

#[tauri::command]
pub(crate) async fn lastfm_state(
    state: tauri::State<'_, crate::AppState>,
) -> Result<LastFmState, String> {
    Ok(state.lastfm.state().await)
}

#[tauri::command]
pub(crate) async fn connect_lastfm(
    state: tauri::State<'_, crate::AppState>,
) -> Result<LastFmState, String> {
    state.services.connect_lastfm().await
}
