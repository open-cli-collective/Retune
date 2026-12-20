use retune_app::lastfm::{
    history_worker::{
        drive_history, resume_history, HistoryHost, HistoryResume, SourceWindowOutcome,
    },
    reconciliation::ImportOwnerPhase,
    review::model::{ImportPhase, LastFmImportSessionV2},
};
use std::sync::Mutex;

struct History {
    session: Mutex<LastFmImportSessionV2>,
    calls: Mutex<Vec<&'static str>>,
}
impl HistoryHost for History {
    type Snapshot = Box<LastFmImportSessionV2>;
    async fn snapshot(&self) -> Result<Option<Self::Snapshot>, String> {
        Ok(Some(Box::new(self.session.lock().unwrap().clone())))
    }
    async fn probe(&self, cutoff: u64) -> Result<(), String> {
        assert_eq!(cutoff, 100);
        self.calls.lock().unwrap().push("probe");
        self.session.lock().unwrap().record_history_metadata(1, 1)?;
        Ok(())
    }
    async fn download(
        &self,
        page: u32,
        total: u32,
        cutoff: u64,
    ) -> Result<SourceWindowOutcome, String> {
        assert_eq!((page, total, cutoff), (1, 1, 100));
        let mut calls = self.calls.lock().unwrap();
        let retry = !calls.contains(&"download");
        calls.push("download");
        if retry {
            return Ok(SourceWindowOutcome::Retryable);
        }
        self.session.lock().unwrap().phase = ImportPhase::Aggregating;
        Ok(SourceWindowOutcome::Complete(vec![1]))
    }
    async fn wait_retry(&self) -> Result<(), String> {
        self.calls.lock().unwrap().push("wait");
        Ok(())
    }
    async fn aggregate(&self) -> Result<(), String> {
        self.calls.lock().unwrap().push("aggregate");
        self.session.lock().unwrap().phase = ImportPhase::Review;
        Ok(())
    }
    async fn failed(&self, message: String) {
        panic!("{message}")
    }
}

#[tokio::test]
async fn download_retries_before_aggregating_and_stops_in_review() {
    let host = History {
        session: Mutex::new(LastFmImportSessionV2::new(
            "user".into(),
            "account".into(),
            100,
        )),
        calls: Mutex::new(vec![]),
    };
    drive_history(&host, || {
        host.calls.lock().unwrap().push("progress");
        std::future::ready(())
    })
    .await;
    assert_eq!(
        *host.calls.lock().unwrap(),
        [
            "probe",
            "progress",
            "download",
            "progress",
            "wait",
            "download",
            "progress",
            "aggregate",
            "progress"
        ]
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
