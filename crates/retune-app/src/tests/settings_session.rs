//! Exercise the settings port without a filesystem, Tauri or a window.
use crate::{
    message::MessageCode,
    persistence::WritePolicy,
    playback::{Playback, RepeatMode, TransportPreference},
    settings::{Settings, SettingsPatch},
    settings_session::{SettingsSession, SettingsStore},
    spotify_session::SpotifySession,
};
use retune_spotify::tokens::{CachedTokenStore, InMemoryTokenStore, TokenStore};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

#[derive(Default)]
struct Policy(AtomicBool);

impl WritePolicy for Policy {
    fn ensure_allowed(&self) -> Result<(), crate::message::UserMessage> {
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
        assert_eq!(
            result.unwrap_err(),
            MessageCode::ChangeNotSaved.saying("save failed")
        );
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

#[tokio::test]
#[ignore = "release repeat preference timings with an in-memory store"]
async fn audit_transport_preferences() {
    use std::time::Instant;
    for count in [0, 250] {
        let mut prefs = Settings::default();
        for i in 0..count {
            prefs
                .playlist_column_orders
                .insert(format!("list{i}"), vec!["artist".into()]);
        }
        prefs.normalize();
        prefs.validate().unwrap();
        assert_eq!(prefs.playlist_column_orders.len(), count);
        let settings: SettingsSession<Store, Policy> = SettingsSession::new(
            prefs,
            Store {
                disk: Mutex::default(),
                outcome: Outcome::Success,
            },
        );
        let player = Playback::default();
        let spotify = SpotifySession::default();
        for changed in [false, true] {
            let mut times = Vec::new();
            for i in 0..26 {
                let mode = if changed && i % 2 == 0 {
                    RepeatMode::All
                } else {
                    RepeatMode::Off
                };
                let start = Instant::now();
                player
                    .set_preference(
                        &settings,
                        &spotify,
                        TransportPreference::Repeat(mode),
                        |_, _| Ok(()),
                        |_| panic!("unexpected event"),
                    )
                    .await
                    .unwrap();
                if i > 0 {
                    times.push(start.elapsed());
                }
            }
            times.sort();
            eprintln!(
                "layouts={count} changed={changed} median={:?} p95={:?}",
                times[12], times[23]
            );
        }
    }
}

/// Set up but not signed in, so every device command fails before the network.
fn signed_out() -> SpotifySession {
    let tokens: Box<dyn TokenStore> = Box::new(InMemoryTokenStore::default());
    SpotifySession::configured(
        "client",
        Arc::new(CachedTokenStore::new(tokens)),
        Default::default(),
    )
}

#[tokio::test]
async fn transport_saves_before_application_and_reports_live_failure() {
    let prefs = session(Outcome::Success);
    let player = Playback::default();
    let spotify = signed_out();
    let error = player
        .set_preference(
            &prefs,
            &spotify,
            TransportPreference::Volume(27),
            |_, current| {
                assert_eq!(current.volume, 27);
                assert_eq!(prefs.shared().volume, 27);
                Ok(())
            },
            |_| panic!("unexpected event"),
        )
        .await
        .unwrap_err();
    assert!(matches!(error.reason, MessageCode::VolumeNotApplied { .. }));
    assert_eq!(prefs.shared().volume, 27);
    let error = player
        .set_preference(
            &prefs,
            &spotify,
            TransportPreference::Shuffle(true),
            |_, _| Ok(()),
            |event| {
                assert!(event.shuffle && prefs.shared().shuffle);
                Err("window gone".into())
            },
        )
        .await
        .unwrap_err();
    assert!(error
        .message
        .starts_with("Shuffle was saved, but the player view could not be updated:"));
}

#[tokio::test]
async fn transport_save_failure_never_publishes_or_applies() {
    let prefs = session(Outcome::Before);
    let player = Playback::default();
    let spotify = SpotifySession::default();
    let error = player
        .set_preference(
            &prefs,
            &spotify,
            TransportPreference::Shuffle(true),
            |_, _| panic!("failed commit published"),
            |_| panic!("failed commit applied"),
        )
        .await
        .unwrap_err();
    assert_eq!(error.message, "save failed");
    assert!(!prefs.shared().shuffle);
    let error = player
        .set_preference(
            &prefs,
            &spotify,
            TransportPreference::Volume(101),
            |_, _| panic!("invalid commit published"),
            |_| panic!("invalid commit applied"),
        )
        .await
        .unwrap_err();
    assert!(error.message.contains("between 0 and 100"));
}

#[tokio::test]
async fn unchanged_transport_retries_device_without_saving_and_obeys_recovery() {
    let player = Playback::default();
    let spotify = signed_out();
    let prefs = session(Outcome::Before);
    let before = prefs.shared();
    let retry = player
        .set_preference(
            &prefs,
            &spotify,
            TransportPreference::Volume(before.volume),
            |_, _| panic!("unchanged preference published"),
            |_| panic!("volume published shuffle"),
        )
        .await;
    let MessageCode::VolumeNotApplied { cause } = retry.unwrap_err().reason else {
        panic!("expected why the volume was not applied");
    };
    assert_eq!(cause.reason, MessageCode::NothingPlaying);
    assert!(Arc::ptr_eq(&before, &prefs.shared()));
    let policy = Arc::new(Policy::default());
    policy.mark_recovery_required();
    let blocked = SettingsSession::new_with_restore_state(
        Settings::default(),
        Store {
            disk: Mutex::default(),
            outcome: Outcome::Success,
        },
        policy,
    );
    let result = player
        .set_preference(
            &blocked,
            &spotify,
            TransportPreference::Shuffle(false),
            |_, _| panic!("blocked write"),
            |_| panic!("blocked player"),
        )
        .await;
    assert_eq!(result.unwrap_err().message, "recovery required");
}
