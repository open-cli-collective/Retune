use retune_app::lastfm::{
    download::PageSource,
    history::ParsedRecentTracksPage,
    history_worker::{drive_history, resume_history, HistoryHost, HistoryResume},
    page_window::{FetchFailure, SourcePageFetchResult},
    publication::{publish_history, HistoryOwner, PublicationHost},
    reconciliation::ImportOwnerPhase,
    review::model::{ImportPhase, LastFmImportSessionV2, ParsedScrobble},
    storage::{cluster_store::ClusterStore, ImportSessionStore},
};
use std::sync::{Arc, Mutex};
#[derive(Clone)]
struct History {
    session: Arc<Mutex<LastFmImportSessionV2>>,
    calls: Arc<Mutex<Vec<String>>>,
    store: ImportSessionStore,
    gate: Arc<tokio::sync::Mutex<()>>,
    clusters: Arc<Mutex<ClusterStore>>,
}
impl HistoryHost for History {
    type Snapshot = Box<LastFmImportSessionV2>;
    async fn snapshot(&self) -> Result<Option<Self::Snapshot>, String> {
        Ok(Some(Box::new(self.session.lock().unwrap().clone())))
    }
    async fn update(
        &self,
        edit: impl FnOnce(&mut LastFmImportSessionV2) -> Result<(), String> + Send,
    ) -> Result<(), String> {
        edit(&mut self.session.lock().unwrap())
    }
    async fn cache(
        &self,
        before: Self::Snapshot,
        total: u32,
        parsed: ParsedRecentTracksPage,
    ) -> Result<(), String> {
        assert_eq!(before.next_page, parsed.page);
        assert_eq!(before.total_pages, Some(total));
        self.calls
            .lock()
            .unwrap()
            .push(format!("cache {}", parsed.page));
        self.store.write_page(&before, &parsed)
    }
}

impl HistoryOwner for History {
    async fn commit(
        &self,
        user: &str,
        write: impl std::future::Future<Output = Result<(), String>> + Send,
    ) -> Result<bool, String> {
        assert_eq!(user, "user");
        assert_eq!(self.session.lock().unwrap().phase, ImportPhase::Aggregating);
        write.await?;
        self.calls.lock().unwrap().push("commit".into());
        Ok(true)
    }
}
impl PublicationHost for History {
    fn history_store(&self) -> &ImportSessionStore {
        &self.store
    }
    async fn quarantine(&self, _: &ImportOwnerPhase, _: u64) -> Result<(), String> {
        panic!("unexpected quarantine")
    }
    async fn persistence_guard(&self) -> tokio::sync::OwnedMutexGuard<()> {
        self.gate.clone().lock_owned().await
    }
    async fn current_owner(&self) -> Option<ImportOwnerPhase> {
        Some(ImportOwnerPhase::from(&*self.session.lock().unwrap()))
    }
    fn clusters(&self) -> Arc<Mutex<ClusterStore>> {
        self.clusters.clone()
    }
    async fn refresh_backlog(&self, user: &str, account: Option<&str>) -> Result<(), String> {
        assert!(self.gate.try_lock().is_ok());
        assert_eq!((user, account), ("user", Some("account")));
        let session = self.session.lock().unwrap();
        assert!(!self.store.cache_path(&session.cache_id).unwrap().exists());
        assert_eq!(session.phase, ImportPhase::Review);
        assert!(session.retryable_error.is_none());
        assert_eq!(session.rows[0].play_count, 2);
        assert_eq!((session.rows[0].earliest, session.rows[0].latest), (1, 2));
        self.calls.lock().unwrap().push("refresh".into());
        Ok(())
    }
}
impl PageSource for History {
    async fn fetch(&self, user: &str, page: u32, from: u64, to: u64) -> SourcePageFetchResult {
        assert_eq!((user, from, to), ("user", 0, 100));
        let mut calls = self.calls.lock().unwrap();
        let retry = calls.is_empty();
        calls.push(format!("fetch {page}"));
        if retry {
            return Err(FetchFailure::Retryable("offline".into()));
        }
        Ok(ParsedRecentTracksPage {
            page,
            tracks: vec![ParsedScrobble {
                artist: "Artist".into(),
                album: "Album".into(),
                track: "Song".into(),
                timestamp: u64::from(page),
            }],
            total_pages: Some(2),
            ..Default::default()
        })
    }
    async fn wait(&self, _: &str) -> Result<(), String> {
        assert_eq!(
            self.session
                .lock()
                .unwrap()
                .retryable_error
                .as_ref()
                .unwrap()
                .attempt,
            1
        );
        self.calls.lock().unwrap().push("wait".into());
        Ok(())
    }
}
#[tokio::test]
async fn download_retries_before_aggregating_and_stops_in_review() {
    let dir = tempfile::tempdir().unwrap();
    let host = history_fixture(&dir);
    drive_history(
        &host,
        &host,
        "user",
        |snapshot| publish_history(&host, &host, snapshot),
        || std::future::ready(()),
    )
    .await
    .unwrap();
    let calls = host.calls.lock().unwrap();
    assert_eq!(&calls[..3], ["fetch 1", "wait", "fetch 1"]);
    assert_eq!(
        calls
            .iter()
            .filter(|s| !s.starts_with("fetch"))
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["wait", "cache 2", "cache 1", "commit", "refresh"]
    );
}

