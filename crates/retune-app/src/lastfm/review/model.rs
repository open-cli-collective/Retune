use crate::message::{MessageCode, UserMessage};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ImportPhase {
    Downloading,
    Aggregating,
    Review,
    Done,
    Suspended,
}

#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum CountMode {
    #[default]
    Sum,
    Overwrite,
    Zero,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Confidence {
    Exact,
    Likely,
    Low,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AlbumRelation {
    BestMatch,
    SameSongs,
    Superset,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ReviewAction {
    ArchiveBatch,
    IgnoreAlbum,
    IgnoreArtist,
    SkipAlbum,
    UnarchiveBatch,
    Restore,
}

impl ReviewAction {
    pub(crate) fn sweeps_backlog(self) -> bool {
        match self {
            Self::IgnoreArtist | Self::Restore => true,
            Self::ArchiveBatch | Self::IgnoreAlbum | Self::SkipAlbum | Self::UnarchiveBatch => {
                false
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportDefaults {
    pub import_content: bool,
    pub include_historical_play_counts: bool,
    pub whole_album: bool,
}

impl Default for ImportDefaults {
    fn default() -> Self {
        Self {
            import_content: true,
            include_historical_play_counts: true,
            whole_album: false,
        }
    }
}

impl ImportDefaults {
    pub(crate) fn validate(&self) -> Result<(), UserMessage> {
        if !self.import_content && !self.include_historical_play_counts {
            return Err(MessageCode::ImportOptionsEmpty.into());
        }
        if self.whole_album && !self.import_content {
            return Err("Whole-album import requires content import to be enabled.".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SourceVariant {
    pub artist: String,
    pub album: String,
    pub track: String,
    pub play_count: u64,
    pub earliest: u64,
    pub latest: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SourceRow {
    pub stable_id: String,
    pub artist: String,
    pub album: String,
    pub track: String,
    pub variants: Vec<SourceVariant>,
    pub play_count: u64,
    pub earliest: u64,
    pub latest: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AlbumCandidate {
    pub uri: String,
    pub name: String,
    pub artist: String,
    #[serde(default)]
    pub in_library: bool,
    pub track_uris: Vec<String>,
    #[serde(default)]
    pub track_names: Vec<String>,
    #[serde(default)]
    pub track_artists: Vec<String>,
    #[serde(default)]
    pub track_albums: Vec<String>,
    #[serde(default)]
    pub track_durations: Vec<u64>,
    pub relation: Option<AlbumRelation>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CollectionAlbumCandidate {
    #[serde(flatten)]
    pub matching: AlbumCandidate,
    #[serde(default)]
    pub image_url: Option<String>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub album_type: Option<String>,
    #[serde(default)]
    pub total_tracks: u32,
    #[serde(default)]
    pub track_numbers: Vec<Option<u32>>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionAlbumMatchState {
    #[serde(default)]
    pub cached_candidates: Vec<CollectionAlbumCandidate>,
    #[serde(default)]
    pub selected_album_uris: Vec<String>,
    #[serde(default)]
    pub automatic_selection_disabled: bool,
    #[serde(default)]
    pub full_album_choices: BTreeMap<String, bool>,
    /// Candidate URIs inserted by the selected-album rerank, keyed by source row.
    /// Baseline search/library candidates are deliberately not recorded here.
    #[serde(default)]
    pub injected_candidate_uris: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CollectionTrackMatchStatus {
    #[serde(rename = "matched")]
    Matched,
    #[serde(rename = "ambiguous")]
    Ambiguous,
    #[serde(rename = "unmatched")]
    Unmatched,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CollectionTrackStatus {
    pub uri: String,
    pub status: CollectionTrackMatchStatus,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CollectionAlbumCoverage {
    pub uri: String,
    pub matched: usize,
    pub unique_coverage: usize,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CollectionAlbumPreviewCoverage {
    pub uri: String,
    pub selected: bool,
    pub matched: usize,
    pub unique_coverage: usize,
    pub marginal_matches: i32,
    pub ambiguity_changes: i32,
    pub track_statuses: Vec<CollectionTrackStatus>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CollectionCoverage {
    pub matched: usize,
    pub ambiguous: usize,
    pub unresolved: usize,
    pub selected_albums: Vec<CollectionAlbumCoverage>,
    pub previews: Vec<CollectionAlbumPreviewCoverage>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CollectionMatchView {
    pub cached_albums: Vec<CollectionAlbumCandidate>,
    pub selected_album_uris: Vec<String>,
    pub full_album_uris: BTreeSet<String>,
    pub coverage: CollectionCoverage,
    pub whole_album_ready: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MatchResult {
    pub source_id: String,
    pub search_term: String,
    pub confidence: Option<Confidence>,
    pub selected_uri: Option<String>,
    pub candidates: std::sync::Arc<Vec<AlbumCandidate>>,
    pub track_matches: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportMatchSelection {
    pub id: String,
    pub uri: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum RowStatus {
    Pending,
    Done,
    Skipped,
    IgnoredAlbum,
    IgnoredArtist,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RowDecision {
    pub status: RowStatus,
}

impl Default for RowDecision {
    fn default() -> Self {
        Self {
            status: RowStatus::Pending,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageOptions {
    pub import_content: bool,
    pub include_historical_play_counts: bool,
    pub whole_album: bool,
    pub genre: Option<String>,
    pub rating: Option<u8>,
    pub selected_track_ids: BTreeSet<String>,
}

impl Default for PageOptions {
    fn default() -> Self {
        Self {
            import_content: true,
            include_historical_play_counts: true,
            whole_album: false,
            genre: None,
            rating: None,
            selected_track_ids: BTreeSet::new(),
        }
    }
}

impl PageOptions {
    pub(crate) fn from_defaults(defaults: &ImportDefaults) -> Self {
        Self {
            import_content: defaults.import_content,
            include_historical_play_counts: defaults.include_historical_play_counts,
            whole_album: defaults.whole_album,
            ..Self::default()
        }
    }

    pub(crate) fn validate(&self) -> Result<(), UserMessage> {
        ImportDefaults {
            import_content: self.import_content,
            include_historical_play_counts: self.include_historical_play_counts,
            whole_album: self.whole_album,
        }
        .validate()?;
        if self.rating.is_some_and(|rating| !(1..=5).contains(&rating)) {
            return Err("Rating must be between 1 and 5.".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RetryableError {
    #[serde(flatten)]
    pub problem: UserMessage,
    pub attempt: u32,
    pub retryable: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportBatch {
    pub page: u32,
    pub source_ids: Vec<String>,
    #[serde(default)]
    pub custom: bool,
    /// Optional user-facing title. Older sessions leave this unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation_name: Option<String>,
    /// `None` identifies batches written before source clustering was persisted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_shaped: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub representative_artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub representative_album: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub album_labels: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastFmImportSessionV2 {
    pub version: u8,
    pub lastfm_username: String,
    pub spotify_account_id: Option<String>,
    pub history_to: u64,
    #[serde(default)]
    pub downloaded_through: Option<u64>,
    pub cache_id: String,
    pub next_page: u32,
    pub total_pages: Option<u32>,
    pub downloaded_pages: u32,
    pub total_scrobbles: u64,
    pub included_scrobbles: u64,
    pub skipped_now_playing: u64,
    pub skipped_undated: u64,
    pub phase: ImportPhase,
    pub retryable_error: Option<RetryableError>,
    pub defaults: ImportDefaults,
    pub batches: Vec<ImportBatch>,
    pub rows: Vec<SourceRow>,
    #[serde(with = "crate::lastfm::match_records")]
    pub matches: BTreeMap<String, MatchResult>,
    pub decisions: BTreeMap<String, RowDecision>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub archived_source_ids: BTreeSet<String>,
    pub page_options: BTreeMap<String, PageOptions>,
    pub count_modes: BTreeMap<String, CountMode>,
    #[serde(default)]
    pub collection_album_matches: BTreeMap<u32, CollectionAlbumMatchState>,
    #[serde(default)]
    pub default_count_mode: CountMode,
    #[serde(default)]
    pub incremental_source_keys: BTreeMap<String, String>,
    pub search_terms: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum QueueStatus {
    Done,
    Skipped,
    IgnoredAlbum,
    IgnoredArtist,
    Failed,
}

#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum ApplyFailureCode {
    SpotifyRateLimited,
    SpotifyQuotaExhausted,
    #[default]
    #[serde(other)]
    ApplyFailed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum ImportApplyFinished {
    Succeeded {
        #[serde(rename = "batchId")]
        batch_id: u32,
    },
    Failed {
        #[serde(rename = "batchId")]
        batch_id: u32,
        problem: UserMessage,
        /// Superseded by `problem`, as are the next two.
        code: ApplyFailureCode,
        message: String,
        #[serde(rename = "retryAt")]
        retry_at: Option<u64>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportQueueItem {
    /// Space-delimited normalized source fields, never provider selections.
    pub source_search: String,
    pub page: u32,
    pub name: String,
    pub artist: String,
    pub album: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub custom_batch: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub collection_shaped: bool,
    pub album_label_count: usize,
    pub play_count: u64,
    pub imported_play_count: u64,
    pub remaining_play_count: u64,
    pub latest: u64,
    pub source_count: usize,
    pub remaining: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    pub album_entities: u32,
    pub track_entities: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<QueueStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<UserMessage>,
    /// Superseded by `problem`, as is the next one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<ApplyFailureCode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportQueuePage {
    pub items: Vec<ImportQueueItem>,
    pub cursor: usize,
    pub next_cursor: Option<usize>,
    pub total: usize,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AcceptAllSummary {
    pub album_entities: u32,
    pub track_entities: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedScrobble {
    pub artist: String,
    pub album: String,
    pub track: String,
    pub timestamp: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastFmAlbumMapping {
    pub spotify_album_uri: String,
    pub track_uris_by_name: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastFmMappings {
    #[serde(default)]
    pub default_count_mode: CountMode,
    pub track_mappings: BTreeMap<String, String>,
    pub album_mappings: BTreeMap<String, LastFmAlbumMapping>,
    pub ignored_albums: BTreeSet<String>,
    pub ignored_artists: BTreeSet<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryUpdate {
    pub uri: String,
    pub play_count: Option<u64>,
    pub earliest: Option<u64>,
    pub latest: Option<u64>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedLastFmMappings {
    pub version: u8,
    pub lastfm_username: Option<String>,
    pub spotify_account_id: Option<String>,
    pub dormant: bool,
    pub mappings: LastFmMappings,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApplyJobStatus {
    #[default]
    Queued,
    Running,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApplyJobStage {
    #[default]
    Upstream,
    Local,
    Mappings,
    Decision,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApplyMembership {
    None,
    Album {
        uri: String,
        name: String,
        artist: String,
    },
    Tracks(Vec<String>),
    AlbumsAndTracks {
        albums: Vec<ApplyAlbum>,
        tracks: Vec<String>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyAlbum {
    pub uri: String,
    pub name: String,
    pub artist: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyMapping {
    pub source_key: String,
    pub artist: String,
    pub album: String,
    pub track: String,
    pub target_uri: String,
    pub album_uri: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyPlan {
    pub session_id: String,
    pub lastfm_username: String,
    pub spotify_account_id: String,
    pub batch_id: u32,
    pub artist: String,
    pub album: String,
    /// Full source membership at enqueue, including any deferred rows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub batch_source_ids: Vec<String>,
    pub committed_ids: Vec<String>,
    #[serde(default)]
    pub archive_batch: bool,
    #[serde(default)]
    pub archive_remainder: bool,
    pub options: PageOptions,
    pub membership: ApplyMembership,
    pub updates: Vec<HistoryUpdate>,
    pub metadata_uris: Vec<String>,
    pub mappings: Vec<ApplyMapping>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewApplyJob {
    pub id: String,
    pub plan: ApplyPlan,
    #[serde(default)]
    pub status: ApplyJobStatus,
    #[serde(default)]
    pub stage: ApplyJobStage,
    #[serde(default)]
    pub attempt: u32,
    #[serde(flatten, with = "crate::message::saved_error")]
    pub error: Option<UserMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<ApplyFailureCode>,
    #[serde(default)]
    pub retry_at: Option<u64>,
    #[serde(default)]
    pub bulk_index: Option<usize>,
    /// Retune started this attempt, so a failure only shows on the batch.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automatic: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptAllCursor {
    pub session_id: String,
    pub lastfm_username: String,
    pub spotify_account_id: String,
    pub next_batch_index: usize,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyFailure {
    pub code: ApplyFailureCode,
    pub message: Box<UserMessage>,
    pub endpoint_family: Option<String>,
    pub retry_at: Option<u64>,
    pub ambiguous_outcome: bool,
}

impl ApplyFailure {
    pub fn apply_failed(message: impl Into<UserMessage>) -> Self {
        Self {
            code: ApplyFailureCode::ApplyFailed,
            message: Box::new(message.into()),
            endpoint_family: None,
            retry_at: None,
            ambiguous_outcome: false,
        }
    }

    /// Spotify refused the request because of a limit, so nothing was changed.
    pub fn is_spotify_limit(&self) -> bool {
        !self.ambiguous_outcome
            && matches!(
                self.code,
                ApplyFailureCode::SpotifyRateLimited | ApplyFailureCode::SpotifyQuotaExhausted
            )
    }
}

impl From<String> for ApplyFailure {
    fn from(message: String) -> Self {
        Self::apply_failed(message)
    }
}

impl From<UserMessage> for ApplyFailure {
    fn from(message: UserMessage) -> Self {
        Self::apply_failed(message)
    }
}

impl From<&str> for ApplyFailure {
    fn from(message: &str) -> Self {
        Self::apply_failed(message)
    }
}

impl MatchResult {
    /// A release search shares its listings until a row actually needs an edit.
    pub(crate) fn candidates_mut(&mut self) -> &mut Vec<AlbumCandidate> {
        std::sync::Arc::make_mut(&mut self.candidates)
    }
}
