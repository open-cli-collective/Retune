use retune_app::playlist_view::PlaylistListView;
use retune_app::{
    playback_resources::PlaylistQueue,
    playlist_remote as playlists,
    services::{SpotifyDestination, SpotifyNavigation},
    shadow_playlists,
    track_order::TrackSort,
};

use tauri::Manager;

use crate::{
    spotify_commands::{spotify_item_link, SpotifyOpenTarget},
    AppState,
};

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn playlists_list(
    state: tauri::State<'_, AppState>,
    uris: Option<Vec<String>>,
) -> Result<Vec<PlaylistListView>, String> {
    state
        .services
        .list_playlists(uris.as_deref().unwrap_or_default())
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) fn open_spotify_playlist(id: String, target: SpotifyOpenTarget) -> Result<(), String> {
    playlists::validate_playlist_id(&id)?;
    tauri_plugin_opener::open_url(spotify_item_link("playlist", &id, target)?, None::<&str>)
        .map_err(|error| match target {
            SpotifyOpenTarget::App => format!("Could not open the Spotify app: {error}"),
            SpotifyOpenTarget::Web => error.to_string(),
        })
}

#[tauri::command]
pub(super) async fn resolve_spotify_track_destination(
    state: tauri::State<'_, AppState>,
    uri: String,
    destination: SpotifyDestination,
) -> Result<SpotifyNavigation, String> {
    state.services.track_destination(&uri, destination).await
}

#[tauri::command]
pub(super) async fn reorder_playlists(
    app: tauri::AppHandle,
    ids: Vec<String>,
) -> Result<(), String> {
    app.state::<AppState>()
        .services
        .reorder_playlists(&ids)
        .await
}

#[tauri::command]
pub(super) async fn playlist_unfollow(app: tauri::AppHandle, id: String) -> Result<(), String> {
    app.state::<AppState>()
        .services
        .unfollow_playlist(&id)
        .await
}

#[tauri::command]
pub(super) async fn playlist_tracks(
    app: tauri::AppHandle,
    id: String,
    known: Option<String>,
    catalog: Option<(u64, u64)>,
    webview: tauri::Webview,
    preview: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<tauri::ipc::Response, String> {
    // Bind before any fallible work so early returns also release the JS callback.
    let preview = preview.map(|channel| channel.channel_on(webview));
    app.state::<AppState>()
        .services
        .playlist_tracks(
            id,
            known.as_deref(),
            catalog,
            move |rows| {
                if let Some(channel) = preview {
                    if let Ok(json) = serde_json::to_string(rows) {
                        let _ = channel.send(tauri::ipc::Response::new(json));
                    }
                }
            },
            |reply| {
                serde_json::to_string(&reply)
                    .map(tauri::ipc::Response::new)
                    .map_err(|error| error.to_string())
            },
        )
        .await
}

#[tauri::command]
pub(super) async fn playlist_order(
    app: tauri::AppHandle,
    queue: PlaylistQueue,
    sort: TrackSort,
) -> Result<Vec<u32>, String> {
    app.state::<AppState>()
        .services
        .playlist_order(queue, sort)
        .await
}

#[tauri::command]
pub(super) async fn playlist_create(
    app: tauri::AppHandle,
    name: String,
) -> Result<PlaylistListView, String> {
    app.state::<AppState>()
        .services
        .create_playlist(&name)
        .await
}

#[tauri::command]
pub(super) async fn playlist_add(
    app: tauri::AppHandle,
    id: String,
    uris: Vec<String>,
) -> Result<(), String> {
    app.state::<AppState>()
        .services
        .add_to_playlist(&id, uris)
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn playlist_add_album(
    app: tauri::AppHandle,
    id: String,
    album_uri: String,
    album_label: Option<String>,
) -> Result<(), String> {
    app.state::<AppState>()
        .services
        .add_album_to_playlist(&id, album_uri, album_label.as_deref())
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn playlist_reorder(
    app: tauri::AppHandle,
    id: String,
    range_start: u32,
    insert_before: u32,
    range_length: u32,
) -> Result<(), String> {
    app.state::<AppState>()
        .services
        .move_in_playlist(&id, range_start, insert_before, range_length)
        .await
}

#[tauri::command]
pub(super) async fn playlist_remove(
    app: tauri::AppHandle,
    id: String,
    indices: Vec<u32>,
) -> Result<(), String> {
    app.state::<AppState>()
        .services
        .remove_from_playlist(&id, &indices)
        .await
}

#[tauri::command]
pub(super) async fn discover_shadow_playlists(
    app: tauri::AppHandle,
) -> Result<Vec<shadow_playlists::Candidate>, String> {
    app.state::<AppState>().services.shadow_candidates().await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn shadow_playlist(
    app: tauri::AppHandle,
    id: String,
    account: Option<String>,
    progress: tauri::ipc::Channel<shadow_playlists::Progress>,
) -> Result<(), String> {
    app.state::<AppState>()
        .services
        .shadow_playlist(id, account, move |update| {
            let _ = progress.send(update);
        })
        .await
}

#[tauri::command]
pub(super) async fn stop_shadowing_playlist(
    app: tauri::AppHandle,
    id: String,
) -> Result<(), String> {
    app.state::<AppState>().services.stop_shadowing(id).await
}

#[tauri::command]
pub(super) async fn refresh_shadow_playlists(
    app: tauri::AppHandle,
    id: Option<String>,
    force: bool,
    progress: tauri::ipc::Channel<shadow_playlists::Progress>,
) -> Result<(), String> {
    app.state::<AppState>()
        .services
        .refresh_shadows(id, force, move |update| {
            let _ = progress.send(update);
        })
        .await
}
