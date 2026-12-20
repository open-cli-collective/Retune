pub(crate) use retune_app::lastfm::reconciliation::{ExternalScrobble, ReconciliationResult};
pub(crate) use retune_app::lastfm::review::model::*;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::lastfm::AcceptedScrobbleReceipt;

pub(crate) type ImportStateView =
    retune_app::lastfm::status::ImportStateView<crate::store::Cooldown>;
pub(crate) use retune_app::lastfm::status::{SyncProgress, SyncStatus};

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ApplyFailure {
    pub(super) code: ApplyFailureCode,
    pub(super) message: String,
    pub(super) endpoint_family: Option<String>,
    pub(super) retry_at: Option<u64>,
    pub(super) ambiguous_outcome: bool,
}

pub(crate) use retune_app::lastfm::review::ImportPageView;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ParsedRecentTracksPage {
    pub page: u32,
    pub total_pages: Option<u32>,
    pub total: Option<u64>,
    pub tracks: Vec<ParsedScrobble>,
    pub skipped_now_playing: u64,
    pub skipped_undated: u64,
}

pub(crate) type LastFmApplicationJournal =
    retune_app::lastfm::ApplicationJournal<ExternalScrobble, AcceptedScrobbleReceipt>;
pub(crate) use retune_app::lastfm::{JournalRecovery, JournalRecoveryError};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RawCacheManifest {
    pub(super) version: u8,
    pub(super) cache_id: String,
    pub(super) lastfm_username: String,
    pub(super) history_to: u64,
    pub(super) total_pages: u32,
    pub(super) pages: BTreeMap<u32, u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CachedRawPage {
    pub(super) lastfm_username: String,
    pub(super) history_to: u64,
    pub(super) total_pages: u32,
    pub(super) parsed: ParsedRecentTracksPage,
}

pub(super) use retune_app::lastfm::sync::IncrementalRange;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LastFmSyncState {
    pub(super) version: u8,
    pub(super) lastfm_username: Option<String>,
    pub(super) spotify_account_id: Option<String>,
    pub(super) synced_through: Option<u64>,
    pub(super) last_synced_at: Option<u64>,
    pub(super) active: Option<IncrementalRange>,
    pub(super) backlog: Vec<ExternalScrobble>,
    pub(super) sync_problem: Option<String>,
    pub(super) journal: Option<LastFmApplicationJournal>,
    #[serde(default)]
    pub(super) apply_queue: Vec<ReviewApplyJob>,
    #[serde(default)]
    pub(super) accept_all: Option<AcceptAllCursor>,
}

#[cfg(test)]
mod tests {
    use super::ReviewAction;

    #[test]
    fn review_action_wire_values_and_policy_are_closed() {
        for (action, wire, sweeps_backlog) in [
            (ReviewAction::ArchiveBatch, "archive-batch", false),
            (ReviewAction::IgnoreAlbum, "ignore-album", false),
            (ReviewAction::IgnoreArtist, "ignore-artist", true),
            (ReviewAction::SkipAlbum, "skip-album", false),
            (ReviewAction::UnarchiveBatch, "unarchive-batch", false),
            (ReviewAction::Restore, "restore", true),
        ] {
            let json = format!("\"{wire}\"");
            assert_eq!(serde_json::from_str::<ReviewAction>(&json).unwrap(), action);
            assert_eq!(serde_json::to_string(&action).unwrap(), json);
            assert_eq!(action.sweeps_backlog(), sweeps_backlog);
        }
        assert!(serde_json::from_str::<ReviewAction>("\"unknown\"").is_err());
    }
}

impl LastFmSyncState {
    pub(super) fn status(&self, syncing: bool) -> SyncStatus {
        SyncStatus {
            syncing,
            sync_progress: self.active.as_ref().map(|range| SyncProgress {
                downloaded_pages: range.downloaded_pages,
                total_pages: range.total_pages,
            }),
            sync_problem: self.sync_problem.clone(),
            last_synced_at: self.last_synced_at,
            pending_review: self.backlog.len(),
        }
    }
}
