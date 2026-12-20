use retune_app::lastfm::{
    review::{
        model::{LastFmImportSessionV2, PersistedLastFmMappings},
        LASTFM_MAPPINGS_VERSION,
    },
    storage::{
        model::LastFmSyncState, ImportStorage, ReviewTransaction, StoredSession,
        LASTFM_SYNC_VERSION,
    },
};
use std::fs;

#[test]
fn recover_then_reopen_without_a_desktop_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("lastfm-review-transaction.json");
    let record = ReviewTransaction::migration(
        Some(LastFmImportSessionV2::new(
            "user".into(),
            "spotify".into(),
            42,
        )),
        LastFmSyncState {
            version: LASTFM_SYNC_VERSION,
            synced_through: Some(42),
            ..Default::default()
        },
        PersistedLastFmMappings {
            version: LASTFM_MAPPINGS_VERSION,
            ..Default::default()
        },
    );
    fs::write(&journal, serde_json::to_vec(&record).unwrap()).unwrap();
    for _ in 0..2 {
        let loaded = ImportStorage::new(dir.path()).load().unwrap();
        assert!(!journal.exists());
        let StoredSession::Resident(Some(session)) = loaded.session else {
            panic!("missing recovered session")
        };
        assert_eq!(session.lastfm_username, "user");
        assert_eq!(loaded.sync_state.synced_through, Some(42));
        assert_eq!(loaded.mappings.version, LASTFM_MAPPINGS_VERSION);
    }
}
#[test]
fn corrupt_journal_blocks_startup() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("lastfm-review-transaction.json");
    fs::write(&journal, b"{").unwrap();
    assert!(ImportStorage::new(dir.path()).load().is_err());
    assert_eq!(fs::read(journal).unwrap(), b"{");
}
