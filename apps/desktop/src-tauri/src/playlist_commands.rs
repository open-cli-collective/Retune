use std::{
    collections::HashMap,
    sync::atomic::{AtomicBool, Ordering},
};

use retune_core::model::{Library, SourceId};
use retune_spotify::tokens::Tokens;
use serde::Serialize;
use tauri::Manager;

use crate::{
    library_commands::{rating_view, BrowseRevision, RatingView},
    notify_error, playlists, provider, provider_from,
    spotify_commands::{
        spotify_item_link, spotify_track_destination, SpotifyDestination, SpotifyNavigation,
        SpotifyOpenTarget,
    },
    track_id, AppState, SpotifyProvider,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PlaylistListView {
    id: String,
    name: String,
    owned: bool,
    owner: Option<String>,
    contains: bool,
    track_count: usize,
    items_available: bool,
    shadow: Option<crate::shadow_playlists::Shadow>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PlaylistTrackView {
    id: Option<u64>,
    uri: String,
    name: String,
    art: String,
    alb: String,
    cat: String,
    disc_no: Option<u32>,
    track_no: Option<u32>,
    duration_secs: u64,
    enabled: bool,
    play_count: u32,
    last_played_at: Option<u64>,
    added_at: Option<u64>,
    release_date: Option<String>,
    kind: Option<String>,
    bitrate_kbps: Option<u32>,
    overridden: bool,
    is_local: bool,
    rating: Option<RatingView>,
}

fn playlist_list_views(cache: &playlists::PlaylistCache, uris: &[String]) -> Vec<PlaylistListView> {
    cache
        .playlists
        .iter()
        .map(|playlist| PlaylistListView {
            id: playlist.id.clone(),
            name: playlist.name.clone(),
            owned: playlist.owned,
            owner: playlist.owner.clone(),
            shadow: playlist.shadow.clone(),
            contains: !uris.is_empty()
                && uris
                    .iter()
                    .all(|uri| playlist.tracks.iter().any(|item| item == uri)),
            track_count: playlist.track_count,
            items_available: playlist.owned
                || playlist.track_count == 0
                || !playlist.tracks.is_empty(),
        })
        .collect()
}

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
    playlists::validate_playlist_ids(&ids)?;
    let state = app.state::<AppState>();
    let (operation, mut cache) = state.playlists.begin_mutation().await?;
    playlists::reorder_playlists(&mut cache, &ids)?;
    save_playlists(&app, operation, cache, false).await
}

#[tauri::command]
pub(super) async fn playlist_unfollow(app: tauri::AppHandle, id: String) -> Result<(), String> {
    playlists::validate_playlist_id(&id)?;
    let state = app.state::<AppState>();
    let client = provider_from(&state)?;
    let (mut operation, mut cache) = state.playlists.begin_mutation().await?;
    operation.remote_started();
    if let Err(error) = playlists::unfollow(client.as_ref(), &mut cache, &id).await {
        return Err(
            reconcile_playlist_mutation(&app, client.as_ref(), operation, &cache, error).await,
        );
    }
    operation.remote_resolved();
    save_playlists(&app, operation, cache, true).await
}

#[derive(Clone, Serialize)]
#[serde(untagged)]
pub(super) enum PlaylistRow {
    Catalog(u64),
    External(Box<ExternalTrack>),
    Full(Box<PlaylistTrackView>),
}

// Playlist-only tracks have no library overlay. Keep this tuple aligned with
// ExternalTrack in spotifyGateway.ts.
#[derive(Clone, Serialize)]
pub(super) struct ExternalTrack(
    String,
    String,
    String,
    String,
    u64,
    Option<u32>,
    Option<u32>,
    Option<String>,
);

#[derive(Serialize)]
pub(super) struct PlaylistTracksReply {
    queue: crate::playback_resources::PlaylistQueue,
    revision: String,
    rows: Option<Vec<PlaylistRow>>,
}

#[derive(Debug, PartialEq)]
enum RowPlan {
    Reuse,
    Project(Option<SourceId>),
}

fn plan_rows(
    id: &str,
    generation: u64,
    metadata: u64,
    stats: u64,
    known: Option<&str>,
    catalog: Option<(u64, u64)>,
    source_for: impl FnOnce(u64, u64) -> Option<SourceId>,
) -> (String, RowPlan) {
    let revision = format!("{id}:{generation}:{metadata}:{stats}");
    let plan = if known == Some(&revision) {
        RowPlan::Reuse
    } else {
        let source = catalog
            .filter(|&(_, cursor)| cursor == stats)
            .and_then(|(version, _)| source_for(version, metadata));
        RowPlan::Project(source)
    };
    (revision, plan)
}

pub(super) async fn authorized_playlist(
    state: &AppState,
    id: &str,
) -> Result<(std::sync::Arc<playlists::PlaylistCache>, u64), String> {
    playlists::validate_playlist_id(id)?;
    let (cache, generation) = state.playlists.versioned_snapshot()?;
    let playlist = cache
        .playlists
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(|| format!("Unknown playlist {id}"))?;
    if let Some(shadow) = &playlist.shadow {
        if shadow_credentials(state).await?.username != shadow.account {
            return Err("This shadow belongs to another Spotify account.".into());
        }
    }
    Ok((cache, generation))
}

#[tauri::command]
pub(super) async fn playlist_tracks(
    app: tauri::AppHandle,
    id: String,
    known: Option<String>,
    catalog: Option<(u64, u64)>,
    webview: tauri::Webview,
    preview: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<PlaylistTracksReply, String> {
    // Bind before any fallible work so early returns also release the JS callback.
    let preview = preview.map(|channel| channel.channel_on(webview));
    let state = app.state::<AppState>();
    let (cache, generation) = authorized_playlist(&state, &id).await?;
    // Only validate session-local rows after checking authority and ownership.
    let view = state.library.browse_snapshot(None);
    let (revision, plan) = plan_rows(
        &id,
        generation,
        view.metadata,
        view.stats,
        known.as_deref(),
        catalog,
        |revision, metadata| {
            app.state::<std::sync::Mutex<BrowseRevision>>()
                .lock()
                .expect("browse revision mutex poisoned")
                .catalog_source(revision, metadata)
        },
    );
    let queue = crate::playback_resources::PlaylistQueue {
        positions: None,
        id: id.clone(),
        generation,
        metadata: view.metadata,
    };
    let rows = match plan {
        RowPlan::Reuse => None,
        RowPlan::Project(source) => Some(
            tauri::async_runtime::spawn_blocking(move || {
                playlist_track_views(&cache, &view, &id, source, |rows| {
                    if let Some(channel) = preview {
                        let _ = channel.send(rows.to_vec());
                    }
                })
            })
            .await
            .map_err(|error| error.to_string())??,
        ),
    };
    Ok(PlaylistTracksReply {
        revision,
        queue,
        rows,
    })
}

#[tauri::command]
pub(super) async fn preload_playlist_track(
    app: tauri::AppHandle,
    id: String,
    index: usize,
    uri: String,
) {
    let state = app.state::<AppState>();
    let Ok(cache) = state.playlists.read_snapshot() else {
        return;
    };
    let Some(playlist) = cache.playlists.iter().find(|p| p.id == id) else {
        return;
    };
    let account = if playlist.shadow.is_some() {
        shadow_credentials(&state).await.ok().map(|c| c.username)
    } else {
        None
    };
    let library = state.library.read_snapshot();
    if let Some(target) = playlist_hint_target(playlist, index, &uri, account.as_deref(), &library)
    {
        state
            .playback
            .hint(crate::playback::PreloadHint::Track(target));
    }
}

fn playlist_hint_target<'a>(
    playlist: &'a playlists::CachedPlaylist,
    index: usize,
    expected: &str,
    account: Option<&str>,
    library: &'a Library,
) -> Option<&'a str> {
    // Sorting changes the visual index. Verify the upstream position in case
    // an edit moved the row between display and the second press.
    let uri = playlist.tracks.get(index)?.as_str();
    if uri != expected
        || !uri.starts_with("spotify:track:")
        || playlist
            .shadow
            .as_ref()
            .is_some_and(|s| Some(s.account.as_str()) != account)
    {
        return None;
    }
    match library.get_by_uri(uri) {
        Some(track) if !track.enabled => None,
        Some(track) => Some(&track.uri),
        None => Some(uri),
    }
}

