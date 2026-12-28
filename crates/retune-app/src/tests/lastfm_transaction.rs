use crate::message::UserMessage;
use crate::{
    lastfm::{
        download::{download, DownloadHost, PageSource},
        history::ParsedRecentTracksPage,
        page_window::{FetchFailure, SourcePageFetchResult},
        reconciliation::AcceptedScrobbleReceipt,
        review::{
            model::{LastFmMappings, ParsedScrobble},
            source_id,
        },
        storage::{incremental_cache_session, model::LastFmSyncState, ImportSessionStore},
        sync::{incremental_cache_id, IncrementalRange},
        transaction::*,
    },
    persistence::{LibraryState, OverlayStore, WritePolicy},
};
use retune_core::model::{Library, NewTrack, SourceId};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use tokio::sync::{Mutex as Gate, MutexGuard};

#[derive(Default)]
struct Policy;
impl WritePolicy for Policy {
    fn ensure_allowed(&self) -> Result<(), UserMessage> {
        Ok(())
    }
    fn mark_recovery_required(&self) {
        panic!("unexpected library write failure")
    }
}
#[derive(Clone, Default)]
struct Writes(Arc<Mutex<Vec<u32>>>);
impl OverlayStore for Writes {
    type Error = UserMessage;
    fn load(&self) -> Result<Option<Library>, UserMessage> {
        Ok(None)
    }
    fn save(&self, library: &Library) -> Result<(), UserMessage> {
        self.0.lock().unwrap().push(library.tracks()[0].play_count);
        Ok(())
    }
}
struct Host {
    gate: Gate<()>,
    ledger: Gate<()>,
    store: ImportSessionStore,
    state: Mutex<Arc<LastFmSyncState>>,
    fail_checkpoint: AtomicBool,
    change_user: AtomicBool,
    pruned: Mutex<Vec<Option<u64>>>,
}
impl SyncHost for Host {
    fn gate(&self) -> &Gate<()> {
        &self.gate
    }
    fn store(&self) -> &ImportSessionStore {
        &self.store
    }
    fn now(&self) -> u64 {
        30
    }
    async fn committed(&self) -> Arc<LastFmSyncState> {
        self.state.lock().unwrap().clone()
    }
    async fn mutate(
        &self,
        change: impl FnOnce(&mut LastFmSyncState) -> Result<(), UserMessage> + Send,
    ) -> Result<(), UserMessage> {
        let mut current = self.state.lock().unwrap();
        let mut next = current.as_ref().clone();
        change(&mut next)?;
        if next.journal.is_none() && self.fail_checkpoint.swap(false, Ordering::SeqCst) {
            return Err("checkpoint interrupted".into());
        }
        *current = Arc::new(next);
        Ok(())
    }
    async fn mappings(&self, _: &str, _: Option<&str>) -> Result<LastFmMappings, UserMessage> {
        Ok(LastFmMappings {
            track_mappings: [(
                source_id("Artist", "Album", "Song"),
                "spotify:track:one".into(),
            )]
            .into(),
            ..Default::default()
        })
    }
    async fn refresh(&self, _: &str, _: Option<&str>) -> Result<(), UserMessage> {
        panic!("interrupted transaction cannot publish review")
    }
}
impl ReceiptHost for Host {
    async fn accounts(&self) -> (Option<String>, Option<String>) {
        let switched = self.change_user.load(Ordering::SeqCst) && self.ledger.try_lock().is_err();
        (Some(if switched { "other" } else { "user" }.into()), None)
    }
    async fn lock_activation(&self) -> impl Send + '_ {
        self.ledger.lock().await
    }
    async fn settle_and_lock(&self) -> MutexGuard<'_, ()> {
        self.ledger.lock().await
    }
    async fn receipts(&self) -> Arc<Vec<AcceptedScrobbleReceipt>> {
        Arc::default()
    }
    async fn prune(
        &self,
        _: &[AcceptedScrobbleReceipt],
        through: Option<u64>,
    ) -> Result<(), UserMessage> {
        assert!(self.ledger.try_lock().is_err());
        let state = self.committed().await;
        assert!(state.journal.is_none() && state.active.is_none());
        assert_eq!(state.synced_through, through);
        self.pruned.lock().unwrap().push(through);
        Ok(())
    }
}

