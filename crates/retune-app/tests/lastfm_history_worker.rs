use retune_app::lastfm::{
    download::PageSource,
    history::ParsedRecentTracksPage,
    history_worker::{drive_history, resume_history, HistoryHost, HistoryResume},
    page_window::{FetchFailure, SourcePageFetchResult},
    reconciliation::ImportOwnerPhase,
    review::model::{ImportPhase, LastFmImportSessionV2},
};
use std::sync::{Arc, Mutex};
#[derive(Clone)]
struct History {
    session: Arc<Mutex<LastFmImportSessionV2>>,
    calls: Arc<Mutex<Vec<String>>>,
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
    let host = History {
        session: Arc::new(Mutex::new(LastFmImportSessionV2::new(
            "user".into(),
            "account".into(),
            100,
        ))),
        calls: Arc::default(),
    };
    drive_history(
        &host,
        &host,
        "user",
        || async {
            let mut s = host.session.lock().unwrap();
            assert_eq!(s.phase, ImportPhase::Aggregating);
            assert!(s.retryable_error.is_none());
            s.phase = ImportPhase::Review;
            host.calls.lock().unwrap().push("aggregate".into());
            Ok(())
        },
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
        ["wait", "cache 2", "cache 1", "aggregate"]
    );
}

#[tokio::test]
async fn aggregation_resumes_only_for_the_live_owner() {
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
    for identity in [Err("offline".into()), Ok("other".into())] {
        assert!(matches!(
            resume_history(Some(ImportOwnerPhase::from(&session)), async { identity }).await,
            HistoryResume::Suspend
        ));
    }
    assert!(matches!(
        resume_history(Some(ImportOwnerPhase::from(&session)), async {
            Ok("user".into())
        })
        .await,
        HistoryResume::Run(_)
    ));
}

#[tokio::test]
async fn late_window_cannot_write_to_replacement_with_same_cutoff_and_user() {
    let old = LastFmImportSessionV2::new("user".into(), "account".into(), 100);
    let host = History {
        session: Arc::new(Mutex::new(old.clone())),
        calls: Arc::default(),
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
