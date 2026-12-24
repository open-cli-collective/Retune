#[cfg(any(test, feature = "test-support"))]
use retune_spotify::client::{SpotifyClient, Transport};

use crate::store::{self, FsCooldownStore, FsSpotifyLibraryStore, SpotifyLibraryState};

use crate::lastfm::review::model::{ApplyFailure, ApplyFailureCode};
use crate::restore_latch::RestoreMutationState;
#[cfg(any(test, feature = "test-support"))]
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpotifyActionFailureKind {
    RateLimited,
    QuotaExhausted,
    Other,
}

#[derive(Debug)]
pub struct SpotifyActionFailure {
    pub kind: SpotifyActionFailureKind,
    pub message: String,
    pub endpoint_family: Option<String>,
    pub retry_at: Option<u64>,
    pub ambiguous_outcome: bool,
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
    pub fn other(message: impl Into<String>) -> Self {
        Self {
            kind: SpotifyActionFailureKind::Other,
            message: message.into(),
            endpoint_family: None,
            retry_at: None,
            ambiguous_outcome: false,
            source: None,
        }
    }

    pub fn into_message(self) -> String {
        self.message
    }
}

impl std::fmt::Display for SpotifyActionFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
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

impl From<store::StoreError> for SpotifyActionFailure {
    fn from(error: store::StoreError) -> Self {
        Self {
            kind: SpotifyActionFailureKind::Other,
            message: error.to_string(),
            endpoint_family: None,
            retry_at: None,
            ambiguous_outcome: false,
            source: Some(Box::new(error)),
        }
    }
}

impl From<SpotifyActionFailure> for ApplyFailure {
    fn from(failure: SpotifyActionFailure) -> Self {
        let code = match failure.kind {
            SpotifyActionFailureKind::RateLimited => ApplyFailureCode::SpotifyRateLimited,
            SpotifyActionFailureKind::QuotaExhausted => ApplyFailureCode::SpotifyQuotaExhausted,
            SpotifyActionFailureKind::Other => ApplyFailureCode::ApplyFailed,
        };
        Self {
            code,
            message: failure.message,
            endpoint_family: failure.endpoint_family,
            retry_at: failure.retry_at,
            ambiguous_outcome: failure.ambiguous_outcome,
        }
    }
}

struct SpotifyActionCooldown {
    endpoint: String,
    kind: store::CooldownKind,
    deadline: u64,
}

fn classify_spotify_action_error(
    error: &retune_spotify::Error,
    now: u64,
) -> (
    SpotifyActionFailureKind,
    Option<u64>,
    Option<SpotifyActionCooldown>,
) {
    match error {
        retune_spotify::Error::RateLimited {
            endpoint,
            retry_after_secs,
        } => {
            let deadline = now.saturating_add(*retry_after_secs);
            (
                SpotifyActionFailureKind::RateLimited,
                Some(deadline),
                Some(SpotifyActionCooldown {
                    endpoint: endpoint.clone(),
                    kind: store::CooldownKind::Transient,
                    deadline,
                }),
            )
        }
        retune_spotify::Error::QuotaExceeded {
            endpoint,
            retry_after_secs,
        } => {
            let deadline = retry_after_secs.map(|seconds| now.saturating_add(seconds));
            (
                SpotifyActionFailureKind::QuotaExhausted,
                deadline,
                deadline.map(|deadline| SpotifyActionCooldown {
                    endpoint: endpoint.clone(),
                    kind: store::CooldownKind::Quota,
                    deadline,
                }),
            )
        }
        _ => (SpotifyActionFailureKind::Other, None, None),
    }
}

fn spotify_action_failure(
    cooldown_store: &FsCooldownStore,
    error: retune_spotify::Error,
    now: u64,
) -> SpotifyActionFailure {
    let (kind, retry_at, cooldown) = classify_spotify_action_error(&error, now);
    let endpoint_family = error
        .endpoint()
        .map(retune_spotify::client::endpoint_family);
    let ambiguous_outcome = error.ambiguous_outcome();
    if let Some(cooldown) = cooldown {
        if let Err(persist_error) = record_cooldown(
            cooldown_store,
            &cooldown.endpoint,
            cooldown.kind,
            cooldown.deadline,
            now,
        ) {
            log::warn!("Could not persist Spotify action cooldown: {persist_error}");
        }
    }
    SpotifyActionFailure {
        kind,
        message: error.to_string(),
        endpoint_family,
        retry_at,
        ambiguous_outcome,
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

#[cfg(any(test, feature = "test-support"))]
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

    #[test]
    fn spotify_action_classification_preserves_typed_kind_and_supplied_deadline() {
        let quota = retune_spotify::Error::QuotaExceeded {
            endpoint: "/me/library".into(),
            retry_after_secs: Some(120),
        };
        let (kind, retry_at, cooldown) = classify_spotify_action_error(&quota, 1_000);
        assert_eq!(kind, SpotifyActionFailureKind::QuotaExhausted);
        assert_eq!(retry_at, Some(1_120));
        let cooldown = cooldown.unwrap();
        assert_eq!(cooldown.endpoint, "/me/library");
        assert_eq!(cooldown.kind, crate::store::CooldownKind::Quota);
        assert_eq!(cooldown.deadline, 1_120);
        let unknown = retune_spotify::Error::QuotaExceeded {
            endpoint: "/me/library".into(),
            retry_after_secs: None,
        };
        let (kind, retry_at, cooldown) = classify_spotify_action_error(&unknown, 1_000);
        assert_eq!(kind, SpotifyActionFailureKind::QuotaExhausted);
        assert_eq!(retry_at, None);
        assert!(cooldown.is_none());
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

        assert_eq!(failure.kind, SpotifyActionFailureKind::RateLimited);
        assert_eq!(failure.retry_at, Some(1_017));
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
        assert!(failure.ambiguous_outcome);
        assert!(std::error::Error::source(&failure).is_some());
    }
}
