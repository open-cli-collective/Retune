//! The Last.fm importer: download, matching, review and apply for one account.
//! `UseCases` is the whole interactive surface; hosts add windows or prompts.
pub(crate) use crate::lastfm::review::*;
use crate::message::{MessageCode, UserMessage};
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
use crate::lastfm::connection::{AcceptedScrobbleReceipt, ScrobbleMetadata};

#[cfg(test)]
use crate::lastfm::storage::checkpoint;
use crate::lastfm::storage::{self as store, cluster_store, LASTFM_SYNC_VERSION};
fn clear_search_quota(
    cooldown_store: &crate::store::FsCooldownStore,
    source: retune_spotify::client::SearchSource,
) -> Result<(), UserMessage> {
    cooldown_store
        .clear_quota_after_search(source, crate::unix_now())
        .map_err(|error| error.to_string().into())
}

mod application;
mod apply;
pub use application::{Owners, UseCases};
pub(crate) use apply::execute_apply_job;

mod collection;
mod coordinator;
mod incremental;
mod matching;
pub mod model;
#[cfg(test)]
use matching::is_album_search_term;
#[cfg(test)]
use model::{CollectionAlbumMatchState, SourceVariant};
mod reconciliation;
mod review;
#[cfg(test)]
use crate::lastfm::sync::{incremental_cache_id, IncrementalRange};
#[cfg(test)]
use model::ApplyJobStatus;
mod service;
mod source;

#[cfg(test)]
use apply::{apply_work_pending, commit_apply_plan, run_apply_upstream_effect};

use collection::*;
pub use collection::{ReviewBatchKey, ReviewTarget};
use coordinator::*;
use incremental::*;
#[cfg(test)]
pub(crate) use matching::classify_album_candidates_by_name;
use matching::{
    album_search_term, album_tracks_complete, collection_album_candidate, preserve_match_selection,
    CollectionLookup, CollectionMembership,
};
#[cfg(test)]
use matching::{
    album_track_candidate, album_track_match_index, automatic_album_candidate,
    classify_album_candidates_for_rows, collection_album_search_term, collection_track_candidates,
    match_result_for, rank_collection_candidates, ratify_collection_result,
    ratify_collection_result_with_selected_albums, track_search_term,
};
#[allow(unused_imports)]
pub use model::LastFmAlbumMapping;
#[cfg(test)]
use model::LastFmApplicationJournal;
pub use model::ReviewAction;
use model::{AcceptAllCursor, ApplyJobStage, LastFmSyncState, ReviewApplyJob};
pub use model::{
    AcceptAllSummary, AlbumCandidate, CollectionAlbumCandidate, CountMode, ImportDefaults,
    ImportMatchSelection, ImportPageView, ImportPhase, ImportQueuePage, ImportStateView,
    LastFmImportSessionV2, LastFmMappings, MatchResult, PersistedLastFmMappings, RowStatus,
    SourceRow,
};
#[cfg(test)]
use model::{
    AlbumRelation, ApplyFailure, ApplyMembership, ApplyPlan, ImportBatch, PageOptions, RowDecision,
};
#[allow(unused_imports)]
pub use model::{
    ApplyFailureCode, Confidence, ExternalScrobble, HistoryUpdate, ParsedScrobble,
    ReconciliationResult,
};
#[cfg(test)]
use model::{
    CachedRawPage, CollectionTrackMatchStatus, ParsedRecentTracksPage, QueueStatus,
    RawCacheManifest, RetryableError,
};
#[cfg(test)]
use reconciliation::apply_history_updates;
#[cfg(test)]
use reconciliation::apply_incremental_updates;
#[cfg(test)]
use reconciliation::reconcile_incremental;
#[allow(unused_imports)]
pub(crate) use reconciliation::resolved_timestamps;
use reconciliation::source_album_key;
use review::*;
#[cfg(test)]
use service::requires_spotify_ownership;
pub use service::RunnerGuard;
pub use service::Service;
#[cfg(test)]
use source::aggregate_scrobbles;
pub(crate) use source::normalize_for_match;
pub(crate) use source::run_import;
#[cfg(test)]
use source::SourceWindowOutcome;
#[cfg(test)]
use source::{
    download_page_window, source_id, source_page_window, source_runner_step, SourceRunnerStep,
};
#[cfg(test)]
use store::incremental_cache_session;
pub use store::normalize_restored_mappings;
use store::{
    suspended_source_phase, ImportSessionStore, IncrementalStore, MappingsStore, ReviewTransaction,
    ReviewTransactionStore,
};

pub async fn history_cutoff(
    settings: &crate::store::SettingsState,
    username: &str,
) -> Result<u64, UserMessage> {
    let (cutoff, _) = settings
        .mutate(
            |settings| {
                crate::settings::reconcile_lastfm_scrobbling_profile(
                    settings,
                    username,
                    crate::unix_now(),
                );
                settings
                    .lastfm_scrobbling_profile
                    .as_ref()
                    .map(|profile| profile.started_at)
                    .ok_or_else(|| "Could not establish the Last.fm history cutoff.".into())
            },
            |_, _| Ok(()),
        )
        .await?;
    Ok(cutoff)
}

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
    ImportStateView::project(session)
}

pub async fn lastfm_username(
    lastfm: &crate::lastfm::connection::Service,
) -> Result<String, UserMessage> {
    lastfm
        .state()
        .await
        .username
        .ok_or_else(|| MessageCode::LastfmNotConnected.into())
}

