//! Offline host for the complete sync service. Only the journal may persist data.
use super::*;
use crate::settings::Settings;
use retune_core::model::{Library, NewTrack};
use retune_spotify::client::{fake_client, Response};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone)]
struct Host(Arc<Mutex<Arc<PublishedMembership>>>);
impl Membership for Host {
    type Guard = Self;
    fn published(&self) -> Arc<PublishedMembership> {
        self.0.lock().unwrap().clone()
    }
    async fn lock(&self) -> Self {
        self.clone()
    }
}
impl MembershipGuard for Host {
    fn published(&self) -> Arc<PublishedMembership> {
        Membership::published(self)
    }
    fn install(&self, next: SpotifyLibraryState) {
        *self.0.lock().unwrap() = PublishedMembership::new(next);
    }
}
impl WritePolicy for Host {
    fn ensure_allowed(&self) -> Result<(), String> {
        Ok(())
    }
    fn mark_recovery_required(&self) {
        panic!("unexpected recovery")
    }
}
impl OverlayStore for Host {
    type Error = String;
    fn load(&self) -> Result<Option<Library>, String> {
        unreachable!()
    }
    fn save(&self, _: &Library) -> Result<(), String> {
        unreachable!()
    }
}
impl SettingsStore for Host {
    fn exists(&self) -> Result<bool, String> {
        Ok(false)
    }
    fn load(&self) -> Result<Option<Settings>, String> {
        unreachable!()
    }
    fn save(&self, _: &Settings) -> Result<(), String> {
        unreachable!()
    }
}
impl SyncStore<Host> for Host {
    fn files_present(&self) -> bool {
        false
    }
    fn commit(
        self,
        c: Changes,
        _: &Host,
    ) -> Result<(SpotifyLibraryState, Library, Settings), String> {
        assert!(Membership::published(&self).state().saved_tracks.is_empty());
        assert_eq!(c.membership.after.saved_tracks.len(), 1);
        assert_eq!(c.library.after.tracks().len(), 1);
        assert_eq!(c.settings.after.last_full_sync, Some(123));
        Ok((c.membership.after, c.library.after, c.settings.after))
    }
}
struct Source(String, bool);
impl MediaProvider for Source {
    async fn complete_snapshot(
        &self,
        phase: &mut (dyn FnMut(LibraryKind) + Send),
        progress: &(dyn Fn(SyncBatch) + Send + Sync),
    ) -> Result<Vec<Snapshot>, String> {
        let kind = LibraryKind::Tracks;
        phase(kind);
        progress(SyncBatch {
            track_count: 1,
            section: kind,
            done: 1,
            total: Some(1),
        });
        let track = NewTrack {
            uri: "spotify:track:a".into(),
            name: "Track".into(),
            ..Default::default()
        };
        Ok(vec![Snapshot {
            account_id: Some(self.0.clone()),
            saved_tracks: Some([(track.uri.clone(), Some(1))].into()),
            saved_albums: Some(Default::default()),
            batches: vec![vec![track]],
            partial: self.1,
            quota_exhausted: false,
            genres_degraded: false,
            progress: None,
            section_progress: SectionProgress {
                label: kind.label(),
                done: 1,
                total: Some(1),
            },
        }])
    }
}
#[tokio::test]
async fn only_the_active_account_reaches_migration_and_publication() {
    for (id, stale, partial) in [
        ("account", false, false),
        ("other", false, false),
        ("other", false, true),
        ("account", true, false),
    ] {
        let host = Host(Arc::new(Mutex::new(PublishedMembership::new(
            Default::default(),
        ))));
        let policy = Arc::new(host.clone());
        let library =
            LibraryState::new_with_restore_state(Library::new(), host.clone(), policy.clone());
        let settings = SettingsSession::new_with_restore_state(
            Settings::default(),
            host.clone(),
            policy.clone(),
        );
        let session = SpotifySession::default();
        let revision = session.revision();
        if stale {
            session.invalidate().await;
        }
        let client = fake_client(
            [Response::json(
                200,
                serde_json::json!({"id":"legacy","account_id":"account"}),
            )],
            &retune_spotify::auth::SCOPES,
        );
        let migrated = AtomicBool::new(false);
        let counts = Mutex::new(Vec::new());
        let result = SpotifySyncApplication {
            session: &session,
            membership: &host,
            library: &library,
            settings: &settings,
            restore_mutations: &policy,
            store: host.clone(),
        }
        .run(
            &client,
            revision,
            |account| {
                assert_eq!(account, "account");
                Ok(Source(id.into(), partial))
            },
            |legacy, account| {
                assert_eq!(legacy, "legacy");
                assert_eq!(account, "account");
                migrated.store(true, Ordering::Relaxed);
                std::future::ready(Ok(()))
            },
            |event| {
                if let SyncEvent::Count(c) = event {
                    counts.lock().unwrap().push((c.tracks, c.fraction));
                }
                Ok(())
            },
            || 123,
        )
        .await;
        let success = id == "account" && !stale;
        assert_eq!(result.is_ok(), success, "{:?}", result.err());
        assert_eq!(migrated.load(Ordering::Relaxed), success);
        assert_eq!(Membership::published(&host).state().is_exact(), success);
        assert_eq!(settings.shared().spotify_sync_completed, success);
        assert_eq!(library.snapshot().tracks().len(), usize::from(success));
        if success {
            assert_eq!(*counts.lock().unwrap(), [(1, 0.2), (1, 1.)]);
        }
    }
}
