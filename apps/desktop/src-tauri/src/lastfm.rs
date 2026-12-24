//! Tauri commands for the connected Last.fm account.
use tauri::Manager;
use tauri_plugin_opener::OpenerExt;

pub(crate) use retune_app::lastfm::connection::*;

#[tauri::command]
pub(crate) async fn lastfm_state(
    state: tauri::State<'_, crate::AppState>,
) -> Result<LastFmState, String> {
    Ok(state.lastfm.state().await)
}

#[tauri::command]
pub(crate) async fn connect_lastfm(app: tauri::AppHandle) -> Result<LastFmState, String> {
    let (url, state) = app.state::<crate::AppState>().lastfm.connect().await?;
    app.opener()
        .open_url(url.to_string(), None::<String>)
        .map_err(|_| "Could not open Last.fm in the system browser.")?;
    Ok(state)
}
