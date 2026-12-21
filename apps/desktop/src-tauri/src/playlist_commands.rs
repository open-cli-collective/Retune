use retune_app::playlist_lifecycle::{Edit, PlaylistLifecycle};
use retune_app::playlists::{PlaylistSnapshot, RowPlan};
fn lifecycle<'a>(
    app: &'a tauri::AppHandle,
    state: &'a AppState,
) -> PlaylistLifecycle<
    'a,
    crate::store::FsPlaylistStore,
    crate::restore_latch::RestoreMutationState,
    impl Fn() -> Result<(), String> + Copy + 'a,
> {
    PlaylistLifecycle {
        state: &state.playlists,
        session: &state.spotify_session,
        changed: move || crate::emit_main(app, "playlists-changed", ()).map_err(|e| e.to_string()),
    }
}

use retune_app::playlist_view::{
    playlist_list_views, playlist_track_views, PlaylistListView, PlaylistTracksReply,
};

use tauri::Manager;

use crate::{
    library_commands::BrowseRevision,
    notify_error, playlists, provider, provider_from,
    spotify_commands::{
        spotify_item_link, spotify_track_destination, SpotifyDestination, SpotifyNavigation,
        SpotifyOpenTarget,
    },
    track_id, AppState, SpotifyProvider,
};

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn playlists_list(
    state: tauri::State<'_, AppState>,
    uris: Option<Vec<String>>,
) -> Result<Vec<PlaylistListView>, String> {
    let uris = uris.unwrap_or_default();
    playlists::validate_playlist_uris(&uris)?;
    let cache = state.playlists.read_snapshot()?;
    let account = shadow_credentials(&state).await.ok().map(|c| c.username);
    let mut views = playlist_list_views(&cache, &uris);
    views.retain(|p| {
        p.shadow
            .as_ref()
            .is_none_or(|s| Some(&s.account) == account.as_ref())
    });
    Ok(views)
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
    let id = track_id(&uri).ok_or("This track is not from Spotify.")?;
    let track = provider_from(&state)?
        .track(id)
        .await
        .map_err(|error| error.to_string())?;
    spotify_track_destination(&track, destination)
}

#[tauri::command]
pub(super) async fn reorder_playlists(
    app: tauri::AppHandle,
    ids: Vec<String>,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    lifecycle(&app, &state).reorder_sidebar(&ids).await
}

#[tauri::command]
pub(super) async fn playlist_unfollow(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let state = app.state::<AppState>();
    lifecycle(&app, &state)
        .edit(provider_from(&state)?.as_ref(), Edit::Unfollow(&id))
        .await
        .map(|_| ())
}

pub(super) async fn authorized_playlist(
    state: &AppState,
    id: &str,
) -> Result<PlaylistSnapshot, String> {
    playlists::validate_playlist_id(id)?;
    let snapshot = state.playlists.versioned_snapshot()?;
    let playlist = snapshot
        .cache()
        .playlists
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(|| format!("Unknown playlist {id}"))?;
    if let Some(shadow) = &playlist.shadow {
        if shadow_credentials(state).await?.username != shadow.account {
            return Err("This shadow belongs to another Spotify account.".into());
        }
    }
    Ok(snapshot)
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
    let state = app.state::<AppState>();
    let snapshot = authorized_playlist(&state, &id).await?;
    let generation = snapshot.generation();
    // Only validate session-local rows after checking authority and ownership.
    let view = state.library.browse_snapshot(None);
    let (revision, plan) = app.state::<BrowseRevision>().application.plan_playlist(
        &id,
        &snapshot,
        &view,
        known.as_deref(),
        catalog,
    );
    let queue = crate::playback_resources::PlaylistQueue {
        positions: None,
        id: id.clone(),
        generation,
        metadata: view.metadata,
    };
    fn encode(reply: PlaylistTracksReply<'_>) -> Result<tauri::ipc::Response, String> {
        serde_json::to_string(&reply)
            .map(tauri::ipc::Response::new)
            .map_err(|error| error.to_string())
    }
    match plan {
        RowPlan::Reuse => encode(PlaylistTracksReply {
            revision,
            queue,
            rows: None,
        }),
        RowPlan::Project(source) => tauri::async_runtime::spawn_blocking(move || {
            let rows = playlist_track_views(snapshot.cache(), &view, &id, source, |rows| {
                if let Some(channel) = preview {
                    if let Ok(json) = serde_json::to_string(rows) {
                        let _ = channel.send(tauri::ipc::Response::new(json));
                    }
                }
            })?;
            encode(PlaylistTracksReply {
                revision,
                queue,
                rows: Some(rows),
            })
        })
        .await
        .map_err(|error| error.to_string())?,
    }
}

