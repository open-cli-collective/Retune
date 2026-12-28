use crate::message::UserMessage;
use crate::{
    lastfm::{
        deferred::{save_or_postpone, send_waiting, ResendHost, SaveHost, UpstreamHost},
        review::{model::*, snapshot_cache_id},
        storage::{model::LastFmSyncState, DeferredSaves, ImportStorage, LASTFM_SYNC_VERSION},
    },
    persistence::{LibraryState, OverlayStore, WritePolicy},
};
use retune_core::model::{Library, NewTrack};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

struct Policy;
impl WritePolicy for Policy {
    fn ensure_allowed(&self) -> Result<(), UserMessage> {
        Ok(())
    }
    fn mark_recovery_required(&self) {
        panic!("unexpected write failure")
    }
}

#[derive(Clone)]
struct Memory;
impl OverlayStore for Memory {
    type Error = UserMessage;
    fn load(&self) -> Result<Option<Library>, UserMessage> {
        Ok(None)
    }
    fn save(&self, _: &Library) -> Result<(), UserMessage> {
        Ok(())
    }
}

/// Spotify and the connected account, without a window, provider or runtime.
#[derive(Default)]
struct Spotify {
    account: Mutex<String>,
    limited: Mutex<bool>,
    /// Answers for the next saves. Everything else succeeds.
    answers: Mutex<Vec<Result<(), ApplyFailure>>>,
    received: Mutex<Vec<u32>>,
    review: Option<Arc<LastFmImportSessionV2>>,
}

fn limit() -> ApplyFailure {
    ApplyFailure {
        code: ApplyFailureCode::SpotifyRateLimited,
        retry_at: Some(500),
        ..ApplyFailure::apply_failed("limited")
    }
}

impl SaveHost for Spotify {
    type Account = String;
    fn limit(&self) -> Result<Option<ApplyFailure>, UserMessage> {
        Ok(self.limited.lock().unwrap().then(limit))
    }
    async fn save(&self, account: &mut String, plan: &ApplyPlan) -> Result<(), ApplyFailure> {
        assert_eq!(*account, plan.spotify_account_id);
        self.received.lock().unwrap().push(plan.batch_id);
        self.answers.lock().unwrap().pop().unwrap_or(Ok(()))
    }
}
impl UpstreamHost for Spotify {
    type Review = Arc<LastFmImportSessionV2>;
    async fn verify_accounts(
        &self,
        account: &String,
        plan: &ApplyPlan,
    ) -> Result<(), ApplyFailure> {
        if *account != plan.spotify_account_id {
            return Err("account changed".into());
        }
        Ok(())
    }
    async fn review(&self) -> Result<Option<Self::Review>, UserMessage> {
        Ok(self.review.clone())
    }
    fn now(&self) -> u64 {
        30
    }
}
impl ResendHost for Spotify {
    async fn lock_account(&self) -> (String, String) {
        let account = self.account.lock().unwrap().clone();
        (account.clone(), account)
    }
}

fn plan(batch_id: u32, account: &str) -> ApplyPlan {
    let uri = format!("spotify:track:{batch_id}");
    ApplyPlan {
        session_id: snapshot_cache_id("user", 42),
        lastfm_username: "user".into(),
        spotify_account_id: account.into(),
        batch_id,
        artist: "Artist".into(),
        album: "Album".into(),
        batch_source_ids: vec!["source".into()],
        committed_ids: vec!["source".into()],
        archive_batch: false,
        archive_remainder: false,
        options: PageOptions::default(),
        membership: ApplyMembership::Tracks(vec![uri.clone()]),
        updates: vec![],
        metadata_uris: vec![uri],
        mappings: vec![],
    }
}

fn library(tracks: u32) -> LibraryState<Memory, Policy> {
    let mut library = Library::new();
    library.upsert_all((1..=tracks).map(|id| NewTrack {
        uri: format!("spotify:track:{id}"),
        ..Default::default()
    }));
    LibraryState::new_with_restore_state(library, Memory, Arc::new(Policy))
}

/// What a restart does: read everything back from the data directory.
async fn start(dir: &Path) -> DeferredSaves<Policy> {
    let loaded = ImportStorage::new(dir).load().unwrap();
    assert_eq!(loaded.sync_state.sync_problem, None);
    assert!(loaded.sync_state.legacy_deferred_saves.is_empty());
    let waiting = DeferredSaves::new(Arc::new(Policy));
    waiting.install(loaded.deferred_saves).await;
    waiting
}