#[tokio::test]
async fn account_switch_then_interrupted_checkpoint_recovers_once_without_desktop() {
    interrupted_recovery(10).await;
}

#[tokio::test]
async fn recovery_preserves_cache_for_another_window_with_the_same_end() {
    interrupted_recovery(9).await;
}

async fn interrupted_recovery(journal_start: u64) {
    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    let mut state = LastFmSyncState {
        lastfm_username: Some("user".into()),
        synced_through: Some(10),
        active: Some(IncrementalRange {
            from: 10,
            to: 20,
            query_from: 9,
            query_to: 21,
            next_page: 1,
            total_pages: Some(1),
            cache_id: incremental_cache_id("user", 10, 20),
            ..Default::default()
        }),
        ..Default::default()
    };
    let session = incremental_cache_session(&state, "user").unwrap();
    store
        .write_page(
            &session,
            &ParsedRecentTracksPage {
                page: 1,
                total_pages: Some(1),
                tracks: (11..14)
                    .map(|timestamp| ParsedScrobble {
                        artist: "Artist".into(),
                        album: "Album".into(),
                        track: "Song".into(),
                        timestamp,
                    })
                    .collect(),
                ..Default::default()
            },
        )
        .unwrap();
    let range = state.active.as_mut().unwrap();
    range.next_page = 0;
    range.downloaded_pages = 1;
    let host = Host {
        gate: Gate::new(()),
        ledger: Gate::new(()),
        store,
        state: Mutex::new(Arc::new(state)),
        fail_checkpoint: true.into(),
        change_user: true.into(),
        pruned: Mutex::default(),
    };
    let mut catalog = Library::new();
    catalog.add(NewTrack {
        uri: "spotify:track:one".into(),
        source: SourceId::Music,
        ..Default::default()
    });
    let writes = Writes::default();
    let library = LibraryState::<_, Policy>::new(catalog, writes.clone());
    let apply = || apply_completed_range(&library, &host, &host, "user");

    assert!(apply()
        .await
        .unwrap_err()
        .message
        .contains("Accounts changed"));
    assert!(host.committed().await.journal.is_none());
    assert!(writes.0.lock().unwrap().is_empty());
    host.change_user.store(false, Ordering::SeqCst);

    assert_eq!(apply().await.unwrap_err().message, "checkpoint interrupted");
    let interrupted = host.committed().await;
    assert!(interrupted.journal.is_some());
    assert_eq!(interrupted.synced_through, Some(10));
    assert_eq!(*writes.0.lock().unwrap(), vec![3]);
    assert!(host.pruned.lock().unwrap().is_empty());
    assert!(host.store.read_manifest(&session).unwrap().is_some());
    assert!(apply().await.unwrap_err().message.contains("pending"));

    // Simulate a saved journal for [9,20) alongside a valid [10,20) cache.
    if journal_start != 10 {
        host.mutate(|sync| {
            sync.synced_through = Some(journal_start);
            sync.journal.as_mut().unwrap().checkpoint_before = Some(journal_start);
            Ok(())
        })
        .await
        .unwrap();
    }
    for _ in 0..2 {
        recover_pending_journal(&library, &host, &host)
            .await
            .unwrap();
    }
    // Reassert durability of the after-image once. A second recovery must
    // neither rewrite it again nor apply the three plays a second time.
    assert_eq!(*writes.0.lock().unwrap(), vec![3, 3]);
    assert_eq!(library.read_snapshot().tracks()[0].play_count, 3);
    assert_eq!(*host.pruned.lock().unwrap(), vec![Some(20)]);
    assert_eq!(
        host.store.read_manifest(&session).unwrap().is_none(),
        journal_start == 10
    );
}