pub(super) fn playlist_track_views(
    playlists: &playlists::PlaylistCache,
    view: &crate::library_state::BrowseSnapshot,
    id: &str,
    source: Option<SourceId>,
    preview: impl FnOnce(&[PlaylistRow]),
) -> Result<Vec<PlaylistRow>, String> {
    let playlist = playlists
        .playlists
        .iter()
        .find(|playlist| playlist.id == id)
        .ok_or_else(|| format!("Unknown playlist {id}"))?;
    // Consume metadata only as far as needed for the visible prefix. Keep
    // the first occurrence even for duplicates and reordered playlists.
    let mut metadata = playlist.spotify_tracks.iter();
    let mut cached_by_uri = HashMap::with_capacity(playlist.spotify_tracks.len());
    let mut projected = playlist.tracks.iter().map(|uri| {
        let cached = cached_by_uri.get(uri.as_str()).copied().or_else(|| {
            for track in metadata.by_ref() {
                cached_by_uri.entry(track.uri.as_str()).or_insert(track);
                if track.uri == *uri {
                    return Some(track);
                }
            }
            None
        });
        if let Some(track) = view.track_at_uri(uri) {
            let supplemental = cached.is_some_and(|extra| {
                (track.disc_no.is_none() && extra.disc_no.is_some())
                    || (track.track_no.is_none() && extra.track_no.is_some())
                    || (track.release_date.is_none() && extra.release_date.is_some())
            });
            if source == Some(track.source) && !supplemental && !uri.starts_with("file:") {
                return PlaylistRow::Catalog(track.id.0);
            }
            PlaylistRow::Full(Box::new(PlaylistTrackView {
                id: Some(track.id.0),
                uri: track.uri.clone(),
                name: track.name.clone(),
                art: track.art.clone(),
                alb: track.alb.clone(),
                cat: track.cat.clone(),
                disc_no: track
                    .disc_no
                    .or_else(|| cached.and_then(|track| track.disc_no)),
                track_no: track
                    .track_no
                    .or_else(|| cached.and_then(|track| track.track_no)),
                duration_secs: track.duration.as_secs(),
                enabled: track.enabled,
                play_count: track.play_count,
                last_played_at: track.last_played_at,
                added_at: track.added_at,
                release_date: track
                    .release_date
                    .clone()
                    .or_else(|| cached.and_then(|track| track.release_date.clone())),
                kind: track.kind.clone(),
                bitrate_kbps: track.bitrate_kbps,
                overridden: track
                    .orig_cat
                    .as_ref()
                    .is_some_and(|original| original != &track.cat),
                is_local: false,
                rating: view.library.effective_rating(track).map(rating_view),
            }))
        } else {
            PlaylistRow::External(Box::new(ExternalTrack(
                uri.clone(),
                cached.map(|track| track.name.clone()).unwrap_or_default(),
                cached.map(|track| track.art.clone()).unwrap_or_default(),
                cached.map(|track| track.alb.clone()).unwrap_or_default(),
                cached.map_or(0, |track| track.duration / 1000),
                cached.and_then(|track| track.disc_no),
                cached.and_then(|track| track.track_no),
                cached.and_then(|track| track.release_date.clone()),
            )))
        }
    });
    let mut rows = Vec::with_capacity(playlist.tracks.len());
    if playlist.tracks.len() >= 4096 {
        rows.extend(projected.by_ref().take(64));
        preview(&rows);
    }
    rows.extend(projected);
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use retune_core::model::NewTrack;

    use super::*;

    #[test]
    fn playlist_hint_checks_position_account_and_enabled_merge_target() {
        use retune_core::model::{MergePlayCount, TrackEdit, TrackMergeOptions, TrackMergeTarget};
        let source = "spotify:track:source";
        let target = "spotify:track:target";
        let playlist = playlists::CachedPlaylist {
            id: "weekly".into(),
            name: "Weekly".into(),
            snapshot_id: "snapshot".into(),
            owned: false,
            owner: None,
            track_count: 1,
            tracks: vec![source.into()].into(),
            shadow: Some(crate::shadow_playlists::Shadow {
                account: "me".into(),
                refreshed_at: 0,
                attempted_at: 0,
                error: None,
            }),
            track_metadata_version: playlists::TRACK_METADATA_VERSION,
            spotify_tracks: Default::default(),
        };
        let mut library = Library::new();
        let me = Some("me");
        assert_eq!(
            playlist_hint_target(&playlist, 0, source, me, &library),
            Some(source)
        );
        assert_eq!(
            playlist_hint_target(&playlist, 1, source, me, &library),
            None
        );
        assert_eq!(
            playlist_hint_target(&playlist, 0, target, me, &library),
            None
        );
        for account in [None, Some("another")] {
            assert_eq!(
                playlist_hint_target(&playlist, 0, source, account, &library),
                None
            );
        }
        let ids = [source, target].map(|uri| {
            library.add(NewTrack {
                uri: uri.into(),
                ..NewTrack::default()
            })
        });
        library
            .merge_tracks(
                &ids,
                TrackMergeTarget::Existing(ids[1]),
                TrackMergeOptions {
                    edit: TrackEdit::default(),
                    rating: None,
                    play_count: MergePlayCount::Highest,
                    merged_at: 1,
                },
            )
            .unwrap();
        assert_eq!(
            playlist_hint_target(&playlist, 0, source, me, &library),
            Some(target)
        );
        library.set_track_enabled(ids[1], false).unwrap();
        assert_eq!(
            playlist_hint_target(&playlist, 0, source, me, &library),
            None
        );
    }

    #[test]
    fn playlist_reuse_requires_current_rows_and_catalog_cursors() {
        let source = |rev, metadata| (rev == 11 && metadata == 3).then_some(SourceId::Music);
        let (token, _) = plan_rows("a", 2, 3, 4, None, None, source);
        let plan = |id, generation, metadata, stats, catalog| {
            plan_rows(
                id,
                generation,
                metadata,
                stats,
                Some(&token),
                catalog,
                source,
            )
            .1
        };
        assert_eq!(plan("a", 2, 3, 4, None), RowPlan::Reuse);
        for (id, generation, metadata, stats) in [
            ("b", 2, 3, 4),
            ("a", 5, 3, 4),
            ("a", 2, 5, 4),
            ("a", 2, 3, 5),
        ] {
            assert_eq!(
                plan(id, generation, metadata, stats, None),
                RowPlan::Project(None)
            );
        }
        assert_eq!(
            plan("a", 5, 3, 4, Some((11, 4))),
            RowPlan::Project(Some(SourceId::Music))
        );
        for cursor in [(10, 4), (11, 3)] {
            assert_eq!(plan("a", 5, 3, 4, Some(cursor)), RowPlan::Project(None));
        }
        assert_eq!(plan("a", 5, 6, 4, Some((11, 4))), RowPlan::Project(None));
    }

    #[test]
    fn playlist_view_fills_missing_library_fields_from_spotify() {
        let mut library = Library::new();
        let id = library.add(NewTrack {
            uri: "spotify:track:one".into(),
            name: "Song".into(),
            duration: Duration::from_secs(180),
            ..NewTrack::default()
        });
        let mut playlists = playlists::PlaylistCache {
            playlists: vec![playlists::CachedPlaylist {
                id: "playlist".into(),
                name: "Playlist".into(),
                snapshot_id: "snapshot".into(),
                owned: true,
                owner: None,
                track_count: 1,
                tracks: vec!["spotify:track:one".into()].into(),
                shadow: None,
                track_metadata_version: playlists::TRACK_METADATA_VERSION,
                spotify_tracks: vec![playlists::CachedTrack {
                    uri: "spotify:track:one".into(),
                    name: "Song".into(),
                    art: "Artist".into(),
                    alb: "Album".into(),
                    duration: 180_000,
                    disc_no: Some(2),
                    track_no: Some(7),
                    release_date: Some("1999".into()),
                }]
                .into(),
            }],
        };

        let view = crate::library_state::PublishedLibrary::new(library).browse_snapshot(None);
        let tracks =
            playlist_track_views(&playlists, &view, "playlist", Some(SourceId::Music), |_| {})
                .unwrap();

        let PlaylistRow::Full(track) = &tracks[0] else {
            panic!("missing Spotify fields")
        };
        assert_eq!(track.id, Some(id.0));
        assert_eq!((track.disc_no, track.track_no), (Some(2), Some(7)));
        assert_eq!(track.release_date.as_deref(), Some("1999"));

        let empty =
            crate::library_state::PublishedLibrary::new(Library::new()).browse_snapshot(None);
        let outside = playlist_track_views(&playlists, &empty, "playlist", None, |_| {}).unwrap();
        assert_eq!(
            serde_json::to_value(outside).unwrap(),
            serde_json::json!([[
                "spotify:track:one",
                "Song",
                "Artist",
                "Album",
                180,
                2,
                7,
                "1999"
            ]])
        );

        // The first metadata entry wins even if the request starts out of order
        // and duplicate URIs span the preview boundary.
        let mut large = playlists.clone();
        let list = &mut large.playlists[0];
        let mut duplicate = list.spotify_tracks[0].clone();
        duplicate.name = "Later".into();
        list.spotify_tracks = [list.spotify_tracks[0].clone(), duplicate].into();
        let mut uris = vec!["spotify:track:one".to_string(); 10_000];
        uris[0] = "spotify:track:missing".into();
        list.tracks = uris.into();
        let mut prefix = None;
        let all = playlist_track_views(&large, &empty, "playlist", None, |rows| {
            prefix = Some(serde_json::to_value(rows).unwrap());
        })
        .unwrap();
        assert_eq!(all.len(), 10_000);
        let prefix = prefix.unwrap();
        assert_eq!(prefix[0][1], "");
        assert_eq!(prefix[1][1], "Song");
        assert_eq!(
            prefix,
            serde_json::to_value(&all[..prefix.as_array().unwrap().len()]).unwrap()
        );
        assert_eq!(serde_json::to_value(&all[9999]).unwrap()[1], "Song");

        playlists.playlists[0].spotify_tracks = Default::default();
        for source in [None, Some(SourceId::Podcasts), Some(SourceId::Music)] {
            let rows = playlist_track_views(&playlists, &view, "playlist", source, |_| {}).unwrap();
            if source == Some(SourceId::Music) {
                assert_eq!(
                    serde_json::to_value(rows).unwrap(),
                    serde_json::json!([id.0])
                );
            } else {
                assert!(matches!(rows[0], PlaylistRow::Full(_)));
            }
        }
    }

    #[test]
    fn playlist_membership_requires_all_nonempty_uris() {
        let mut cache = playlists::PlaylistCache {
            playlists: vec![playlists::CachedPlaylist {
                id: "playlist".into(),
                name: "Playlist".into(),
                snapshot_id: "snapshot".into(),
                owned: true,
                owner: None,
                track_count: 2,
                tracks: vec!["one".into(), "two".into()].into(),
                shadow: None,
                track_metadata_version: playlists::TRACK_METADATA_VERSION,
                spotify_tracks: Default::default(),
            }],
        };

        assert!(playlist_list_views(&cache, &["one".into(), "two".into()])[0].contains);
        assert!(!playlist_list_views(&cache, &["one".into(), "missing".into()])[0].contains);
        assert!(!playlist_list_views(&cache, &["missing".into()])[0].contains);
        assert!(!playlist_list_views(&cache, &[])[0].contains);
        assert!(playlist_list_views(&cache, &[])[0].items_available);
        cache.playlists[0].owned = false;
        cache.playlists[0].tracks = Default::default();
        assert!(!playlist_list_views(&cache, &[])[0].items_available);
    }

    #[test]
    fn playlist_reconnect_hint_is_dispatched_once() {
        let notified = AtomicBool::new(false);
        let mut messages = vec![];
        let legacy = Tokens {
            access: String::new(),
            refresh: String::new(),
            expires_at: 0,
            scopes: "user-library-read".into(),
            playback_credentials: None,
        };
        let forbidden = || retune_spotify::Error::Http {
            endpoint: "/playlists/id/tracks".into(),
            status: 403,
            body: "Insufficient client scope".into(),
        };

        assert_eq!(
            dispatch_playlist_error(&notified, forbidden(), Some(&legacy), |message| {
                messages.push(message)
            }),
            None
        );
        assert_eq!(
            dispatch_playlist_error(&notified, forbidden(), Some(&legacy), |message| {
                messages.push(message)
            }),
            None
        );
        assert_eq!(messages, [playlists::RECONNECT_HINT]);
        let unrelated = retune_spotify::Error::Http {
            endpoint: "/playlists/id/tracks".into(),
            status: 500,
            body: playlists::RECONNECT_HINT.into(),
        };
        let expected = unrelated.to_string();
        assert_eq!(
            dispatch_playlist_error(&notified, unrelated, Some(&legacy), |_| panic!()),
            Some(expected)
        );
    }
}