#[tokio::test]
async fn postponed_saves_survive_a_restart_and_send_once_for_their_account() {
    let dir = tempfile::tempdir().unwrap();
    let library = library(4);
    let waiting = start(dir.path()).await;
    let spotify = Spotify {
        account: Mutex::new("one".into()),
        limited: Mutex::new(true),
        ..Default::default()
    };
    for (id, account) in [(1, "two"), (2, "one"), (3, "one"), (4, "one")] {
        for _ in 0..2 {
            // Again after a crash that lost the job's checkpoint.
            save_or_postpone(
                &spotify,
                &library,
                &waiting,
                &mut account.into(),
                &plan(id, account),
            )
            .await
            .unwrap();
        }
    }
    let changed = save_or_postpone(
        &spotify,
        &library,
        &waiting,
        &mut "two".into(),
        &plan(2, "one"),
    )
    .await;
    assert_eq!(changed.unwrap_err().message.message, "account changed");
    assert_eq!(waiting.waiting(), 4);

    let waiting = start(dir.path()).await;
    assert_eq!(waiting.waiting(), 4);
    assert_eq!(send_waiting(&spotify, &waiting).await, Ok(0));
    assert!(spotify.received.lock().unwrap().is_empty());

    *spotify.limited.lock().unwrap() = false;
    spotify.answers.lock().unwrap().push(Err("refused".into()));
    assert_eq!(send_waiting(&spotify, &waiting).await, Ok(0));
    assert_eq!(send_waiting(&spotify, &waiting).await, Ok(3));
    assert_eq!(*spotify.received.lock().unwrap(), [2, 3, 4, 2]);

    let waiting = start(dir.path()).await;
    assert_eq!(send_waiting(&spotify, &waiting).await, Ok(0));
    *spotify.account.lock().unwrap() = "two".into();
    assert_eq!(send_waiting(&spotify, &waiting).await, Ok(1));
    assert_eq!(start(dir.path()).await.waiting(), 0);
}

#[tokio::test]
async fn a_limit_hit_while_saving_needs_details_for_every_new_track() {
    let dir = tempfile::tempdir().unwrap();
    let library = library(0);
    let waiting = start(dir.path()).await;
    let mut spotify = Spotify::default();
    let mut two = plan(1, "one");
    two.metadata_uris.push("spotify:track:2".into());
    spotify.answers.lock().unwrap().push(Err(limit()));
    let refused = save_or_postpone(&spotify, &library, &waiting, &mut "one".into(), &two).await;
    assert!(refused.unwrap_err().is_spotify_limit());
    assert_eq!(
        (waiting.waiting(), library.snapshot().tracks().len()),
        (0, 0)
    );

    let mut session = LastFmImportSessionV2::new("user".into(), "one".into(), 42);
    session.matches.insert(
        "source".into(),
        MatchResult {
            source_id: "source".into(),
            search_term: String::new(),
            confidence: None,
            selected_uri: None,
            candidates: Arc::new(vec![AlbumCandidate {
                artist: "Artist".into(),
                name: "Album".into(),
                track_uris: two.metadata_uris.clone(),
                track_names: vec!["First".into(), "Second".into()],
                ..Default::default()
            }]),
            track_matches: Default::default(),
        },
    );
    spotify.review = Some(Arc::new(session));
    spotify.answers.lock().unwrap().push(Err(limit()));
    save_or_postpone(&spotify, &library, &waiting, &mut "one".into(), &two)
        .await
        .unwrap();
    let names: Vec<_> = library
        .snapshot()
        .tracks()
        .iter()
        .map(|t| t.name.clone())
        .collect();
    assert_eq!(names, ["First", "Second"]);
    assert_eq!(waiting.waiting(), 1);

    // Other failures stay with the job.
    spotify.answers.lock().unwrap().push(Err("offline".into()));
    let failed = save_or_postpone(
        &spotify,
        &library,
        &waiting,
        &mut "one".into(),
        &plan(2, "one"),
    )
    .await;
    assert_eq!(failed.unwrap_err().message.message, "offline");
    assert_eq!(waiting.waiting(), 1);
}