pub(super) async fn sync_playlists(
    app: &tauri::AppHandle,
    client: &SpotifyProvider,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    lifecycle(app, &state)
        .sync(client, |e| notify_error(app, e))
        .await
}

async fn save_playlists(
    app: &tauri::AppHandle,
    operation: crate::playlist_state::PlaylistOperation,
    cache: playlists::PlaylistCache,
    _invalidate_on_failure: bool,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    let _operation = state.playlists.commit(operation, cache).await?;
    crate::emit_main(app, "playlists-changed", ()).map_err(|error| error.to_string())
}

#[tauri::command]
pub(super) async fn playlist_create(
    app: tauri::AppHandle,
    name: String,
) -> Result<PlaylistListView, String> {
    let state = app.state::<AppState>();
    lifecycle(&app, &state)
        .edit(provider_from(&state)?.as_ref(), Edit::Create(&name))
        .await?
        .ok_or_else(|| "Playlist was not created.".into())
}

#[tauri::command]
pub(super) async fn playlist_add(
    app: tauri::AppHandle,
    id: String,
    uris: Vec<String>,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    lifecycle(&app, &state)
        .edit(
            provider_from(&state)?.as_ref(),
            Edit::Add {
                id: &id,
                uris,
                library: &state.library.read_snapshot(),
            },
        )
        .await
        .map(|_| ())
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn playlist_add_album(
    app: tauri::AppHandle,
    id: String,
    album_uri: String,
    album_label: Option<String>,
) -> Result<(), String> {
    playlists::validate_playlist_id(&id)?;
    playlists::validate_playlist_uris(std::slice::from_ref(&album_uri))?;
    playlists::reject_local_uris(std::slice::from_ref(&album_uri), |_| album_label.clone())?;
    let provider = provider_from(&app.state::<AppState>())?;
    let tracks = provider::album_tracks(provider.as_ref(), &album_uri).await?;
    let uris = tracks.into_iter().map(|track| track.uri).collect();
    let state = app.state::<AppState>();
    lifecycle(&app, &state)
        .edit(
            provider.as_ref(),
            Edit::Add {
                id: &id,
                uris,
                library: &state.library.read_snapshot(),
            },
        )
        .await
        .map(|_| ())
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn playlist_reorder(
    app: tauri::AppHandle,
    id: String,
    range_start: u32,
    insert_before: u32,
    range_length: u32,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    lifecycle(&app, &state)
        .edit(
            provider_from(&state)?.as_ref(),
            Edit::Reorder {
                id: &id,
                range_start,
                insert_before,
                range_length,
            },
        )
        .await
        .map(|_| ())
}

#[tauri::command]
pub(super) async fn playlist_remove(
    app: tauri::AppHandle,
    id: String,
    indices: Vec<u32>,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    lifecycle(&app, &state)
        .edit(
            provider_from(&state)?.as_ref(),
            Edit::Remove {
                id: &id,
                indices: &indices,
            },
        )
        .await
        .map(|_| ())
}

async fn shadow_credentials(
    state: &AppState,
) -> Result<retune_spotify::tokens::PlaybackCredentials, String> {
    provider_from(state)?.load_tokens().await.map_err(|e| e.to_string())?
        .and_then(|t| t.playback_credentials)
        .ok_or_else(|| "Connect to Spotify and authorize built-in playback in File → Account to shadow playlists.".into())
}

#[tauri::command]
pub(super) async fn discover_shadow_playlists(
    app: tauri::AppHandle,
) -> Result<Vec<crate::shadow_playlists::Candidate>, String> {
    let state = app.state::<AppState>();
    let revision = state.spotify_session.revision();
    let credentials = shadow_credentials(&state).await?;
    let reader = crate::shadow_playlists::Reader::connect(&credentials).await?;
    let candidates = tokio::time::timeout(
        std::time::Duration::from_secs(90),
        reader.discover(&credentials.username),
    )
    .await
    .map_err(|_| "Playlist discovery timed out. Try again.".to_string())??;
    let _commit = state.spotify_session.commit_revision(revision).await?;
    Ok(candidates)
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn shadow_playlist(
    app: tauri::AppHandle,
    id: String,
    account: Option<String>,
    progress: tauri::ipc::Channel<crate::shadow_playlists::Progress>,
) -> Result<(), String> {
    playlists::validate_playlist_id(&id)?;
    let state = app.state::<AppState>();
    let revision = state.spotify_session.revision();
    let (operation, mut cache) = state.playlists.begin_mutation().await?;
    let credentials = shadow_credentials(&state).await?;
    if account.as_ref().is_some_and(|a| a != &credentials.username) {
        return Err("Spotify account changed. Discover playlists again.".into());
    }
    let previous = cache.playlists.iter().find(|p| p.id == id);
    if previous.is_some_and(|p| p.owned) {
        return Err("Your own playlists already sync with Retune.".into());
    }
    let reader = crate::shadow_playlists::Reader::connect(&credentials).await?;
    let fetched = tokio::time::timeout(
        std::time::Duration::from_secs(180),
        reader.fetch(&id, &credentials.username, previous, |update| {
            let _ = progress.send(update);
        }),
    )
    .await
    .map_err(|_| "Shadowing timed out. Existing tracks are unchanged.".to_string())??;
    if let Some(previous) = cache.playlists.iter_mut().find(|p| p.id == id) {
        *previous = fetched;
    } else {
        cache.playlists.push(fetched);
    }
    let _commit = state.spotify_session.commit_revision(revision).await?;
    save_playlists(&app, operation, cache, false).await
}

#[tauri::command]
pub(super) async fn stop_shadowing_playlist(
    app: tauri::AppHandle,
    id: String,
) -> Result<(), String> {
    playlists::validate_playlist_id(&id)?;
    let state = app.state::<AppState>();
    let (operation, mut cache) = state.playlists.begin_mutation().await?;
    cache.playlists.retain(|p| p.id != id || p.shadow.is_none());
    save_playlists(&app, operation, cache, false).await
}

#[tauri::command]
pub(super) async fn refresh_shadow_playlists(
    app: tauri::AppHandle,
    id: Option<String>,
    force: bool,
    progress: tauri::ipc::Channel<crate::shadow_playlists::Progress>,
) -> Result<(), String> {
    if let Some(id) = &id {
        playlists::validate_playlist_id(id)?;
    }
    let state = app.state::<AppState>();
    let revision = state.spotify_session.revision();
    let (operation, mut cache) = state.playlists.begin_mutation().await?;
    let credentials = shadow_credentials(&state).await?;
    let now = crate::unix_now();
    let indices = cache
        .playlists
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            id.as_ref().is_none_or(|id| id == &p.id)
                && p.shadow
                    .as_ref()
                    .is_some_and(|s| s.account == credentials.username && (force || s.due(now)))
        })
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    if indices.is_empty() {
        return Ok(());
    }
    let reader = crate::shadow_playlists::Reader::connect(&credentials).await;
    let mut failure = None;
    for index in indices {
        let previous = &cache.playlists[index];
        let fetched = match &reader {
            Ok(reader) => tokio::time::timeout(
                std::time::Duration::from_secs(180),
                reader.fetch(
                    &previous.id,
                    &credentials.username,
                    Some(previous),
                    |update| {
                        let _ = progress.send(update);
                    },
                ),
            )
            .await
            .map_err(|_| "Playlist refresh timed out.".to_string())
            .and_then(|r| r),
            Err(error) => Err(error.clone()),
        };
        if let Err(error) = crate::shadow_playlists::apply_refresh(
            &mut cache.playlists[index],
            fetched,
            crate::unix_now(),
        ) {
            failure = Some(error);
        }
    }
    let _commit = state.spotify_session.commit_revision(revision).await?;
    save_playlists(&app, operation, cache, false).await?;
    failure.map_or(Ok(()), Err)
}
