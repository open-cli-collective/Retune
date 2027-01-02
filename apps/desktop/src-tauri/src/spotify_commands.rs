use crate::AppState;
use retune_app::api::{
    AlbumPageView, ArtistAlbumsPage, ArtistPageView, ConnectionState, Cover, SearchResults,
    SpotifyRoute, SpotifyRouteRequest, SpotifySyncStatus, UserMessage,
};
use serde::Deserialize;
use tauri::Manager;

#[tauri::command]
pub(super) async fn resolve_spotify_route(
    route: SpotifyRouteRequest,
) -> Result<SpotifyRoute, UserMessage> {
    route.resolve()
}

#[tauri::command]
pub(super) async fn spotify_sync_status(
    state: tauri::State<'_, AppState>,
) -> Result<SpotifySyncStatus, UserMessage> {
    state.services.sync_status().await
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum SpotifyOpenTarget {
    App,
    Web,
}

pub(super) fn spotify_item_link(
    kind: &str,
    id: &str,
    target: SpotifyOpenTarget,
) -> Result<String, String> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        return Err("Invalid Spotify ID.".into());
    }
    Ok(match target {
        SpotifyOpenTarget::App => format!("spotify:{kind}:{id}"),
        SpotifyOpenTarget::Web => format!("https://open.spotify.com/{kind}/{id}"),
    })
}

#[tauri::command]
pub(super) async fn connection_state(
    state: tauri::State<'_, AppState>,
) -> Result<ConnectionState, UserMessage> {
    state.services.connection().await
}

#[tauri::command]
pub(super) async fn connect_spotify(app: tauri::AppHandle) -> Result<(), UserMessage> {
    app.state::<AppState>().services.connect_spotify().await
}

/// For windows that close before the user is done in the browser. The main
/// window shows what goes wrong.
#[tauri::command]
pub(super) fn start_spotify_sign_in(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        if let Err(error) = connect_spotify(app.clone()).await {
            super::notify_error(&app, error);
        }
    });
}

#[tauri::command]
pub(super) async fn authorize_spotify_playback(app: tauri::AppHandle) -> Result<(), UserMessage> {
    app.state::<AppState>()
        .services
        .authorize_spotify_playback()
        .await
}

#[tauri::command]
pub(super) async fn disconnect_spotify(app: tauri::AppHandle) -> Result<(), UserMessage> {
    app.state::<AppState>().services.disconnect_spotify().await
}

/// Local covers travel as raw bytes, Spotify covers as a link.
fn cover_response(cover: Option<Cover>) -> Result<tauri::ipc::Response, String> {
    let url = match cover {
        Some(Cover::Image(image)) => return Ok(tauri::ipc::Response::new(image.bytes)),
        Some(Cover::Url(url)) => Some(url),
        None => None,
    };
    serde_json::to_string(&url)
        .map(tauri::ipc::Response::new)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
#[test]
fn covers_use_raw_bytes_links_or_null() {
    use tauri::ipc::{InvokeResponseBody, IpcResponse};
    let body = |cover| cover_response(cover).unwrap().body().unwrap();
    let bytes = vec![0xff, 0xd8, 0xff, 0];
    let image = retune_app::api::CoverImage {
        bytes: bytes.clone(),
        mime: None,
    };
    assert!(
        matches!(body(Some(Cover::Image(image))), InvokeResponseBody::Raw(raw) if raw == bytes)
    );
    assert!(
        matches!(body(Some(Cover::Url("link".into()))), InvokeResponseBody::Json(json) if json == "\"link\"")
    );
    assert!(matches!(body(None), InvokeResponseBody::Json(json) if json == "null"));
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn track_artwork(
    state: tauri::State<'_, AppState>,
    uri: String,
    min_width: Option<u32>,
) -> Result<tauri::ipc::Response, UserMessage> {
    let min_width = min_width.unwrap_or(64).clamp(1, 2048);
    Ok(cover_response(state.artwork(&uri, min_width).await?)?)
}

#[tauri::command]
pub(super) async fn sync_from_spotify(app: tauri::AppHandle) -> Result<(), UserMessage> {
    app.state::<AppState>().services.sync_spotify().await
}

#[tauri::command]
pub(super) async fn spotify_search(
    app: tauri::AppHandle,
    query: String,
    offset: u32,
) -> Result<SearchResults, UserMessage> {
    app.state::<AppState>()
        .services
        .search_spotify(&query, offset)
        .await
}

#[tauri::command]
pub(super) async fn spotify_album_page(
    state: tauri::State<'_, AppState>,
    uri: String,
) -> Result<AlbumPageView, UserMessage> {
    state.services.spotify_album(&uri).await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn spotify_artist_page(
    state: tauri::State<'_, AppState>,
    artist_id: String,
) -> Result<ArtistPageView, UserMessage> {
    state.services.spotify_artist(&artist_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn spotify_artist_following(
    state: tauri::State<'_, AppState>,
    artist_id: String,
) -> Result<bool, UserMessage> {
    state.services.follows_artist(&artist_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn spotify_follow_artist(
    state: tauri::State<'_, AppState>,
    artist_id: String,
    follow: bool,
) -> Result<(), UserMessage> {
    state.services.follow_artist(&artist_id, follow).await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn spotify_artist_albums(
    app: tauri::AppHandle,
    artist_id: String,
    offset: u32,
) -> Result<ArtistAlbumsPage, UserMessage> {
    app.state::<AppState>()
        .services
        .spotify_artist_albums(&artist_id, offset)
        .await
}

#[tauri::command]
pub(super) async fn add_spotify_album(
    app: tauri::AppHandle,
    uri: String,
    name: String,
    artist: String,
) -> Result<(), UserMessage> {
    app.state::<AppState>()
        .services
        .save_spotify_album(&uri, &name, &artist)
        .await
}

#[tauri::command]
pub(super) async fn remove_spotify_album(
    app: tauri::AppHandle,
    uri: String,
) -> Result<(), UserMessage> {
    app.state::<AppState>()
        .services
        .unsave_spotify_album(uri)
        .await
}

#[tauri::command]
pub(super) async fn add_spotify_track(
    app: tauri::AppHandle,
    uri: String,
) -> Result<(), UserMessage> {
    add_spotify_tracks(app, vec![uri]).await.map(|_| ())
}

#[tauri::command]
pub(super) async fn add_spotify_tracks(
    app: tauri::AppHandle,
    uris: Vec<String>,
) -> Result<Vec<u64>, UserMessage> {
    app.state::<AppState>()
        .services
        .save_spotify_tracks(uris)
        .await
}

#[tauri::command]
pub(super) async fn remove_spotify_track(
    app: tauri::AppHandle,
    uri: String,
) -> Result<(), UserMessage> {
    app.state::<AppState>()
        .services
        .unsave_spotify_track(uri)
        .await
}
