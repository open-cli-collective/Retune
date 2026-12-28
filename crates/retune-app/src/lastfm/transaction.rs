//! Application and recovery of completed Last.fm sync windows.
use super::{
    reconciliation::{
        reconcile_history, reconcile_visible, AcceptedScrobbleReceipt, ExternalScrobble,
    },
    recover_application_journal,
    review::model::LastFmMappings,
    review::normalize_for_match,
    storage::model::LastFmApplicationJournal,
    storage::{incremental_cache_session, model::LastFmSyncState, ImportSessionStore},
    HistoryV1, JournalRecovery, LibraryTransition,
};
use crate::message::{MessageCode, UserMessage};

use crate::persistence::{LibraryState, OverlayStore, WritePolicy};
use std::{future::Future, sync::Arc};
use tokio::sync::{Mutex, MutexGuard};

use retune_core::model::{Library, PlayBatch};
use std::collections::BTreeMap;

async fn prepare_history<S: OverlayStore, P: WritePolicy>(
    library: &LibraryState<S, P>,
    increments: BTreeMap<String, u64>,
    latest: BTreeMap<String, u64>,
) -> Result<(HistoryV1, Library), UserMessage> {
    let current = library.read_snapshot();
    let fingerprints = library.fingerprints.clone();
    tokio::task::spawn_blocking(move || {
        let mut cache = fingerprints
            .lock()
            .expect("library fingerprint cache poisoned");
        let before = cache.digest(&current).map_err(|e| e.to_string())?;
        let mut next = (*current).clone();
        let batch: PlayBatch = next.apply_play_increments(&increments, &latest);
        let after = cache.digest(&next).map_err(|e| e.to_string())?;
        Ok((
            HistoryV1 {
                before,
                after,
                batch,
            },
            next,
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Shared by mapping edits and completed download windows. Mutations must be
/// serialized, durably saved and only then published to readers.
pub trait SyncHost: Sync {
    fn gate(&self) -> &Mutex<()>;
    fn store(&self) -> &ImportSessionStore;
    fn now(&self) -> u64;
    fn committed(&self) -> impl Future<Output = Arc<LastFmSyncState>> + Send;
    fn mutate(
        &self,
        change: impl FnOnce(&mut LastFmSyncState) -> Result<(), UserMessage> + Send,
    ) -> impl Future<Output = Result<(), UserMessage>> + Send;
    fn mappings(
        &self,
        username: &str,
        account: Option<&str>,
    ) -> impl Future<Output = Result<LastFmMappings, UserMessage>> + Send;
    fn refresh(
        &self,
        username: &str,
        account: Option<&str>,
    ) -> impl Future<Output = Result<(), UserMessage>> + Send;
}

/// Connector operations for account ownership and local scrobble accounting.
pub trait ReceiptHost: Sync {
    fn accounts(&self) -> impl Future<Output = (Option<String>, Option<String>)> + Send;
    /// Keep the connected identity and its receipt ledger stable until
    /// the replacement account checkpoint is durable.
    fn lock_activation(&self) -> impl Future<Output = impl Send + '_> + Send;
    fn settle_and_lock(&self) -> impl Future<Output = MutexGuard<'_, ()>> + Send;
    fn receipts(&self) -> impl Future<Output = Arc<Vec<AcceptedScrobbleReceipt>>> + Send;
    fn prune(
        &self,
        consumed: &[AcceptedScrobbleReceipt],
        through: Option<u64>,
    ) -> impl Future<Output = Result<(), UserMessage>> + Send;
}

/// Validate and filter the same committed range used to stage the transaction.
/// Keep sorting and normalization off the async executor along with disk I/O.
pub async fn read_incremental_events(
    store: &ImportSessionStore,
    state: &LastFmSyncState,
    username: &str,
) -> Result<Vec<ExternalScrobble>, UserMessage> {
    let Some(range) = &state.active else {
        return Ok(Vec::new());
    };
    let (from, to) = (range.from, range.to);
    let session = incremental_cache_session(state, username)?;
    let store = store.clone();
    tokio::task::spawn_blocking(move || {
        let parsed = store.read_pages(&session)?;
        let mut events = parsed
            .into_iter()
            .filter(|scrobble| scrobble.timestamp >= from && scrobble.timestamp < to)
            .map(|scrobble| ExternalScrobble {
                artist: scrobble.artist,
                album: scrobble.album,
                track: scrobble.track,
                timestamp: scrobble.timestamp,
                submitted: None,
            })
            .collect::<Vec<_>>();
        events.sort_by(|left, right| {
            left.timestamp
                .cmp(&right.timestamp)
                .then_with(|| {
                    normalize_for_match(&left.artist).cmp(&normalize_for_match(&right.artist))
                })
                .then_with(|| {
                    normalize_for_match(&left.album).cmp(&normalize_for_match(&right.album))
                })
                .then_with(|| {
                    normalize_for_match(&left.track).cmp(&normalize_for_match(&right.track))
                })
        });
        Ok(events)
    })
    .await
    .map_err(|_| "Last.fm incremental aggregation task stopped.".to_string())?
}

pub async fn apply_completed_range<S: OverlayStore, P: WritePolicy>(
    library: &LibraryState<S, P>,
    host: &impl SyncHost,
    connector: &impl ReceiptHost,
    username: &str,
) -> Result<(), UserMessage> {
    let _reconciliation_guard = host.gate().lock().await;
    let sync_before = host.committed().await;
    let Some(range) = sync_before.active.as_ref() else {
        return Ok(());
    };
    if sync_before.journal.is_some() {
        return Err("Recover the pending Last.fm journal before applying another range.".into());
    }
    if sync_before.lastfm_username.as_deref() != Some(username) {
        return Err(MessageCode::ImportAccountMismatch
            .saying("The Last.fm range belongs to another account."));
    }
    if range.next_page != 0 {
        return Err("Last.fm incremental range is not complete.".into());
    }
    let downloaded = read_incremental_events(host.store(), &sync_before, username).await?;
    let (current_user, cached_spotify_account) = connector.accounts().await;
    if current_user.as_deref() != Some(username) {
        return Err(MessageCode::ImportAccountMismatch
            .saying("The Last.fm account changed during incremental reconciliation."));
    }

    if sync_before
        .spotify_account_id
        .as_deref()
        .is_some_and(|expected| cached_spotify_account.as_deref() != Some(expected))
    {
        return Err(MessageCode::ImportAccountMismatch
            .saying("The Spotify account changed during incremental reconciliation."));
    }
    if sync_before.spotify_account_id.is_none() && cached_spotify_account.is_some() {
        return Err(
            "Spotify account identity became available during incremental download; retry the sync."
                .into(),
        );
    }
    let _receipt_guard = connector.settle_and_lock().await;
    if connector.accounts().await != (current_user, cached_spotify_account) {
        return Err(MessageCode::ImportAccountMismatch
            .saying("Accounts changed while settling Last.fm submissions."));
    }
    let receipts = connector.receipts().await;
    let mut library_transaction = library.begin_transaction()?;
    let spotify_account_id = sync_before.spotify_account_id.as_deref();
    let mappings = host.mappings(username, spotify_account_id).await?;
    // A single pass preserves receipt consumption across the boundary.
    let events = sync_before.backlog.iter().chain(&downloaded);
    let result = reconcile_history(events, &receipts, &mappings, &library.browse_snapshot(None));
    drop(downloaded);
    // With no library writes the sync file alone is the transaction.
    // Never serialize two full libraries for an empty poll.
    let valid = |state: &LastFmSyncState| {
        state.active.as_ref() == Some(range)
            && state.lastfm_username.as_deref() == Some(username)
            && state.lastfm_username == sync_before.lastfm_username
            && state.spotify_account_id == sync_before.spotify_account_id
            && state.synced_through == sync_before.synced_through
            && state.backlog == sync_before.backlog
    };
    let changed = !result.increments.is_empty();
    if changed {
        let (history, after_library) =
            prepare_history(library, result.increments, result.latest).await?;
        let batch = history.batch.clone();
        let journal = LastFmApplicationJournal {
            library: LibraryTransition::Incremental { history },
            checkpoint_before: sync_before.synced_through,
            checkpoint_after: Some(range.to),
            backlog_before: sync_before.backlog.clone(),
            backlog_after: result.unresolved.clone(),
            consumed_receipts: result.consumed_receipts.clone(),
        };
        host.mutate(|state| {
            if !valid(state) || state.journal.is_some() {
                return Err("Last.fm incremental state changed before applying.".into());
            }
            state.journal = Some(journal);
            Ok(())
        })
        .await?;
        library_transaction = library
            .persist_history_in_transaction(library_transaction, after_library, batch)
            .await?;
    }
    host.mutate(|state| {
        let staged = match &state.journal {
            None => !changed,
            Some(journal) => {
                changed
                    && journal.matches_checkpoint(state.synced_through, &state.backlog)
                    && journal.checkpoint_after == Some(range.to)
                    && journal.backlog_after == result.unresolved
                    && journal.consumed_receipts == result.consumed_receipts
            }
        };
        if !valid(state) || !staged {
            return Err("Last.fm incremental state changed before checkpointing.".into());
        }
        state.synced_through = Some(range.to);
        state.last_synced_at = Some(host.now());
        state.backlog = result.unresolved;
        state.active = None;
        state.journal = None;
        state.sync_problem = None;
        Ok(())
    })
    .await?;
    drop(library_transaction);
    connector
        .prune(&result.consumed_receipts, Some(range.to))
        .await?;
    remove_completed_cache(host.store(), &range.cache_id).await;
    host.refresh(username, sync_before.spotify_account_id.as_deref())
        .await?;
    Ok(())
}

async fn remove_completed_cache(store: &ImportSessionStore, id: &str) {
    let store = store.clone();
    let id = id.to_owned();
    if let Err(error) = tokio::task::spawn_blocking(move || store.remove_snapshot(&id))
        .await
        .map_err(std::io::Error::other)
        .and_then(|result| result)
    {
        log::warn!("Could not remove completed Last.fm incremental cache: {error}");
    }
}

pub async fn recover_pending_journal<S: OverlayStore, P: WritePolicy>(
    library: &LibraryState<S, P>,
    host: &impl SyncHost,
    connector: &impl ReceiptHost,
) -> Result<(), UserMessage> {
    let _reconciliation_guard = host.gate().lock().await;
    let state = host.committed().await;
    let Some(journal) = state.journal.as_ref() else {
        return Ok(());
    };
    if !journal.matches_checkpoint(state.synced_through, &state.backlog) {
        return Err("Last.fm application journal conflicts with the saved sync state.".into());
    }
    let (username, account) = connector.accounts().await;
    if state.lastfm_username != username {
        return Err(MessageCode::ImportAccountMismatch
            .saying("The Last.fm account changed before journal recovery."));
    }
    if state.spotify_account_id.is_some() && state.spotify_account_id != account {
        return Err(MessageCode::ImportAccountMismatch
            .saying("The Spotify account changed before journal recovery."));
    }
    let _receipt_guard = connector.settle_and_lock().await;
    if connector.accounts().await != (username.clone(), account) {
        return Err(MessageCode::ImportAccountMismatch
            .saying("Accounts changed while settling Last.fm recovery."));
    }
    let library_transaction = library.begin_transaction()?;
    let mut recovered = library.snapshot();
    let saved = Arc::clone(&state);
    let (outcome, recovered) = tokio::task::spawn_blocking(move || {
        let outcome = recover_application_journal(
            &mut recovered,
            saved.journal.as_ref().expect("checked journal"),
        )
        .map_err(|e| e.to_string())?;
        Ok::<_, UserMessage>((outcome, recovered))
    })
    .await
    .map_err(|e| e.to_string())??;
    let library_transaction = match (outcome, &journal.library) {
        (JournalRecovery::AppliedBefore, LibraryTransition::Incremental { history }) => {
            library
                .persist_history_in_transaction(
                    library_transaction,
                    recovered,
                    history.batch.clone(),
                )
                .await?
        }
        // The after image may be readable after a failed fsync. Establish
        // durability again before retiring the only recovery record.
        (JournalRecovery::AlreadyApplied, _) | (_, LibraryTransition::Full { .. }) => {
            library
                .replace_in_transaction(library_transaction, recovered, ())
                .await?
                .0
        }
    };
    host.mutate(|sync| {
        if sync.journal.as_ref() != Some(journal)
            || !journal.matches_checkpoint(sync.synced_through, &sync.backlog)
            || sync.lastfm_username != username
            || sync.spotify_account_id != state.spotify_account_id
            || sync.active != state.active
        {
            return Err("Last.fm sync state changed during journal recovery.".into());
        }
        sync.synced_through = journal.checkpoint_after;
        sync.last_synced_at = Some(host.now());
        sync.backlog = sync.journal.take().expect("checked journal").backlog_after;
        sync.active = None;
        sync.sync_problem = None;
        Ok(())
    })
    .await?;
    connector
        .prune(&journal.consumed_receipts, journal.checkpoint_after)
        .await?;
    drop(library_transaction);
    // A mapping sweep has no window. Only remove a snapshot whose ID
    // matches the recovered owner and boundaries.
    if let (Some(user), Some(range)) = (username.as_deref(), state.active.as_ref()) {
        if journal.checkpoint_before == Some(range.from)
            && journal.checkpoint_after == Some(range.to)
            && range.next_page == 0
            && range.cache_id == super::sync::incremental_cache_id(user, range.from, range.to)
        {
            remove_completed_cache(host.store(), &range.cache_id).await;
        }
    }
    Ok(())
}

pub async fn sweep_backlog<S: OverlayStore, P: WritePolicy>(
    library: &LibraryState<S, P>,
    host: &impl SyncHost,
    username: &str,
    spotify_account_id: &str,
) -> Result<(), UserMessage> {
    let _reconciliation_guard = host.gate().lock().await;
    let before = host.committed().await;
    if before.backlog.is_empty() || before.active.is_some() {
        return host.refresh(username, Some(spotify_account_id)).await;
    }
    if !before.owns_backlog(username, Some(spotify_account_id)) {
        return Ok(());
    }
    let library_transaction = library.begin_transaction()?;
    let mappings = host.mappings(username, Some(spotify_account_id)).await?;
    let result = reconcile_visible(&before.backlog, &mappings, &library.browse_snapshot(None));
    if result.unresolved == before.backlog {
        drop(library_transaction);
        return host.refresh(username, Some(spotify_account_id)).await;
    }
    if result.increments.is_empty() {
        host.mutate(|state| state.commit_ignored_sweep(&before, result.unresolved))
            .await?;
        drop(library_transaction);
        return host.refresh(username, Some(spotify_account_id)).await;
    }
    let (history, after_library) =
        prepare_history(library, result.increments, result.latest).await?;
    let batch = history.batch.clone();
    let journal = LastFmApplicationJournal {
        library: LibraryTransition::Incremental { history },
        checkpoint_before: before.synced_through,
        checkpoint_after: before.synced_through,
        backlog_before: before.backlog.clone(),
        backlog_after: result.unresolved.clone(),
        consumed_receipts: Vec::new(),
    };
    host.mutate(|state| state.stage_mapping_sweep(&before, journal))
        .await?;
    let library_transaction = library
        .persist_history_in_transaction(library_transaction, after_library, batch)
        .await?;
    host.mutate(|state| state.finish_mapping_sweep(&before, result.unresolved))
        .await?;
    let result = host.refresh(username, Some(spotify_account_id)).await;
    drop(library_transaction);
    result
}