impl DownloadHost for Host {
    async fn problem(&self, message: Option<UserMessage>) -> Result<(), UserMessage> {
        self.mutate(|s| {
            s.sync_problem = message;
            Ok(())
        })
        .await
    }
    async fn suspend(&self) -> Result<(), UserMessage> {
        panic!("unexpected suspension")
    }
}

fn window() -> IncrementalRange {
    IncrementalRange {
        from: 10,
        to: 20,
        query_from: 9,
        query_to: 21,
        next_page: 1,
        cache_id: incremental_cache_id("user", 10, 20),
        ..Default::default()
    }
}

fn download_host(dir: &tempfile::TempDir) -> Host {
    Host {
        gate: Gate::new(()),
        ledger: Gate::new(()),
        store: ImportSessionStore::new(dir.path()),
        state: Mutex::new(Arc::new(LastFmSyncState {
            lastfm_username: Some("user".into()),
            synced_through: Some(10),
            active: Some(window()),
            ..Default::default()
        })),
        fail_checkpoint: false.into(),
        change_user: false.into(),
        pruned: Mutex::default(),
    }
}

#[derive(Clone, Default)]
struct Pages {
    calls: Arc<Mutex<Vec<u32>>>,
    waits: Arc<Mutex<usize>>,
}
impl PageSource for Pages {
    async fn fetch(&self, user: &str, page: u32, from: u64, to: u64) -> SourcePageFetchResult {
        assert_eq!((user, from, to), ("user", 9, 21));
        let mut calls = self.calls.lock().unwrap();
        calls.push(page);
        if (page == 1 && calls.len() == 1)
            || (page == 2 && calls.iter().filter(|n| **n == 2).count() == 1)
        {
            return Err(FetchFailure::Retryable("retry".into()));
        }
        Ok(ParsedRecentTracksPage {
            page,
            total_pages: Some(3),
            tracks: vec![ParsedScrobble {
                artist: "Artist".into(),
                album: "Album".into(),
                track: page.to_string(),
                timestamp: 14 - u64::from(page),
            }],
            ..Default::default()
        })
    }
    async fn wait(&self, _: &str) -> Result<(), UserMessage> {
        let mut waits = self.waits.lock().unwrap();
        *waits += 1;
        if *waits == 2 {
            return Err("disconnected".into());
        }
        Ok(())
    }
}

#[tokio::test]
async fn interrupted_window_resumes_the_unacknowledged_suffix_after_a_probe_retry() {
    let dir = tempfile::tempdir().unwrap();
    let host = download_host(&dir);
    let source = Pages::default();
    assert_eq!(
        download(&host, &source, "user", &window())
            .await
            .unwrap_err()
            .message,
        "disconnected"
    );
    let saved = host.committed().await;
    let cursor = saved.active.as_ref().unwrap();
    assert_eq!((cursor.downloaded_pages, cursor.next_page), (1, 2));
    assert_eq!(
        saved
            .sync_problem
            .as_ref()
            .map(|problem| problem.message.as_str()),
        Some("disconnected")
    );
    download(&host, &source, "user", cursor).await.unwrap();
    let state = host.committed().await;
    let events = read_incremental_events(host.store(), &state, "user")
        .await
        .unwrap();
    assert_eq!(
        events.iter().map(|e| e.timestamp).collect::<Vec<_>>(),
        [11, 12, 13]
    );
    assert_eq!(
        source
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|n| **n == 3)
            .count(),
        1
    );
}