pub(super) async fn sync_playlists(
    app: &tauri::AppHandle,
    client: &SpotifyProvider,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    let session_revision = state.spotify_session.revision();
    let (operation, current) = state.playlists.begin_sync().await?;
    let sync_result = playlists::sync(client, &current).await;
    let _session_commit = state
        .spotify_session
        .commit_revision(session_revision)
        .await?;
    let synced = match sync_result {
        Ok(synced) => synced,
        Err(error) => {
            let tokens = client.load_tokens().await.ok().flatten();
            if let Some(error) = dispatch_playlist_error(
                &state.playlist_reauth_notified,
                error,
                tokens.as_ref(),
                |error| notify_error(app, error),
            ) {
                return Err(error);
            }
            return Ok(());
        }
    };
    save_playlists(app, operation, synced, false).await
}

async fn playlist_error<T: retune_spotify::client::Transport>(
    client: &retune_spotify::client::SpotifyClient<T>,
    error: retune_spotify::Error,
) -> String {
    let tokens = client.load_tokens().await.ok().flatten();
    match playlists::classify_error(error, tokens.as_ref()) {
        playlists::PlaylistFailure::ReconnectRequired => playlists::RECONNECT_HINT.into(),
        playlists::PlaylistFailure::Spotify(error) => error.to_string(),
    }
}

