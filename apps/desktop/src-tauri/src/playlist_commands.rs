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

use retune_app::playlist_view::{playlist_track_views, PlaylistListView, PlaylistTracksReply};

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
    state
        .playlists
        .list(&state.spotify_session, uris.as_deref().unwrap_or_default())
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
    state
        .playlists
        .authorized_playlist(&state.spotify_session, id)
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

#[tauri::command]
pub(super) async fn discover_shadow_playlists(
    app: tauri::AppHandle,
) -> Result<Vec<crate::shadow_playlists::Candidate>, String> {
    let state = app.state::<AppState>();
    lifecycle(&app, &state)
        .discover::<crate::shadow_playlists::Reader>()
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn shadow_playlist(
    app: tauri::AppHandle,
    id: String,
    account: Option<String>,
    progress: tauri::ipc::Channel<crate::shadow_playlists::Progress>,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    lifecycle(&app, &state)
        .shadow::<crate::shadow_playlists::Reader>(id, account, move |update| {
            let _ = progress.send(update);
        })
        .await
}

#[tauri::command]
pub(super) async fn stop_shadowing_playlist(
    app: tauri::AppHandle,
    id: String,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    lifecycle(&app, &state).stop_shadowing(id).await
}

#[tauri::command]
pub(super) async fn refresh_shadow_playlists(
    app: tauri::AppHandle,
    id: Option<String>,
    force: bool,
    progress: tauri::ipc::Channel<crate::shadow_playlists::Progress>,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    lifecycle(&app, &state)
        .refresh::<crate::shadow_playlists::Reader>(id, force, crate::unix_now, move |update| {
            let _ = progress.send(update);
        })
        .await
}
