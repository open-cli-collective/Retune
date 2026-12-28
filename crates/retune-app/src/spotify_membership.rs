#[cfg(test)]
use retune_spotify::client::{SpotifyClient, Transport};

use crate::message::{MessageCode, UserMessage};
use crate::store::{self, FsCooldownStore, FsSpotifyLibraryStore, SpotifyLibraryState};

use crate::lastfm::review::model::{ApplyFailure, ApplyFailureCode};
use crate::restore_latch::RestoreMutationState;
#[cfg(test)]
pub use crate::spotify_actions::{
    apply_track_removal, preserve_track_before_removal, remove_from_library,
};
pub use crate::spotify_actions::{save_album_locked, save_tracks_locked};
pub use crate::spotify_sync::PublishedMembership;
use crate::spotify_sync::{MembershipSession, MembershipStore, MembershipWriter};
pub type SpotifyMembership = MembershipSession<FsSpotifyLibraryStore, RestoreMutationState>;
pub type SpotifyMembershipGuard = MembershipWriter<FsSpotifyLibraryStore, RestoreMutationState>;

impl MembershipStore for FsSpotifyLibraryStore {
    type Error = store::StoreError;
    type ActionError = SpotifyActionFailure;
    fn exists(&self) -> store::StoreResult<bool> {
        Ok(self.exists()?)
    }
    fn load(&self) -> store::StoreResult<SpotifyLibraryState> {
        self.load()
    }
    fn save(&self, state: &SpotifyLibraryState) -> store::StoreResult<()> {
        self.save(state)
    }
    fn save_edit(
        &self,
        before: &SpotifyLibraryState,
        edit: &crate::spotify_sync::MembershipEdit,
    ) -> store::StoreResult<()> {
        self.persist_edit(before, edit)
    }
}

#[derive(Debug)]
pub struct SpotifyActionFailure {
    pub message: UserMessage,
    pub endpoint_family: Option<String>,
    pub source: Option<Box<dyn std::error::Error + Send + Sync>>,
}

pub fn record_cooldown(
    cooldown_store: &FsCooldownStore,
    endpoint: &str,
    kind: store::CooldownKind,
    deadline: u64,
    now: u64,
) -> Result<(), String> {
    cooldown_store
        .record_cooldown(endpoint, kind, deadline, now)
        .map_err(|error| error.to_string())
}

impl SpotifyActionFailure {
    pub fn other(message: impl Into<UserMessage>) -> Self {
        Self {
            message: message.into(),
            endpoint_family: None,
            source: None,
        }
    }

    pub fn into_message(self) -> UserMessage {
        self.message
    }
}

impl std::fmt::Display for SpotifyActionFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.message.fmt(formatter)
    }
}

impl std::error::Error for SpotifyActionFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_ref()
            .map(|source| source.as_ref() as &(dyn std::error::Error + 'static))
    }
}

impl From<String> for SpotifyActionFailure {
    fn from(message: String) -> Self {
        Self::other(message)
    }
}

impl From<UserMessage> for SpotifyActionFailure {
    fn from(message: UserMessage) -> Self {
        Self::other(message)
    }
}

impl From<store::StoreError> for SpotifyActionFailure {
    fn from(error: store::StoreError) -> Self {
        Self {
            message: match error {
                store::StoreError::Io(ref io) => {
                    io.get_ref().and_then(|inner| inner.downcast_ref()).cloned()
                }
                _ => None,
            }
            .unwrap_or_else(|| MessageCode::ChangeNotSaved.saying(error.to_string())),
            endpoint_family: None,
            source: Some(Box::new(error)),
        }
    }
}

impl From<SpotifyActionFailure> for ApplyFailure {
    fn from(failure: SpotifyActionFailure) -> Self {
        let UserMessage { reason, message } = failure.message;
        let (code, retry_at) = match reason {
            MessageCode::SpotifyLimited {
                quota_exhausted: false,
                resume_at,
            } => (ApplyFailureCode::SpotifyRateLimited, resume_at),
            MessageCode::SpotifyLimited {
                quota_exhausted: true,
                resume_at,
            } => (ApplyFailureCode::SpotifyQuotaExhausted, resume_at),
            _ => (ApplyFailureCode::ApplyFailed, None),
        };
        Self {
            code,
            message,
            endpoint_family: failure.endpoint_family,
            retry_at,
            ambiguous_outcome: reason == MessageCode::SpotifyChangeUncertain,
        }
    }
}

