//! A host supplies the provider, account migration, clock and progress sink.
use super::*;
use crate::{
    message::{MessageCode, UserMessage},
    persistence::{LibraryState, OverlayStore, WritePolicy},
    settings_session::{SettingsSession, SettingsStore},
    spotify_session::SpotifySession,
};
use retune_spotify::{
    client::{HttpTransport, SpotifyClient, Transport},
    tokens::PlaybackCredentials,
};
use std::{
    future::Future,
    sync::{Arc, Mutex},
};

pub trait Membership: Sync {
    type Guard: MembershipGuard;
    fn published(&self) -> Arc<PublishedMembership>;
    fn lock(&self) -> impl Future<Output = Self::Guard> + Send;
}
pub enum SyncEvent {
    Phase(MessageCode),
    Count(SyncProgressCount),
}
pub struct SpotifySyncApplication<'a, L, S, P, M, J> {
    pub session: &'a SpotifySession,
    pub membership: &'a M,
    pub library: &'a LibraryState<L, P>,
    pub settings: &'a SettingsSession<S, P>,
    pub restore_mutations: &'a Arc<P>,
    pub store: J,
}
pub struct SpotifySyncResult {
    pub genres_degraded: bool,
    pub partial: bool,
    pub quota_exhausted: bool,
    pub progress: Vec<SectionProgress>,
    pub earliest_cooldown: Option<u64>,
    pub request_counts: std::collections::BTreeMap<String, u64>,
    pub library_changed: bool,
    pub session_commit: tokio::sync::OwnedRwLockReadGuard<()>,
}