async fn reconcile_playlist_mutation<T: retune_spotify::client::Transport>(
    app: &tauri::AppHandle,
    client: &retune_spotify::client::SpotifyClient<T>,
    mut operation: crate::playlist_state::PlaylistOperation,
    cache: &playlists::PlaylistCache,
    error: retune_spotify::Error,
) -> String {
    let ambiguous = matches!(&error, retune_spotify::Error::AmbiguousMutation { .. });
    let message = playlist_error(client, error).await;
    if ambiguous {
        match playlists::sync(client, cache).await {
            Ok(reconciled) => {
                if let Err(error) = save_playlists(app, operation, reconciled, true).await {
                    return format!("{message} Reconciliation failed: {error}");
                }
            }
            Err(error) => return format!("{message} Reconciliation failed: {error}"),
        }
    } else {
        operation.remote_resolved();
    }
    message
}

async fn playlist_add_inner(
    app: &tauri::AppHandle,
    id: String,
    uris: Vec<String>,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    let (mut operation, mut cache) = state.playlists.begin_mutation().await?;
    let library = state
        .library
        .lock()
        .expect("library mutex poisoned")
        .clone();
    let client = provider_from(&state)?;
    operation.remote_started();
    if let Err(error) = playlists::add(client.as_ref(), &mut cache, &library, &id, uris).await {
        return Err(match error {
            playlists::PlaylistAddError::Local(message) => {
                operation.remote_resolved();
                message
            }
            playlists::PlaylistAddError::Unknown(id) => {
                operation.remote_resolved();
                format!("Unknown playlist {id}")
            }
            playlists::PlaylistAddError::ReadOnly => {
                operation.remote_resolved();
                "Only your playlists can be changed.".into()
            }
            playlists::PlaylistAddError::Spotify(error) => {
                reconcile_playlist_mutation(app, client.as_ref(), operation, &cache, error).await
            }
        });
    }
    operation.remote_resolved();
    save_playlists(app, operation, cache, true).await
}

