//! Spotify's side of the library, playlists and settings.
use super::spotify_sync::album_page_view;
use crate::message::MessageCode;
use crate::{
    restore_latch,
    spotify_actions::album_id,
    spotify_browse::{self as browse, mark_album_membership},
    spotify_provider::{self as provider, ArtistAlbumsPage, SyncBatch},
    spotify_sync::{reconcile_spotify_account, record_sync_schedule, SyncProgressState},
    startup::{self, StartupFiles},
    store::{self, OverlayStore, Settings, SpotifyLibraryState},
};
use retune_core::model::{AlbumKey, Library, Rating, SourceId};
use retune_spotify::client::{Album, Transport};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

async fn load(app_data_dir: PathBuf) -> Result<StartupFiles, String> {
    tokio::task::spawn_blocking(move || {
        startup::load(&app_data_dir, Default::default()).map_err(|error| error.to_string())
    })
    .await
    .unwrap()
}

fn mark_track_membership(
    library: &Library,
    state: &SpotifyLibraryState,
    tracks: &mut [browse::SearchTrack],
) {
    browse::mark_track_membership(
        &crate::library::LibrarySession::new(library.clone()).browse_snapshot(None),
        state,
        tracks,
    )
}

fn record_full_sync(settings: &mut crate::store::Settings, partial: bool, now: u64) -> bool {
    record_sync_schedule(settings, partial, now, None)
}

async fn artist_albums_outcome<T: Transport>(
    provider: &SpotifyClient<T>,
    cooldown_store: &crate::store::FsCooldownStore,
    artist_id: &str,
    offset: u32,
    now: u64,
    display_now: chrono::DateTime<chrono::Local>,
) -> Result<ArtistAlbumsPage, crate::message::UserMessage> {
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

#[tokio::test]
async fn startup_file_recovery_preserves_corrupt_evidence() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("library.json"), "invalid library").unwrap();
    let loaded = load(dir.path().to_path_buf()).await.unwrap();
    assert!(loaded.library.tracks().is_empty());
    let notice = loaded.recovery_notice.unwrap();
    let MessageCode::LibraryDamaged { moved_to } = notice.reason else {
        panic!("{notice}");
    };
    assert!(std::path::Path::new(&moved_to).exists());
    assert!(std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(Result::ok)
        .any(|entry| std::fs::read_to_string(entry.path())
            .is_ok_and(|bytes| bytes == "invalid library")));
    let path = dir.path().to_path_buf();
    std::fs::write(path.join("settings.json"), "invalid settings").unwrap();
    assert!(load(path.clone()).await.is_err());
    assert_eq!(
        std::fs::read_to_string(path.join("settings.json")).unwrap(),
        "invalid settings"
    );
}

#[tokio::test]
#[ignore = "manual startup filesystem benchmark; generated fixture only"]
async fn startup_files_performance() {
    let source = std::env::var_os("RETUNE_PERF_FIXTURE").expect("generated fixture directory");
    for sample in 1..=3 {
        let dir = tempfile::tempdir().unwrap();
        for name in ["library.json", "settings.json"] {
            std::fs::copy(
                std::path::Path::new(&source).join(name),
                dir.path().join(name),
            )
            .unwrap();
        }
        let started = std::time::Instant::now();
        let pending = load(dir.path().to_path_buf());
        let dispatch_ms = started.elapsed().as_secs_f64() * 1000.;
        let loaded = pending.await.unwrap();
        let ready_ms = started.elapsed().as_secs_f64() * 1000.;
        assert_eq!(loaded.library.tracks().len(), 4000);
        println!(
            "{}",
            serde_json::json!({"sample":sample,"dispatchMs":dispatch_ms,"readyMs":ready_ms,"tracks":loaded.library.tracks().len()})
        );
    }
}

#[derive(Clone, Default)]
struct RecordingOverlayStore(Arc<std::sync::Mutex<Vec<Library>>>);

