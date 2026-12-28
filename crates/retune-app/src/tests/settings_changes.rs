use crate::settings::{SettingsPatch, Theme};
use crate::store::{FsSettingsStore, SaveHook, SettingsState};
use crate::{playback::PlaybackBackend, store::Settings};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

#[test]
fn settings_patch_matches_the_shared_frontend_fixture() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../../tests/fixtures/ipc-contracts.json")).unwrap();
    let patch: SettingsPatch = serde_json::from_value(fixture["settingsPatch"].clone()).unwrap();

    assert_eq!(patch.theme, Some(Theme::Dark));
    assert_eq!(patch.language, Some(Some("pt-BR".into())));
    assert_eq!(patch.sort_column, Some(None));
    assert_eq!(patch.spotify_client_id.as_deref(), Some("fixture-client"));
    assert_eq!(
        patch.playback_backend,
        Some(crate::playback::PlaybackBackend::Local)
    );
    assert_eq!(patch.streaming_bitrate, Some(320));
    assert_eq!(patch.audio_cache_gb, Some(50));
    assert_eq!(patch.play_threshold_percent, Some(90));
    assert_eq!(patch.lastfm_scrobbling, Some(false));
}

#[tokio::test]
async fn unrelated_settings_do_not_request_a_backend_switch() {
    let temp = tempfile::tempdir().unwrap();
    let state = SettingsState::new(Settings::default(), FsSettingsStore::new(temp.path()));
    let original = state.snapshot().playback_backend;
    for patch in [
        SettingsPatch {
            ignore_leading_the: Some(true),
            ..SettingsPatch::default()
        },
        SettingsPatch {
            playback_backend: Some(original),
            ..SettingsPatch::default()
        },
    ] {
        let result = state
            .patch(patch, None, crate::unix_now, |_, _| Ok(()))
            .await
            .unwrap();
        assert!(!result.backend_changed);
    }
    let other = match original {
        PlaybackBackend::Local => PlaybackBackend::Connect,
        PlaybackBackend::Connect => PlaybackBackend::Local,
    };
    let result = state
        .patch(
            SettingsPatch {
                playback_backend: Some(other),
                ..SettingsPatch::default()
            },
            None,
            crate::unix_now,
            |_, _| Ok(()),
        )
        .await
        .unwrap();
    assert!(result.backend_changed);
}

#[test]
fn oversized_settings_patch_is_rejected_before_store_or_memory_changes() {
    fn assert_rejected_without_store(patch: SettingsPatch) {
        let temp = tempfile::tempdir().unwrap();
        let store = FsSettingsStore::new(temp.path());
        let state = SettingsState::new(Settings::default(), store.clone());
        let result = crate::tasks::block_on(state.mutate(
            move |settings| {
                patch.validate()?;
                patch.apply(settings);
                Ok(())
            },
            |_, _| Ok(()),
        ));
        assert!(result.is_err());
        assert_eq!(state.snapshot(), Settings::default());
        assert_eq!(store.load().unwrap(), None);
    }

    assert_rejected_without_store(SettingsPatch {
        spotify_client_id: Some("x".repeat(4 * 1024 + 1)),
        ..SettingsPatch::default()
    });
    assert_rejected_without_store(SettingsPatch {
        column_widths: Some(BTreeMap::from([("x".repeat(4 * 1024 + 1), 1)])),
        ..SettingsPatch::default()
    });
}

#[test]
fn invalid_or_failed_settings_patch_has_no_memory_event_or_runtime_effects() {
    fn assert_no_effects(patch: SettingsPatch, fail_store: bool) {
        let temp = tempfile::tempdir().unwrap();
        let store = FsSettingsStore::new(temp.path());
        store.save(&Settings::default()).unwrap();
        let state = SettingsState::new(Settings::default(), store.clone());
        let events = Arc::new(AtomicUsize::new(0));
        let runtime = Arc::new(AtomicUsize::new(0));
        let release = fail_store.then(|| {
            let hook = SaveHook::new(true);
            store.arm_save(Arc::clone(&hook));
            std::thread::spawn(move || {
                hook.wait_until_reached();
                hook.release();
            })
        });
        let event_count = Arc::clone(&events);
        let runtime_count = Arc::clone(&runtime);

        let result = crate::tasks::block_on(async {
            state
                .patch(patch, None, crate::unix_now, move |_, _| {
                    event_count.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                })
                .await?;
            runtime_count.fetch_add(1, Ordering::SeqCst);
            Ok::<_, crate::message::UserMessage>(())
        });
        if let Some(release) = release {
            release.join().unwrap();
        }

        assert!(result.is_err());
        assert_eq!(state.snapshot(), Settings::default());
        assert_eq!(store.load().unwrap(), Some(Settings::default()));
        assert_eq!(events.load(Ordering::SeqCst), 0);
        assert_eq!(runtime.load(Ordering::SeqCst), 0);
    }

    assert_no_effects(
        SettingsPatch {
            spotify_client_id: Some("x".repeat(4 * 1024 + 1)),
            ..SettingsPatch::default()
        },
        false,
    );
    assert_no_effects(
        SettingsPatch {
            theme: Some(Theme::Dark),
            ..SettingsPatch::default()
        },
        true,
    );
}
