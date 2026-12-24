use tauri::Manager;

use retune_app::{
    playback::{
        PlayOutcome, PlayRequest, PlaybackAuthorizationPrompt, PreloadRequest, QueueRequest,
        RepeatMode, TransportPreference,
    },
    playback_resources::{self, PlaybackResource},
};

use crate::{media_keys::MediaControl, AppState};

pub(crate) async fn handle_media_control(
    app: &tauri::AppHandle,
    control: MediaControl,
) -> Result<(), String> {
    let services = &app.state::<AppState>().services;
    match control {
        MediaControl::SetPlaying(playing) => services.set_playing(playing).await,
        MediaControl::Toggle => services.toggle_playback().await,
        MediaControl::Stop => services.stop().await,
        MediaControl::Next => services.step(1).await,
        MediaControl::Previous => services.step(-1).await,
        MediaControl::Seek(seconds) => services.seek(seconds).await,
    }
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn preload_player_step(app: tauri::AppHandle, current_id: u64, direction: i8) {
    preload(
        &app,
        PreloadRequest::Step {
            current_id,
            direction,
        },
    )
    .await;
}

#[tauri::command]
pub(super) async fn preload_library_track(app: tauri::AppHandle, id: u64) {
    preload(&app, PreloadRequest::Library(id)).await;
}

#[tauri::command]
pub(super) async fn preload_playlist_track(
    app: tauri::AppHandle,
    id: String,
    index: usize,
    uri: String,
) {
    preload(
        &app,
        PreloadRequest::Playlist {
            id: &id,
            index,
            uri: &uri,
        },
    )
    .await;
}

async fn preload(app: &tauri::AppHandle, request: PreloadRequest<'_>) {
    app.state::<AppState>().services.preload(request).await;
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn play_tracks(
    app: tauri::AppHandle,
    resources: Option<Vec<PlaybackResource>>,
    library_queue: Option<playback_resources::LibraryQueue>,
    playlist_queue: Option<playback_resources::PlaylistQueue>,
    start_index: Option<usize>,
    disconnected_target: Option<String>,
) -> Result<PlayOutcome, String> {
    let queue = match (library_queue, playlist_queue, resources) {
        (Some(queue), None, None) => QueueRequest::Library(queue),
        (None, Some(queue), None) => QueueRequest::Playlist(queue),
        (None, None, Some(rows)) => QueueRequest::Resources(rows),
        _ => return Err("Expected one playback queue.".into()),
    };
    app.state::<AppState>()
        .services
        .play(
            PlayRequest {
                queue,
                start: start_index,
            },
            disconnected_target.as_deref(),
        )
        .await
}

#[tauri::command]
pub(super) fn pending_playback(
    state: tauri::State<'_, AppState>,
    cancel: bool,
) -> Option<PlaybackAuthorizationPrompt> {
    if cancel {
        state.playback.begin_play_intent();
        return None;
    }
    state.playback.pending_prompt()
}

#[tauri::command]
pub(super) async fn player_toggle(app: tauri::AppHandle) -> Result<(), String> {
    app.state::<AppState>().services.toggle_playback().await
}

#[tauri::command]
pub(super) async fn player_next(app: tauri::AppHandle) -> Result<(), String> {
    app.state::<AppState>().services.step(1).await
}

#[tauri::command]
pub(super) async fn player_prev(app: tauri::AppHandle) -> Result<(), String> {
    app.state::<AppState>().services.step(-1).await
}

#[tauri::command]
pub(super) async fn player_seek(app: tauri::AppHandle, seconds: u64) -> Result<(), String> {
    app.state::<AppState>().services.seek(seconds).await
}

#[tauri::command]
pub(super) async fn player_set_volume(app: tauri::AppHandle, volume: u8) -> Result<(), String> {
    app.state::<AppState>()
        .services
        .set_transport(TransportPreference::Volume(volume))
        .await
}

#[tauri::command]
pub(super) async fn set_repeat(app: tauri::AppHandle, mode: RepeatMode) -> Result<(), String> {
    app.state::<AppState>()
        .services
        .set_transport(TransportPreference::Repeat(mode))
        .await
}

#[tauri::command]
pub(super) async fn set_shuffle(app: tauri::AppHandle, shuffle: bool) -> Result<(), String> {
    app.state::<AppState>()
        .services
        .set_transport(TransportPreference::Shuffle(shuffle))
        .await
}
