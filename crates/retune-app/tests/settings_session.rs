//! Exercise the settings port without a filesystem, Tauri or a window.
use retune_app::{
    persistence::WritePolicy,
    settings::{Settings, SettingsPatch},
    settings_session::{SettingsSession, SettingsStore},
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

#[derive(Default)]
struct Policy(AtomicBool);

impl WritePolicy for Policy {
    fn ensure_allowed(&self) -> Result<(), String> {
        if self.0.load(Ordering::Acquire) {
            Err("recovery required".into())
        } else {
            Ok(())
        }
    }
    fn mark_recovery_required(&self) {
        self.0.store(true, Ordering::Release);
    }
}

#[derive(Clone, Copy)]
enum Outcome {
    Success,
    Before,
    After,
    Foreign,
}

struct Store {
    disk: Mutex<Option<Settings>>,
    outcome: Outcome,
}

impl SettingsStore for Store {
    fn exists(&self) -> Result<bool, String> {
        Ok(self.disk.lock().unwrap().is_some())
    }
    fn load(&self) -> Result<Option<Settings>, String> {
        Ok(self.disk.lock().unwrap().clone())
    }
    fn save(&self, candidate: &Settings) -> Result<(), String> {
        let mut disk = self.disk.lock().unwrap();
        match self.outcome {
            Outcome::Before => (),
            Outcome::After | Outcome::Success => *disk = Some(candidate.clone()),
            Outcome::Foreign => {
                *disk = Some(Settings {
                    zoom: 1.2,
                    ..candidate.clone()
                })
            }
        }
        if matches!(self.outcome, Outcome::Success) {
            Ok(())
        } else {
            Err("save failed".into())
        }
    }
}

fn session(outcome: Outcome) -> SettingsSession<Store, Policy> {
    SettingsSession::new(
        Settings::default(),
        Store {
            disk: Mutex::default(),
            outcome,
        },
    )
}

#[tokio::test]
async fn a_failed_write_only_publishes_a_verified_replacement() {
    for outcome in [Outcome::Before, Outcome::After, Outcome::Foreign] {
        let session = session(outcome);
        let old = session.shared();
        let result = session
            .mutate(
                |s| {
                    s.shuffle = !s.shuffle;
                    Ok(())
                },
                |_, _| panic!("failed save emitted events"),
            )
            .await;
        assert_eq!(result.unwrap_err(), "save failed");
        let replaced = matches!(outcome, Outcome::After);
        assert_eq!(session.shared().shuffle != old.shuffle, replaced);
        assert_eq!(
            session.begin_transaction().await.is_err(),
            matches!(outcome, Outcome::Foreign)
        );
    }
}

#[tokio::test]
async fn patch_reports_effects_after_publication_and_preserves_older_readers() {
    let session = session(Outcome::Success);
    let prior = session.shared();
    let result = session
        .patch(
            SettingsPatch {
                gapless: Some(!prior.gapless),
                spotify_client_id: Some("client".into()),
                ..Default::default()
            },
            Some("listener"),
            || 123,
            |before, current| {
                assert_eq!(before, prior.as_ref());
                assert_eq!(current, session.shared().as_ref());
                Ok(())
            },
        )
        .await
        .unwrap();
    assert!(result.audio_changed && result.client_id_changed && !result.backend_changed);
    assert_eq!(
        result
            .settings
            .lastfm_scrobbling_profile
            .as_ref()
            .unwrap()
            .started_at,
        123
    );
    assert!(prior.lastfm_scrobbling_profile.is_none());
    let unchanged = session
        .mutate(|_| Ok(()), |_, _| panic!("no-op emitted events"))
        .await
        .unwrap()
        .1;
    assert!(Arc::ptr_eq(&unchanged, &result.settings));
}
