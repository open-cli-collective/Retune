//! Resume a fixed incremental window through strictly ordered page checkpoints.
use super::{
    history::ParsedRecentTracksPage,
    page_window::{fetch_window, FetchFailure, SourcePageFetchResult, WindowFailure},
    storage::{incremental_cache_session, model::LastFmSyncState},
    sync::{IncrementalRange, SyncPlan, Window},
    transaction::{self, ReceiptHost, SyncHost},
};
use crate::message::{MessageCode, UserMessage};
use crate::persistence::{LibraryState, OverlayStore, WritePolicy};
use std::{future::Future, sync::Arc};

/// Each source captures one connector generation. Waiting must be interruptible
/// when that generation disconnects, even between page windows.
pub trait PageSource: Clone + Send + Sync + 'static {
    fn fetch(
        &self,
        user: &str,
        page: u32,
        from: u64,
        to: u64,
    ) -> impl Future<Output = SourcePageFetchResult> + Send;
    fn wait(&self, user: &str) -> impl Future<Output = Result<(), UserMessage>> + Send;
}
pub trait DownloadHost: SyncHost {
    fn problem(
        &self,
        message: Option<UserMessage>,
    ) -> impl Future<Output = Result<(), UserMessage>> + Send;
    fn suspend(&self) -> impl Future<Output = Result<(), UserMessage>> + Send;
}

fn check_window(
    state: &LastFmSyncState,
    user: &str,
    expected: &IncrementalRange,
) -> Result<(), UserMessage> {
    if state.lastfm_username.as_deref() != Some(user)
        || state.active.as_ref() != Some(expected)
        || state.journal.is_some()
    {
        return Err("Last.fm incremental range changed during download.".into());
    }
    Ok(())
}

pub async fn checkpoint_page(
    host: &impl SyncHost,
    user: &str,
    expected: &IncrementalRange,
    page: u32,
    mut parsed: ParsedRecentTracksPage,
) -> Result<(), UserMessage> {
    let state = host.committed().await;
    check_window(&state, user, expected)?;
    expected.validate_page(page, parsed.page)?;
    let session = incremental_cache_session(&state, user)?;
    drop(state);
    parsed.tracks.retain(|row| row.timestamp < expected.to);
    let store = host.store().clone();
    tokio::task::spawn_blocking(move || store.write_page(&session, &parsed))
        .await
        .map_err(|_| "Last.fm incremental cache task stopped.".to_string())??;
    host.mutate(|state| {
        check_window(state, user, expected)?;
        state
            .active
            .as_mut()
            .expect("checked window")
            .acknowledge(expected, page)
    })
    .await
}

pub async fn wait_for_retry(
    host: &impl DownloadHost,
    source: &impl PageSource,
    user: &str,
    message: UserMessage,
) -> Result<(), UserMessage> {
    host.problem(Some(message)).await?;
    if let Err(error) = source.wait(user).await {
        host.problem(Some(error.clone())).await?;
        return Err(error);
    }
    Ok(())
}

async fn probe(
    host: &impl DownloadHost,
    source: &impl PageSource,
    user: &str,
    range: &IncrementalRange,
) -> Result<(), UserMessage> {
    let parsed = loop {
        check_window(host.committed().await.as_ref(), user, range)?;
        match source
            .fetch(user, 1, range.query_from, range.query_to)
            .await
        {
            Ok(parsed) => break parsed,
            Err(FetchFailure::Retryable(message)) => {
                wait_for_retry(host, source, user, message).await?
            }
            Err(FetchFailure::Permanent(message) | FetchFailure::AccountMismatch(message)) => {
                host.problem(Some(message.clone())).await?;
                return Err(message);
            }
        }
    };
    let total = parsed
        .total_pages
        .ok_or_else(|| "Last.fm incremental metadata did not include total pages.".to_string())?;
    if (total > 0 && parsed.page != 1) || (total == 0 && !parsed.tracks.is_empty()) {
        return Err("Last.fm incremental page metadata is invalid.".into());
    }
    // Some responses use a single empty envelope for zero results. Its
    // durable representation is the same completed zero-page cursor we
    // already accept from the API. Never infer absence from counts alone.
    let total = if total == 1
        && parsed.total == Some(0)
        && parsed.tracks.is_empty()
        && parsed.skipped_undated == 0
        && parsed.skipped_now_playing == 0
    {
        0
    } else {
        total
    };
    let mut next = range.clone();
    next.total_pages = Some(total);
    next.total_scrobbles = parsed.total.unwrap_or_default();
    next.next_page = total;
    host.mutate(|state| {
        check_window(state, user, range)?;
        state.sync_problem = None;
        state.active = Some(next.clone());
        Ok(())
    })
    .await?;
    if total == 1 {
        checkpoint_page(host, user, &next, 1, parsed).await?;
    }
    Ok(())
}