impl OverlayStore for RecordingOverlayStore {
    type Error = store::StoreError;
    fn load(&self) -> store::StoreResult<Option<Library>> {
        Ok(None)
    }

    fn save(&self, library: &Library) -> store::StoreResult<()> {
        self.0
            .lock()
            .expect("recording store mutex poisoned")
            .push(library.clone());
        Ok(())
    }
}

use crate::store::{FsCooldownStore, FsOverlayStore, FsPlaylistStore, LibraryState, PlaylistState};
use retune_core::model::NewTrack;
use retune_spotify::{
    auth,
    client::{
        fake_client, FakeTransport, Image, Page, Response, SimplifiedArtist, SpotifyClient, Track,
    },
};

use crate::settings::LastFmScrobblingProfile;
use std::time::Duration;

#[test]
fn spotify_album_id_accepts_only_strict_album_uris() {
    assert_eq!(album_id("spotify:album:album"), Some("album"));
    assert_eq!(album_id("spotify:album:"), None);
    assert_eq!(album_id("spotify:album:album:extra"), None);
    assert_eq!(album_id("spotify:track:track"), None);
    assert_eq!(album_id("file:///tmp/album"), None);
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
fn record_play_updates_known_uri_once_and_ignores_unknown_uri() {
    let mut library = Library::new();
    let id = library.add(metadata_track(
        "spotify:track:track",
        "Genre",
        "Artist",
        "Album",
    ));
    library.merge_history_absolute("spotify:track:track", Some(3), None, None);
    let store = RecordingOverlayStore::default();
    let library = crate::persistence::LibraryState::<_, restore_latch::RestoreMutationState>::new(
        library,
        store.clone(),
    );
    assert!(library.record_play("spotify:track:track", 123).unwrap());
    assert!(!library.record_play("spotify:track:missing", 456).unwrap());
    let current = library.read_snapshot();
    let track = current.get(id).unwrap();
    assert_eq!(track.play_count, 4);
    assert_eq!(track.last_played_at, Some(123));
    let saves = store.0.lock().unwrap();
    assert_eq!(saves.len(), 1);
    assert_eq!(saves[0], *current);
}

#[test]
fn record_play_waits_for_library_transaction_and_wakes() {
    let directory = tempfile::tempdir().unwrap();
    let mut library = Library::new();
    let id = library.add(metadata_track(
        "spotify:track:track",
        "Genre",
        "Artist",
        "Album",
    ));
    let library = Arc::new(LibraryState::new(
        library,
        FsOverlayStore::new(directory.path()),
    ));
    let transaction = library.begin_transaction().unwrap();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (finished_tx, finished_rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn({
        let library = Arc::clone(&library);
        move || {
            started_tx.send(()).unwrap();
            let result = library.record_play("spotify:track:track", 123);
            finished_tx.send(result).unwrap();
        }
    });
    started_rx.recv().unwrap();
    assert!(finished_rx.recv_timeout(Duration::from_millis(50)).is_err());
    drop(transaction);
    assert!(finished_rx
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
        .unwrap());
    worker.join().unwrap();

    assert_eq!(library.lock().unwrap().get(id).unwrap().play_count, 1);
    assert_eq!(
        FsOverlayStore::new(directory.path())
            .load()
            .unwrap()
            .unwrap(),
        *library.lock().unwrap()
    );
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

fn playlist_cache() -> crate::playlists::PlaylistCache {
    crate::playlists::PlaylistCache {
        playlists: vec![crate::playlists::CachedPlaylist {
            id: "playlist".into(),
            name: "Playlist".into(),
            snapshot_id: "old".into(),
            owned: true,
            owner: None,
            track_count: 2,
            tracks: vec!["one".into(), "two".into()].into(),
            shadow: None,
            track_metadata_version: crate::playlists::TRACK_METADATA_VERSION,
            spotify_tracks: Default::default(),
        }],
    }
}

#[tokio::test]
async fn playlist_sync_and_later_mutation_commit_in_gate_order() {
    let directory = tempfile::tempdir().unwrap();
    let state = Arc::new(PlaylistState::new(
        playlist_cache(),
        FsPlaylistStore::new(directory.path()),
    ));

    let (sync_guard, mut synced) = state.begin_mutation().await.unwrap();
    synced.playlists[0].name = "Synced".into();

    let (mutation_started, mutation_waiting) = tokio::sync::oneshot::channel();
    let mutation = {
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            mutation_started.send(()).unwrap();
            let (operation, mut next) = state.begin_mutation().await.unwrap();
            let mut created = next.playlists[0].clone();
            created.id = "created".into();
            created.name = "Created".into();
            next.playlists.push(created);
            state.commit(operation, next).await.unwrap();
        })
    };

    mutation_waiting.await.unwrap();
    state.commit(sync_guard, synced).await.unwrap();
    mutation.await.unwrap();

    let final_cache = state.snapshot().unwrap();
    assert_eq!(final_cache.playlists[0].name, "Synced");
    assert!(final_cache
        .playlists
        .iter()
        .any(|playlist| playlist.id == "created"));
    assert_eq!(
        FsPlaylistStore::new(directory.path()).load().unwrap(),
        final_cache
    );
}

#[tokio::test]
async fn failed_playlist_save_makes_old_memory_non_authoritative() {
    let directory = tempfile::tempdir().unwrap();
    let before = playlist_cache();
    let store = FsPlaylistStore::new(directory.path());
    store.save(&before).unwrap();
    let control = store.clone();
    let state = PlaylistState::new(before.clone(), store);
    let hook = store::SaveHook::new(true);
    control.arm_save(Arc::clone(&hook));
    let mut next = before.clone();
    next.playlists[0].name = "Changed".into();

    let (operation, _) = state.begin_mutation().await.unwrap();
    let failed = state.commit(operation, next);
    let release = std::thread::spawn(move || {
        hook.wait_until_reached();
        hook.release();
    });
    assert!(failed.await.is_err());
    release.join().unwrap();
    assert!(state.snapshot().is_err());
    assert!(state.begin_mutation().await.is_err());
    let (_guard, refresh_base) = state.begin_sync().await.unwrap();
    assert_eq!(*refresh_base, crate::playlists::PlaylistCache::default());
    assert_eq!(
        FsPlaylistStore::new(directory.path()).load().unwrap(),
        before
    );
}

fn playlist_client(responses: impl IntoIterator<Item = Response>) -> SpotifyClient<FakeTransport> {
    fake_client(responses, &auth::SCOPES)
}

fn quota_until(resume_at: Option<u64>) -> MessageCode {
    MessageCode::SpotifyLimited {
        quota_exhausted: true,
        resume_at,
    }
}

#[tokio::test]
async fn artist_albums_reports_persisted_quota_cooldown() {
    let dir = tempfile::tempdir().unwrap();
    let store = FsCooldownStore::new(dir.path());
    store
        .save_cooldowns(&BTreeMap::from([(
            "/artists".into(),
            store::Cooldown {
                kind: store::CooldownKind::Quota,
                deadline: 200,
            },
        )]))
        .unwrap();
    let client = playlist_client([]);

    let error = artist_albums_outcome(&client, &store, "artist", 0, 100, chrono::Local::now())
        .await
        .unwrap_err();

    assert_eq!(error.reason, quota_until(Some(200)));
    assert!(client.transport().requests().is_empty());
    assert_eq!(
        store.cooldowns(100).unwrap()[store::GLOBAL_QUOTA_KEY].kind,
        store::CooldownKind::Quota
    );
}

#[tokio::test]
async fn artist_albums_persists_live_quota_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let store = FsCooldownStore::new(dir.path());
    let client = playlist_client([Response::quota_exceeded(Some(120))]);

    let error = artist_albums_outcome(&client, &store, "artist", 0, 100, chrono::Local::now())
        .await
        .unwrap_err();

    assert_eq!(error.reason, quota_until(Some(220)));
    assert_eq!(
        store.cooldowns(100).unwrap()[store::GLOBAL_QUOTA_KEY],
        store::Cooldown {
            kind: store::CooldownKind::Quota,
            deadline: 220,
        }
    );
}

