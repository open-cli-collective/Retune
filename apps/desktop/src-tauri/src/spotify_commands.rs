use crate::{
    emit_main,
    provider::{self, ArtistAlbumsPage, SearchResults},
    provider_from, resolve_track_artwork,
    spotify_membership::SpotifyActionFailure,
    unix_now, AppState,
};
#[cfg(test)]
pub(super) use browse::mark_album_membership;
use retune_app::services::{AppEvent, ConnectionState, SpotifySyncStatus};
#[cfg(test)]
use {
    crate::store::SpotifyLibraryState,
    retune_core::model::Library,
    std::{path::PathBuf, sync::Arc},
};
#[cfg(test)]
pub(super) fn mark_track_membership(
    library: &Library,
    state: &SpotifyLibraryState,
    tracks: &mut [browse::SearchTrack],
) {
    browse::mark_track_membership(
        &retune_app::library::LibrarySession::new(library.clone()).browse_snapshot(None),
        state,
        tracks,
    )
}
use retune_app::spotify_actions as actions;
use retune_app::spotify_browse::{self as browse, AlbumPageView, ArtistPageView};
#[cfg(test)]
use retune_app::{library_view::rating_view, spotify_browse::required_artist_follow_state};
use retune_spotify::client::Track as SpotifyTrack;
#[cfg(test)]
use retune_spotify::client::{SpotifyClient, Transport};
use serde::{Deserialize, Serialize};
use tauri::Manager;

#[cfg(test)]
use retune_app::spotify_session::SpotifySession;

pub(super) fn emit_spotify_sync_status(app: &tauri::AppHandle) -> Result<(), String> {
    app.state::<AppState>().emit(AppEvent::SyncStatusChanged)
}

#[tauri::command]
pub(super) async fn spotify_sync_status(
    state: tauri::State<'_, AppState>,
) -> Result<SpotifySyncStatus, String> {
    state.services.sync_status().await
}

#[cfg(test)]
pub(super) use retune_app::spotify_sync::record_sync_schedule;

#[cfg(test)]
pub(super) use retune_app::spotify_sync::SyncProgressState;
#[cfg(test)]
fn prepare_sync_library(
    library: &Library,
    first: bool,
    tracks: Vec<retune_core::model::NewTrack>,
    membership: Option<SpotifyLibraryState>,
) -> Result<(Library, Option<SpotifyLibraryState>), String> {
    retune_app::spotify_sync::prepare_sync_library(library, first, tracks, membership, unix_now)
}

#[cfg(test)]
use retune_app::spotify_sync::SyncCommitReceipt;
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
async fn commit_sync_state(
    membership: crate::spotify_membership::SpotifyMembershipGuard,
    library: crate::store::LibraryState,
    settings: crate::store::SettingsState,
    restore_mutations: Arc<crate::restore_latch::RestoreMutationState>,
    app_data_dir: PathBuf,
    library_transaction: retune_app::persistence::LibraryTransactionGuard,
    next_membership: SpotifyLibraryState,
    next_library: Library,
    partial: bool,
    committed_at: u64,
    cooldown_deadline: Option<u64>,
    session_commit: tokio::sync::OwnedRwLockReadGuard<()>,
    #[cfg(test)] commit_hook: Option<(usize, Arc<crate::store::SaveHook>)>,
) -> Result<SyncCommitReceipt, String> {
    retune_app::spotify_sync::commit_sync_state(
        membership,
        library,
        settings,
        restore_mutations,
        {
            let mut files = retune_app::spotify_sync_commit::SyncFiles::new(
                &app_data_dir,
                crate::store::FsSpotifyLibraryStore::new(&app_data_dir),
            );
            files.hook = commit_hook;
            files
        },
        library_transaction,
        next_membership,
        next_library,
        partial,
        committed_at,
        cooldown_deadline,
        session_commit,
    )
    .await
}

#[cfg(test)]
pub(super) use retune_app::spotify_sync::{
    rebase_sync_membership, reconcile_spotify_account, remember_playback_profile_id,
};
#[cfg(test)]
pub(super) fn record_full_sync(
    settings: &mut crate::store::Settings,
    partial: bool,
    now: u64,
) -> bool {
    record_sync_schedule(settings, partial, now, None)
}

