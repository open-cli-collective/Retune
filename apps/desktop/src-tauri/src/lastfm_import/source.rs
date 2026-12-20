pub(crate) use retune_app::lastfm::review::normalize_for_match;
#[cfg(test)]
pub(crate) use retune_app::lastfm::review::{aggregate_scrobbles, source_id};
use std::{future::Future, sync::Arc};

use serde_json::Value;

#[cfg(test)]
use super::model::ParsedScrobble;
use super::model::RetryableError;
#[cfg(test)]
use super::model::{ImportPhase, LastFmImportSessionV2};
use super::Service;

#[cfg(test)]
use retune_app::lastfm::history::sort_scrobbles;
pub(super) use retune_app::lastfm::recent_tracks::parse_recent_tracks_page;

pub(super) use retune_app::lastfm::history_worker::SourceWindowOutcome;
#[cfg(test)]
pub(super) use retune_app::lastfm::history_worker::{source_runner_step, SourceRunnerStep};

#[cfg(test)]
pub(super) use retune_app::lastfm::page_window::source_page_window;
use retune_app::lastfm::page_window::{
    fetch_window, FetchFailure, SourcePageFetchResult, WindowFailure,
};

pub(super) async fn download_page_window<F, Fut>(
    service: Arc<Service>,
    next_page: u32,
    total_pages: u32,
    fetch: F,
) -> Result<SourceWindowOutcome, String>
where
    F: Fn(u32) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = SourcePageFetchResult> + Send + 'static,
{
    let checkpoint_service = Arc::clone(&service);
    let checkpoint = move |page, parsed| {
        let service = Arc::clone(&checkpoint_service);
        async move { service.checkpoint_page(page, parsed).await.map(|_| ()) }
    };
    let failure = match fetch_window(next_page, total_pages, fetch, checkpoint).await {
        Ok(pages) => return Ok(SourceWindowOutcome::Complete(pages)),
        Err(WindowFailure::Checkpoint(error)) => return Err(error),
        Err(WindowFailure::Fetch(failure)) => failure,
    };
    match failure {
        FetchFailure::AccountMismatch(_) => {
            service.suspend_for_account_mismatch().await?;
            Ok(SourceWindowOutcome::Suspended)
        }
        FetchFailure::Retryable(message) => {
            let attempt = service
                .snapshot_for_work()
                .await?
                .and_then(|s| {
                    s.retryable_error
                        .as_ref()
                        .filter(|e| e.retryable)
                        .map(|e| e.attempt.saturating_add(1))
                })
                .unwrap_or(1);
            service
                .set_retryable_error(Some(RetryableError {
                    message,
                    attempt,
                    retryable: true,
                }))
                .await?;
            Ok(SourceWindowOutcome::Retryable)
        }
        FetchFailure::Permanent(message) => {
            service
                .set_retryable_error(Some(RetryableError {
                    message: message.clone(),
                    attempt: 0,
                    retryable: false,
                }))
                .await?;
            Err(message)
        }
    }
}

pub(super) async fn fetch_source_page(
    lastfm: &Arc<crate::lastfm::Service>,
    username: &str,
    generation: u64,
    page: u32,
    from: u64,
    history_to: u64,
) -> SourcePageFetchResult {
    match lastfm
        .import_recent_tracks_page(username, generation, page, from, history_to)
        .await
    {
        Ok(payload) => parse_recent_tracks_page(&payload).map_err(FetchFailure::Permanent),
        Err(error) if error.account_mismatch => Err(FetchFailure::AccountMismatch(error.message)),
        Err(error) if error.retryable => Err(FetchFailure::Retryable(error.message)),
        Err(error) => Err(FetchFailure::Permanent(error.message)),
    }
}

#[cfg(test)]
pub(super) fn startup_resume_plan(
    session: Option<&LastFmImportSessionV2>,
) -> Option<(String, u64)> {
    session
        .filter(|session| {
            matches!(
                session.phase,
                ImportPhase::Downloading | ImportPhase::Aggregating
            )
        })
        .map(|session| (session.lastfm_username.clone(), session.history_to))
}

#[cfg(test)]
pub(super) fn startup_lastfm_identity_matches(
    session: &LastFmImportSessionV2,
    live_username: Option<&str>,
) -> bool {
    session.phase != ImportPhase::Aggregating
        || live_username == Some(session.lastfm_username.as_str())
}