#[tokio::test]
async fn artist_albums_does_not_invent_live_quota_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let store = FsCooldownStore::new(dir.path());
    let client = playlist_client([Response::quota_exceeded(None)]);

    let error = artist_albums_outcome(&client, &store, "artist", 0, 100, chrono::Local::now())
        .await
        .unwrap_err();

    assert_eq!(error.reason, quota_until(None));
    assert!(store.cooldowns(100).unwrap().is_empty());
}

#[tokio::test]
async fn playlist_album_add_reloads_canonical_tracks() {
    let client = playlist_client([
        Response::json(
            200,
            serde_json::json!({
                "id": "album", "uri": "spotify:album:album", "name": "Album",
                "artists": [], "release_date": "2024", "total_tracks": 2,
                "tracks": {
                    "items": [
                        {"uri": "spotify:track:one", "name": "One", "artists": []},
                        {"uri": "spotify:track:two", "name": "Two", "artists": []}
                    ],
                    "next": null, "total": 2
                }
            }),
        ),
        Response::json(201, serde_json::json!({"snapshot_id": "new"})),
        Response::json(
            200,
            serde_json::json!({
                "items": [
                    {"is_local": false, "item": {
                        "uri": "spotify:track:external", "name": "External", "artists": []
                    }},
                    {"is_local": false, "item": {
                        "uri": "spotify:track:one", "name": "One", "artists": []
                    }},
                    {"is_local": false, "item": {
                        "uri": "spotify:track:two", "name": "Two", "artists": []
                    }}
                ],
                "next": null, "total": 3
            }),
        ),
    ]);
    let tracks = provider::album_tracks(&client, "spotify:album:album")
        .await
        .unwrap();
    let mut cache = playlist_cache();
    cache.playlists[0].track_count = 0;
    cache.playlists[0].tracks = Default::default();

    crate::playlist_remote::add(
        &client,
        &mut cache,
        &Library::new(),
        "playlist",
        tracks.into_iter().map(|track| track.uri).collect(),
    )
    .await
    .unwrap();

    assert_eq!(
        cache.playlists[0].tracks.iter().collect::<Vec<_>>(),
        [
            "spotify:track:external",
            "spotify:track:one",
            "spotify:track:two"
        ]
    );
    assert_eq!(
        cache.playlists[0]
            .spotify_tracks
            .iter()
            .map(|track| track.uri.as_str())
            .collect::<Vec<_>>(),
        [
            "spotify:track:external",
            "spotify:track:one",
            "spotify:track:two"
        ]
    );
    assert_eq!(client.transport().requests().len(), 3);
}