async fn save_playlists(
    app: &tauri::AppHandle,
    operation: crate::playlist_state::PlaylistOperation,
    cache: playlists::PlaylistCache,
    invalidate_on_failure: bool,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    let _operation = state
        .playlists
        .commit(operation, cache, invalidate_on_failure)
        .await?;
    crate::emit_main(app, "playlists-changed", ()).map_err(|error| error.to_string())
}

fn dispatch_playlist_error(
    notified: &AtomicBool,
    error: retune_spotify::Error,
    tokens: Option<&Tokens>,
    notify: impl FnOnce(String),
) -> Option<String> {
    match playlists::classify_error(error, tokens) {
        playlists::PlaylistFailure::Spotify(error) => Some(error.to_string()),
        playlists::PlaylistFailure::ReconnectRequired => {
            if !notified.swap(true, Ordering::Relaxed) {
                notify(playlists::RECONNECT_HINT.into());
            }
            None
        }
    }
}

#[tauri::command]
pub(super) async fn playlist_create(
    app: tauri::AppHandle,
    name: String,
) -> Result<PlaylistListView, String> {
    playlists::validate_playlist_name(&name)?;
    let state = app.state::<AppState>();
    let name = name.trim();
    if name.is_empty() {
        return Err("Playlist name is required.".into());
    }
    let (mut operation, mut cache) = state.playlists.begin_mutation().await?;
    let client = provider_from(&state)?;
    operation.remote_started();
    if let Err(error) = playlists::create(client.as_ref(), &mut cache, name).await {
        return Err(
            reconcile_playlist_mutation(&app, client.as_ref(), operation, &cache, error).await,
        );
    }
    operation.remote_resolved();
    let created = playlist_list_views(&cache, &[])
        .pop()
        .expect("create inserted playlist");
    save_playlists(&app, operation, cache, true).await?;
    Ok(created)
}

