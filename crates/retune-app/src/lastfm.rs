//! Last.fm import transactions. The host owns account checks, I/O and publication.
pub mod backlog;
pub mod download;
pub mod history;
pub mod history_worker;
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
pub mod worker;
use retune_core::model::Library;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationJournal<Event, Receipt> {
    pub before_library: Library,
    pub after_library: Library,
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
    if *library == journal.before_library {
        *library = journal.after_library.clone();
        return Ok(JournalRecovery::AppliedBefore);
    }
    if *library == journal.after_library {
        return Ok(JournalRecovery::AlreadyApplied);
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
    fn checkpoint_and_backlog_must_both_match() {
        let journal = ApplicationJournal::<u8, ()> {
            before_library: Library::new(),
            after_library: Library::new(),
            checkpoint_before: Some(10),
            checkpoint_after: Some(20),
            backlog_before: vec![1, 2],
            backlog_after: vec![],
            consumed_receipts: vec![],
        };
        assert!(journal.matches_checkpoint(Some(10), &[1, 2]));
        assert!(!journal.matches_checkpoint(Some(20), &[1, 2]));
        assert!(!journal.matches_checkpoint(Some(10), &[2, 1]));
    }
}