#[test]
fn exact_membership_distinguishes_album_and_individual_track_states() {
    for (saved_album, saved_track) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut library = Library::new();
        library.add(metadata_track(
            "spotify:track:one",
            "Rock",
            "Artist",
            "Album",
        ));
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
            Rating::new(4),
        );
        let mut spotify_library = SpotifyLibraryState {
            account_id: "account".into(),
            complete: true,
            ..SpotifyLibraryState::default()
        };
        if saved_track {
            spotify_library
                .saved_tracks
                .insert("spotify:track:one".into(), Some(10));
        }
        if saved_album {
            spotify_library.saved_albums.insert(
                "spotify:album:album".into(),
                store::SavedAlbumRecord {
                    uri: "spotify:album:album".into(),
                    name: "Album".into(),
                    artists: vec!["Artist".into()],
                    release_date: Some("2024-02-03".into()),
                    album_type: Some("album".into()),
                    added_at: Some(11),
                    track_uris: vec!["spotify:track:one".into(), "spotify:track:two".into()],
                }
                .into(),
            );
        }

        let mut albums = vec![provider::SearchAlbum {
            uri: "spotify:album:album".into(),
            name: "Album".into(),
            artist: "Artist".into(),
            year: Some("2024".into()),
            image_url: None,
            album_type: Some("Album".into()),
            track_count: 2,
            in_library: false,
        }];
        let mut tracks = vec![provider::SearchTrack {
            uri: "spotify:track:one".into(),
            name: "One".into(),
            artist: "Artist".into(),
            alb: "Album".into(),
            duration_secs: 1,
            image_url: None,
            album_uri: Some("spotify:album:album".into()),
            in_library: false,
        }];

        mark_album_membership(&library, &spotify_library, &mut albums);
        mark_track_membership(&library, &spotify_library, &mut tracks);
        let page = album_page_view(&library, &spotify_library, spotify_album());

        assert_eq!(albums[0].in_library, saved_album);
        assert_eq!(tracks[0].in_library, saved_track);
        assert!(page.content_complete);
        assert_eq!(page.saved_album, saved_album);
        assert_eq!(page.tracks[0].saved_individually, saved_track);
        assert!(!page.tracks[1].saved_individually);
        assert_eq!(page.album_rating, Some(4));
    }
}