#[cfg(test)]
pub(super) async fn artist_albums_outcome<T: Transport>(
    provider: &SpotifyClient<T>,
    cooldown_store: &crate::store::FsCooldownStore,
    artist_id: &str,
    offset: u32,
    now: u64,
    display_now: chrono::DateTime<chrono::Local>,
) -> Result<ArtistAlbumsPage, String> {
    browse::artist_releases(
        provider,
        cooldown_store,
        artist_id,
        offset,
        now,
        |deadline| provider::format_resume_time(deadline, display_now),
    )
    .await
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

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum SpotifyDestination {
    Album,
    Artist,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(super) enum SpotifyNavigation {
    Album { uri: String, highlight: String },
    Artist { id: String },
}

pub(super) fn spotify_track_destination(
    track: &SpotifyTrack,
    destination: SpotifyDestination,
) -> Result<SpotifyNavigation, String> {
    match destination {
        SpotifyDestination::Album => track
            .album
            .as_ref()
            .map(|album| SpotifyNavigation::Album {
                uri: album.uri.clone(),
                highlight: track.uri.clone(),
            })
            .ok_or_else(|| "Spotify album is unavailable.".into()),
        SpotifyDestination::Artist => track
            .artists
            .first()
            .map(|artist| SpotifyNavigation::Artist {
                id: artist.id.clone(),
            })
            .ok_or_else(|| "Spotify artist is unavailable.".into()),
    }
}

#[cfg(test)]
pub(super) fn album_page_view(
    library: &Library,
    membership: &SpotifyLibraryState,
    album: retune_spotify::client::Album,
) -> AlbumPageView {
    browse::album_page_view(
        &retune_app::library::LibrarySession::new(library.clone()).browse_snapshot(None),
        membership,
        album,
    )
}
#[cfg(test)]
use retune_app::spotify_actions::album_library_uris;

#[tauri::command]
pub(super) async fn connection_state(
    state: tauri::State<'_, AppState>,
) -> Result<ConnectionState, String> {
    state.services.connection().await
}

#[tauri::command]
pub(super) async fn connect_spotify(app: tauri::AppHandle) -> Result<(), String> {
    app.state::<AppState>().services.connect_spotify().await
}

#[tauri::command]
pub(super) async fn authorize_spotify_playback(app: tauri::AppHandle) -> Result<(), String> {
    app.state::<AppState>()
        .services
        .authorize_spotify_playback()
        .await
}

#[tauri::command]
pub(super) async fn disconnect_spotify(app: tauri::AppHandle) -> Result<(), String> {
    app.state::<AppState>().services.disconnect_spotify().await
}

fn local_cover_response(art: Option<retune_audio::Artwork>) -> tauri::ipc::Response {
    match art {
        Some(image) => tauri::ipc::Response::new(image.bytes),
        None => tauri::ipc::Response::new("null".to_owned()),
    }
}

#[cfg(test)]
#[test]
fn local_covers_use_raw_ipc_and_absence_is_json_null() {
    use tauri::ipc::{InvokeResponseBody, IpcResponse};
    let bytes = vec![0xff, 0xd8, 0xff, 0];
    let art = retune_audio::Artwork {
        bytes: bytes.clone(),
        mime: None,
    };
    assert!(
        matches!(local_cover_response(Some(art)).body().unwrap(),InvokeResponseBody::Raw(raw) if raw==bytes)
    );
    assert!(
        matches!(local_cover_response(None).body().unwrap(),InvokeResponseBody::Json(json) if json=="null")
    );
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn track_artwork(
    state: tauri::State<'_, AppState>,
    uri: String,
    min_width: Option<u32>,
) -> Result<tauri::ipc::Response, String> {
    let local_path = crate::authorized_local_artwork_path(
        &state.library.lock().expect("library mutex poisoned"),
        &uri,
    )?;
    if let Some(path) = local_path {
        let cache = state.local_artwork_cache.clone();
        return tauri::async_runtime::spawn_blocking(move || {
            cache
                .read(&uri, &path, min_width.unwrap_or(64))
                .map(local_cover_response)
        })
        .await
        .map_err(|error| error.to_string())?;
    }
    let provider = provider_from(&state).ok();
    let url = resolve_track_artwork(
        provider.as_deref(),
        &state.local_artwork_cache,
        Ok(None),
        &uri,
        min_width.unwrap_or(64).clamp(1, 2048),
    )
    .await?;
    serde_json::to_string(&url)
        .map(tauri::ipc::Response::new)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(super) async fn sync_from_spotify(app: tauri::AppHandle) -> Result<(), String> {
    app.state::<AppState>().services.sync_spotify().await
}

#[tauri::command]
pub(super) async fn spotify_search(
    app: tauri::AppHandle,
    query: String,
    offset: u32,
) -> Result<SearchResults, String> {
    let state = app.state::<AppState>();
    browse::search_page(
        &state.spotify_session,
        &query,
        offset,
        |source| {
            let store = state.cooldown_store.clone();
            let app = app.clone();
            async move {
                tokio::task::spawn_blocking(move || {
                    store
                        .clear_quota_after_search(source, unix_now())
                        .map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| e.to_string())??;
                let _ = emit_spotify_sync_status(&app);
                Ok(())
            }
        },
        || {
            (
                state.library.browse_snapshot(None),
                state.spotify_membership.published(),
            )
        },
    )
    .await
}

#[tauri::command]
pub(super) async fn spotify_album_page(
    state: tauri::State<'_, AppState>,
    uri: String,
) -> Result<AlbumPageView, String> {
    browse::album_page(&state.spotify_session, &uri, || {
        (
            state.library.browse_snapshot(None),
            state.spotify_membership.published(),
        )
    })
    .await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn spotify_artist_page(
    state: tauri::State<'_, AppState>,
    artist_id: String,
) -> Result<ArtistPageView, String> {
    browse::artist_page(&state.spotify_session, &artist_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn spotify_artist_following(
    state: tauri::State<'_, AppState>,
    artist_id: String,
) -> Result<bool, String> {
    browse::artist_following(&state.spotify_session, &artist_id, unix_now()).await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn spotify_follow_artist(
    state: tauri::State<'_, AppState>,
    artist_id: String,
    follow: bool,
) -> Result<(), String> {
    let (provider, _grant) = actions::mutation_client(&state.spotify_session).await?;
    browse::follow_artist(
        &state.spotify_session,
        provider.as_ref(),
        &artist_id,
        follow,
        unix_now(),
    )
    .await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn spotify_artist_albums(
    app: tauri::AppHandle,
    artist_id: String,
    offset: u32,
) -> Result<ArtistAlbumsPage, String> {
    let state = app.state::<AppState>();
    let display_now = chrono::Local::now();
    let page = browse::artist_albums(
        &state.spotify_session,
        &state.cooldown_store,
        &artist_id,
        offset,
        unix_now(),
        |deadline| provider::format_resume_time(deadline, display_now),
        || {
            (
                state.library.browse_snapshot(None),
                state.spotify_membership.published(),
            )
        },
    )
    .await;
    let _ = emit_spotify_sync_status(&app);
    page
}

#[tauri::command]
pub(super) async fn add_spotify_album(
    app: tauri::AppHandle,
    uri: String,
    name: String,
    artist: String,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    let (provider, mut membership, _grant) =
        actions::membership_edit(&state.spotify_session, &state.spotify_membership).await?;
    let library_owner = state.library.owner();
    actions::save_album_locked(
        provider.as_ref(),
        &mut membership,
        &library_owner,
        &state.cooldown_store,
        &uri,
        &name,
        &artist,
        unix_now(),
    )
    .await
    .map_err(SpotifyActionFailure::into_message)?;
    emit_main(&app, "library-changed", ()).map_err(|error| error.to_string())
}

#[tauri::command]
pub(super) async fn remove_spotify_album(app: tauri::AppHandle, uri: String) -> Result<(), String> {
    let state = app.state::<AppState>();
    let (provider, mut membership, _grant) =
        actions::membership_edit(&state.spotify_session, &state.spotify_membership).await?;
    actions::remove_album(
        provider.as_ref(),
        &mut membership,
        &state.library.owner(),
        &state.cooldown_store,
        uri,
        unix_now,
    )
    .await
    .map_err(SpotifyActionFailure::into_message)?;
    drop(membership);
    drop(_grant);
    emit_main(&app, "library-changed", ()).map_err(|error| error.to_string())
}

#[tauri::command]
pub(super) async fn add_spotify_track(app: tauri::AppHandle, uri: String) -> Result<(), String> {
    add_spotify_tracks(app, vec![uri]).await.map(|_| ())
}

#[tauri::command]
pub(super) async fn add_spotify_tracks(
    app: tauri::AppHandle,
    uris: Vec<String>,
) -> Result<Vec<u64>, String> {
    validate_spotify_track_uris(&uris)?;
    let state = app.state::<AppState>();
    let library_owner = state.library.owner();
    let cached_tracks = state.playlists.cached_library_tracks(&uris);
    let ids = actions::save_tracks(
        &state.spotify_session,
        &state.spotify_membership,
        &library_owner,
        &state.cooldown_store,
        uris,
        cached_tracks,
        unix_now(),
    )
    .await
    .map_err(SpotifyActionFailure::into_message)?;
    emit_main(&app, "library-changed", ()).map_err(|error| error.to_string())?;
    Ok(ids)
}

use retune_app::spotify_actions::validate_spotify_track_uris;

#[tauri::command]
pub(super) async fn remove_spotify_track(app: tauri::AppHandle, uri: String) -> Result<(), String> {
    let state = app.state::<AppState>();
    let (provider, mut membership, _grant) =
        actions::membership_edit(&state.spotify_session, &state.spotify_membership).await?;
    let excluded = actions::remove_track(
        provider.as_ref(),
        &mut membership,
        &state.library.owner(),
        &state.cooldown_store,
        uri,
        unix_now,
    )
    .await
    .map_err(SpotifyActionFailure::into_message)?;
    drop(membership);
    drop(_grant);
    if let Some(id) = excluded {
        state.playback.exclude_track(id).await;
    }
    emit_main(&app, "library-changed", ()).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, sync::Arc, time::Duration};

    use retune_core::model::{AlbumKey, EffectiveRating, Library, NewTrack, Rating, SourceId};
    use retune_spotify::{
        client::{Album, FakeTransport, Image, Page, SimplifiedArtist, SpotifyClient, Track},
        tokens::InMemoryTokenStore,
    };

    use super::{
        album_page_view, commit_sync_state, prepare_sync_library, rating_view,
        rebase_sync_membership, remember_playback_profile_id, required_artist_follow_state,
        validate_spotify_track_uris, SpotifySession,
    };
    use crate::{
        restore_latch::RestoreMutationState,
        spotify_membership::SpotifyMembership,
        store::LibraryState,
        store::{
            FsOverlayStore, FsSettingsStore, FsSpotifyLibraryStore, OverlayStore, SaveHook,
            SavedAlbumRecord, Settings, SettingsState, SpotifyLibraryState,
        },
    };

    #[tokio::test]
    #[ignore = "release sync contention audit with durable writes"]
    async fn audit_sync_contention() {
        use std::time::Instant;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let policy = Arc::new(RestoreMutationState::default());
        let mut initial = Library::new();
        let tracks = (0..10_000)
            .map(|i| {
                metadata_track(
                    &format!("spotify:track:{i:022}"),
                    "Genre",
                    "Artist",
                    "Album",
                )
            })
            .collect::<Vec<_>>();
        initial.add_all(tracks.clone());
        let id = initial.tracks()[0].id;
        let saved = SpotifyLibraryState {
            account_id: "account".into(),
            complete: true,
            saved_tracks: tracks.iter().map(|t| (t.uri.clone(), None)).collect(),
            ..Default::default()
        };
        for edits in [0, 10] {
            let mut current = saved.clone();
            for n in 0..edits {
                current
                    .saved_tracks
                    .remove(&format!("spotify:track:{n:022}"));
                current
                    .saved_tracks
                    .insert(format!("spotify:track:new{n}"), Some(20));
            }
            let mut timings = Vec::new();
            for _ in 0..21 {
                let incoming = saved.clone();
                let start = Instant::now();
                let result = rebase_sync_membership(&saved, &current, incoming);
                timings.push(start.elapsed());
                assert_eq!(result, current);
            }
            timings.sort();
            eprintln!("REBASE edits={edits} median={:?}", timings[10]);
        }
        let prefs = Settings {
            spotify_sync_completed: true,
            ..Default::default()
        };
        let overlay = FsOverlayStore::new(path);
        overlay.save(&initial).unwrap();
        FsSpotifyLibraryStore::new(path).save(&saved).unwrap();
        FsSettingsStore::new(path).save(&prefs).unwrap();
        let library = LibraryState::new_with_restore_state(initial, overlay, policy.clone());
        let membership = SpotifyMembership::new_with_restore_state(
            saved.clone(),
            FsSpotifyLibraryStore::new(path),
            policy.clone(),
        );
        let settings = SettingsState::new_with_restore_state(
            prefs,
            FsSettingsStore::new(path),
            policy.clone(),
        );
        let session = SpotifySession::default();
        let mut now = 100;
        for changed in [false, true] {
            let mut samples = [vec![], vec![], vec![], vec![]];
            for n in 0..9 {
                now += 1;
                let mut incoming = tracks.clone();
                if changed {
                    incoming[1].cat = format!("Genre {n}");
                }
                let next = saved.clone();
                let guard = membership.lock().await;
                let token = session.commit_revision(session.revision()).await.unwrap();
                let lock = library.begin_transaction().unwrap();
                let edit = library.clone();
                let enabled = !edit.read_snapshot().tracks()[0].enabled;
                let (tx, rx) = std::sync::mpsc::sync_channel(0);
                let worker = std::thread::spawn(move || {
                    tx.send(()).unwrap();
                    let start = Instant::now();
                    let snapshot = edit.read_snapshot();
                    let read = start.elapsed();
                    drop(snapshot);
                    edit.set_track_enabled(id, enabled).unwrap();
                    (read, start.elapsed())
                });
                rx.recv().unwrap();
                let start = Instant::now();
                let current = library.snapshot();
                let (candidate, next) = tokio::task::spawn_blocking(move || {
                    prepare_sync_library(&current, false, incoming, Some(next))
                })
                .await
                .unwrap()
                .unwrap();
                samples[0].push(start.elapsed());
                let receipt = commit_sync_state(
                    guard,
                    library.clone(),
                    settings.clone(),
                    policy.clone(),
                    path.into(),
                    lock,
                    next.unwrap(),
                    candidate,
                    false,
                    now,
                    None,
                    token,
                    None,
                )
                .await
                .unwrap();
                samples[1].push(start.elapsed());
                assert_eq!(receipt.library_changed, changed);
                let (read, elapsed) = worker.join().unwrap();
                samples[2].push(read);
                samples[3].push(elapsed);
                assert_eq!(library.read_snapshot().tracks()[0].enabled, enabled);
                assert_eq!(
                    FsOverlayStore::new(path).load().unwrap().unwrap(),
                    library.snapshot()
                );
            }
            eprintln!(
                "SYNC changed={changed} prep,total,read,edit {:?}",
                samples.map(|mut s| {
                    s.sort();
                    s[4]
                })
            );
        }
    }

    fn metadata_track(uri: &str, cat: &str, art: &str, alb: &str) -> NewTrack {
        NewTrack {
            uri: uri.into(),
            cat: cat.into(),
            art: art.into(),
            alb: alb.into(),
            name: uri.into(),
            duration: Duration::from_secs(1),
            ..NewTrack::default()
        }
    }

    #[test]
    #[ignore = "release Spotify projection timings"]
    fn audit_spotify_browse() {
        fn measure<T>(label: &str, mut f: impl FnMut() -> T) {
            use std::{hint::black_box, time::Instant};
            black_box(f());
            let mut samples = (0..15)
                .map(|_| {
                    let start = Instant::now();
                    black_box(f());
                    start.elapsed()
                })
                .collect::<Vec<_>>();
            samples.sort();
            eprintln!("BROWSE {label} {:?}", samples[7]);
        }
        let mut library = Library::new();
        library.add_all(
            (0..50000)
                .map(|i| metadata_track(&format!("spotify:track:{i}"), "Rock", "Artist", "Album")),
        );
        let membership = crate::spotify_membership::PublishedMembership::new(SpotifyLibraryState {
            account_id: "account".into(),
            complete: true,
            saved_tracks: library
                .tracks()
                .iter()
                .map(|t| (t.uri.clone(), None))
                .collect(),
            ..Default::default()
        });
        let mut album = spotify_album();
        let page = album.tracks.as_mut().unwrap();
        page.items = (0..12)
            .map(|i| Track {
                uri: format!("spotify:track:{}", 49988 + i),
                name: format!("Song {i}"),
                ..page.items[0].clone()
            })
            .collect();
        album.total_tracks = 12;
        page.total = 12;
        let mut tracks = page
            .items
            .iter()
            .take(10)
            .map(|t| crate::provider::SearchTrack {
                uri: t.uri.clone(),
                name: t.name.clone(),
                artist: "Artist".into(),
                alb: "Album".into(),
                duration_secs: 1,
                image_url: None,
                album_uri: None,
                in_library: false,
            })
            .collect::<Vec<_>>();
        let mut albums = (0..10)
            .map(|i| crate::provider::SearchAlbum {
                uri: format!("spotify:album:{i}"),
                name: format!("Album {i}"),
                artist: "Artist".into(),
                year: None,
                image_url: None,
                album_type: None,
                track_count: 12,
                in_library: false,
            })
            .collect::<Vec<_>>();
        let session = retune_app::library::LibrarySession::new(library.clone());
        let search = |state: &SpotifyLibraryState, albums: &mut [_], tracks: &mut [_]| {
            super::mark_album_membership(&library, state, albums);
            super::browse::mark_track_membership(&session.browse_snapshot(None), state, tracks);
            std::hint::black_box((albums, tracks));
        };
        measure("exact", || {
            search(membership.clone().state(), &mut albums, &mut tracks)
        });
        measure("fallback", || {
            search(&SpotifyLibraryState::default(), &mut albums, &mut tracks)
        });
        measure("album-cold", || {
            super::album_page_view(&library, membership.clone().state(), album.clone())
        });
        for hit in [true, false] {
            if !hit {
                for item in &mut album.tracks.as_mut().unwrap().items {
                    item.uri.push('x');
                }
            }
            measure(if hit { "album-hit" } else { "album-miss" }, || {
                retune_app::spotify_browse::album_page_view(
                    &session.browse_snapshot(None),
                    membership.clone().state(),
                    album.clone(),
                )
            });
        }
    }

    fn spotify_album() -> Album {
        Album {
            id: "album".into(),
            uri: "spotify:album:album".into(),
            name: "Album".into(),
            artists: vec![SimplifiedArtist {
                id: "artist".into(),
                name: "Artist".into(),
            }],
            images: vec![Image {
                url: "cover".into(),
                width: Some(300),
            }],
            release_date: Some("2024-02-03".into()),
            album_type: Some("compilation".into()),
            total_tracks: 2,
            tracks: Some(Page {
                items: vec![
                    Track {
                        uri: "spotify:track:one".into(),
                        name: "One".into(),
                        duration_ms: Some(1_500),
                        track_number: Some(1),
                        disc_number: Some(1),
                        artists: vec![],
                        album: None,
                    },
                    Track {
                        uri: "spotify:track:two".into(),
                        name: "Two".into(),
                        duration_ms: Some(2_500),
                        track_number: Some(2),
                        disc_number: Some(1),
                        artists: vec![],
                        album: None,
                    },
                ],
                next: None,
                skipped: 0,
                total: 2,
            }),
        }
    }

    #[test]
    fn album_page_uses_large_artwork_for_the_header_and_lightbox() {
        let mut album = spotify_album();
        album.images = [64, 640, 300]
            .map(|width| Image {
                url: format!("art-{width}"),
                width: Some(width),
            })
            .to_vec();
        let library = Library::new();
        let membership = SpotifyLibraryState::default();
        assert_eq!(
            album_page_view(&library, &membership, album.clone())
                .image_url
                .as_deref(),
            Some("art-640")
        );
        album.images.retain(|image| image.width != Some(640));
        assert_eq!(
            album_page_view(&library, &membership, album.clone())
                .image_url
                .as_deref(),
            Some("art-300")
        );
        album.images.clear();
        assert_eq!(
            album_page_view(&library, &membership, album).image_url,
            None
        );
    }

    #[test]
    fn hidden_merged_recordings_do_not_supply_stale_album_ids() {
        use retune_core::model::{MergePlayCount, TrackMergeOptions, TrackMergeTarget};
        let mut library = Library::new();
        let ids = ["spotify:track:one", "spotify:track:two"]
            .map(|uri| library.add(metadata_track(uri, "Rock", "Artist", "Album")));
        library
            .merge_tracks(
                &ids,
                TrackMergeTarget::Existing(ids[0]),
                TrackMergeOptions {
                    edit: Default::default(),
                    rating: Rating::new(5),
                    play_count: MergePlayCount::Sum,
                    merged_at: 1,
                },
            )
            .unwrap();
        library.remove_tracks(&ids[..1]).unwrap();
        let mut membership = SpotifyLibraryState {
            account_id: "account".into(),
            complete: true,
            ..Default::default()
        };
        membership.add_saved_track("spotify:track:two".into(), Some(1));
        let page = album_page_view(&library, &membership, spotify_album());
        assert!(!page.content_complete);
        assert!(page
            .tracks
            .iter()
            .all(|track| track.track_id.is_none() && track.rating.is_none()));
        assert!(!page.tracks[0].saved_individually);
        assert!(page.tracks[1].saved_individually);
        library.restore_track("spotify:track:two").unwrap();
        let page = album_page_view(&library, &membership, spotify_album());
        assert!(page
            .tracks
            .iter()
            .all(|track| track.track_id == Some(ids[0].0)));
    }

    #[test]
    fn album_page_resolves_library_ids_ratings_and_completeness() {
        let mut library = Library::new();
        let mut first = metadata_track("spotify:track:one", "Rock", "Artist", "Album");
        first.added_at = Some(42);
        let id = library.add(first);
        library.set_track_rating(id, Rating::new(4)).unwrap();
        library.set_album_rating(
            AlbumKey {
                source: SourceId::Music,
                art: "Artist".into(),
                alb: "Album".into(),
            },
            Rating::new(5),
        );

        let page = album_page_view(&library, &SpotifyLibraryState::default(), spotify_album());

        assert_eq!(page.album_type, "Compilation");
        assert_eq!(page.year.as_deref(), Some("2024"));
        assert_eq!(page.total_duration_secs, 4);
        assert!(!page.saved_album);
        assert!(!page.content_complete);
        assert_eq!(page.added_at, Some(42));
        assert_eq!(page.album_rating, None);
        assert_eq!(page.tracks[0].track_id, Some(id.0));
        assert_eq!(
            page.tracks[0].rating,
            Some(rating_view(EffectiveRating::Explicit(
                Rating::new(4).unwrap()
            )))
        );
        assert_eq!(page.tracks[1].track_id, None);

        library.add(metadata_track(
            "spotify:track:two",
            "Rock",
            "Artist",
            "Album",
        ));
        let page = album_page_view(&library, &SpotifyLibraryState::default(), spotify_album());
        assert!(page.saved_album);
        assert!(page.content_complete);
        assert_eq!(page.album_rating, Some(5));
    }

    #[test]
    fn album_page_resolves_alternate_track_uri_to_retained_overlay() {
        let mut library = Library::new();
        let mut retained = metadata_track("spotify:track:retained", "Rock", "Artist", "Album");
        retained.name = "One".into();
        retained.duration = Duration::from_millis(1_500);
        retained.track_no = Some(1);
        retained.disc_no = Some(1);
        retained.release_date = Some("2024-02-03".into());
        retained.kind = Some("Spotify".into());
        retained.added_at = Some(42);
        let mut hidden = retained.clone();
        hidden.uri = "spotify:track:one".into();
        let hidden = library.add(hidden);
        library.remove_tracks(&[hidden]).unwrap();
        let id = library.add(retained);
        library.set_track_rating(id, Rating::new(4)).unwrap();
        library.add(metadata_track(
            "spotify:track:two",
            "Rock",
            "Artist",
            "Album",
        ));
        library.set_album_rating(
            AlbumKey {
                source: SourceId::Music,
                art: "Artist".into(),
                alb: "Album".into(),
            },
            Rating::new(5),
        );

        let mut album = spotify_album();
        // Explicit removal wins over an identical active recording. A third
        // URI with no user decision may still use the active alternate.
        let original = album_page_view(&library, &SpotifyLibraryState::default(), album.clone());
        assert_eq!(original.tracks[0].track_id, None);
        album.tracks.as_mut().unwrap().items[0].uri = "spotify:track:alternate".into();
        let page = album_page_view(&library, &SpotifyLibraryState::default(), album);

        assert_eq!(page.tracks[0].track_id, Some(id.0));
        assert_eq!(
            page.tracks[0].rating,
            Some(rating_view(EffectiveRating::Explicit(
                Rating::new(4).unwrap()
            )))
        );
        assert!(page.content_complete);
        assert_eq!(page.album_rating, Some(5));
        assert_eq!(page.added_at, Some(42));
    }

    #[test]
    fn artist_follow_failure_remains_unavailable() {
        let error = required_artist_follow_state(
            "artist",
            Err(retune_spotify::Error::Transport("offline".into())),
        )
        .unwrap_err();

        assert!(error.contains("artist"));
        assert!(error.contains("offline"));
    }

    #[test]
    fn album_library_actions_use_only_the_album_uri() {
        assert_eq!(
            super::album_library_uris("spotify:album:album"),
            ["spotify:album:album"]
        );
    }

    #[tokio::test]
    async fn sync_retains_profile_id_for_playback_authorization() {
        let store = InMemoryTokenStore::new(Some(retune_spotify::tokens::Tokens {
            access: "access".into(),
            refresh: "refresh".into(),
            expires_at: 10,
            scopes: "scope".into(),
            playback_credentials: None,
        }));
        let client = SpotifyClient::new("client", FakeTransport::default(), store);

        remember_playback_profile_id(&client, "web-user")
            .await
            .unwrap();

        let cached = client
            .token_store()
            .load()
            .unwrap()
            .unwrap()
            .playback_credentials
            .unwrap();
        assert_eq!(cached.username, "web-user");
        assert!(cached.auth_data.is_empty());
    }

    #[test]
    fn bulk_track_input_accepts_any_number_of_valid_tracks() {
        let uri = format!("spotify:track:{}", "x".repeat(64));
        assert!(validate_spotify_track_uris(&vec![uri; 10_001]).is_ok());
        assert!(
            validate_spotify_track_uris(&[format!("spotify:track:{}", "x".repeat(65))]).is_err()
        );
    }

    #[test]
    fn album_dates_use_the_survivor_discovered_in_this_sync() {
        let mut song = metadata_track("spotify:track:first", "Genre", "Artist", "Album");
        song.added_at = Some(42);
        let mut second = song.clone();
        second.uri = "spotify:track:second".into();
        second.added_at = Some(48);
        let mut album = saved_album("spotify:album:release");
        album.track_uris.push(second.uri.clone());
        album.added_at = None;
        let state = SpotifyLibraryState {
            account_id: "test".into(),
            complete: true,
            saved_albums: BTreeMap::from([(album.uri.clone(), album.into())]),
            ..Default::default()
        };
        let (library, membership) = retune_app::spotify_sync::prepare_sync_library(
            &Library::new(),
            false,
            vec![song, second],
            Some(state),
            || 99,
        )
        .unwrap();
        assert_eq!(library.tracks().len(), 1);
        assert_eq!(
            membership.unwrap().saved_albums["spotify:album:release"].added_at,
            Some(42)
        );
    }

    #[test]
    fn sync_fills_missing_album_dates_through_aliases_and_keeps_known_dates() {
        let mut original = metadata_track("spotify:track:original", "Genre", "Artist", "Album");
        original.added_at = Some(42);
        let mut library = Library::new();
        library.add(original.clone());
        let mut alias = original;
        alias.uri = "spotify:track:alias".into();
        for date in [Some(1), None] {
            let mut album = saved_album("spotify:album:release");
            album.track_uris.push(alias.uri.clone());
            album.added_at = date;
            let state = SpotifyLibraryState {
                saved_albums: BTreeMap::from([(album.uri.clone(), album.into())]),
                ..Default::default()
            };
            let (_, result) =
                prepare_sync_library(&library, false, vec![alias.clone()], Some(state)).unwrap();
            assert_eq!(
                result.unwrap().saved_albums["spotify:album:release"].added_at,
                date.or(Some(42))
            );
        }
    }

    fn saved_album(uri: &str) -> SavedAlbumRecord {
        SavedAlbumRecord {
            uri: uri.into(),
            name: uri.into(),
            artists: vec![],
            release_date: None,
            album_type: None,
            added_at: Some(1),
            track_uris: vec![],
        }
    }

    #[test]
    fn delayed_sync_rebases_explicit_membership_adds_and_removes() {
        let baseline = retune_app::spotify_sync::normalize_sync_baseline(
            SpotifyLibraryState {
                account_id: "legacy-profile-id".into(),
                complete: true,
                saved_tracks: BTreeMap::from([
                    ("spotify:track:kept".into(), Some(1)),
                    ("spotify:track:removed".into(), Some(1)),
                ]),
                saved_albums: BTreeMap::from([
                    (
                        "spotify:album:kept".into(),
                        saved_album("spotify:album:kept").into(),
                    ),
                    (
                        "spotify:album:removed".into(),
                        saved_album("spotify:album:removed").into(),
                    ),
                ]),
            },
            "legacy-profile-id",
            "account",
        );
        assert_eq!(baseline.account_id, "account");
        let mut current = baseline.clone();
        current.saved_tracks.remove("spotify:track:removed");
        current
            .saved_tracks
            .insert("spotify:track:added".into(), Some(2));
        current.saved_albums.remove("spotify:album:removed");
        current.saved_albums.insert(
            "spotify:album:added".into(),
            saved_album("spotify:album:added").into(),
        );
        let mut incoming = baseline.clone();
        incoming
            .saved_tracks
            .insert("spotify:track:remote".into(), Some(3));
        incoming.saved_albums.insert(
            "spotify:album:remote".into(),
            saved_album("spotify:album:remote").into(),
        );

        let rebased = rebase_sync_membership(&baseline, &current, incoming);

        assert_eq!(
            rebased.saved_tracks.keys().cloned().collect::<Vec<_>>(),
            [
                "spotify:track:added",
                "spotify:track:kept",
                "spotify:track:remote"
            ]
        );
        assert_eq!(
            rebased.saved_albums.keys().cloned().collect::<Vec<_>>(),
            [
                "spotify:album:added",
                "spotify:album:kept",
                "spotify:album:remote"
            ]
        );
    }

    #[test]
    fn repeat_sync_requires_both_persisted_data_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        use retune_app::spotify_sync::SyncStore;
        let present = || {
            retune_app::spotify_sync_commit::SyncFiles::new(path, FsSpotifyLibraryStore::new(path))
                .files_present()
        };
        assert!(!present());
        FsOverlayStore::new(path).save(&Library::new()).unwrap();
        assert!(!present());
        FsSpotifyLibraryStore::new(path)
            .save(&SpotifyLibraryState::default())
            .unwrap();
        assert!(present());
        std::fs::remove_file(path.join("library.json")).unwrap();
        assert!(!present());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn repeat_sync_releases_edits_before_schedule_io_and_preserves_published_views() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let policy = Arc::new(RestoreMutationState::default());
        let catalog = FsOverlayStore::new(path);
        let mut initial = Library::new();
        initial.add(metadata_track(
            "spotify:track:one",
            "Genre",
            "Artist",
            "Album",
        ));
        catalog.save(&initial).unwrap();
        let library = LibraryState::new_with_restore_state(initial, catalog, policy.clone());
        let member_store = FsSpotifyLibraryStore::new(path);
        let saved = SpotifyLibraryState {
            account_id: "account".into(),
            complete: true,
            ..Default::default()
        };
        member_store.save(&saved).unwrap();
        let membership =
            SpotifyMembership::new_with_restore_state(saved, member_store, policy.clone());
        let prefs = Settings {
            spotify_sync_completed: true,
            ..Default::default()
        };
        let store = FsSettingsStore::new(path);
        store.save(&prefs).unwrap();
        let settings = SettingsState::new_with_restore_state(prefs, store.clone(), policy.clone());
        let session = SpotifySession::default();
        let published = library.read_snapshot();
        let before = membership.published();
        for fail in [true, false] {
            let hook = SaveHook::new(fail);
            store.arm_save(hook.clone());
            let task = tokio::spawn(commit_sync_state(
                membership.lock().await,
                library.clone(),
                settings.clone(),
                policy.clone(),
                path.into(),
                library.begin_transaction().unwrap(),
                membership.snapshot(),
                library.snapshot(),
                false,
                42,
                None,
                session.commit_revision(session.revision()).await.unwrap(),
                None,
            ));
            let reached = tokio::time::timeout(Duration::from_secs(5), async {
                while !hook.is_reached() {
                    tokio::task::yield_now().await;
                }
            })
            .await;
            reached.unwrap();
            hook.wait_until_reached();
            let available = library.begin_transaction().is_ok();
            hook.release();
            let result = task.await.unwrap();
            assert!(available);
            assert_eq!(result.is_err(), fail);
            assert_eq!(settings.snapshot().last_full_sync, (!fail).then_some(42));
            assert_eq!(store.load().unwrap(), Some(settings.snapshot()));
            assert!(Arc::ptr_eq(&published, &library.read_snapshot()));
            assert!(Arc::ptr_eq(&before, &membership.published()));
            assert!(!path.join("spotify-sync-journal.json").exists());
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn cancelled_sync_commit_finishes_atomically_and_reports_invalidation_decision() {
        let directory = tempfile::tempdir().unwrap();
        let restore_mutations = Arc::new(RestoreMutationState::default());
        let before_membership = SpotifyLibraryState::default();
        let after_membership = SpotifyLibraryState {
            account_id: "account".into(),
            complete: true,
            ..SpotifyLibraryState::default()
        };
        let before_library = Library::new();
        let mut after_library = Library::new();
        after_library.add(metadata_track(
            "spotify:track:new",
            "Artist",
            "Artist",
            "Album",
        ));
        let before_settings = Settings::default();
        FsSpotifyLibraryStore::new(directory.path())
            .save(&before_membership)
            .unwrap();
        FsOverlayStore::new(directory.path())
            .save(&before_library)
            .unwrap();
        FsSettingsStore::new(directory.path())
            .save(&before_settings)
            .unwrap();
        let membership = SpotifyMembership::new_with_restore_state(
            before_membership,
            FsSpotifyLibraryStore::new(directory.path()),
            Arc::clone(&restore_mutations),
        );
        let library = LibraryState::new_with_restore_state(
            before_library,
            FsOverlayStore::new(directory.path()),
            Arc::clone(&restore_mutations),
        );
        let settings = SettingsState::new_with_restore_state(
            before_settings,
            FsSettingsStore::new(directory.path()),
            Arc::clone(&restore_mutations),
        );
        let session = SpotifySession::default();
        let hook = SaveHook::new(false);
        let task = tokio::spawn(commit_sync_state(
            membership.lock().await,
            library.clone(),
            settings.clone(),
            Arc::clone(&restore_mutations),
            directory.path().to_owned(),
            library.begin_transaction().unwrap(),
            after_membership.clone(),
            after_library.clone(),
            false,
            42,
            None,
            session.commit_revision(session.revision()).await.unwrap(),
            Some((1, Arc::clone(&hook))),
        ));
        while !hook.is_reached() {
            tokio::task::yield_now().await;
        }
        hook.wait_until_reached();
        task.abort();
        hook.release();

        tokio::time::timeout(Duration::from_secs(2), async {
            while library.snapshot() != after_library {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(membership.snapshot(), after_membership);
        assert!(settings.snapshot().spotify_sync_completed);
        assert_eq!(
            FsOverlayStore::new(directory.path()).load().unwrap(),
            Some(after_library.clone())
        );
        assert!(!directory.path().join("spotify-sync-journal.json").exists());

        let mut changed_again = after_library;
        changed_again.add(metadata_track(
            "spotify:track:second",
            "Artist",
            "Artist",
            "Album",
        ));
        let receipt = commit_sync_state(
            membership.lock().await,
            library.clone(),
            settings.clone(),
            restore_mutations,
            directory.path().to_owned(),
            library.begin_transaction().unwrap(),
            after_membership,
            changed_again,
            false,
            43,
            None,
            session.commit_revision(session.revision()).await.unwrap(),
            None,
        )
        .await
        .unwrap();
        assert!(
            receipt.library_changed,
            "committed library change must invalidate"
        );
    }
}