#[tokio::test]
async fn a_stale_page_cannot_advance_a_replacement_window() {
    let dir = tempfile::tempdir().unwrap();
    let host = download_host(&dir);
    let old = IncrementalRange {
        total_pages: Some(1),
        ..window()
    };
    let replacement = IncrementalRange {
        to: 21,
        query_to: 22,
        cache_id: incremental_cache_id("user", 10, 21),
        ..old.clone()
    };
    host.mutate(|s| {
        s.active = Some(replacement.clone());
        Ok(())
    })
    .await
    .unwrap();
    let parsed = ParsedRecentTracksPage {
        page: 1,
        total_pages: Some(1),
        ..Default::default()
    };
    assert!(
        crate::lastfm::download::checkpoint_page(&host, "user", &old, 1, parsed)
            .await
            .is_err()
    );
    let state = host.committed().await;
    assert_eq!(state.active.as_ref(), Some(&replacement));
    let session = incremental_cache_session(&state, "user").unwrap();
    assert!(host.store.read_manifest(&session).unwrap().is_none());
}

#[derive(Clone)]
struct Probe(ParsedRecentTracksPage);
impl PageSource for Probe {
    async fn fetch(&self, _: &str, _: u32, _: u64, _: u64) -> SourcePageFetchResult {
        Ok(self.0.clone())
    }
    async fn wait(&self, _: &str) -> Result<(), UserMessage> {
        panic!("unexpected retry")
    }
}

#[tokio::test]
async fn only_a_confirmed_empty_probe_can_finish_without_a_page_cache() {
    let empty = ParsedRecentTracksPage {
        page: 1,
        total_pages: Some(1),
        total: Some(0),
        ..Default::default()
    };
    for (page, cached) in [
        (empty.clone(), false),
        (
            ParsedRecentTracksPage {
                total: None,
                ..empty.clone()
            },
            true,
        ),
        (
            ParsedRecentTracksPage {
                skipped_undated: 1,
                ..empty.clone()
            },
            true,
        ),
        (
            ParsedRecentTracksPage {
                tracks: vec![ParsedScrobble {
                    artist: "Artist".into(),
                    album: "Album".into(),
                    track: "Song".into(),
                    timestamp: 11,
                }],
                ..empty
            },
            true,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let host = download_host(&dir);
        let rows = page.tracks.len();
        download(&host, &Probe(page), "user", &window())
            .await
            .unwrap();
        let state = host.committed().await;
        let session = incremental_cache_session(&state, "user").unwrap();
        assert_eq!(session.next_page, 0);
        assert_eq!(session.downloaded_pages, u32::from(cached));
        assert_eq!(
            host.store.read_manifest(&session).unwrap().is_some(),
            cached
        );
        assert_eq!(
            read_incremental_events(host.store(), &state, "user")
                .await
                .unwrap()
                .len(),
            rows
        );
    }
}

#[tokio::test]
async fn switching_back_while_activation_waits_preserves_the_old_cache_and_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let host = download_host(&dir);
    let id = incremental_cache_id("other", 10, 20);
    host.mutate(|s| {
        s.lastfm_username = Some("other".into());
        s.active.as_mut().unwrap().cache_id = id.clone();
        Ok(())
    })
    .await
    .unwrap();
    let before = host.committed().await;
    let path = host.store.cache_path(&id).unwrap();
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("sentinel"), b"pending").unwrap();
    let library = LibraryState::<_, Policy>::new(Library::new(), Writes::default());
    let source = Pages::default();
    let gate = host.gate.lock().await;
    let run = crate::lastfm::download::run(&library, &host, &host, &source, "user");
    tokio::pin!(run);
    // Poll once through the initial account check to the contended gate.
    tokio::select! {biased;
    result=&mut run=>panic!("unexpected early completion: {result:?}"),
    _=std::future::ready(())=>{}
    }
    host.change_user.store(true, Ordering::SeqCst);
    drop(gate);
    assert!(run.await.unwrap_err().message.contains("account changed"));
    assert_eq!(host.committed().await, before);
    assert_eq!(std::fs::read(path.join("sentinel")).unwrap(), b"pending");
}
