pub(crate) use retune_app::lastfm::review::*;
use std::{
    collections::{BTreeSet, HashMap},
    future::Future,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

#[cfg(test)]
use retune_core::model::Library;
#[cfg(test)]
use serde_json::Value;
#[cfg(test)]
use std::collections::BTreeMap;
use tokio::sync::Mutex;

#[cfg(test)]
use crate::lastfm::{AcceptedScrobbleReceipt, ScrobbleMetadata};

const LASTFM_PAGE_WINDOW_SIZE: u32 = 4;
pub(crate) const MAX_SERIALIZED_SESSION_BYTES: usize = 512 * 1024 * 1024;
const MAX_RAW_CACHE_BYTES: u64 = 100 * 1024 * 1024;
const LASTFM_SYNC_VERSION: u8 = 1;

pub(super) fn clear_search_quota(
    cooldown_store: &crate::store::FsCooldownStore,
    source: retune_spotify::client::SearchSource,
) -> Result<(), String> {
    cooldown_store
        .clear_quota_after_search(source, crate::unix_now())
        .map_err(|error| error.to_string())
}

mod application;
mod apply;

mod collection;
pub(crate) mod commands;
mod coordinator;
mod incremental;
mod matching;
mod model;
use matching::is_album_search_term;
#[cfg(test)]
use model::SourceVariant;
mod checkpoint;
mod cluster_store;
mod reconciliation;
mod review;
mod service;
mod source;
mod store;
mod summary;

#[cfg(test)]
use apply::{
    apply_failure_event, apply_work_pending, commit_apply_plan, execute_apply_job,
    run_apply_upstream_effect,
};

use collection::*;
pub(crate) use commands::{resume_persisted_apply, resume_persisted_import};
use coordinator::*;
use incremental::*;
pub(crate) use matching::classify_album_candidates_by_name;
use matching::{
    album_search_term, album_tracks_complete, automatic_album_candidate_for_rows,
    classify_album_candidates_for_rows, collection_album_candidate,
    collection_album_candidate_from_release, collection_album_search_term,
    collection_album_summary, match_result_for, match_result_for_release, preserve_match_selection,
    rank_collection_candidates, supported_album_summaries, track_search_term, CollectionMembership,
};
#[cfg(test)]
use matching::{
    album_track_candidate, album_track_match_index, automatic_album_candidate,
    collection_track_candidates, ratify_collection_result,
    ratify_collection_result_with_selected_albums,
};
#[allow(unused_imports)]
pub(crate) use model::LastFmAlbumMapping;
use model::{
    AcceptAllCursor, ApplyJobStage, ApplyJobStatus, IncrementalRange, LastFmSyncState,
    ReviewAction, ReviewApplyJob,
};
pub(crate) use model::{
    AcceptAllSummary, AlbumCandidate, CollectionAlbumCandidate, CollectionAlbumMatchState,
    CountMode, ImportDefaults, ImportMatchSelection, ImportPageView, ImportPhase, ImportQueuePage,
    ImportStateView, JournalRecovery, LastFmApplicationJournal, LastFmImportSessionV2,
    LastFmMappings, MatchResult, ParsedRecentTracksPage, PersistedLastFmMappings, RetryableError,
    RowStatus, SourceRow,
};
#[cfg(test)]
use model::{
    AlbumRelation, ApplyFailure, ApplyMembership, ApplyPlan, ImportBatch, PageOptions, RowDecision,
};
#[allow(unused_imports)]
pub(crate) use model::{
    ApplyFailureCode, Confidence, ExternalScrobble, HistoryUpdate, JournalRecoveryError,
    ParsedScrobble, ReconciliationResult,
};
#[cfg(test)]
use model::{CachedRawPage, CollectionTrackMatchStatus, QueueStatus, RawCacheManifest};
use reconciliation::source_album_key;
#[allow(unused_imports)]
pub(crate) use reconciliation::{apply_history_updates, apply_metadata, resolved_timestamps};
pub(crate) use reconciliation::{
    apply_incremental_updates, reconcile_incremental, recover_application_journal,
};
use review::*;
#[cfg(test)]
use service::requires_spotify_ownership;
use service::RunnerGuard;
pub(crate) use service::Service;
pub(crate) use source::{aggregate_scrobbles, normalize_for_match, parse_recent_tracks_page};
use source::{
    discard_post_cutoff, download_page_window_with_checkpoint, fetch_incremental_page_with_retry,
    fetch_source_page, read_incremental_events, run_import, sort_scrobbles, SourceWindowOutcome,
};
#[cfg(test)]
use source::{
    download_page_window, source_id, source_page_window, source_runner_step, SourcePageFetchResult,
    SourceRunnerStep,
};
use store::{
    incremental_cache_id, incremental_cache_session, suspended_source_phase, ImportSessionStore,
    IncrementalStore, MappingsStore, ReviewTransaction, ReviewTransactionStore,
};
pub(crate) use store::{
    load_mappings_for_recovery, normalize_restored_mappings, save_mappings_for_recovery,
};

fn source_batch_map(session: &LastFmImportSessionV2) -> HashMap<String, u32> {
    let mut result = HashMap::new();
    for batch in review_batches(session) {
        for source_id in &batch.source_ids {
            result.insert(source_id.clone(), batch.page);
        }
    }
    result
}

fn state_view(session: Option<&LastFmImportSessionV2>) -> ImportStateView {
    let progress = session
        .map(|s| ReviewProgress::calculate(s, &PendingApplies::default()))
        .unwrap_or_default();
    state_view_with_progress(session, progress)
}

fn state_view_with_progress(
    session: Option<&LastFmImportSessionV2>,
    progress: ReviewProgress,
) -> ImportStateView {
    let processed_scrobbles = session
        .map(|session| {
            session
                .included_scrobbles
                .saturating_add(session.skipped_now_playing)
                .saturating_add(session.skipped_undated)
        })
        .unwrap_or_default();
    ImportStateView {
        phase: session.map(|session| session.phase),
        username: session.map(|session| session.lastfm_username.clone()),
        spotify_account_id: session.and_then(|session| session.spotify_account_id.clone()),
        history_to: session.map(|session| session.history_to),
        downloaded_through: session.and_then(|session| session.downloaded_through),
        next_page: session.map(|session| session.next_page).unwrap_or(1),
        total_pages: session.and_then(|session| session.total_pages),
        downloaded_pages: session
            .map(|session| session.downloaded_pages)
            .unwrap_or_default(),
        total_scrobbles: session
            .map(|session| session.total_scrobbles)
            .unwrap_or_default(),
        included_scrobbles: session
            .map(|session| session.included_scrobbles)
            .unwrap_or_default(),
        processed_scrobbles,
        matched_scrobbles: progress.matched_scrobbles,
        defaults: session
            .map(|session| session.defaults.clone())
            .unwrap_or_default(),
        remaining: progress.remaining,
        retryable_error: session.and_then(|session| session.retryable_error.clone()),
        search_terms: session.map(|session| session.search_terms).unwrap_or(true),
        syncing: false,
        sync_progress: None,
        last_synced_at: None,
        pending_review: 0,
        sync_problem: None,
        applying_all: false,
        spotify_limit: None,
    }
}

fn matched_scrobbles(session: &LastFmImportSessionV2) -> u64 {
    session
        .rows
        .iter()
        .filter(|row| default_decision(session, &row.stable_id).status == RowStatus::Done)
        .map(|row| row.play_count)
        .sum()
}

fn suspended_state_view(session: &LastFmImportSessionV2) -> ImportStateView {
    ImportStateView {
        phase: Some(ImportPhase::Suspended),
        username: None,
        spotify_account_id: None,
        history_to: None,
        downloaded_through: None,
        next_page: 1,
        total_pages: None,
        downloaded_pages: 0,
        total_scrobbles: 0,
        included_scrobbles: 0,
        processed_scrobbles: 0,
        matched_scrobbles: matched_scrobbles(session),
        defaults: ImportDefaults::default(),
        remaining: 0,
        retryable_error: Some(RetryableError {
            message: "This import is suspended because the connected account changed. Reconnect Last.fm and Spotify to resume.".into(),
            attempt: 0,
            retryable: false,
        }),
        search_terms: true,
        syncing: false,
        sync_progress: None,
        last_synced_at: None,
        pending_review: 0,
        sync_problem: None,
        applying_all: false,
        spotify_limit: None,
    }
}

async fn lastfm_username(lastfm: &crate::lastfm::Service) -> Result<String, String> {
    lastfm
        .state()
        .await
        .username
        .ok_or_else(|| "Connect Last.fm before importing its history.".to_string())
}

async fn ensure_import_readable<T>(
    service: &Service,
    lastfm: &crate::lastfm::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, String>,
    connection_state: impl Fn() -> Result<bool, String>,
) -> Result<bool, String>
where
    T: retune_spotify::client::Transport,
{
    let Some(owner) = service.owner_phase().await else {
        return Ok(true);
    };
    match lastfm_username(lastfm).await {
        Ok(username) if username == owner.lastfm_username => {
            if owner.phase == ImportPhase::Suspended {
                if owner.requires_spotify_ownership() {
                    let _ = current_spotify_binding_is_current(
                        service,
                        lastfm,
                        spotify_membership,
                        provider,
                        connection_state,
                        true,
                    )
                    .await?;
                }
                return Ok(false);
            }
            if owner.requires_spotify_ownership() {
                current_spotify_binding_is_current(
                    service,
                    lastfm,
                    spotify_membership,
                    provider,
                    connection_state,
                    false,
                )
                .await
            } else {
                Ok(true)
            }
        }
        Ok(_) | Err(_) => {
            service.suspend_for_account_mismatch().await?;
            Ok(false)
        }
    }
}

async fn current_spotify_binding_is_current<T>(
    service: &Service,
    lastfm: &crate::lastfm::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, String>,
    connection_state: impl FnOnce() -> Result<bool, String>,
    allow_suspended: bool,
) -> Result<bool, String>
where
    T: retune_spotify::client::Transport,
{
    let Some(owner) = service.owner_phase().await else {
        return Ok(false);
    };
    if owner.spotify_account_id.is_none() {
        return Ok(true);
    }
    let membership_guard = spotify_membership.lock().await;
    let expected = owner.spotify_account_id.as_deref().unwrap_or_default();
    let cached = membership_guard.snapshot();
    if cached_spotify_identity_matches(expected, &cached) == Some(false) {
        service.suspend_for_account_mismatch().await?;
        return Ok(false);
    }
    let binding = match current_account_binding(
        service,
        lastfm,
        &membership_guard,
        provider,
        connection_state,
        false,
        true,
        allow_suspended,
    )
    .await
    {
        Ok((binding, _)) => binding,
        Err(_) => {
            service.suspend_for_account_mismatch().await?;
            return Ok(false);
        }
    };
    debug_assert_eq!(binding.lastfm_username, owner.lastfm_username);
    Ok(true)
}

async fn current_import_view(
    service: &Service,
    lastfm: &crate::lastfm::Service,
) -> Result<ImportStateView, String> {
    let Some(owner) = service.owner_phase().await else {
        return Ok(service.state().await);
    };
    match lastfm
        .with_import_owner(&owner.lastfm_username, || async {
            Ok(service.state().await)
        })
        .await?
    {
        Some(view) => Ok(view),
        None => {
            service.suspend_for_account_mismatch().await?;
            Ok(service.state().await)
        }
    }
}

fn cached_spotify_account(
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
) -> Option<String> {
    let library = spotify_membership.snapshot();
    (!library.account_id.is_empty()).then_some(library.account_id)
}

async fn recover_before_apply_job(
    library: &crate::library_state::LibraryState,
    lastfm: &Arc<crate::lastfm::Service>,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    service: &Service,
) -> Result<(), String> {
    recover_pending_incremental_journal(library, lastfm, spotify_membership, service).await
}

async fn prepare_accept_all_batches<F, Fut>(
    service: &Service,
    mut prepare: F,
) -> Result<AcceptAllSummary, String>
where
    F: FnMut(u32, String, String) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    // Keep the session resident but release the read lock before matching.
    let (requests, _lease) = service
        .read_review(|session| batch_match_plan(session, None))
        .await?;
    for (batch_id, artist, album) in requests {
        prepare(batch_id, artist, album).await?;
    }
    let (summary, _summary_lease) = service
        .read_review(|session| {
            let (albums, tracks) = accept_all_entity_uris(session);
            AcceptAllSummary {
                album_entities: albums.len() as u32,
                track_entities: tracks.len() as u32,
            }
        })
        .await?;
    Ok(summary)
}

