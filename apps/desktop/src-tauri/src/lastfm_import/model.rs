pub(crate) use retune_app::lastfm::reconciliation::{ExternalScrobble, ReconciliationResult};
pub(crate) use retune_app::lastfm::review::model::*;
pub(crate) type ImportStateView =
    retune_app::lastfm::status::ImportStateView<crate::store::Cooldown>;
pub(crate) use retune_app::lastfm::status::SyncStatus;

pub(crate) use retune_app::lastfm::review::ImportPageView;

pub(crate) use retune_app::lastfm::history::ParsedRecentTracksPage;

#[cfg(test)]
pub(crate) use retune_app::lastfm::storage::model::LastFmApplicationJournal;
pub(crate) use retune_app::lastfm::storage::model::LastFmSyncState;
#[cfg(test)]
pub(super) use retune_app::lastfm::storage::model::{CachedRawPage, RawCacheManifest};
#[cfg(test)]
pub(crate) use retune_app::lastfm::{JournalRecovery, JournalRecoveryError};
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
