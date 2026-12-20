use retune_app::{
    lastfm::{
        history::ParsedRecentTracksPage,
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
    fn ensure_allowed(&self) -> Result<(), String> {
        Ok(())
    }
    fn mark_recovery_required(&self) {
        panic!("unexpected library write failure")
    }
}
#[derive(Clone, Default)]
struct Writes(Arc<Mutex<Vec<u32>>>);
impl OverlayStore for Writes {
    type Error = String;
    fn load(&self) -> Result<Option<Library>, String> {
        Ok(None)
    }
    fn save(&self, library: &Library) -> Result<(), String> {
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
        change: impl FnOnce(&mut LastFmSyncState) -> Result<(), String> + Send,
    ) -> Result<(), String> {
        let mut current = self.state.lock().unwrap();
        let mut next = current.as_ref().clone();
        change(&mut next)?;
        if next.journal.is_none() && self.fail_checkpoint.swap(false, Ordering::SeqCst) {
            return Err("checkpoint interrupted".into());
        }
        *current = Arc::new(next);
        Ok(())
    }
    async fn mappings(&self, _: &str, _: Option<&str>) -> Result<LastFmMappings, String> {
        Ok(LastFmMappings {
            track_mappings: [(
                source_id("Artist", "Album", "Song"),
                "spotify:track:one".into(),
            )]
            .into(),
            ..Default::default()
        })
    }
    async fn refresh(&self, _: &str, _: Option<&str>) -> Result<(), String> {
        panic!("interrupted transaction cannot publish review")
    }
}
impl ReceiptHost for Host {
    async fn accounts(&self) -> (Option<String>, Option<String>) {
        let switched = self.change_user.load(Ordering::SeqCst) && self.ledger.try_lock().is_err();
        (Some(if switched { "other" } else { "user" }.into()), None)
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
    ) -> Result<(), String> {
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

    assert!(apply().await.unwrap_err().contains("Accounts changed"));
    assert!(host.committed().await.journal.is_none());
    assert!(writes.0.lock().unwrap().is_empty());
    host.change_user.store(false, Ordering::SeqCst);

    assert_eq!(apply().await.unwrap_err(), "checkpoint interrupted");
    let interrupted = host.committed().await;
    assert!(interrupted.journal.is_some());
    assert_eq!(interrupted.synced_through, Some(10));
    assert_eq!(*writes.0.lock().unwrap(), vec![3]);
    assert!(host.pruned.lock().unwrap().is_empty());
    assert!(host.store.read_manifest(&session).unwrap().is_some());
    assert!(apply().await.unwrap_err().contains("pending"));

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
    assert_eq!(*writes.0.lock().unwrap(), vec![3]);
    assert_eq!(*host.pruned.lock().unwrap(), vec![Some(20)]);
    assert_eq!(
        host.store.read_manifest(&session).unwrap().is_none(),
        journal_start == 10
    );
}