async fn select_best_matches_for_batch(
    service: &Service,
    username: &str,
    spotify_account_id: &str,
    batch_id: u32,
    artist: &str,
    album: &str,
) -> Result<(), String> {
    let Some(page) = service.page_for_work(batch_id, artist, album).await? else {
        return Err("Unknown Last.fm import review batch.".into());
    };
    let collection_shaped = page.collection_shaped;
    let mut selected_album_uris = BTreeSet::new();
    for item in page.rows {
        if !matches!(
            item.decision.status,
            RowStatus::Pending | RowStatus::Skipped
        ) {
            continue;
        }
        let Some(result) = item.match_result else {
            continue;
        };
        if result.selected_uri.is_some() {
            continue;
        }
        if collection_shaped {
            // Collection ratification already records only conservative track
            // matches; unresolved candidates must stay unresolved in Accept All.
            continue;
        }
        let Some(candidate) = best_candidate(&result) else {
            continue;
        };
        if candidate.uri.starts_with("spotify:album:")
            && !selected_album_uris.insert(candidate.uri.clone())
        {
            continue;
        }
        service
            .select_match(
                username,
                spotify_account_id,
                batch_id,
                &item.source.stable_id,
                &candidate.uri,
            )
            .await?;
    }
    Ok(())
}

async fn enqueue_next_accept_all_job(service: &Service) -> Result<bool, String> {
    loop {
        let _transition = service.begin_review_transition().await?;
        let sync = service.sync_snapshot().await;
        let Some(cursor) = sync.accept_all.clone() else {
            return Ok(false);
        };
        if sync
            .apply_queue
            .iter()
            .any(|job| job.status == ApplyJobStatus::Failed)
        {
            return Ok(false);
        }
        if sync
            .apply_queue
            .iter()
            .any(|job| matches!(job.status, ApplyJobStatus::Queued | ApplyJobStatus::Running))
        {
            return Ok(true);
        }
        let (target, _lease) = service
            .with_review_jobs(|session, _| next_bulk_target(session, &cursor))
            .await?;
        let Some(target) = target else {
            return service
                .mutate_sync(|state| state.review_jobs().publish_bulk_step(&cursor, None))
                .await;
        };
        select_best_matches_for_batch(
            service,
            &cursor.lastfm_username,
            &cursor.spotify_account_id,
            target.batch.page,
            &target.artist,
            &target.album,
        )
        .await?;
        let (plan, _plan_lease) = service
            .with_review_jobs(|session, _| plan_bulk_target(session, &cursor, &target))
            .await?;
        let queued = service
            .mutate_sync(|state| {
                state
                    .review_jobs()
                    .publish_bulk_step(&cursor, Some((target.index, plan)))
            })
            .await?;
        if queued {
            log::info!(target: "lastfm_import", "accept-all queued batch={}", target.batch.page);
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retune_spotify::client::{fake_client, Response, SearchSource};

    #[tokio::test]
    async fn importer_network_search_clears_quota_but_cache_hit_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let cooldown_store = crate::store::FsCooldownStore::new(dir.path());
        let now = crate::unix_now();
        let deadline = now.saturating_add(300);
        cooldown_store
            .record_cooldown("/search", crate::store::CooldownKind::Quota, deadline, now)
            .unwrap();
        let client = fake_client(
            [Response::json(
                200,
                serde_json::json!({
                    "albums": {"items": [], "next": null, "total": 0}
                }),
            )],
            "",
        );

        let (_, source) = album_candidates_with_source(&client, "Artist Album", None, None, &[])
            .await
            .unwrap();
        assert_eq!(source, SearchSource::Network);
        clear_search_quota(&cooldown_store, source).unwrap();
        assert!(cooldown_store.effective_cooldown(now).unwrap().is_none());

        cooldown_store
            .record_cooldown("/search", crate::store::CooldownKind::Quota, deadline, now)
            .unwrap();
        let (_, source) = album_candidates_with_source(&client, "Artist Album", None, None, &[])
            .await
            .unwrap();
        assert_eq!(source, SearchSource::Cache);
        clear_search_quota(&cooldown_store, source).unwrap();
        assert_eq!(
            cooldown_store
                .effective_cooldown(now)
                .unwrap()
                .unwrap()
                .deadline,
            deadline
        );
        assert_eq!(client.transport().requests().len(), 1);
    }
}

#[cfg(test)]
mod integration_tests;
