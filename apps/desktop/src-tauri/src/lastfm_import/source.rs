pub(crate) use retune_app::lastfm::review::normalize_for_match;
#[cfg(test)]
pub(crate) use retune_app::lastfm::review::{aggregate_scrobbles, source_id};
use std::{future::Future, sync::Arc};

#[cfg(test)]
use super::model::ImportPhase;
use super::model::{LastFmImportSessionV2, ParsedRecentTracksPage};
#[cfg(test)]
use super::model::{ParsedScrobble, RetryableError};
use super::Service;

#[cfg(test)]
use retune_app::lastfm::history::sort_scrobbles;
pub(super) use retune_app::lastfm::recent_tracks::parse_recent_tracks_page;

#[cfg(test)]
pub(super) use retune_app::lastfm::history_worker::SourceWindowOutcome;
#[cfg(test)]
pub(super) use retune_app::lastfm::history_worker::{source_runner_step, SourceRunnerStep};

#[cfg(test)]
pub(super) use retune_app::lastfm::page_window::source_page_window;
use retune_app::lastfm::page_window::{FetchFailure, SourcePageFetchResult};

#[cfg(test)]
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
    let snapshot = service.snapshot_for_work().await?.unwrap();
    history_worker::HistoryDownload::new(service.as_ref(), &snapshot)
        .window(next_page, total_pages, fetch)
        .await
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

use retune_app::lastfm::{
    download::PageSource,
    history_worker::{self, HistoryHost},
};
use std::time::Duration;
#[derive(Clone)]
pub(super) struct LastFmPageSource {
    pub(super) lastfm: Arc<crate::lastfm::Service>,
    pub(super) generation: u64,
    pub(super) delay: Duration,
}
impl PageSource for LastFmPageSource {
    async fn fetch(&self, user: &str, page: u32, from: u64, to: u64) -> SourcePageFetchResult {
        fetch_source_page(&self.lastfm, user, self.generation, page, from, to).await
    }
    async fn wait(&self, user: &str) -> Result<(), String> {
        self.lastfm
            .wait_for_import_retry(user, self.generation, self.delay)
            .await
            .map_err(|e| e.message)
    }
}

impl LastFmPageSource {
    pub(super) fn new(lastfm: Arc<crate::lastfm::Service>) -> Self {
        Self {
            generation: lastfm.import_generation(),
            lastfm,
            delay: crate::lastfm::import_retry_delay(usize::MAX),
        }
    }
}

impl HistoryHost for Service {
    type Snapshot = super::service::SessionSnapshot;
    async fn snapshot(&self) -> Result<Option<Self::Snapshot>, String> {
        self.snapshot_for_work().await
    }
    async fn update(
        &self,
        edit: impl FnOnce(&mut LastFmImportSessionV2) -> Result<(), String> + Send,
    ) -> Result<(), String> {
        self.mutate_session(|current| {
            let mut session = current.ok_or("No Last.fm import session is active.")?;
            edit(&mut session)?;
            Ok((Some(session), ()))
        })
        .await
    }
    async fn cache(
        &self,
        mut before: Self::Snapshot,
        total: u32,
        parsed: ParsedRecentTracksPage,
    ) -> Result<(), String> {
        if before.total_pages.is_none() {
            Arc::make_mut(&mut before.session).total_pages = Some(total);
        }
        let store = self.store.clone();
        tauri::async_runtime::spawn_blocking(move || store.write_page(&before, &parsed))
            .await
            .map_err(|_| "Last.fm import cache task stopped.".to_string())?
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
    let source = LastFmPageSource::new(lastfm.clone());
    if let Err(error) = history_worker::drive_history(
        service.as_ref(),
        &source,
        &username,
        |snapshot| {
            retune_app::lastfm::publication::publish_history(
                service.as_ref(),
                lastfm.as_ref(),
                snapshot,
            )
        },
        progress,
    )
    .await
    {
        log::warn!(target:crate::diagnostics::LOG_TARGET,"Last.fm history worker stopped: {error}");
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