/// Only a different connected account stops an import. One that cannot be
/// checked right now (signed out, offline, rate limited, still loading) is
/// assumed to be the same account, and reading never contacts Spotify.
pub(crate) async fn different_account_connected(
    owner: &service::ImportOwnerPhase,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
) -> bool {
    lastfm
        .state()
        .await
        .username
        .is_some_and(|username| username != owner.lastfm_username)
        || (owner.requires_spotify_ownership()
            && owner.spotify_account_id.as_deref().is_some_and(|expected| {
                spotify_membership
                    .inspect(|cached| cached_spotify_identity_matches(expected, cached))
                    == Some(false)
            }))
}

async fn ensure_import_readable(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
) -> Result<bool, UserMessage> {
    let Some(owner) = service.owner_phase().await else {
        return Ok(true);
    };
    let suspended = owner.phase == ImportPhase::Suspended;
    if different_account_connected(&owner, lastfm, spotify_membership).await {
        if !suspended {
            service.suspend_for_account_mismatch().await?;
        }
        return Ok(false);
    }
    if suspended {
        return service
            .resume_suspended_review(&owner.lastfm_username)
            .await;
    }
    Ok(true)
}

async fn current_import_view(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
) -> Result<ImportStateView, UserMessage> {
    read_for_import_owner(service, lastfm, || service.state()).await
}

async fn read_for_import_owner<T: Send, F: Future<Output = T> + Send>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    read: impl Fn() -> F + Sync,
) -> Result<T, UserMessage> {
    let Some(owner) = service.owner_phase().await else {
        return Ok(read().await);
    };
    if let Some(value) = lastfm
        .with_import_owner(&owner.lastfm_username, || async { Ok(read().await) })
        .await?
    {
        return Ok(value);
    }
    service.suspend_for_account_mismatch().await?;
    Ok(read().await)
}

pub(crate) async fn check_progress_owner(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
) -> Result<(), UserMessage> {
    read_for_import_owner(service, lastfm, || std::future::ready(())).await
}

fn cached_spotify_account(
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
) -> Option<String> {
    // Sync can use an established account even when saved tracks are incomplete.
    spotify_membership.inspect(|library| library.known_account().map(str::to_owned))
}

pub(crate) async fn recover_before_apply_job(
    library: &crate::store::LibraryState,
    lastfm: &Arc<crate::lastfm::connection::Service>,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    service: &Service,
) -> Result<(), UserMessage> {
    recover_pending_incremental_journal(library, lastfm, spotify_membership, service).await
}

async fn prepare_accept_all_batches<F, Fut>(
    service: &Service,
    mut prepare: F,
) -> Result<AcceptAllSummary, UserMessage>
where
    F: FnMut(u32, String, String) -> Fut,
    Fut: Future<Output = Result<(), UserMessage>>,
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
    transition: &tokio::sync::MutexGuard<'_, ()>,
    username: &str,
    spotify_account_id: &str,
    batch_id: u32,
    artist: &str,
    album: &str,
) -> Result<(), UserMessage> {
    let Some(page) = service.page_for_work(batch_id, artist, album).await? else {
        return Err(MessageCode::ImportBatchNotFound.into());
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
            .select_under_transition(
                transition,
                username,
                spotify_account_id,
                batch_id,
                &[(item.source.stable_id, candidate.uri.clone())],
            )
            .await?;
    }
    Ok(())
}

async fn enqueue_next_accept_all_job(service: &Service) -> Result<bool, UserMessage> {
    loop {
        let transition = service.begin_review_transition().await?;
        let cursor = match service
            .inspect_sync(|s| next_bulk_step(&s.apply_queue, s.accept_all.as_ref()))
            .await
        {
            BulkStep::Stop => return Ok(false),
            BulkStep::DrainQueue => return Ok(true),
            BulkStep::Plan(cursor) => cursor,
        };
        let (target, _lease) = service
            .with_review_jobs(|session, jobs| next_bulk_target(session, jobs, &cursor))
            .await?;
        let Some(target) = target else {
            return service
                .mutate_sync(|state| state.review_jobs().publish_bulk_step(&cursor, None))
                .await;
        };
        select_best_matches_for_batch(
            service,
            &transition,
            &cursor.lastfm_username,
            &cursor.spotify_account_id,
            target.batch.page,
            &target.artist,
            &target.album,
        )
        .await?;
        let (plan, _plan_lease) = service
            .with_review_jobs(|session, jobs| plan_bulk_target(session, jobs, &cursor, &target))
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

    #[test]
    fn history_cutoff_is_persisted_for_the_account() {
        use crate::settings::LastFmScrobblingProfile;
        use crate::store::{FsSettingsStore, Settings, SettingsState};
        let temp = tempfile::tempdir().unwrap();
        let settings = SettingsState::new(Settings::default(), FsSettingsStore::new(temp.path()));

        let cutoff = crate::tasks::block_on(history_cutoff(&settings, "listener")).unwrap();

        assert!(cutoff > 0);
        assert_eq!(
            crate::tasks::block_on(history_cutoff(&settings, "listener")),
            Ok(cutoff)
        );
        assert_eq!(
            settings.snapshot().lastfm_scrobbling_profile,
            Some(LastFmScrobblingProfile {
                username: "listener".into(),
                started_at: cutoff,
            })
        );
    }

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

        let (_, source) =
            album_candidates_with_source(&client, "Artist Album", AlbumDiscovery::Manual, |_| {})
                .await
                .unwrap();
        assert_eq!(source, SearchSource::Network);
        clear_search_quota(&cooldown_store, source).unwrap();
        assert!(cooldown_store.effective_cooldown(now).unwrap().is_none());

        cooldown_store
            .record_cooldown("/search", crate::store::CooldownKind::Quota, deadline, now)
            .unwrap();
        let (_, source) =
            album_candidates_with_source(&client, "Artist Album", AlbumDiscovery::Manual, |_| {})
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
