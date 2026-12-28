//! Durable transport preferences shared by native and desktop hosts.
use super::{Playback, PlayerStateEvent, RepeatMode};
use crate::message::{MessageCode, UserMessage};
use crate::{
    persistence::WritePolicy,
    settings::Settings,
    settings_session::{SettingsSession, SettingsStore},
    spotify_session::SpotifySession,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportPreference {
    Volume(u8),
    Repeat(RepeatMode),
    Shuffle(bool),
}

impl Playback {
    /// Save and publish before applying to the live player. A disconnected
    /// device must not roll back a user's preference.
    pub async fn set_preference<S: SettingsStore, P: WritePolicy>(
        &self,
        settings: &SettingsSession<S, P>,
        session: &SpotifySession,
        preference: TransportPreference,
        committed: impl FnOnce(&Settings, &Settings) -> Result<(), String>,
        publish: impl FnOnce(PlayerStateEvent) -> Result<(), String>,
    ) -> Result<(), UserMessage> {
        use TransportPreference::*;
        // Test equality behind the same recovery check and writer gate as
        // a real edit. A device may still need to retry the live operation.
        let transaction = settings.begin_transaction().await?;
        let current = settings.shared();
        let unchanged = match preference {
            Volume(value) => current.volume == value,
            Repeat(value) => current.repeat == value,
            Shuffle(value) => current.shuffle == value,
        };
        drop(current);
        if unchanged {
            drop(transaction);
        } else {
            transaction
                .mutate(
                    |s| {
                        match preference {
                            Volume(value) => s.volume = value,
                            Repeat(value) => s.repeat = value,
                            Shuffle(value) => s.shuffle = value,
                        }
                        Ok(())
                    },
                    committed,
                )
                .await?;
        }
        match preference {
            Volume(value) => self
                .set_volume(session.provider().ok().as_deref(), value)
                .await
                .map_err(|error| {
                    MessageCode::VolumeNotApplied {
                        cause: error.into(),
                    }
                    .into()
                }),
            Repeat(value) => self
                .set_repeat(session.provider().ok().as_deref(), value)
                .await
                .map_err(|error| {
                    MessageCode::RepeatNotApplied {
                        cause: error.into(),
                    }
                    .into()
                }),
            Shuffle(value) => publish(self.set_shuffle(value).await).map_err(|e| {
                format!("Shuffle was saved, but the player view could not be updated: {e}").into()
            }),
        }
    }
}