#[tauri::command]
pub(super) async fn playlist_add(
    app: tauri::AppHandle,
    id: String,
    uris: Vec<String>,
) -> Result<(), String> {
    playlists::validate_playlist_id(&id)?;
    playlists::validate_playlist_uris(&uris)?;
    playlist_add_inner(&app, id, uris).await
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
    playlist_add_inner(&app, id, uris).await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn playlist_reorder(
    app: tauri::AppHandle,
    id: String,
    range_start: u32,
    insert_before: u32,
    range_length: u32,
) -> Result<(), String> {
    playlists::validate_playlist_id(&id)?;
    let state = app.state::<AppState>();
    let client = provider_from(&state)?;
    let (mut operation, mut cache) = state.playlists.begin_mutation().await?;
    operation.remote_started();
    let result = playlists::reorder(
        client.as_ref(),
        &mut cache,
        &id,
        range_start,
        insert_before,
        range_length,
    )
    .await;
    finish_playlist_mutation(&app, client.as_ref(), operation, cache, result).await
}

async fn finish_playlist_mutation<T: retune_spotify::client::Transport>(
    app: &tauri::AppHandle,
    client: &retune_spotify::client::SpotifyClient<T>,
    mut operation: crate::playlist_state::PlaylistOperation,
    cache: playlists::PlaylistCache,
    result: Result<(), playlists::PlaylistMutationError>,
) -> Result<(), String> {
    match result {
        Ok(()) => {
            operation.remote_resolved();
            save_playlists(app, operation, cache, true).await
        }
        Err(playlists::PlaylistMutationError::Reloaded) => {
            operation.remote_resolved();
            save_playlists(app, operation, cache, true).await?;
            Err(playlists::STALE_PLAYLIST.into())
        }
        Err(playlists::PlaylistMutationError::Spotify(error)) => {
            operation.remote_resolved();
            Err(playlist_error(client, error).await)
        }
        Err(playlists::PlaylistMutationError::Other(error)) => {
            operation.remote_resolved();
            Err(error)
        }
    }
}

#[tauri::command]
pub(super) async fn playlist_remove(
    app: tauri::AppHandle,
    id: String,
    indices: Vec<u32>,
) -> Result<(), String> {
    playlists::validate_playlist_id(&id)?;
    playlists::validate_playlist_indices(&indices)?;
    let state = app.state::<AppState>();
    let client = provider_from(&state)?;
    let (mut operation, mut cache) = state.playlists.begin_mutation().await?;
    operation.remote_started();
    let result = playlists::remove(client.as_ref(), &mut cache, &id, &indices).await;
    finish_playlist_mutation(&app, client.as_ref(), operation, cache, result).await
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
