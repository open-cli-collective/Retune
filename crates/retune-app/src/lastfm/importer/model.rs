pub use crate::lastfm::reconciliation::{ExternalScrobble, ReconciliationResult};
pub use crate::lastfm::review::model::*;
pub type ImportStateView = crate::lastfm::status::ImportStateView<crate::store::Cooldown>;
pub use crate::lastfm::status::SyncStatus;

pub use crate::lastfm::review::ImportPageView;

pub use crate::lastfm::history::ParsedRecentTracksPage;

#[cfg(test)]
pub use crate::lastfm::storage::model::LastFmApplicationJournal;
pub use crate::lastfm::storage::model::LastFmSyncState;
#[cfg(test)]
pub(super) use crate::lastfm::storage::model::{CachedRawPage, RawCacheManifest};
#[cfg(test)]
pub use crate::lastfm::{JournalRecovery, JournalRecoveryError};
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