#[tokio::test]
async fn aggregation_resumes_unless_another_account_is_connected() {
    let mut session = LastFmImportSessionV2::new("user".into(), "account".into(), 100);
    let owner = || Some(ImportOwnerPhase::from(&session));
    assert!(matches!(
        resume_history(owner(), async {
            panic!("download checks identity at request time")
        })
        .await,
        HistoryResume::Run(_)
    ));
    session.phase = ImportPhase::Aggregating;
    assert!(matches!(
        resume_history(Some(ImportOwnerPhase::from(&session)), async {
            Ok("other".into())
        })
        .await,
        HistoryResume::Suspend
    ));
    for identity in [Err("offline".into()), Ok("user".into())] {
        assert!(matches!(
            resume_history(Some(ImportOwnerPhase::from(&session)), async { identity }).await,
            HistoryResume::Run(_)
        ));
    }
}

#[derive(Clone)]
struct Interrupted;
impl PageSource for Interrupted {
    async fn fetch(&self, _: &str, _: u32, _: u64, _: u64) -> SourcePageFetchResult {
        Err(FetchFailure::Retryable("offline".into()))
    }
    async fn wait(&self, _: &str) -> Result<(), String> {
        Err("Last.fm is disconnected.".into())
    }
}

#[tokio::test]
async fn an_interrupted_download_pauses_without_suspending() {
    let dir = tempfile::tempdir().unwrap();
    let host = history_fixture(&dir);
    drive_history(
        &host,
        &Interrupted,
        "user",
        |_| async { panic!("nothing to aggregate") },
        || std::future::ready(()),
    )
    .await
    .unwrap();
    let session = host.session.lock().unwrap();
    assert_eq!(session.phase, ImportPhase::Downloading);
    let error = session.retryable_error.as_ref().unwrap();
    assert_eq!(
        (error.message.as_str(), error.retryable),
        ("Last.fm is disconnected.", false)
    );
}

#[tokio::test]
async fn late_window_cannot_write_to_replacement_with_same_cutoff_and_user() {
    let old = LastFmImportSessionV2::new("user".into(), "account".into(), 100);
    let dir = tempfile::tempdir().unwrap();
    let host = History {
        session: Arc::new(Mutex::new(old.clone())),
        calls: Arc::default(),
        store: ImportSessionStore::new(dir.path()),
        gate: Arc::default(),
        clusters: Arc::default(),
    };
    let job = retune_app::lastfm::history_worker::HistoryDownload::new(&host, &old);
    host.session
        .lock()
        .unwrap()
        .cache_id
        .push_str("-replacement");
    let before = host.session.lock().unwrap().clone();
    for result in [
        Ok(ParsedRecentTracksPage {
            page: 1,
            total_pages: Some(1),
            ..Default::default()
        }),
        Err(FetchFailure::Retryable("late".into())),
        Err(FetchFailure::AccountMismatch("stale".into())),
    ] {
        assert!(job
            .window(1, 1, move |_| std::future::ready(result.clone()))
            .await
            .is_err());
        assert_eq!(*host.session.lock().unwrap(), before);
        assert!(host.calls.lock().unwrap().is_empty());
    }
}

fn history_fixture(dir: &tempfile::TempDir) -> History {
    History {
        session: Arc::new(Mutex::new(LastFmImportSessionV2::new(
            "user".into(),
            "account".into(),
            100,
        ))),
        calls: Arc::default(),
        store: ImportSessionStore::new(dir.path()),
        gate: Arc::default(),
        clusters: Arc::default(),
    }
}

#[tokio::test]
async fn late_aggregation_error_cannot_mark_a_restarted_download_or_rebound_account() {
    for rebind in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let host = history_fixture(&dir);
        host.session
            .lock()
            .unwrap()
            .record_history_metadata(0, 0)
            .unwrap();
        let mut replacement = host.session.lock().unwrap().clone();
        if rebind {
            replacement.spotify_account_id = Some("new-account".into());
        } else {
            replacement = LastFmImportSessionV2::new("user".into(), "account".into(), 100);
        }
        let outcome = drive_history(
            &host,
            &host,
            "user",
            |_| {
                *host.session.lock().unwrap() = replacement.clone();
                std::future::ready(Err("old worker failed".into()))
            },
            || std::future::ready(()),
        )
        .await;
        assert_eq!(*host.session.lock().unwrap(), replacement);
        assert!(outcome.is_err());
    }
}

#[tokio::test]
async fn rebound_spotify_account_cannot_be_aggregated_by_the_original_worker() {
    let dir = tempfile::tempdir().unwrap();
    let host = history_fixture(&dir);
    let mut switched = false;
    let result = drive_history(
        &host,
        &host,
        "user",
        |_| async { panic!("stale worker reached aggregation") },
        || {
            let mut s = host.session.lock().unwrap();
            if s.phase == ImportPhase::Aggregating && !switched {
                s.spotify_account_id = Some("new-account".into());
                switched = true;
            }
            std::future::ready(())
        },
    )
    .await;
    assert!(switched && result.is_err());
    let saved = host.session.lock().unwrap();
    assert_eq!(saved.phase, ImportPhase::Aggregating);
    assert!(saved.retryable_error.is_none());
}