/// Re-read the durable cursor after a partial window. A stale response must
/// never be acknowledged against a replacement range with the same page number.
pub async fn download(
    host: &impl DownloadHost,
    source: &impl PageSource,
    user: &str,
    initial: &IncrementalRange,
) -> Result<(), UserMessage> {
    loop {
        let state = host.committed().await;
        let range = state
            .active
            .as_ref()
            .ok_or_else(|| "Last.fm incremental range disappeared.".to_string())?;
        if range.cache_id != initial.cache_id
            || range.from != initial.from
            || range.to != initial.to
            || range.query_from != initial.query_from
            || range.query_to != initial.query_to
        {
            return Err("Last.fm incremental range changed during download.".into());
        }
        check_window(&state, user, range)?;
        let Some(total) = range.total_pages else {
            probe(host, source, user, range).await?;
            continue;
        };
        if range.next_page == 0 {
            return Ok(());
        }
        let fetch = source.clone();
        let name: Arc<str> = user.into();
        let (from, to) = (range.query_from, range.query_to);
        let result = fetch_window(
            range.next_page,
            total,
            move |page| {
                let fetch = fetch.clone();
                let name = name.clone();
                async move { fetch.fetch(&name, page, from, to).await }
            },
            |page, parsed| {
                let mut expected = range.clone();
                expected.next_page = page;
                expected.downloaded_pages = total - page;
                async move { checkpoint_page(host, user, &expected, page, parsed).await }
            },
        )
        .await;
        match result {
            Ok(_) => continue,
            Err(
                WindowFailure::Checkpoint(error)
                | WindowFailure::Fetch(FetchFailure::Permanent(error)),
            ) => return Err(error),
            Err(WindowFailure::Fetch(FetchFailure::AccountMismatch(_))) => {
                host.suspend().await?;
                return Err(MessageCode::ImportAccountMismatch
                    .saying("Last.fm incremental sync was suspended."));
            }
            Err(WindowFailure::Fetch(FetchFailure::Retryable(_))) => {
                wait_for_retry(
                    host,
                    source,
                    user,
                    "Last.fm incremental download will resume after a temporary error.".into(),
                )
                .await?
            }
        }
    }
}

