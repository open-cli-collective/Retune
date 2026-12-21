use retune_core::model::Library;
use retune_spotify::{
    catalog::SpotifyCatalog,
    client::{SpotifyClient, Transport},
};
use std::sync::{Arc, Mutex};
use tauri::Manager;

use crate::{
    media_keys::MediaControl,
    playback::{
        PendingRetry, PlayOutcome, PlayRequest, PlaybackAuthorizationPrompt, PlaybackEffect,
        PlaylistRevision, QueueRequest, RepeatMode,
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
    let Some((request, intent)) = app.state::<AppState>().playback.begin_request(
        PlayRequest {
            queue,
            start: start_index,
        },
        disconnected_target.as_deref(),
    )?
    else {
        return Ok(PlayOutcome::Connect);
    };
    play_request(&app, request, intent).await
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

pub(super) async fn resume_pending(app: &tauri::AppHandle, authorized: bool) {
    if let Err(error) = retry_playback(app, authorized).await {
        crate::notify_error(app, error);
    }
}

async fn retry_playback(app: &tauri::AppHandle, authorized: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    match state.playback.take_retry(true, authorized) {
        Some(PendingRetry::Connected(request, intent)) => {
            play_request(app, request, intent).await?;
        }
        Some(PendingRetry::Authorized(retry)) => {
            let checked = async {
                if let Some(source) = retry.playlist() {
                    let playlist =
                        crate::playlist_commands::authorized_playlist(&state, &source.id).await?;
                    source.validate(
                        playlist.generation(),
                        state.library.browse_snapshot(None).metadata,
                    )?;
                }
                provider_from(&state)
            }
            .await;
            let client = match checked {
                Ok(client) => client,
                Err(err) => {
                    state.playback.discard_retry(retry);
                    return Err(err);
                }
            };
            let outcome = state.playback.resume_authorized(retry, client).await?;
            state
                .playback
                .publish_outcome(&outcome, &state.spotify_session, |effect| {
                    execute_effect(app, effect)
                })
                .await;
        }
        None => {}
    }
    Ok(())
}

async fn play_request(
    app: &tauri::AppHandle,
    request: PlayRequest,
    intent: u64,
) -> Result<PlayOutcome, String> {
    let PlayRequest {
        queue,
        start: start_index,
    } = request;
    let state = app.state::<AppState>();
    let client = provider_from(&state).ok();
    let (snapshot, resolved_index) = match queue {
        QueueRequest::Library(queue) => {
            let view = state.library.browse_snapshot(None);
            let resolve = app
                .state::<crate::library_commands::BrowseRevision>()
                .application
                .pin_library_queue(view, queue, start_index)?;
            tauri::async_runtime::spawn_blocking(resolve)
                .await
                .map_err(|error| error.to_string())??
        }
        QueueRequest::Playlist(queue) => {
            let revision = PlaylistRevision {
                id: queue.id.clone(),
                generation: queue.generation,
                metadata: queue.metadata,
            };
            let snapshot = crate::playlist_commands::authorized_playlist(&state, &queue.id).await?;
            let view = state.library.browse_snapshot(None);
            let catalog = Arc::clone(&state.spotify_catalog);
            let prepared = tauri::async_runtime::spawn_blocking(move || {
                playback_resources::resolve_playlist(
                    &queue,
                    &snapshot,
                    &view,
                    start_index,
                    &catalog,
                )
            })
            .await
            .map_err(|error| error.to_string())??;
            let (tracks, start) = match prepared {
                playback_resources::PlaylistResolution::Indexed(queue, start) => (queue, start),
                playback_resources::PlaylistResolution::Mixed(rows) => {
                    let (tracks, start) =
                        finish_resources(rows, start_index, client.as_deref()).await?;
                    (tracks.into(), start)
                }
            };
            (tracks.with_playlist_revision(revision), start)
        }
        QueueRequest::Resources(resources) => {
            let library = state.library.read_snapshot();
            let playlists = state.playlists.read_snapshot()?;
            let (tracks, start) = resolve_resources(
                resources,
                start_index,
                library,
                playlists,
                Arc::clone(&state.spotify_catalog),
                client.as_deref(),
            )
            .await?;
            (tracks.into(), start)
        }
    };
    let outcome = state
        .playback
        .play_for_intent(
            client,
            snapshot,
            start_index.map(|_| resolved_index),
            intent,
        )
        .await?;
    state
        .playback
        .publish_outcome(&outcome, &state.spotify_session, |effect| {
            execute_effect(app, effect)
        })
        .await;
    Ok(outcome)
}

async fn resolve_resources<T: Transport>(
    resources: Vec<PlaybackResource>,
    start_index: Option<usize>,
    library: Arc<Library>,
    playlists: Arc<crate::playlists::PlaylistCache>,
    catalog: Arc<Mutex<SpotifyCatalog>>,
    client: Option<&SpotifyClient<T>>,
) -> Result<(Vec<crate::playback::SnapshotTrack>, usize), String> {
    let prepared = tauri::async_runtime::spawn_blocking(move || {
        playback_resources::resolve_cached(
            &resources,
            start_index.unwrap_or(0),
            &library,
            &playlists,
            &catalog,
        )
    })
    .await
    .map_err(|error| error.to_string())??;
    finish_resources(prepared, start_index, client).await
}

async fn finish_resources<T: Transport>(
    prepared: playback_resources::PreparedRows,
    start_index: Option<usize>,
    client: Option<&SpotifyClient<T>>,
) -> Result<(Vec<crate::playback::SnapshotTrack>, usize), String> {
    let playback_resources::PreparedRows {
        tracks: mut resolved,
        enabled,
        missing,
    } = prepared;
    for (i, resource) in missing {
        let id = crate::provider::spotify_id(&resource.uri, "track")
            .map_err(|_| "Spotify episode metadata is unavailable.".to_string())?;
        let fetched = client
            .ok_or_else(|| "Connect to Spotify to play this track.".to_string())?
            .track(id)
            .await
            .map_err(|error| error.to_string())?;
        if fetched.uri != resource.uri {
            return Err("Spotify returned a different playback resource.".into());
        }
        resolved[i] = Some(playback_resources::from_spotify(&resource, &fetched));
    }
    let tracks = resolved
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| "Playback resource metadata is unavailable.".to_string())?;
    let (snapshot, start_index) = playback_resources::finish(tracks, start_index, &enabled)?;
    Ok((snapshot, start_index))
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
    let state = app.state::<AppState>();
    let client = provider_from(&state).ok();
    let outcome = if direction < 0 {
        state.playback.prev(client).await?
    } else {
        state.playback.next(client).await?
    };
    state
        .playback
        .publish_outcome(&outcome, &state.spotify_session, |effect| {
            execute_effect(app, effect)
        })
        .await;
    Ok(())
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use retune_core::model::{NewTrack, SourceId};
    use retune_spotify::client::{fake_client, Response};

    use super::*;
    use crate::playlists::{CachedPlaylist, CachedTrack, PlaylistCache, TRACK_METADATA_VERSION};

    fn resource(id: u64, uri: &str) -> PlaybackResource {
        PlaybackResource {
            id,
            uri: uri.into(),
        }
    }

    fn playlist_track(uri: &str, name: &str) -> PlaylistCache {
        PlaylistCache {
            playlists: vec![CachedPlaylist {
                id: "playlist".into(),
                name: "Playlist".into(),
                snapshot_id: "snapshot".into(),
                owned: true,
                owner: None,
                track_count: 1,
                tracks: vec![uri.into()].into(),
                shadow: None,
                track_metadata_version: TRACK_METADATA_VERSION,
                spotify_tracks: vec![CachedTrack {
                    uri: uri.into(),
                    name: name.into(),
                    art: "Artist".into(),
                    alb: "Album".into(),
                    duration: 42_000,
                    disc_no: None,
                    track_no: None,
                    release_date: None,
                }]
                .into(),
            }],
        }
    }

    #[tokio::test]
    async fn catalog_fills_only_playlist_misses_and_preserves_duplicate_entries() {
        let mut catalog = SpotifyCatalog::default();
        for uri in ["spotify:track:a", "spotify:track:b"] {
            catalog.observe_track(&retune_spotify::client::Track {
                uri: uri.into(),
                name: "Catalog".into(),
                duration_ms: Some(10000),
                track_number: Some(1),
                disc_number: Some(1),
                album: None,
                artists: vec![],
            });
        }
        let client = fake_client(Vec::<Response>::new(), "");
        let (tracks, _) = resolve_resources(
            vec![
                resource(1, "spotify:track:b"),
                resource(2, "spotify:track:a"),
                resource(3, "spotify:track:b"),
            ],
            Some(0),
            Library::new().into(),
            playlist_track("spotify:track:a", "Playlist").into(),
            Arc::new(Mutex::new(catalog)),
            Some(&client),
        )
        .await
        .unwrap();
        assert_eq!(
            tracks
                .iter()
                .map(|t| (t.id, t.name.as_str()))
                .collect::<Vec<_>>(),
            [(1, "Catalog"), (2, "Playlist"), (3, "Catalog")]
        );
        assert!(client.transport().requests().is_empty());
    }

    #[tokio::test]
    async fn resolver_hydrates_episode_and_track_from_playlist_metadata() {
        let client = fake_client(Vec::<Response>::new(), "");
        for (uri, name) in [
            ("spotify:episode:episode1", "Episode"),
            ("spotify:track:track1", "Playlist Track"),
        ] {
            let (tracks, index) = resolve_resources(
                vec![resource(7, uri)],
                Some(0),
                Library::new().into(),
                playlist_track(uri, name).into(),
                Default::default(),
                Some(&client),
            )
            .await
            .unwrap();
            assert_eq!((tracks[0].id, tracks[0].name.as_str(), index), (7, name, 0));
        }
        assert!(client.transport().requests().is_empty());
    }

    #[tokio::test]
    async fn resolver_hydrates_an_uncached_spotify_track_from_the_provider() {
        let client = fake_client(
            [Response::json(
                200,
                serde_json::json!({
                    "uri": "spotify:track:track2",
                    "name": "Remote Track",
                    "duration_ms": 42000,
                    "artists": [{"id": "artist1", "name": "Artist"}],
                    "album": {"id": "album1", "uri": "spotify:album:album1", "name": "Album"}
                }),
            )],
            "",
        );
        let (tracks, _) = resolve_resources(
            vec![resource(8, "spotify:track:track2")],
            Some(0),
            Library::new().into(),
            PlaylistCache::default().into(),
            Default::default(),
            Some(&client),
        )
        .await
        .unwrap();
        assert_eq!((tracks[0].id, tracks[0].name.as_str()), (8, "Remote Track"));
        assert_eq!(client.transport().requests().len(), 1);
    }

    #[tokio::test]
    async fn resolver_preserves_a_mixed_local_and_spotify_queue() {
        let mut library = Library::new();
        library.add(NewTrack {
            uri: "file:///music/local.flac".into(),
            source: SourceId::Music,
            name: "Local".into(),
            duration: Duration::from_secs(10),
            ..NewTrack::default()
        });
        let client = fake_client(Vec::<Response>::new(), "");
        let resources = [
            resource(999, "file:///music/local.flac"),
            resource(9, "spotify:track:track3"),
        ];
        let (tracks, index) = resolve_resources(
            resources.to_vec(),
            Some(1),
            library.into(),
            playlist_track("spotify:track:track3", "Spotify").into(),
            Default::default(),
            Some(&client),
        )
        .await
        .unwrap();
        assert_eq!(
            tracks.iter().map(|track| track.id).collect::<Vec<_>>(),
            vec![999, 9]
        );
        assert_eq!(index, 1);
        assert!(client.transport().requests().is_empty());
    }
}