fn spotify_action_failure(
    cooldown_store: &FsCooldownStore,
    error: retune_spotify::Error,
    now: u64,
) -> SpotifyActionFailure {
    let message = UserMessage::from_spotify(&error, now);
    if let (
        MessageCode::SpotifyLimited {
            quota_exhausted,
            resume_at: Some(deadline),
        },
        Some(endpoint),
    ) = (&message.reason, error.endpoint())
    {
        let kind = if *quota_exhausted {
            store::CooldownKind::Quota
        } else {
            store::CooldownKind::Transient
        };
        if let Err(persist_error) = record_cooldown(cooldown_store, endpoint, kind, *deadline, now)
        {
            log::warn!("Could not persist Spotify action cooldown: {persist_error}");
        }
    }
    SpotifyActionFailure {
        message,
        endpoint_family: error
            .endpoint()
            .map(retune_spotify::client::endpoint_family),
        source: Some(Box::new(error)),
    }
}

impl crate::spotify_actions::ActionErrors<SpotifyActionFailure> for FsCooldownStore {
    async fn failure(
        &self,
        error: retune_spotify::Error,
        now: Option<u64>,
    ) -> SpotifyActionFailure {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            spotify_action_failure(&store, error, now.unwrap_or_else(crate::unix_now))
        })
        .await
        .unwrap_or_else(|e| SpotifyActionFailure::other(e.to_string()))
    }
}

#[cfg(test)]
pub async fn save_tracks<T: Transport>(
    provider: &SpotifyClient<T>,
    membership: &SpotifyMembership,
    library_owner: &crate::store::LibraryOwner,
    cooldown_store: &FsCooldownStore,
    uris: Vec<String>,
    cached_tracks: Vec<retune_core::model::NewTrack>,
    added_at: u64,
) -> Result<Vec<u64>, SpotifyActionFailure> {
    let mut membership = membership.lock().await;
    save_tracks_locked(
        provider,
        &mut membership,
        library_owner,
        cooldown_store,
        uris,
        cached_tracks,
        added_at,
    )
    .await
}

#[cfg(test)]
mod action_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn quota(resume_at: Option<u64>) -> MessageCode {
        MessageCode::SpotifyLimited {
            quota_exhausted: true,
            resume_at,
        }
    }

    #[test]
    fn a_quota_is_only_remembered_with_the_deadline_spotify_gave() {
        let directory = tempfile::tempdir().unwrap();
        let store = FsCooldownStore::new(directory.path());
        let failure = |retry_after_secs| {
            let error = retune_spotify::Error::QuotaExceeded {
                endpoint: "/me/library".into(),
                retry_after_secs,
            };
            spotify_action_failure(&store, error, 1_000).message.reason
        };
        assert_eq!(failure(None), quota(None));
        assert!(store.cooldowns(1_000).unwrap().is_empty());
        assert_eq!(failure(Some(120)), quota(Some(1_120)));
        assert_eq!(
            store.effective_cooldown(1_000).unwrap(),
            Some(store::Cooldown {
                kind: store::CooldownKind::Quota,
                deadline: 1_120,
            })
        );
    }

    #[test]
    fn cooldown_persistence_failure_does_not_erase_retry_deadline() {
        let directory = tempfile::tempdir().unwrap();
        let blocked = directory.path().join("not-a-directory");
        std::fs::write(&blocked, b"blocked").unwrap();
        let store = FsCooldownStore::new(&blocked);

        let failure = spotify_action_failure(
            &store,
            retune_spotify::Error::RateLimited {
                endpoint: "/me/library".into(),
                retry_after_secs: 17,
            },
            1_000,
        );

        assert_eq!(
            failure.message.reason,
            MessageCode::SpotifyLimited {
                quota_exhausted: false,
                resume_at: Some(1_017),
            }
        );
    }

    #[test]
    fn ambiguous_mutation_metadata_does_not_depend_on_display_text() {
        let directory = tempfile::tempdir().unwrap();
        let store = FsCooldownStore::new(directory.path());
        let failure = spotify_action_failure(
            &store,
            retune_spotify::Error::AmbiguousMutation {
                endpoint: "/me/tracks".into(),
                status: None,
                detail: "translated transport detail".into(),
                source: None,
            },
            1_000,
        );

        assert_eq!(failure.endpoint_family.as_deref(), Some("/me/tracks"));
        assert!(std::error::Error::source(&failure).is_some());
        assert!(ApplyFailure::from(failure).ambiguous_outcome);
    }
}