/// Run one activation, current poll or fixed window through durable application.
pub async fn run<S: OverlayStore, P: WritePolicy>(
    library: &LibraryState<S, P>,
    host: &impl DownloadHost,
    connector: &impl ReceiptHost,
    source: &impl PageSource,
    username: &str,
) -> Result<(), UserMessage> {
    let now = host.now();
    // Account resolution and settling may have awaited a provider since
    // the runner captured the user. Check before removing a prior cache.
    let (connected, spotify_account_id) = connector.accounts().await;
    if connected.as_deref() != Some(username) {
        return Err(MessageCode::ImportAccountMismatch
            .saying("The Last.fm account changed before incremental sync."));
    }
    let before = host.committed().await;
    if before.lastfm_username.as_deref() == Some(username) {
        transaction::recover_pending_journal(library, host, connector).await?;
    } else {
        let _activation = host.gate().lock().await;
        let _owner = connector.lock_activation().await;
        if connector.accounts().await != (connected, spotify_account_id.clone()) {
            return Err(MessageCode::ImportAccountMismatch
                .saying("The connected account changed while waiting for activation."));
        }
        let latest = host.committed().await;
        if latest.lastfm_username != before.lastfm_username
            || latest.active != before.active
            || latest.journal != before.journal
        {
            return Err(MessageCode::ImportAccountMismatch
                .saying("Last.fm account changed before activation."));
        }
        if let Some(range) = &before.active {
            let store = host.store().clone();
            let id = range.cache_id.clone();
            tokio::task::spawn_blocking(move || store.remove_snapshot(&id))
                .await
                .map_err(std::io::Error::other)
                .and_then(|r| r)
                .map_err(|error| {
                    format!("Could not remove the previous Last.fm account cache: {error}")
                })?;
        }
        host.mutate(|state| {
            if state.lastfm_username != before.lastfm_username
                || state.active != before.active
                || state.journal != before.journal
            {
                return Err(MessageCode::ImportAccountMismatch
                    .saying("Last.fm account changed during activation."));
            }
            state.lastfm_username = Some(username.to_owned());
            state.spotify_account_id = spotify_account_id.clone();
            // Activation is itself a complete checkpoint. Never publish an
            // intermediate owner with an unset cursor.
            state.synced_through = Some(now);
            state.last_synced_at = Some(now);
            state.active = None;
            state.backlog.clear();
            state.journal = None;
            state.sync_problem = None;
            Ok(())
        })
        .await?;
        return Ok(());
    }
    drop(before);
    let current = host.committed().await;
    if current.lastfm_username.as_deref() != Some(username) {
        return Err(MessageCode::ImportAccountMismatch
            .saying("Last.fm account changed before window planning."));
    }
    let validate = |state: &LastFmSyncState| {
        if state.lastfm_username != current.lastfm_username
            || state.active != current.active
            || state.synced_through != current.synced_through
            || state.journal.is_some()
        {
            return Err("Last.fm window changed during planning.".to_string());
        }
        Ok(())
    };
    let plan = SyncPlan::prepare(
        username,
        now,
        current.synced_through,
        current.active.is_some(),
        current.spotify_account_id.as_deref(),
        spotify_account_id.as_deref(),
    );
    let (bind, window) = match plan {
        SyncPlan::Initialize => {
            let _activation = host.gate().lock().await;
            let _owner = connector.lock_activation().await;
            if connector.accounts().await != (connected, spotify_account_id.clone()) {
                return Err(MessageCode::ImportAccountMismatch
                    .saying("The connected account changed while waiting for activation."));
            }
            host.mutate(|state| {
                validate(state)?;
                state.synced_through = Some(now);
                state.last_synced_at = Some(now);
                state.spotify_account_id = spotify_account_id.clone();
                Ok(())
            })
            .await?;
            return Ok(());
        }

        SyncPlan::Pause(message) => {
            host.problem(Some(message.into())).await?;
            return Err(message.into());
        }
        SyncPlan::Continue {
            bind_spotify,
            window,
        } => (bind_spotify, window),
    };
    if bind {
        host.mutate(|state| {
            validate(state)?;
            if state.spotify_account_id.is_some() {
                return Err(MessageCode::ImportAccountMismatch
                    .saying("Spotify account changed during binding."));
            }
            state.spotify_account_id = spotify_account_id.clone();
            Ok(())
        })
        .await?;
    }
    if let Some(spotify_account_id) = spotify_account_id.as_deref() {
        if current.active.is_some() {
            host.refresh(username, Some(spotify_account_id)).await?;
        } else {
            transaction::sweep_backlog(library, host, username, spotify_account_id).await?;
        }
    } else {
        host.refresh(username, None).await?;
    }
    let initial = match window {
        Window::Current => {
            host.mutate(|state| {
                validate(state)?;
                state.last_synced_at = Some(now);
                Ok(())
            })
            .await?;
            return Ok(());
        }
        Window::Start(range) => {
            host.mutate(|state| {
                validate(state)?;
                state.active = Some(range.clone());
                Ok(())
            })
            .await?;
            range
        }
        Window::Resume => current
            .active
            .clone()
            .ok_or_else(|| "Last.fm incremental range disappeared.".to_string())?,
    };
    drop(current);
    download(host, source, username, &initial).await?;
    transaction::apply_completed_range(library, host, connector, username).await
}
