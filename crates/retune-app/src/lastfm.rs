//! Last.fm import transactions. The host owns account checks, I/O and publication.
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
