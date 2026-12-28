use crate::AppState;
use retune_app::api::{DecisionTrack, MergeEdit, TrackMergePreview, UserMessage};
use tauri::Manager;

#[tauri::command]
pub(super) async fn get_track_merge(
    app: tauri::AppHandle,
    ids: Vec<u64>,
    target_uri: Option<String>,
) -> Result<TrackMergePreview, UserMessage> {
    app.state::<AppState>()
        .services
        .preview_merge(ids, target_uri)
        .await
}

#[tauri::command]
pub(super) async fn merge_library_tracks(
    app: tauri::AppHandle,
    ids: Vec<u64>,
    target_uri: String,
    edit: MergeEdit,
    expected_revision: String,
) -> Result<u64, UserMessage> {
    app.state::<AppState>()
        .services
        .merge_tracks(ids, target_uri, edit, expected_revision)
        .await
}

#[tauri::command]
pub(super) async fn remove_retune_tracks(
    app: tauri::AppHandle,
    ids: Vec<u64>,
) -> Result<(), UserMessage> {
    app.state::<AppState>().services.remove_tracks(ids).await
}

#[tauri::command]
pub(super) async fn undo_track_merge(app: tauri::AppHandle, id: u64) -> Result<(), UserMessage> {
    app.state::<AppState>().services.undo_merge(id).await
}

#[tauri::command]
pub(super) async fn removed_retune_tracks(
    app: tauri::AppHandle,
) -> Result<Vec<DecisionTrack>, UserMessage> {
    app.state::<AppState>().services.removed_tracks().await
}

#[tauri::command]
pub(super) async fn restore_retune_track(
    app: tauri::AppHandle,
    uri: String,
) -> Result<u64, UserMessage> {
    app.state::<AppState>().services.restore_track(uri).await
}
