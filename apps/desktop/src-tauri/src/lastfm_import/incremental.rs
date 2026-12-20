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

pub(super) async fn run_incremental_sync(
    library: &crate::library_state::LibraryState,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    lastfm: &Arc<crate::lastfm::Service>,
    service: &Arc<Service>,
    username: &str,
) -> Result<(), String> {
    let generation = lastfm.import_generation();
    let now = crate::unix_now();
    let spotify_account_id = cached_spotify_account(spotify_membership);
    use retune_app::lastfm::sync::{SyncPlan, Window};
    let (same, previous_cache_id) = service
        .inspect_sync(|s| {
            (
                s.lastfm_username.as_deref() == Some(username),
                s.active.as_ref().map(|r| r.cache_id.clone()),
            )
        })
        .await;
    if same {
        recover_pending_incremental_journal(library, lastfm, spotify_membership, service).await?;
    } else {
        if let Some(cache_id) = previous_cache_id {
            service.remove_snapshot(&cache_id).await.map_err(|error| {
                format!("Could not remove the previous Last.fm account cache: {error}")
            })?;
        }
        service
            .mutate_sync(|state| {
                state.lastfm_username = Some(username.to_owned());
                state.spotify_account_id = spotify_account_id.clone();
                state.synced_through = None;
                state.last_synced_at = None;
                state.active = None;
                state.backlog.clear();
                state.journal = None;
                state.sync_problem = None;
                Ok(())
            })
            .await?;
    }
    let plan = service
        .inspect_sync(|state| {
            SyncPlan::prepare(
                username,
                now,
                state.synced_through,
                state.active.is_some(),
                state.spotify_account_id.as_deref(),
                spotify_account_id.as_deref(),
            )
        })
        .await;
    let (bind, window) = match plan {
        SyncPlan::Initialize => {
            service
                .mutate_sync(|state| {
                    state.synced_through = Some(now);
                    state.last_synced_at = Some(now);
                    state.spotify_account_id = spotify_account_id.clone();
                    Ok(())
                })
                .await?;
            return Ok(());
        }

        SyncPlan::Pause(message) => {
            set_sync_problem(service, Some(message.into())).await?;
            return Err(message.into());
        }
        SyncPlan::Continue {
            bind_spotify,
            window,
        } => (bind_spotify, window),
    };
    if bind {
        service
            .mutate_sync(|state| {
                state.spotify_account_id = spotify_account_id.clone();
                Ok(())
            })
            .await?;
    }
    if let Some(spotify_account_id) = spotify_account_id.as_deref() {
        if service.inspect_sync(|state| state.active.is_some()).await {
            service
                .sync_backlog_into_review(username, Some(spotify_account_id))
                .await?;
        } else {
            service
                .sweep_backlog_with_mappings(library, username, spotify_account_id)
                .await?;
        }
    } else {
        service.sync_backlog_into_review(username, None).await?;
    }
    match window {
        Window::Current => {
            service
                .mutate_sync(|state| {
                    state.last_synced_at = Some(now);
                    Ok(())
                })
                .await?;
            return Ok(());
        }
        Window::Start(range) => {
            service
                .mutate_sync(|state| {
                    state.active = Some(range);
                    Ok(())
                })
                .await?
        }
        Window::Resume => {}
    }
    loop {
        let range = service
            .inspect_sync(|state| state.active.clone())
            .await
            .ok_or_else(|| "Last.fm incremental range disappeared.".to_string())?;
        if range.total_pages.is_none() {
            let lastfm = Arc::clone(lastfm);
            let payload = fetch_incremental_page_with_retry(
                &lastfm,
                service,
                username,
                generation,
                1,
                range.query_from,
                range.query_to,
            )
            .await?;
            let parsed = parse_recent_tracks_page(&payload)?;
            let total_pages = parsed.total_pages.ok_or_else(|| {
                "Last.fm incremental metadata did not include total pages.".to_string()
            })?;
            service
                .mutate_sync(|state| {
                    let active = state
                        .active
                        .as_mut()
                        .ok_or_else(|| "Last.fm incremental range disappeared.".to_string())?;
                    active.total_pages = Some(total_pages);
                    active.total_scrobbles = parsed.total.unwrap_or_default();
                    active.next_page = total_pages;
                    Ok(())
                })
                .await?;
            // For a single page the probe is already the entire fixed window.
            if total_pages == 1 {
                service
                    .checkpoint_incremental_page(username, 1, parsed)
                    .await?;
            }
            continue;
        }
        if range.next_page != 0 {
            let total_pages = range.total_pages.expect("checked above");
            let lastfm = Arc::clone(lastfm);
            let fetch_username = username.to_owned();
            let query_from = range.query_from;
            let query_to = range.query_to;
            let fetch_generation = generation;
            let retry_lastfm = Arc::clone(&lastfm);
            let checkpoint_service = Arc::clone(service);
            let checkpoint_username = username.to_owned();
            let outcome = download_page_window_with_checkpoint(
                super::source::DownloadOwner::Incremental,
                Arc::clone(service),
                range.next_page,
                total_pages,
                move |page| {
                    let lastfm = Arc::clone(&lastfm);
                    let username = fetch_username.clone();
                    async move {
                        fetch_source_page(
                            &lastfm,
                            &username,
                            fetch_generation,
                            page,
                            query_from,
                            query_to,
                        )
                        .await
                    }
                },
                move |page, parsed| {
                    let service = Arc::clone(&checkpoint_service);
                    let username = checkpoint_username.clone();
                    async move {
                        service
                            .checkpoint_incremental_page(&username, page, parsed)
                            .await
                    }
                },
            )
            .await?;
            match outcome {
                SourceWindowOutcome::Complete(_) => continue,
                SourceWindowOutcome::Retryable => {
                    wait_for_incremental_window_retry(
                        retry_lastfm.as_ref(),
                        service,
                        username,
                        generation,
                        crate::lastfm::import_retry_delay(usize::MAX),
                    )
                    .await?;
                    continue;
                }
                SourceWindowOutcome::Suspended => {
                    return Err("Last.fm incremental sync was suspended.".into());
                }
            }
        }
        apply_completed_incremental_range(library, lastfm, spotify_membership, service, username)
            .await?;
        return Ok(());
    }
}

pub(super) async fn wait_for_incremental_window_retry(
    lastfm: &crate::lastfm::Service,
    service: &Service,
    username: &str,
    generation: u64,
    delay: Duration,
) -> Result<(), String> {
    set_sync_problem(
        service,
        Some("Last.fm incremental download will resume after a temporary error.".into()),
    )
    .await?;
    if let Err(error) = lastfm
        .wait_for_import_retry(username, generation, delay)
        .await
    {
        set_sync_problem(service, Some(error.message.clone())).await?;
        return Err(error.message);
    }
    Ok(())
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
