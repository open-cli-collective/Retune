//! Frontend-independent history and background sync status.
use super::review::{model::*, PendingApplies, ReviewProgress};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportStateView<Limit = ()> {
    pub phase: Option<ImportPhase>,
    pub username: Option<String>,
    pub spotify_account_id: Option<String>,
    pub history_to: Option<u64>,
    pub downloaded_through: Option<u64>,
    pub next_page: u32,
    pub total_pages: Option<u32>,
    pub downloaded_pages: u32,
    pub total_scrobbles: u64,
    pub included_scrobbles: u64,
    pub processed_scrobbles: u64,
    pub matched_scrobbles: u64,
    pub defaults: ImportDefaults,
    pub remaining: usize,
    pub retryable_error: Option<RetryableError>,
    pub search_terms: bool,
    pub syncing: bool,
    pub sync_progress: Option<SyncProgress>,
    pub last_synced_at: Option<u64>,
    pub pending_review: usize,
    pub sync_problem: Option<String>,
    pub applying_all: bool,
    pub spotify_limit: Option<Limit>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncProgress {
    pub downloaded_pages: u32,
    pub total_pages: Option<u32>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub syncing: bool,
    pub sync_progress: Option<SyncProgress>,
    pub sync_problem: Option<String>,
    pub last_synced_at: Option<u64>,
    pub pending_review: usize,
}

impl<Limit> ImportStateView<Limit> {
    pub fn project(session: Option<&LastFmImportSessionV2>) -> Self {
        let progress = session
            .map(|s| ReviewProgress::calculate(s, &PendingApplies::default()))
            .unwrap_or_default();
        Self::with_progress(session, progress)
    }

    pub fn with_progress(
        session: Option<&LastFmImportSessionV2>,
        progress: ReviewProgress,
    ) -> Self {
        if session.is_some_and(|s| s.phase == ImportPhase::Suspended) {
            return Self {
                phase: Some(ImportPhase::Suspended),
                retryable_error: Some(suspension_error()),
                matched_scrobbles: progress.matched_scrobbles,
                ..Self::with_progress(None, ReviewProgress::default())
            };
        }
        let processed_scrobbles = session
            .map(|session| {
                session
                    .included_scrobbles
                    .saturating_add(session.skipped_now_playing)
                    .saturating_add(session.skipped_undated)
            })
            .unwrap_or_default();
        ImportStateView {
            phase: session.map(|session| session.phase),
            username: session.map(|session| session.lastfm_username.clone()),
            spotify_account_id: session.and_then(|session| session.spotify_account_id.clone()),
            history_to: session.map(|session| session.history_to),
            downloaded_through: session.and_then(|session| session.downloaded_through),
            next_page: session.map(|session| session.next_page).unwrap_or(1),
            total_pages: session.and_then(|session| session.total_pages),
            downloaded_pages: session
                .map(|session| session.downloaded_pages)
                .unwrap_or_default(),
            total_scrobbles: session
                .map(|session| session.total_scrobbles)
                .unwrap_or_default(),
            included_scrobbles: session
                .map(|session| session.included_scrobbles)
                .unwrap_or_default(),
            processed_scrobbles,
            matched_scrobbles: progress.matched_scrobbles,
            defaults: session
                .map(|session| session.defaults.clone())
                .unwrap_or_default(),
            remaining: progress.remaining,
            retryable_error: session.and_then(|session| session.retryable_error.clone()),
            search_terms: session.map(|session| session.search_terms).unwrap_or(true),
            syncing: false,
            sync_progress: None,
            last_synced_at: None,
            pending_review: 0,
            sync_problem: None,
            applying_all: false,
            spotify_limit: None,
        }
    }

    pub fn set_sync(&mut self, status: SyncStatus, applying_all: bool) {
        self.syncing = status.syncing;
        self.sync_progress = status.sync_progress;
        self.sync_problem = status.sync_problem;
        self.pending_review = status.pending_review;
        self.last_synced_at = status.last_synced_at;
        self.applying_all = applying_all;
    }
}

fn suspension_error() -> RetryableError {
    RetryableError{
        message:"This import is suspended because the connected account changed. Reconnect Last.fm and Spotify to resume.".into(),
        attempt:0,
        retryable:false,
    }
}
