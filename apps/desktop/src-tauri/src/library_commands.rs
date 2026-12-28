use retune_app::api::{
    BrowseSelection, GetInfoEdit, GetInfoTargets, KnownView, MetadataValues, NavigationRequest,
    SourceId, TrackInfoView, UserMessage,
};
use tauri::Manager;

use crate::AppState;

#[tauri::command]
pub(super) async fn browse(
    app: tauri::AppHandle,
    source: SourceId,
    sel: BrowseSelection,
    query: Option<String>,
    view: Option<KnownView>,
    navigate: Option<NavigationRequest>,
) -> Result<tauri::ipc::Response, UserMessage> {
    app.state::<AppState>()
        .services
        .window_view(source, sel, query, view, navigate)
        .await
        .map(tauri::ipc::Response::new)
}

#[tauri::command]
pub(super) async fn metadata_values(
    app: tauri::AppHandle,
    known_revision: Option<u64>,
) -> Result<Option<MetadataValues>, UserMessage> {
    app.state::<AppState>()
        .services
        .metadata_values(known_revision)
        .await
}

#[tauri::command]
pub(super) async fn genre_values(app: tauri::AppHandle) -> Result<Vec<String>, UserMessage> {
    app.state::<AppState>().services.genres().await
}

#[tauri::command]
pub(super) async fn click_track_star(
    app: tauri::AppHandle,
    id: u64,
    stars: u8,
) -> Result<(), UserMessage> {
    app.state::<AppState>()
        .services
        .click_track_star(id, stars)
        .await
}

#[tauri::command]
pub(super) async fn set_track_enabled(
    app: tauri::AppHandle,
    id: u64,
    enabled: bool,
) -> Result<(), UserMessage> {
    app.state::<AppState>()
        .services
        .set_track_enabled(id, enabled)
        .await
}

#[tauri::command]
pub(super) async fn set_album_rating(
    app: tauri::AppHandle,
    source: SourceId,
    artist: String,
    album: String,
    stars: Option<u8>,
) -> Result<(), UserMessage> {
    app.state::<AppState>()
        .services
        .rate_album(source, artist, album, stars)
        .await
}

#[tauri::command]
pub(super) async fn get_track(
    app: tauri::AppHandle,
    id: u64,
) -> Result<TrackInfoView, UserMessage> {
    app.state::<AppState>().services.track_info(id).await
}

#[tauri::command]
pub(super) async fn edit_track(
    app: tauri::AppHandle,
    id: u64,
    edit: GetInfoEdit,
) -> Result<(), UserMessage> {
    app.state::<AppState>()
        .services
        .edit_tracks(GetInfoTargets::One(id), edit)
        .await
}

#[tauri::command]
pub(super) async fn set_track_infos(
    app: tauri::AppHandle,
    ids: Vec<u64>,
    edit: GetInfoEdit,
) -> Result<(), UserMessage> {
    app.state::<AppState>()
        .services
        .edit_tracks(GetInfoTargets::Batch(ids), edit)
        .await
}
