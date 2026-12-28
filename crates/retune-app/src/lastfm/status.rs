//! Frontend-independent history and background sync status.
use super::review::{model::*, PendingApplies, ReviewProgress};
use crate::message::{MessageCode, UserMessage};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
// Frontends know it with its only limit filled in.
#[allow(unnameable_types)]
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
    pub pending_spotify_saves: usize,
    pub sync_problem: Option<UserMessage>,
    pub applying_all: bool,
    pub spotify_limit: Option<Limit>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SyncProgress {
    pub downloaded_pages: u32,
    pub total_pages: Option<u32>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub syncing: bool,
    pub sync_progress: Option<SyncProgress>,
    pub sync_problem: Option<UserMessage>,
    pub last_synced_at: Option<u64>,
    pub pending_review: usize,
    pub pending_spotify_saves: usize,
}

impl<Limit> ImportStateView<Limit> {
    pub(crate) fn project(session: Option<&LastFmImportSessionV2>) -> Self {
        let progress = session
            .map(|s| ReviewProgress::calculate(s, &PendingApplies::default()))
            .unwrap_or_default();
        Self::with_progress(session, progress)
    }

    pub(crate) fn with_progress(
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
            pending_spotify_saves: 0,
            sync_problem: None,
            applying_all: false,
            spotify_limit: None,
        }
    }

    pub(crate) fn set_sync(&mut self, status: SyncStatus, applying_all: bool) {
        self.syncing = status.syncing;
        self.sync_progress = status.sync_progress;
        self.sync_problem = status.sync_problem;
        self.pending_review = status.pending_review;
        self.pending_spotify_saves = status.pending_spotify_saves;
        self.last_synced_at = status.last_synced_at;
        self.applying_all = applying_all;
    }
}

fn suspension_error() -> RetryableError {
    RetryableError{
        problem: MessageCode::ImportAccountMismatch.saying("This import belongs to a different Last.fm or Spotify account than the one connected now."),
        attempt:0,
        retryable:false,
    }
}

impl LastFmImportSessionV2 {
    pub fn suspend_for_account_change(&mut self) {
        self.phase = ImportPhase::Suspended;
        self.retryable_error = Some(suspension_error());
    }

    /// The host must persist a suspension even when the username check fails.
    /// Spotify ownership and source cache validity are checked by the host first.
    pub fn resume_history(&mut self, username: &str) -> Result<(), UserMessage> {
        if self.lastfm_username != username {
            self.suspend_for_account_change();
            return Err(MessageCode::ImportAccountMismatch.into());
        }
        if self.phase == ImportPhase::Suspended {
            self.phase = if self
                .total_pages
                .is_some_and(|total| self.downloaded_pages >= total)
            {
                if self.rows.is_empty() {
                    ImportPhase::Aggregating
                } else {
                    ImportPhase::Review
                }
            } else {
                ImportPhase::Downloading
            };
            self.retryable_error = None;
        }
        Ok(())
    }

    pub fn record_history_metadata(
        &mut self,
        total_pages: u32,
        total_scrobbles: u64,
    ) -> Result<(), UserMessage> {
        if self.phase != ImportPhase::Downloading {
            return Ok(());
        }
        if let Some(existing) = self.total_pages {
            if existing != total_pages {
                return Err("Last.fm import metadata changed during the snapshot.".into());
            }
            return Ok(());
        }
        self.total_pages = Some(total_pages);
        self.total_scrobbles = total_scrobbles;
        self.next_page = total_pages;
        self.retryable_error = None;
        if total_pages == 0 {
            self.phase = ImportPhase::Aggregating;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn account_change_hides_history_and_resume_keeps_the_fixed_cutoff() {
        let mut session = LastFmImportSessionV2::new("old".into(), "account".into(), 300);
        session.record_history_metadata(2, 200).unwrap();
        session.downloaded_pages = 1;
        session.next_page = 1;
        assert!(session.resume_history("new").is_err());
        let view = ImportStateView::<()>::project(Some(&session));
        assert_eq!(view.phase, Some(ImportPhase::Suspended));
        assert_eq!(
            (view.username, view.spotify_account_id, view.history_to),
            (None, None, None)
        );
        assert_eq!(view.total_scrobbles, 0);
        assert!(!view.retryable_error.unwrap().retryable);
        session.resume_history("old").unwrap();
        assert_eq!(
            (session.phase, session.next_page, session.history_to),
            (ImportPhase::Downloading, 1, 300)
        );
        let before = session.clone();
        assert!(session.record_history_metadata(3, 400).is_err());
        assert_eq!(session, before);
        session.downloaded_pages = 2;
        session.suspend_for_account_change();
        session.resume_history("old").unwrap();
        assert_eq!(session.phase, ImportPhase::Aggregating);
    }
}