struct HistoryWorker {
    lastfm: Arc<crate::lastfm::Service>,
    service: Arc<Service>,
    username: String,
    generation: u64,
}
impl retune_app::lastfm::history_worker::HistoryHost for HistoryWorker {
    type Snapshot = super::service::SessionSnapshot;
    async fn snapshot(&self) -> Result<Option<Self::Snapshot>, String> {
        self.service.snapshot_for_work().await
    }
    async fn probe(&self, cutoff: u64) -> Result<(), String> {
        let payload = fetch_import_page_with_retry(
            &self.lastfm,
            &self.service,
            &self.username,
            self.generation,
            1,
            cutoff,
        )
        .await?;
        let parsed = parse_recent_tracks_page(&payload)?;
        let total = parsed
            .total_pages
            .ok_or("Last.fm metadata did not include a total page count.")?;
        self.service
            .set_metadata(total, parsed.total.unwrap_or_default())
            .await?;
        Ok(())
    }
    async fn aggregate(&self) -> Result<(), String> {
        self.service
            .aggregate_cached(Some(self.lastfm.as_ref()))
            .await?;
        Ok(())
    }
    async fn download(
        &self,
        page: u32,
        total: u32,
        cutoff: u64,
    ) -> Result<SourceWindowOutcome, String> {
        let generation = self.generation;
        let connector = Arc::clone(&self.lastfm);
        let user: Arc<str> = Arc::from(self.username.as_str());
        download_page_window(Arc::clone(&self.service), page, total, move |page| {
            let lastfm = Arc::clone(&connector);
            let username = Arc::clone(&user);
            async move { fetch_source_page(&lastfm, &username, generation, page, 0, cutoff).await }
        })
        .await
    }
    async fn wait_retry(&self) -> Result<(), String> {
        if let Err(error) = self
            .lastfm
            .wait_for_import_retry(
                &self.username,
                self.generation,
                crate::lastfm::import_retry_delay(usize::MAX),
            )
            .await
        {
            self.service.suspend_for_account_mismatch().await?;
            return Err(error.message);
        }
        Ok(())
    }
    async fn failed(&self, message: String) {
        let _ = self
            .service
            .set_retryable_error(Some(RetryableError {
                message,
                attempt: 0,
                retryable: false,
            }))
            .await;
    }
}

pub(super) async fn run_import<F, Fut>(
    lastfm: Arc<crate::lastfm::Service>,
    service: Arc<Service>,
    username: String,
    progress: F,
) where
    F: FnMut() -> Fut + Send,
    Fut: Future<Output = ()> + Send,
{
    let generation = lastfm.import_generation();
    let worker = HistoryWorker {
        lastfm,
        service,
        username,
        generation,
    };
    retune_app::lastfm::history_worker::drive_history(&worker, progress).await;
}

