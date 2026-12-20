use std::time::Duration;

use super::*;

pub(super) async fn set_sync_problem(
    service: &Service,
    message: Option<String>,
) -> Result<(), String> {
    if let Some(problem) = &message {
        if service.sync_status().await.sync_problem.as_ref() != Some(problem) {
            log::warn!(target: crate::diagnostics::LOG_TARGET, "Last.fm sync: {problem}");
        }
    }
    service
        .mutate_sync_unless(
            |state| (state.sync_problem == message).then_some(()),
            |state| {
                state.sync_problem = message.clone();
                Ok(())
            },
        )
        .await
}

use retune_app::lastfm::{
    reconciliation::AcceptedScrobbleReceipt,
    transaction::{self, ReceiptHost, SyncHost},
};

impl SyncHost for Service {
    fn gate(&self) -> &Mutex<()> {
        &self.reconciliation_lock
    }
    fn store(&self) -> &ImportSessionStore {
        &self.store
    }
    fn now(&self) -> u64 {
        crate::unix_now()
    }
    async fn committed(&self) -> Arc<LastFmSyncState> {
        self.committed_sync().await
    }
    async fn mutate(
        &self,
        change: impl FnOnce(&mut LastFmSyncState) -> Result<(), String> + Send,
    ) -> Result<(), String> {
        self.mutate_sync(change).await
    }
    async fn mappings(
        &self,
        username: &str,
        account: Option<&str>,
    ) -> Result<LastFmMappings, String> {
        self.mappings_for(username, account).await
    }
    async fn refresh(&self, username: &str, account: Option<&str>) -> Result<(), String> {
        self.sync_backlog_into_review(username, account).await
    }
}

struct Connector<'a> {
    lastfm: &'a Arc<crate::lastfm::Service>,
    spotify_membership: &'a crate::spotify_membership::SpotifyMembership,
}
impl ReceiptHost for Connector<'_> {
    async fn accounts(&self) -> (Option<String>, Option<String>) {
        (
            self.lastfm.state().await.username,
            cached_spotify_account(self.spotify_membership),
        )
    }
    async fn lock_activation(&self) -> impl Send + '_ {
        self.lastfm.activation_guard().await
    }
    async fn settle_and_lock(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.lastfm.settle_before_import().await;
        self.lastfm.reconciliation_guard().await
    }
    async fn receipts(&self) -> Arc<Vec<AcceptedScrobbleReceipt>> {
        self.lastfm.accepted_receipts().await
    }
    async fn prune(
        &self,
        consumed: &[AcceptedScrobbleReceipt],
        through: Option<u64>,
    ) -> Result<(), String> {
        self.lastfm
            .prune_accepted_receipts_locked(consumed, through)
            .await
    }
}

#[cfg(test)]
pub(super) async fn apply_completed_incremental_range(
    library: &crate::library_state::LibraryState,
    lastfm: &Arc<crate::lastfm::Service>,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    service: &Service,
    username: &str,
) -> Result<(), String> {
    transaction::apply_completed_range(
        library,
        service,
        &Connector {
            lastfm,
            spotify_membership,
        },
        username,
    )
    .await
}

pub(super) async fn recover_pending_incremental_journal(
    library: &crate::library_state::LibraryState,
    lastfm: &Arc<crate::lastfm::Service>,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    service: &Service,
) -> Result<(), String> {
    transaction::recover_pending_journal(
        library,
        service,
        &Connector {
            lastfm,
            spotify_membership,
        },
    )
    .await
}

use retune_app::lastfm::{
    download::{self, DownloadHost, PageSource},
    page_window::SourcePageFetchResult,
};
impl DownloadHost for Service {
    async fn problem(&self, message: Option<String>) -> Result<(), String> {
        set_sync_problem(self, message).await
    }
    async fn suspend(&self) -> Result<(), String> {
        self.suspend_for_account_mismatch().await
    }
}

#[derive(Clone)]
pub(super) struct IncrementalSource {
    pub(super) lastfm: Arc<crate::lastfm::Service>,
    pub(super) generation: u64,
    pub(super) delay: Duration,
}
impl PageSource for IncrementalSource {
    async fn fetch(&self, user: &str, page: u32, from: u64, to: u64) -> SourcePageFetchResult {
        super::source::fetch_source_page(&self.lastfm, user, self.generation, page, from, to).await
    }
    async fn wait(&self, user: &str) -> Result<(), String> {
        self.lastfm
            .wait_for_import_retry(user, self.generation, self.delay)
            .await
            .map_err(|e| e.message)
    }
}
pub(super) async fn run_incremental_sync(
    library: &crate::library_state::LibraryState,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    lastfm: &Arc<crate::lastfm::Service>,
    service: &Arc<Service>,
    username: &str,
) -> Result<(), String> {
    let source = IncrementalSource {
        lastfm: lastfm.clone(),
        generation: lastfm.import_generation(),
        delay: crate::lastfm::import_retry_delay(usize::MAX),
    };
    download::run(
        library,
        service.as_ref(),
        &Connector {
            lastfm,
            spotify_membership,
        },
        &source,
        username,
    )
    .await
}

/// Resolve identity without requiring a complete saved-library download.
pub(super) async fn recover_sync_identity<T: retune_spotify::client::Transport>(
    membership: &crate::spotify_membership::SpotifyMembership,
    provider: impl FnOnce() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, String>,
) -> Result<(), String> {
    let mut guard = membership.lock().await;
    let mut cached = guard.snapshot();
    if !cached.account_id.is_empty() {
        return Ok(());
    }
    let profile = provider()?.me().await.map_err(|error| {
        format!("Could not verify Spotify for Last.fm sync: {error}. Reconnect Spotify and retry.")
    })?;
    cached.account_id = profile
        .account_id()
        .ok_or_else(|| {
            "Spotify did not return an account ID. Reconnect Spotify and retry Last.fm sync."
                .to_string()
        })?
        .to_owned();
    // Identity alone does not make the membership snapshot complete.
    cached.complete = false;
    guard
        .replace(cached)
        .await
        .map_err(|error| error.to_string())
}
