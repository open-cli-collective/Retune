use retune_app::{
    library::BrowseSnapshot,
    playlists::{PlaylistCache, PlaylistSnapshot},
};
use std::sync::Arc;
use tauri::Manager;

use crate::{
    media_keys::MediaControl,
    playback::{
        PendingRetry, PlayOutcome, PlayRequest, PlaybackAuthorizationPrompt, PlaybackEffect,
        PlaybackRequests, PlaybackSources, QueueRequest, RepeatMode,
    },
    playback_resources::{self, PlaybackResource},
    provider_from,
    settings_commands::emit_settings_changed,
    AppState,
};

pub(crate) fn execute_effect(app: &tauri::AppHandle, effect: PlaybackEffect) {
    match effect {
        PlaybackEffect::PlayerState(event) => {
            let _ = crate::emit_main_event(
                app,
                crate::main_events::MainEvent::PlayerState(event.clone()),
            );
            let state = app.state::<AppState>();
            if state.media_keys.update(&event) && event.uri.is_some() {
                tauri::async_runtime::spawn(crate::publish_media_artwork(app.clone(), event));
            }
        }
        PlaybackEffect::OperationError(error) => {
            let _ =
                crate::emit_main_event(app, crate::main_events::MainEvent::OperationError(error));
        }
        PlaybackEffect::OperationRecovered => {
            let _ = crate::emit_main_event(app, crate::main_events::MainEvent::OperationRecovered);
        }
        PlaybackEffect::ConnectionRefresh => {
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) = crate::emit_connection_state_async(&handle).await {
                    crate::notify_error(&handle, error);
                }
            });
        }
        PlaybackEffect::AuthorizationRequired(prompt) => {
            let _ = crate::emit_main_event(
                app,
                crate::main_events::MainEvent::PlaybackAuthorizationRequired(prompt),
            );
        }
        PlaybackEffect::Persist(effect) => {
            if let Err(error) = app.state::<AppState>().playback_effects.submit(effect) {
                crate::notify_error(app, error);
            }
        }
    }
}

pub(crate) async fn handle_media_control(
    app: &tauri::AppHandle,
    control: MediaControl,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    let client = provider_from(&state).ok();
    match control {
        MediaControl::SetPlaying(playing) => {
            state.playback.set_playing(client.as_deref(), playing).await
        }
        MediaControl::Toggle => state.playback.toggle(client.as_deref()).await,
        MediaControl::Next => player_step(app, 1).await,
        MediaControl::Previous => player_step(app, -1).await,
        MediaControl::Seek(seconds) => state.playback.seek(client.as_deref(), seconds).await,
    }
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn preload_player_step(app: tauri::AppHandle, current_id: u64, direction: i8) {
    if matches!(direction, -1 | 1) {
        app.state::<AppState>()
            .playback
            .hint(crate::playback::PreloadHint::Step {
                current_id,
                direction,
            });
    }
}

// Hints never authorize, activate a backend, or change the queue.
#[tauri::command]
pub(super) async fn preload_library_track(app: tauri::AppHandle, id: u64) {
    let state = app.state::<AppState>();
    if !state.playback.is_local_active().await {
        return;
    }
    let library = state.library.read_snapshot();
    let Some(track) = library.get(retune_core::model::TrackId(id)) else {
        return;
    };
    if track.id.0 == id && track.enabled && track.uri.starts_with("spotify:track:") {
        state
            .playback
            .hint(crate::playback::PreloadHint::Track(&track.uri));
    }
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
    requests(&app)
        .start(
            PlayRequest {
                queue,
                start: start_index,
            },
            disconnected_target.as_deref(),
            |effect| execute_effect(&app, effect),
        )
        .await
}

impl PlaybackSources for AppState {
    fn library(&self) -> BrowseSnapshot {
        self.library.browse_snapshot(None)
    }
    fn playlists(&self) -> Result<Arc<PlaylistCache>, String> {
        self.playlists.read_snapshot()
    }
    async fn authorized_playlist(&self, id: &str) -> Result<PlaylistSnapshot, String> {
        crate::playlist_commands::authorized_playlist(self, id).await
    }
}

fn requests(app: &tauri::AppHandle) -> PlaybackRequests<'_, AppState> {
    let state = app.state::<AppState>().inner();
    PlaybackRequests {
        application: &app
            .state::<crate::library_commands::BrowseRevision>()
            .inner()
            .application,
        player: &state.playback,
        session: &state.spotify_session,
        sources: state,
        catalog: &state.spotify_catalog,
    }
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

pub(super) async fn resume_pending(app: &tauri::AppHandle, claim: Option<PendingRetry>) {
    if let Err(error) = requests(app)
        .resume(claim, |effect| execute_effect(app, effect))
        .await
    {
        crate::notify_error(app, error);
    }
}

#[tauri::command]
pub(super) async fn player_toggle(app: tauri::AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let client = provider_from(&state).ok();
    state.playback.toggle(client.as_deref()).await
}

#[tauri::command]
pub(super) async fn player_next(app: tauri::AppHandle) -> Result<(), String> {
    player_step(&app, 1).await
}

pub(crate) async fn player_step(app: &tauri::AppHandle, direction: i8) -> Result<(), String> {
    requests(app)
        .step(direction, |effect| execute_effect(app, effect))
        .await
}

#[tauri::command]
pub(super) async fn player_prev(app: tauri::AppHandle) -> Result<(), String> {
    player_step(&app, -1).await
}

#[tauri::command]
pub(super) async fn player_seek(app: tauri::AppHandle, seconds: u64) -> Result<(), String> {
    let state = app.state::<AppState>();
    let client = provider_from(&state).ok();
    state.playback.seek(client.as_deref(), seconds).await
}

#[tauri::command]
pub(super) async fn player_set_volume(app: tauri::AppHandle, volume: u8) -> Result<(), String> {
    let state = app.state::<AppState>();
    // Persist first: the volume preference must survive even when applying it
    // live fails (disconnected, no active device).
    state
        .settings
        .mutate(
            |settings| {
                settings.volume = volume;
                Ok(())
            },
            |previous, current| emit_settings_changed(&app, previous, current),
        )
        .await?;
    let client = provider_from(&state).ok();
    state
        .playback
        .set_volume(client.as_deref(), volume)
        .await
        .map_err(|error| format!("Volume was saved, but could not be applied: {error}"))
}

#[tauri::command]
pub(super) async fn set_repeat(app: tauri::AppHandle, mode: RepeatMode) -> Result<(), String> {
    let state = app.state::<AppState>();
    state
        .settings
        .mutate(
            |settings| {
                settings.repeat = mode;
                Ok(())
            },
            |previous, current| emit_settings_changed(&app, previous, current),
        )
        .await?;
    let client = provider_from(&state).ok();
    state
        .playback
        .set_repeat(client.as_deref(), mode)
        .await
        .map_err(|error| format!("Repeat mode was saved, but could not be applied: {error}"))
}

#[tauri::command]
pub(super) async fn set_shuffle(app: tauri::AppHandle, shuffle: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    state
        .settings
        .mutate(
            |settings| {
                settings.shuffle = shuffle;
                Ok(())
            },
            |previous, current| emit_settings_changed(&app, previous, current),
        )
        .await?;
    let event = state.playback.set_shuffle(shuffle).await;
    crate::emit_main_event(&app, crate::main_events::MainEvent::PlayerState(event)).map_err(
        |error| format!("Shuffle was saved, but the player view could not be updated: {error}"),
    )
}