#[tokio::test]
async fn saves_in_an_older_sync_file_move_once_even_if_interrupted() {
    let dir = tempfile::tempdir().unwrap();
    let sync = dir.path().join("lastfm-sync.json");
    let old = serde_json::to_vec(&LastFmSyncState {
        version: LASTFM_SYNC_VERSION,
        synced_through: Some(7),
        legacy_deferred_saves: vec![plan(1, "one"), plan(2, "one")],
        ..Default::default()
    })
    .unwrap();
    assert!(String::from_utf8_lossy(&old).contains("\"deferredSaves\":[{"));
    std::fs::write(&sync, &old).unwrap();
    assert_eq!(start(dir.path()).await.waiting(), 2);
    // The journal was written but the old list was not cleared yet.
    std::fs::write(&sync, &old).unwrap();
    let waiting = start(dir.path()).await;
    assert_eq!(waiting.waiting(), 2);
    let text = std::fs::read_to_string(&sync).unwrap();
    assert!(!text.contains("deferredSaves") && text.contains("\"syncedThrough\":7"));

    let spotify = Spotify {
        account: Mutex::new("one".into()),
        ..Default::default()
    };
    assert_eq!(send_waiting(&spotify, &waiting).await, Ok(2));
    assert_eq!(*spotify.received.lock().unwrap(), [1, 2]);
    assert_eq!(start(dir.path()).await.waiting(), 0);
}

/// Compare with the same writes at `c98258d`, where the waiting saves were
/// part of `lastfm-sync.json`.
#[tokio::test]
#[ignore = "release write cost of waiting saves"]
async fn audit_waiting_saves() {
    use std::{collections::BTreeSet, time::Instant};
    fn waiting_plan(i: usize) -> ApplyPlan {
        let ids: Vec<_> = (0..3).map(|k| format!("{:032x}", i * 3 + k)).collect();
        let artist = format!("Artist number {}", i % 3000);
        ApplyPlan {
            session_id: "0123456789abcdef0123456789abcdef".into(),
            lastfm_username: "listener".into(),
            spotify_account_id: "spotify-user-0001".into(),
            artist: artist.clone(),
            album: format!("Album title {i}"),
            batch_source_ids: vec![],
            committed_ids: ids.clone(),
            archive_batch: true,
            options: PageOptions {
                selected_track_ids: ids.into_iter().collect::<BTreeSet<_>>(),
                ..PageOptions::default()
            },
            membership: ApplyMembership::Album {
                uri: format!("spotify:album:{i:022}"),
                name: format!("Album title {i}"),
                artist,
            },
            metadata_uris: (0..3)
                .map(|k| format!("spotify:track:{:022}", i * 3 + k))
                .collect(),
            ..plan(i as u32, "")
        }
    }
    let median = |mut samples: Vec<f64>| {
        samples.sort_by(f64::total_cmp);
        samples[samples.len() / 2]
    };
    for count in [0, 100, 1_000, 5_000, 20_000] {
        let dir = tempfile::tempdir().unwrap();
        let sync = LastFmSyncState {
            version: LASTFM_SYNC_VERSION,
            legacy_deferred_saves: (0..count).map(waiting_plan).collect(),
            ..Default::default()
        };
        let files = ImportStorage::new(dir.path());
        files.sync.save(&sync).unwrap();
        let waiting = start(dir.path()).await;
        let start = Instant::now();
        let state = ImportStorage::new(dir.path()).load().unwrap().sync_state;
        let load = start.elapsed().as_secs_f64() * 1e3;
        let journal = dir.path().join("lastfm-deferred-saves.jsonl");
        let size = |path: &Path| std::fs::metadata(path).map_or(0, |file| file.len());
        let (mut add, mut send, mut checkpoint) = (vec![], vec![], vec![]);
        let before = size(&journal);
        for i in 0..25 {
            let next = waiting_plan(count + i);
            let start = Instant::now();
            waiting.add(next).await.unwrap();
            add.push(start.elapsed().as_secs_f64() * 1e3);
            let start = Instant::now();
            files.sync.save(&state.clone()).unwrap();
            checkpoint.push(start.elapsed().as_secs_f64() * 1e3);
        }
        let appended = (size(&journal) - before) / 25;
        for _ in 0..25 {
            let (id, _) = waiting.next("spotify-user-0001").await.unwrap();
            let start = Instant::now();
            waiting.remove(id).await.unwrap();
            send.push(start.elapsed().as_secs_f64() * 1e3);
        }
        println!(
            "WAITING={count} postpone={:.2}ms ({appended} B) sent={:.2}ms sync_checkpoint={:.2}ms ({} B) load={load:.2}ms",
            median(add),
            median(send),
            median(checkpoint),
            size(&dir.path().join("lastfm-sync.json")),
        );
    }
}