#[test]
fn album_rows_reflect_library_album_identity() {
    let mut library = Library::new();
    library.add(metadata_track(
        "spotify:track:one",
        "Rock",
        "Sum 41",
        "All Killer No Filler",
    ));
    let mut albums = vec![
        provider::SearchAlbum {
            uri: "spotify:album:one".into(),
            name: "All Killer No Filler".into(),
            artist: "Sum 41".into(),
            year: None,
            image_url: None,
            album_type: Some("Album".into()),
            track_count: 2,
            in_library: false,
        },
        provider::SearchAlbum {
            uri: "spotify:album:two".into(),
            name: "Chuck".into(),
            artist: "Sum 41".into(),
            year: None,
            image_url: None,
            album_type: Some("Album".into()),
            track_count: 1,
            in_library: false,
        },
    ];

    mark_album_membership(&library, &SpotifyLibraryState::default(), &mut albums);

    assert!(!albums[0].in_library);
    assert!(!albums[1].in_library);

    library.add(metadata_track(
        "spotify:track:two",
        "Rock",
        "Sum 41",
        "All Killer No Filler",
    ));
    mark_album_membership(&library, &SpotifyLibraryState::default(), &mut albums);

    assert!(albums[0].in_library);
}

#[test]
fn track_rows_reflect_library_track_identity() {
    let mut library = Library::new();
    library.add(metadata_track(
        "spotify:track:one",
        "Rock",
        "Artist",
        "Album",
    ));
    let mut tracks = vec![
        provider::SearchTrack {
            uri: "spotify:track:one".into(),
            name: "One".into(),
            artist: "Artist".into(),
            alb: "Album".into(),
            duration_secs: 1,
            image_url: None,
            album_uri: Some("spotify:album:one".into()),
            in_library: false,
        },
        provider::SearchTrack {
            uri: "spotify:track:two".into(),
            name: "Two".into(),
            artist: "Artist".into(),
            alb: "Album".into(),
            duration_secs: 1,
            image_url: None,
            album_uri: Some("spotify:album:one".into()),
            in_library: true,
        },
    ];

    mark_track_membership(&library, &SpotifyLibraryState::default(), &mut tracks);

    assert!(tracks[0].in_library);
    assert!(!tracks[1].in_library);
}

#[test]
fn sync_progress_is_section_weighted_and_never_moves_backwards() {
    let mut progress = SyncProgressState::default();
    let first = progress.update(&SyncBatch {
        track_count: 2,
        done: 1,
        total: Some(2),
        section: provider::LibraryKind::Albums,
    });
    let second = progress.update(&SyncBatch {
        track_count: 0,
        done: 0,
        total: None,
        section: provider::LibraryKind::Albums,
    });

    assert_eq!(first.tracks, 2);
    assert!((first.fraction - 0.3).abs() < f64::EPSILON);
    assert_eq!(second.fraction, first.fraction);
}

