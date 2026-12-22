use crate::lastfm::{
    history::ParsedRecentTracksPage,
    reconciliation::{AcceptedScrobbleReceipt, ExternalScrobble},
    review::{
        model::{AcceptAllCursor, ApplyPlan, ReviewApplyJob},
        ReviewJobs,
    },
    status::{SyncProgress, SyncStatus},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
pub type LastFmApplicationJournal =
    crate::lastfm::ApplicationJournal<ExternalScrobble, AcceptedScrobbleReceipt>;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawCacheManifest {
    pub version: u8,
    pub cache_id: String,
    pub lastfm_username: String,
    pub history_to: u64,
    pub total_pages: u32,
    pub pages: BTreeMap<u32, u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedRawPage<Page = ParsedRecentTracksPage> {
    pub lastfm_username: String,
    pub history_to: u64,
    pub total_pages: u32,
    pub parsed: Page,
}

pub use crate::lastfm::sync::IncrementalRange;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastFmSyncState {
    pub version: u8,
    pub lastfm_username: Option<String>,
    pub spotify_account_id: Option<String>,
    pub synced_through: Option<u64>,
    pub last_synced_at: Option<u64>,
    pub active: Option<IncrementalRange>,
    pub backlog: Vec<ExternalScrobble>,
    pub sync_problem: Option<String>,
    pub journal: Option<LastFmApplicationJournal>,
    #[serde(default)]
    pub apply_queue: Vec<ReviewApplyJob>,
    #[serde(default)]
    pub accept_all: Option<AcceptAllCursor>,
    /// Spotify saves a limit refused. Their play counts are already applied.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deferred_saves: Vec<ApplyPlan>,
}

impl LastFmSyncState {
    pub fn status(&self, syncing: bool) -> SyncStatus {
        SyncStatus {
            syncing,
            sync_progress: self.active.as_ref().map(|range| SyncProgress {
                downloaded_pages: range.downloaded_pages,
                total_pages: range.total_pages,
            }),
            sync_problem: self.sync_problem.clone(),
            last_synced_at: self.last_synced_at,
            pending_review: self.backlog.len(),
            pending_spotify_saves: self.deferred_saves.len(),
        }
    }
}

impl LastFmSyncState {
    pub fn review_jobs(&mut self) -> ReviewJobs<'_> {
        ReviewJobs {
            apply_queue: &mut self.apply_queue,
            accept_all: &mut self.accept_all,
        }
    }
}
