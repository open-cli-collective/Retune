//! Last.fm import transactions. The host owns account checks, I/O and publication.
pub mod backlog;
pub mod connection;
pub mod deferred;
pub mod download;
pub mod history;
pub mod history_worker;
pub mod importer;
pub mod layout;
mod match_records;
pub mod mutation;
pub mod page_window;
pub mod publication;
pub mod receipts;
pub mod recent_tracks;
pub mod reconciliation;
pub mod residency;
pub mod review;
pub mod service;
pub mod status;
pub mod storage;
pub mod sync;
pub mod transaction;
pub(crate) mod work;
pub mod worker;
use retune_core::model::{Library, LibraryFingerprint, PlayBatch};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum LibraryTransition {
    Full {
        #[serde(rename = "beforeLibrary")]
        before_library: Library,
        #[serde(rename = "afterLibrary")]
        after_library: Library,
    },
    Incremental {
        #[serde(rename = "historyV1")]
        history: HistoryV1,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryV1 {
    before: [u8; 32],
    after: [u8; 32],
    batch: PlayBatch,
}

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationJournal<Event, Receipt> {
    #[serde(flatten)]
    pub library: LibraryTransition,
    pub checkpoint_before: Option<u64>,
    pub checkpoint_after: Option<u64>,
    pub backlog_before: Vec<Event>,
    pub backlog_after: Vec<Event>,
    pub consumed_receipts: Vec<Receipt>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JournalRecovery {
    AppliedBefore,
    AlreadyApplied,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum JournalRecoveryError {
    Conflict,
}

impl std::fmt::Display for JournalRecoveryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Last.fm application journal conflicts with the current library.")
    }
}

impl<Event: PartialEq, Receipt> ApplicationJournal<Event, Receipt> {
    pub fn matches_checkpoint(&self, checkpoint: Option<u64>, backlog: &[Event]) -> bool {
        checkpoint == self.checkpoint_before && backlog == self.backlog_before
    }
}

pub fn recover_application_journal<Event, Receipt>(
    library: &mut Library,
    journal: &ApplicationJournal<Event, Receipt>,
) -> Result<JournalRecovery, JournalRecoveryError> {
    match &journal.library {
        LibraryTransition::Full {
            before_library,
            after_library,
        } => {
            if library == before_library {
                *library = after_library.clone();
                return Ok(JournalRecovery::AppliedBefore);
            }
            if library == after_library {
                return Ok(JournalRecovery::AlreadyApplied);
            }
        }
        LibraryTransition::Incremental { history } => {
            let mut cache = LibraryFingerprint::default();
            let current = cache
                .digest(library)
                .map_err(|_| JournalRecoveryError::Conflict)?;
            if current == history.after {
                return Ok(JournalRecovery::AlreadyApplied);
            }
            if current == history.before {
                let mut next = library.clone();
                history
                    .batch
                    .replay(&mut next)
                    .map_err(|_| JournalRecoveryError::Conflict)?;
                if cache.digest(&next).ok() == Some(history.after) {
                    *library = next;
                    return Ok(JournalRecovery::AppliedBefore);
                }
            }
        }
    }
    Err(JournalRecoveryError::Conflict)
}

const REVIEW_TRANSACTION_VERSION: u32 = 1;

/// Last.fm review records contain only after-images. A surviving record always
/// needs replay, unlike a completed backup restore.
#[derive(Clone, Deserialize, Serialize)]
pub struct ReviewTransaction<Session, SyncState, Mappings> {
    version: u32,
    pub session: Option<Session>,
    pub sync_state: Option<SyncState>,
    pub mappings: Mappings,
}

impl<Session, SyncState, Mappings> ReviewTransaction<Session, SyncState, Mappings> {
    pub fn new(session: Option<Session>, mappings: Mappings) -> Self {
        Self {
            version: REVIEW_TRANSACTION_VERSION,
            session,
            sync_state: None,
            mappings,
        }
    }

    pub fn migration(session: Option<Session>, sync_state: SyncState, mappings: Mappings) -> Self {
        Self {
            version: REVIEW_TRANSACTION_VERSION,
            session,
            sync_state: Some(sync_state),
            mappings,
        }
    }

    pub fn supported(&self) -> bool {
        self.version == REVIEW_TRANSACTION_VERSION
    }

    pub fn commit(
        &self,
        store: &impl ReviewStore<Session, SyncState, Mappings>,
    ) -> Result<(), String> {
        store.begin(self)?;
        self.replay(store)
    }

    pub fn replay(
        &self,
        store: &impl ReviewStore<Session, SyncState, Mappings>,
    ) -> Result<(), String> {
        if let Some(session) = &self.session {
            store.save_session(session)?;
        }
        if let Some(sync) = &self.sync_state {
            store.save_sync(sync)?;
        }
        store.save_mappings(&self.mappings)?;
        store.clear()
    }
}

/// The host holds its persistence gate through replay and publication.
pub trait ReviewStore<S, I, M> {
    fn begin(&self, transaction: &ReviewTransaction<S, I, M>) -> Result<(), String>;
    fn save_session(&self, session: &S) -> Result<(), String>;
    fn save_sync(&self, sync: &I) -> Result<(), String>;
    fn save_mappings(&self, mappings: &M) -> Result<(), String>;
    fn clear(&self) -> Result<(), String>;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_survives_provider_removal_of_highest_id() {
        let mut before = Library::new();
        before.add_all(["kept", "gone"].map(|uri| retune_core::model::NewTrack {
            uri: uri.into(),
            ..Default::default()
        }));
        assert_eq!(before.remove_uris(&["gone".into()]), 1);
        let checkpoint = serde_json::to_vec(&before).unwrap();
        let mut after = before.clone();
        let batch = after.apply_play_increments(&[("kept".into(), 3)].into(), &Default::default());
        let mut cache = LibraryFingerprint::default();
        let journal = ApplicationJournal::<(), ()> {
            library: LibraryTransition::Incremental {
                history: HistoryV1 {
                    before: cache.digest(&before).unwrap(),
                    after: cache.digest(&after).unwrap(),
                    batch: batch.clone(),
                },
            },
            checkpoint_before: Some(1),
            checkpoint_after: Some(2),
            backlog_before: vec![],
            backlog_after: vec![],
            consumed_receipts: vec![],
        };
        for appended in [false, true] {
            let mut reopened: Library = serde_json::from_slice(&checkpoint).unwrap();
            assert_ne!(reopened, before, "reload must rebuild the allocator");
            if appended {
                batch.replay(&mut reopened).unwrap();
            }
            let expected = if appended {
                JournalRecovery::AlreadyApplied
            } else {
                JournalRecovery::AppliedBefore
            };
            assert_eq!(
                recover_application_journal(&mut reopened, &journal),
                Ok(expected)
            );
            assert_eq!(reopened.tracks()[0].play_count, 3);
        }
    }
    #[test]
    fn replay_verifies_both_images_without_publishing_conflicts() {
        let mut before = Library::new();
        before.add_all(["a", "b"].map(|uri| retune_core::model::NewTrack {
            uri: uri.into(),
            ..Default::default()
        }));
        let mut after = before.clone();
        let batch = after.apply_play_increments(&[("a".into(), 3)].into(), &Default::default());
        let mut cache = LibraryFingerprint::default();
        let journal = ApplicationJournal::<u8, ()> {
            library: LibraryTransition::Incremental {
                history: HistoryV1 {
                    before: cache.digest(&before).unwrap(),
                    after: cache.digest(&after).unwrap(),
                    batch,
                },
            },
            checkpoint_before: Some(1),
            checkpoint_after: Some(2),
            backlog_before: vec![],
            backlog_after: vec![],
            consumed_receipts: vec![],
        };
        let bytes = serde_json::to_vec(&journal).unwrap();
        let mut journal: ApplicationJournal<u8, ()> = serde_json::from_slice(&bytes).unwrap();
        let mut current = before.clone();
        assert_eq!(
            recover_application_journal(&mut current, &journal),
            Ok(JournalRecovery::AppliedBefore)
        );
        assert_eq!(current, after);
        assert_eq!(
            recover_application_journal(&mut current, &journal),
            Ok(JournalRecovery::AlreadyApplied)
        );
        current.record_play("b", 44);
        let unrelated = current.clone();
        assert!(recover_application_journal(&mut current, &journal).is_err());
        assert_eq!(current, unrelated);
        let LibraryTransition::Incremental { history } = &mut journal.library else {
            panic!()
        };
        history.after[0] ^= 1;
        current = before.clone();
        assert!(recover_application_journal(&mut current, &journal).is_err());
        assert_eq!(current, before);
    }
    #[test]
    fn checkpoint_and_backlog_must_both_match() {
        let journal = ApplicationJournal::<u8, ()> {
            library: crate::lastfm::LibraryTransition::Full {
                before_library: Library::new(),
                after_library: Library::new(),
            },
            checkpoint_before: Some(10),
            checkpoint_after: Some(20),
            backlog_before: vec![1, 2],
            backlog_after: vec![],
            consumed_receipts: vec![],
        };
        let mut value = serde_json::to_value(&journal).unwrap();
        assert!(value.get("beforeLibrary").is_some() && value.get("afterLibrary").is_some());
        assert_eq!(
            serde_json::from_value::<ApplicationJournal<u8, ()>>(value.clone()).unwrap(),
            journal
        );
        value["historyV1"] = serde_json::json!({});
        assert!(serde_json::from_value::<ApplicationJournal<u8, ()>>(value).is_err());
        assert!(journal.matches_checkpoint(Some(10), &[1, 2]));
        assert!(!journal.matches_checkpoint(Some(20), &[1, 2]));
        assert!(!journal.matches_checkpoint(Some(10), &[2, 1]));
    }
}
