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

#[test]
fn reconcile_only_publishes_durable_structural_changes_for_the_right_owner() {
    use retune_app::lastfm::{
        backlog::BacklogReconciler, reconciliation::ExternalScrobble, residency::SessionResidency,
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("data");
    let files = ImportStorage::new(&root);
    let slot = tokio::sync::Mutex::new(SessionResidency::<()>::resident(None));
    let coordinator = BacklogReconciler {
        slot: &slot,
        store: &files.sessions,
        clusters: &Default::default(),
    };
    let mut sync = LastFmSyncState {
        lastfm_username: Some("user".into()),
        spotify_account_id: Some("spotify".into()),
        backlog: vec![ExternalScrobble {
            artist: "Artist".into(),
            album: "Album".into(),
            track: "Title".into(),
            timestamp: 7,
            submitted: None,
        }],
        ..Default::default()
    };
    for (user, account) in [("other", "spotify"), ("user", "other")] {
        coordinator
            .reconcile(&sync, user, Some(account), 42, false, || {
                panic!("unexpected write")
            })
            .unwrap();
        assert!(!root.exists());
    }
    fs::write(&root, b"obstruct directory").unwrap();
    let mut failed = false;
    assert!(coordinator
        .reconcile(&sync, "user", Some("spotify"), 42, false, || failed = true)
        .is_err());
    assert!(failed);
    assert!(matches!(
        *slot.blocking_lock(),
        SessionResidency::Resident(None, _)
    ));
    fs::remove_file(&root).unwrap();
    let apply = |sync: &LastFmSyncState| {
        coordinator
            .reconcile(sync, "user", Some("spotify"), 42, false, || {
                panic!("write failure")
            })
            .unwrap()
    };
    apply(&sync);
    let first = files.sessions.load().unwrap().unwrap();
    assert_eq!(first.rows[0].play_count, 1);
    sync.backlog.push(sync.backlog[0].clone());
    apply(&sync);
    apply(&sync);
    assert_eq!(files.sessions.load().unwrap().unwrap(), first);
    {
        let guard = slot.blocking_lock();
        let SessionResidency::Resident(Some(s), _) = &*guard else {
            panic!()
        };
        assert_eq!(s.rows[0].play_count, 2);
    }
    sync.backlog.push(ExternalScrobble {
        track: "New title".into(),
        ..sync.backlog[0].clone()
    });
    apply(&sync);
    assert_eq!(files.sessions.load().unwrap().unwrap().rows.len(), 2);
}

/// Isolate one background refresh after a suspended review window closes.
#[test]
#[ignore = "release timing with RETUNE_LASTFM_MEMORY_FIXTURE pointing to a standalone suspended checkpoint"]
fn measure_suspended_refresh() {
    use retune_app::lastfm::{
        backlog::BacklogReconciler, residency::SessionResidency, review::model::ImportPhase,
    };
    use std::io::{self, Read};
    let mut builder = tempfile::Builder::new();
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        builder.permissions(fs::Permissions::from_mode(0o700));
        options.mode(0o600);
    }
    let root = builder.prefix("parked-review-").tempdir().unwrap();
    let mut file = options
        .create_new(true)
        .write(true)
        .open(root.path().join("lastfm-import.json"))
        .unwrap();
    let fixture =
        fs::File::open(std::env::var_os("RETUNE_LASTFM_MEMORY_FIXTURE").unwrap()).unwrap();
    let limit = retune_app::lastfm::storage::MAX_SERIALIZED_SESSION_BYTES as u64;
    assert!(fixture.metadata().unwrap().is_file());
    assert!(io::copy(&mut fixture.take(limit + 1), &mut file).unwrap() <= limit);
    drop(file);
    let files = ImportStorage::new(root.path());
    let session = files.sessions.load().unwrap().unwrap();
    assert_eq!(session.phase, ImportPhase::Suspended);
    let username = session.lastfm_username.clone();
    let account = session.spotify_account_id.clone();
    let sync = LastFmSyncState {
        lastfm_username: Some(username.clone()),
        spotify_account_id: account.clone(),
        ..Default::default()
    };
    let slot = tokio::sync::Mutex::new(SessionResidency::<()>::resident(Some(session)));
    let coordinator = BacklogReconciler {
        slot: &slot,
        store: &files.sessions,
        clusters: &Default::default(),
    };
    for _ in 0..5 {
        drop(slot.blocking_lock().park(&files.sessions, || &sync));
        assert!(slot.blocking_lock().reload_owner().unwrap().is_some());
        let start = std::time::Instant::now();
        coordinator
            .reconcile(&sync, &username, account.as_deref(), 42, false, || {
                panic!("unexpected write failure")
            })
            .unwrap();
        let ns = start.elapsed().as_nanos();
        println!(
            "refresh_ns={ns} reopened={}",
            slot.blocking_lock().reload_owner().unwrap().is_none()
        );
    }
}

#[test]
fn parked_refresh_skips_inactive_imports_but_requires_an_eligible_checkpoint() {
    use retune_app::lastfm::{
        backlog::BacklogReconciler, residency::SessionResidency, review::model::ImportPhase,
    };
    let root = tempfile::tempdir().unwrap();
    let files = ImportStorage::new(root.path());
    // No checkpoint on disk. An attempted reload must fail.
    let sync = LastFmSyncState::default();
    for phase in [
        ImportPhase::Suspended,
        ImportPhase::Downloading,
        ImportPhase::Aggregating,
        ImportPhase::Review,
        ImportPhase::Done,
    ] {
        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 42);
        session.phase = phase;
        let mut parked = SessionResidency::<()>::resident(Some(session));
        drop(parked.park(&files.sessions, || &sync).unwrap());
        let slot = tokio::sync::Mutex::new(parked);
        let result = BacklogReconciler {
            slot: &slot,
            store: &files.sessions,
            clusters: &Default::default(),
        }
        .reconcile(&sync, "user", Some("spotify"), 42, false, || {
            panic!("unexpected write failure")
        });
        if matches!(phase, ImportPhase::Review | ImportPhase::Done) {
            assert!(result.unwrap_err().contains("missing from disk"));
        } else {
            result.unwrap();
        }
        assert_eq!(
            slot.blocking_lock().reload_owner().unwrap().unwrap().phase,
            phase
        );
    }
}