impl<L: OverlayStore, S: SettingsStore, P: WritePolicy, M: Membership, J: SyncStore<P>>
    SpotifySyncApplication<'_, L, S, P, M, J>
{
    pub async fn execute<'c, R: MediaProvider, F: Future<Output = Result<(), String>>>(
        self,
        provider: &'c SpotifyClient<HttpTransport>,
        source: impl FnOnce(&'c SpotifyClient<HttpTransport>, String) -> Result<R, String>,
        migrate: impl FnOnce(String, String) -> F,
        notify: impl Fn(SyncEvent) -> Result<(), String> + Sync + Send,
        clock: impl Fn() -> u64,
    ) -> Result<SpotifySyncResult, UserMessage> {
        let session_revision = self.session.revision_for(provider)?;
        self.run(
            provider,
            session_revision,
            |id| source(provider, id),
            migrate,
            notify,
            clock,
        )
        .await
    }
    async fn run<T: Transport, R: MediaProvider, F: Future<Output = Result<(), String>>>(
        self,
        provider: &SpotifyClient<T>,
        session_revision: u64,
        source: impl FnOnce(String) -> Result<R, String>,
        migrate: impl FnOnce(String, String) -> F,
        notify: impl Fn(SyncEvent) -> Result<(), String> + Sync + Send,
        clock: impl Fn() -> u64,
    ) -> Result<SpotifySyncResult, UserMessage> {
        let baseline_membership = self.membership.published();
        if provider
            .load_tokens()
            .await
            .map_err(|error| error.to_string())?
            .is_none()
        {
            return Err(
                MessageCode::SpotifyNotConnected.saying("Connect to Spotify before syncing.")
            );
        }
        let profile = provider
            .me()
            .await
            .map_err(|error| format!("Could not identify the Spotify account: {error}"))?;
        let account_id = immutable_account_id(&profile)?.to_owned();
        let sync_provider = source(account_id.clone())?;
        let progress = Mutex::new(SyncProgressState::default());
        let on_batch = |batch: SyncBatch| {
            let count = progress
                .lock()
                .expect("sync progress mutex poisoned")
                .update(&batch);
            let _ = notify(SyncEvent::Count(count));
        };
        let first_sync = !self.settings.shared().spotify_sync_completed;
        let outcome = snapshot(
            &sync_provider,
            |section| {
                let _ = notify(SyncEvent::Phase(MessageCode::SyncingSaved { section }));
            },
            &on_batch,
        )
        .await?;
        if outcome.account_id.as_deref() != Some(account_id.as_str()) {
            return Err("Spotify snapshot belongs to another account.".into());
        }
        let tracks_received = progress
            .into_inner()
            .expect("sync progress mutex poisoned")
            .tracks;
        let session_commit = self.session.commit_revision(session_revision).await?;
        if provider
            .load_tokens()
            .await
            .map_err(|error| error.to_string())?
            .is_none()
        {
            return Err(MessageCode::SpotifyConnectionChanged
                .saying("The Spotify connection changed during sync. Try again."));
        }
        remember_playback_profile_id(provider, &profile.id).await?;
        let membership = self.membership.lock().await;
        migrate(profile.id.clone(), account_id.clone()).await?;
        let current = membership.published();
        let SnapshotOutcome {
            account_id: _,
            tracks,
            genres_degraded,
            partial,
            quota_exhausted,
            progress,
            earliest_cooldown,
            request_counts,
            spotify_library,
        } = outcome;
        let library_transaction = self.library.begin_transaction()?;
        let current_library = self.library.snapshot();
        let fallback_time = clock();
        // Keep all mutation owners with the worker even if the caller disappears.
        let (candidate, next_membership, library_transaction, membership, session_commit) =
            tokio::task::spawn_blocking(move || {
                let baseline =
                    normalized_baseline(baseline_membership.state(), &profile.id, &account_id);
                let reconciled = reconciled_account(current.state(), &profile)?.0;
                let spotify_library = spotify_library
                    .map(|incoming| rebase_sync_membership(&baseline, &reconciled, incoming));
                let (candidate, merged) = prepare_sync_library(
                    &current_library,
                    first_sync,
                    tracks,
                    spotify_library,
                    || fallback_time,
                )?;
                Ok::<_, String>((
                    candidate,
                    merged.unwrap_or_else(|| reconciled.into_owned()),
                    library_transaction,
                    membership,
                    session_commit,
                ))
            })
            .await
            .map_err(|e| e.to_string())??;
        notify(SyncEvent::Count(SyncProgressCount {
            tracks: tracks_received,
            fraction: 1.0,
        }))?;
        notify(SyncEvent::Phase(MessageCode::SavingLibrary))?;
        let committed = commit_sync_state(
            membership,
            self.library.clone(),
            self.settings.clone(),
            Arc::clone(self.restore_mutations),
            self.store,
            library_transaction,
            next_membership,
            candidate,
            partial,
            clock(),
            earliest_cooldown,
            session_commit,
        )
        .await?;
        Ok(SpotifySyncResult {
            genres_degraded,
            partial,
            quota_exhausted,
            progress,
            earliest_cooldown,
            request_counts,
            library_changed: committed.library_changed,
            session_commit: committed.session_commit,
        })
    }
}

pub async fn remember_playback_profile_id<T: Transport>(
    client: &SpotifyClient<T>,
    profile_id: &str,
) -> Result<(), UserMessage> {
    let mut expected = client
        .load_tokens()
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "Connect to Spotify before syncing.".to_string())?;
    loop {
        if expected
            .playback_credentials
            .as_ref()
            .is_some_and(|credentials| credentials.username == profile_id)
        {
            return Ok(());
        }
        let mut replacement = expected.clone();
        replacement.playback_credentials = Some(PlaybackCredentials {
            username: profile_id.to_owned(),
            auth_data: vec![],
        });
        if client
            .replace_tokens_if_current(&expected, &replacement)
            .await
            .map_err(|error| error.to_string())?
        {
            return Ok(());
        }
        expected = client
            .load_tokens()
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "The Spotify connection changed during sync. Try again.".to_string())?;
    }
}

#[cfg(test)]
#[path = "host_tests.rs"]
mod host_tests;
