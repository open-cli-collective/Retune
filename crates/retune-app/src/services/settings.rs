//! Saving settings and applying them to the running services.
use super::{AppEvent, Services};
use crate::{
    message::UserMessage,
    playback::{AudioCacheUsage, AudioSettings, PlaybackBackend},
    settings::{reconcile_lastfm_scrobbling_profile, Settings, SettingsPatch, SettingsView},
    settings_session::SettingsCommit,
    unix_now,
};
use std::sync::Arc;

impl Services {
    /// Connections do not survive sleep. Playback opens a new one when needed.
    pub async fn computer_woke(&self) {
        self.playback.invalidate_local().await;
    }

    pub fn settings(&self) -> SettingsView {
        SettingsView::new(self.settings.shared().as_ref())
    }

    /// Spotify audio on disk, and how much of it is of other qualities than
    /// `bitrate`. The default is the current streaming quality.
    pub async fn audio_cache_usage(
        &self,
        bitrate: Option<u16>,
    ) -> Result<AudioCacheUsage, UserMessage> {
        let bitrate = bitrate.unwrap_or_else(|| self.settings.shared().streaming_bitrate);
        self.playback
            .audio_cache_usage(bitrate)
            .await
            .map_err(Into::into)
    }

    pub async fn clear_audio_cache(
        &self,
        bitrate: Option<u16>,
        only_other_qualities: bool,
    ) -> Result<AudioCacheUsage, UserMessage> {
        let current = || self.settings.shared().streaming_bitrate;
        self.playback
            .clear_audio_cache(
                bitrate.unwrap_or_else(current),
                only_other_qualities,
                current,
            )
            .await
            .map_err(Into::into)
    }

    pub(super) fn settings_changed(
        &self,
        previous: &Settings,
        current: &Settings,
    ) -> Result<(), String> {
        self.emit(AppEvent::SettingsChanged(
            (previous.theme != current.theme).then_some(current.theme),
        ))
    }

    /// Saves the patch, then applies it to the running services.
    pub async fn update_settings(&self, patch: SettingsPatch) -> Result<(), UserMessage> {
        patch.validate()?;
        let lastfm_username = if patch.lastfm_scrobbling == Some(true) {
            self.lastfm.state().await.username
        } else {
            None
        };
        let SettingsCommit {
            client_id_changed,
            audio_changed,
            backend_changed,
            settings,
        } = self
            .settings
            .patch(
                patch,
                lastfm_username.as_deref(),
                unix_now,
                |previous, current| self.settings_changed(previous, current),
            )
            .await?;
        if backend_changed {
            self.playback
                .set_requested_backend(settings.playback_backend);
        }
        // Local activation is intentionally lazy: playback owns authorization
        // prompts, and unrelated preference saves must remain offline-safe.
        match settings.playback_backend {
            PlaybackBackend::Connect if self.playback.is_local_active().await => {
                self.playback.switch_to_connect().await;
            }
            PlaybackBackend::Connect | PlaybackBackend::Local => {}
        }
        self.lastfm.set_enabled(settings.lastfm_scrobbling).await;
        self.playback
            .set_play_threshold_percent(settings.play_threshold_percent)
            .await;
        if audio_changed {
            let cache_limit_lowered = self
                .playback
                .set_audio(AudioSettings {
                    bitrate: settings.streaming_bitrate,
                    normalize: settings.normalize_volume,
                    gapless: settings.gapless,
                    cache_gb: settings.audio_cache_gb,
                })
                .await;
            if self.playback.is_local_active().await {
                self.playback.invalidate_local().await;
                if let Ok(client) = self.provider() {
                    if let Err(error) = self.playback.revalidate(client.as_ref()).await {
                        log::warn!("Audio settings applied; session recreation deferred: {error}");
                    }
                }
            }
            // After any old session is gone, so it cannot refill past the new limit.
            if cache_limit_lowered {
                self.playback.trim_audio_cache().await;
            }
        }
        if client_id_changed {
            self.playback.begin_play_intent();
            self.spotify_session
                .reconfigure(
                    &settings.spotify_client_id,
                    Arc::clone(&self.token_store),
                    Arc::clone(&self.spotify_catalog),
                )
                .await;
        }
        Ok(())
    }

    pub(super) async fn set_lastfm_scrobbling(&self, enabled: bool) -> Result<(), String> {
        let username = if enabled {
            self.lastfm.state().await.username
        } else {
            None
        };
        self.settings
            .mutate(
                |settings| {
                    settings.lastfm_scrobbling = enabled;
                    if let Some(username) = username.as_deref() {
                        reconcile_lastfm_scrobbling_profile(settings, username, unix_now());
                    }
                    Ok(())
                },
                |previous, current| self.settings_changed(previous, current),
            )
            .await?;
        Ok(())
    }

    pub(super) async fn set_auto_connect(&self, auto_connect: bool) -> Result<(), String> {
        self.settings
            .mutate(
                |settings| {
                    settings.auto_connect = auto_connect;
                    Ok(())
                },
                |previous, current| self.settings_changed(previous, current),
            )
            .await?;
        Ok(())
    }
}
