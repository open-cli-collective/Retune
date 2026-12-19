pub(crate) use retune_app::lastfm::review::model::*;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::lastfm::{AcceptedScrobbleReceipt, ScrobbleMetadata};

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportStateView {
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
    pub spotify_limit: Option<crate::store::Cooldown>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncProgress {
    pub downloaded_pages: u32,
    pub total_pages: Option<u32>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ApplyFailure {
    pub(super) code: ApplyFailureCode,
    pub(super) message: String,
    pub(super) endpoint_family: Option<String>,
    pub(super) retry_at: Option<u64>,
    pub(super) ambiguous_outcome: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportPageItem {
    pub source: SourceRow,
    pub decision: RowDecision,
    pub match_result: Option<MatchResult>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LibraryMatchInfo {
    pub in_library: bool,
    pub album_in_library: bool,
    pub genres: Vec<String>,
    pub play_count: Option<u64>,
    pub rating: Option<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportPageView {
    pub state: ImportStateView,
    pub batch_id: u32,
    pub name: String,
    pub artist: String,
    pub album: String,
    pub custom_batch: bool,
    pub archived: bool,
    pub collection_shaped: bool,
    pub album_label_count: usize,
    pub page_number: usize,
    pub page_count: usize,
    pub rows: Vec<ImportPageItem>,
    pub options: PageOptions,
    pub fuzzy_groups: BTreeMap<String, Vec<String>>,
    pub count_modes: BTreeMap<String, CountMode>,
    pub resolved_counts: BTreeMap<String, u64>,
    pub locked_count_modes: BTreeSet<String>,
    pub collection: Option<CollectionMatchView>,
    pub library_matches: BTreeMap<String, LibraryMatchInfo>,
    pub suggested_genre: Option<String>,
}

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

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExternalScrobble {
    pub artist: String,
    pub album: String,
    pub track: String,
    pub timestamp: u64,
    #[serde(default)]
    pub submitted: Option<ScrobbleMetadata>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ReconciliationResult {
    pub increments: BTreeMap<String, u64>,
    pub latest: BTreeMap<String, u64>,
    pub unresolved: Vec<ExternalScrobble>,
    pub consumed_receipts: Vec<AcceptedScrobbleReceipt>,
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

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct IncrementalRange {
    pub(super) from: u64,
    pub(super) to: u64,
    pub(super) query_from: u64,
    pub(super) query_to: u64,
    pub(super) cache_id: String,
    pub(super) next_page: u32,
    pub(super) total_pages: Option<u32>,
    pub(super) downloaded_pages: u32,
    pub(super) total_scrobbles: u64,
}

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

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncStatus {
    pub syncing: bool,
    pub sync_progress: Option<SyncProgress>,
    pub sync_problem: Option<String>,
    pub last_synced_at: Option<u64>,
    pub pending_review: usize,
}