#[test]
fn spotify_account_reconciliation_migrates_legacy_ids_and_resets_true_mismatches() {
    let profile = retune_spotify::client::Profile {
        id: "legacy-profile".into(),
        account_id: Some("immutable-account".into()),
        product: None,
    };
    let mut legacy = SpotifyLibraryState {
        account_id: "legacy-profile".into(),
        complete: true,
        ..SpotifyLibraryState::default()
    };
    legacy
        .saved_tracks
        .insert("spotify:track:one".into(), Some(1));

    let (migrated, changed) = reconcile_spotify_account(legacy, &profile).unwrap();
    assert!(!changed);
    assert_eq!(migrated.account_id, "immutable-account");
    assert!(migrated.saved_tracks.contains_key("spotify:track:one"));

    let (reset, changed) = reconcile_spotify_account(
        SpotifyLibraryState {
            account_id: "another-account".into(),
            complete: true,
            ..SpotifyLibraryState::default()
        },
        &profile,
    )
    .unwrap();
    assert!(changed);
    assert_eq!(reset.account_id, "immutable-account");
    assert!(!reset.complete);

    let missing = retune_spotify::client::Profile {
        id: "profile".into(),
        account_id: None,
        product: None,
    };
    assert!(reconcile_spotify_account(reset, &missing).is_err());
}

#[test]
fn partial_completion_records_the_sync_without_marking_it_complete() {
    let mut settings = Settings::default();
    assert!(!record_full_sync(&mut settings, true, 42));
    assert_eq!(settings.last_full_sync, Some(42));
    assert!(!settings.spotify_sync_completed);

    assert!(record_full_sync(&mut settings, false, 43));
    assert_eq!(settings.last_full_sync, Some(43));
    assert!(settings.spotify_sync_completed);
}

#[test]
fn sync_schedule_uses_daily_deadline_and_authoritative_cooldown() {
    let mut settings = Settings::default();
    assert!(record_sync_schedule(&mut settings, false, 1_000, None));
    assert_eq!(settings.next_spotify_sync, Some(1_000 + 24 * 60 * 60));

    let future = settings.next_spotify_sync;
    assert!(!record_sync_schedule(&mut settings, true, 1_100, None,));
    assert_eq!(settings.next_spotify_sync, Some(1_100 + 24 * 60 * 60));
    assert_eq!(settings.last_full_sync, Some(1_100));
    assert_ne!(settings.next_spotify_sync, future);

    record_sync_schedule(&mut settings, true, 1_100, Some(1_200));
    assert_eq!(settings.next_spotify_sync, Some(1_200));
    record_sync_schedule(&mut settings, true, 1_300, Some(1_200));
    assert_eq!(settings.next_spotify_sync, Some(1_300 + 24 * 60 * 60));

    let mut unscheduled = Settings::default();
    record_sync_schedule(&mut unscheduled, true, 2_000, None);
    assert_eq!(unscheduled.next_spotify_sync, Some(2_000 + 24 * 60 * 60));
}

#[test]
fn lastfm_profile_is_account_bound_and_survives_toggles() {
    let mut settings = Settings::default();
    crate::settings::reconcile_lastfm_scrobbling_profile(&mut settings, "first-user", 10);
    assert_eq!(
        settings.lastfm_scrobbling_profile,
        Some(LastFmScrobblingProfile {
            username: "first-user".into(),
            started_at: 10,
        })
    );
    settings.lastfm_scrobbling = false;
    crate::settings::reconcile_lastfm_scrobbling_profile(&mut settings, "first-user", 20);
    assert_eq!(
        settings
            .lastfm_scrobbling_profile
            .as_ref()
            .unwrap()
            .started_at,
        10
    );
    crate::settings::reconcile_lastfm_scrobbling_profile(&mut settings, "second-user", 30);
    assert_eq!(
        settings.lastfm_scrobbling_profile,
        Some(LastFmScrobblingProfile {
            username: "second-user".into(),
            started_at: 30,
        })
    );
}
