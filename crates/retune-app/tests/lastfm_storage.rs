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

#[test]
fn park_restart_and_validate_owner_before_reopening() {
    use retune_app::lastfm::{residency::SessionResidency, review::model::ImportPhase};
    let dir = tempfile::tempdir().unwrap();
    let files = ImportStorage::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 42);
    session.phase = ImportPhase::Review;
    files.sessions.save(&session).unwrap();
    let sync = LastFmSyncState::default();
    let mut slot = SessionResidency::<()>::resident(Some(session.clone()));
    let payload = slot.park(&files.sessions, || &sync).unwrap();
    payload.save_summary(&files.sessions);
    drop(payload);
    assert!(slot.park(&files.sessions, || &sync).is_none());
    drop(files);
    let files = ImportStorage::new(dir.path());
    let loaded = files.load_with_summary::<()>(true).unwrap();
    let mut slot = SessionResidency::from(loaded.session);
    let owner = slot.reload_owner().unwrap().unwrap();
    for field in 0..4 {
        let mut stale = owner.clone();
        match field {
            0 => stale.cache_id.push('x'),
            1 => stale.lastfm_username.push('x'),
            2 => stale.spotify_account_id = None,
            _ => stale.phase = ImportPhase::Done,
        }
        assert!(files
            .sessions
            .reopen(&stale, || -> &LastFmSyncState {
                panic!("stale owner accessed backlog")
            })
            .is_err());
    }
    let ready = files
        .sessions
        .reopen(&owner, || &loaded.sync_state)
        .unwrap();
    let mut changed = ready.clone();
    changed.phase = ImportPhase::Done;
    assert!(slot.install(changed).is_err());
    assert_eq!(slot.reload_owner().unwrap(), Some(owner));
    slot.install(ready).unwrap();
    assert!(slot.reload_owner().unwrap().is_none());
}