async fn fetch_import_page_with_retry(
    lastfm: &Arc<crate::lastfm::Service>,
    service: &Service,
    username: &str,
    generation: u64,
    page: u32,
    history_to: u64,
) -> Result<Value, String> {
    loop {
        match lastfm
            .import_recent_tracks_page(username, generation, page, 0, history_to)
            .await
        {
            Ok(payload) => {
                service.set_retryable_error(None).await?;
                return Ok(payload);
            }
            Err(error) if error.account_mismatch => {
                service.suspend_for_account_mismatch().await?;
                return Err(error.message);
            }
            Err(error) if error.retryable => {
                let attempt = service
                    .snapshot_for_work()
                    .await?
                    .and_then(|snapshot| snapshot.session.retryable_error.clone())
                    .map(|error| error.attempt.saturating_add(1))
                    .unwrap_or(1);
                service
                    .set_retryable_error(Some(RetryableError {
                        message: error.message,
                        attempt,
                        retryable: true,
                    }))
                    .await?;
                if let Err(error) = lastfm
                    .wait_for_import_retry(
                        username,
                        generation,
                        crate::lastfm::import_retry_delay(usize::MAX),
                    )
                    .await
                {
                    service.suspend_for_account_mismatch().await?;
                    return Err(error.message);
                }
            }
            Err(error) => {
                service
                    .set_retryable_error(Some(RetryableError {
                        message: error.message.clone(),
                        attempt: 0,
                        retryable: false,
                    }))
                    .await?;
                return Err(error.message);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scrobble(artist: &str, album: &str, track: &str, timestamp: u64) -> ParsedScrobble {
        ParsedScrobble {
            artist: artist.into(),
            album: album.into(),
            track: track.into(),
            timestamp,
        }
    }

    #[test]
    fn aggregation_input_is_sorted_oldest_first_with_deterministic_ties() {
        let mut scrobbles = vec![
            scrobble("B", "Album", "Track", 20),
            scrobble("A", "Album", "Track", 10),
            scrobble("A", "Album", "Other", 10),
        ];
        sort_scrobbles(&mut scrobbles);
        assert_eq!(
            scrobbles
                .iter()
                .map(|row| (row.artist.clone(), row.track.clone(), row.timestamp))
                .collect::<Vec<_>>(),
            vec![
                ("A".to_owned(), "Other".to_owned(), 10),
                ("A".to_owned(), "Track".to_owned(), 10),
                ("B".to_owned(), "Track".to_owned(), 20),
            ]
        );
    }

    #[test]
    fn aggregation_handles_a_large_unique_input_with_indexed_rows() {
        const UNIQUE_SCROBBLES: usize = 50_000;
        let scrobbles = (0..UNIQUE_SCROBBLES)
            .map(|index| scrobble("Artist", "Album", &format!("Track {index}"), index as u64))
            .collect::<Vec<_>>();
        let mut rows = Vec::new();

        aggregate_scrobbles(&mut rows, &scrobbles);

        assert_eq!(rows.len(), UNIQUE_SCROBBLES);
        assert_eq!(rows[0].track, "Track 0");
        assert_eq!(rows[UNIQUE_SCROBBLES - 1].track, "Track 49999");
    }

    #[test]
    fn source_runner_plans_probe_descending_pages_and_aggregate_without_cursor_advance() {
        let mut session = LastFmImportSessionV2::new_with_defaults(
            "user".into(),
            100,
            super::super::ImportDefaults::default(),
        );
        assert_eq!(source_runner_step(&session), SourceRunnerStep::Probe);

        session.total_pages = Some(3);
        session.next_page = 3;
        session.retryable_error = Some(RetryableError {
            message: "temporary".into(),
            attempt: 1,
            retryable: true,
        });
        assert_eq!(source_runner_step(&session), SourceRunnerStep::Page(3));
        assert_eq!(session.next_page, 3);
        assert_eq!(session.downloaded_pages, 0);

        session.downloaded_pages = 1;
        session.next_page = 2;
        assert_eq!(source_runner_step(&session), SourceRunnerStep::Page(2));
        session.downloaded_pages = 2;
        session.next_page = 1;
        assert_eq!(source_runner_step(&session), SourceRunnerStep::Page(1));
        session.downloaded_pages = 3;
        session.next_page = 0;
        assert_eq!(source_runner_step(&session), SourceRunnerStep::Aggregate);
    }

    #[test]
    fn source_page_windows_cover_full_and_tail_ranges() {
        assert_eq!(source_page_window(12, 12), vec![12, 11, 10, 9]);
        assert_eq!(source_page_window(3, 12), vec![3, 2, 1]);
        assert!(source_page_window(0, 12).is_empty());
    }

    #[test]
    fn startup_resume_plan_uses_the_persisted_source_identity_only() {
        let mut session = LastFmImportSessionV2::new_with_defaults(
            "fixed-user".into(),
            1786804381,
            super::super::ImportDefaults::default(),
        );
        assert_eq!(
            startup_resume_plan(Some(&session)),
            Some(("fixed-user".into(), 1786804381))
        );
        assert!(startup_lastfm_identity_matches(
            &session,
            Some("other-user")
        ));
        session.phase = ImportPhase::Aggregating;
        assert_eq!(
            startup_resume_plan(Some(&session)),
            Some(("fixed-user".into(), 1786804381))
        );
        assert!(startup_lastfm_identity_matches(
            &session,
            Some("fixed-user")
        ));
        assert!(!startup_lastfm_identity_matches(
            &session,
            Some("other-user")
        ));
        assert!(!startup_lastfm_identity_matches(&session, None));
        session.phase = ImportPhase::Review;
        assert_eq!(startup_resume_plan(Some(&session)), None);
        assert_eq!(startup_resume_plan(None), None);
    }
}
