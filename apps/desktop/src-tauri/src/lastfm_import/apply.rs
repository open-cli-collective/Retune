use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    pin::Pin,
};

use super::{
    collection_selected_albums,
    model::{
        AcceptAllCursor, ApplyFailure, ApplyFailureCode, ApplyJobStage, ApplyJobStatus,
        ApplyMembership, ApplyPlan, ImportApplyFinished, ImportStateView, LastFmImportSessionV2,
        PageOptions, ReviewApplyJob, RowStatus,
    },
    review_phase_allowed, Service,
};
use retune_app::lastfm::review::{decision_batch, finish_decision, prepare_apply};

impl ApplyFailure {
    pub(super) fn apply_failed(message: impl Into<String>) -> Self {
        Self {
            code: ApplyFailureCode::ApplyFailed,
            message: message.into(),
            endpoint_family: None,
            retry_at: None,
            ambiguous_outcome: false,
        }
    }
}

impl From<String> for ApplyFailure {
    fn from(message: String) -> Self {
        Self::apply_failed(message)
    }
}

impl From<&str> for ApplyFailure {
    fn from(message: &str) -> Self {
        Self::apply_failed(message)
    }
}

impl From<crate::spotify_membership::SpotifyActionFailure> for ApplyFailure {
    fn from(failure: crate::spotify_membership::SpotifyActionFailure) -> Self {
        let code = match failure.kind {
            crate::spotify_membership::SpotifyActionFailureKind::RateLimited => {
                ApplyFailureCode::SpotifyRateLimited
            }
            crate::spotify_membership::SpotifyActionFailureKind::QuotaExhausted => {
                ApplyFailureCode::SpotifyQuotaExhausted
            }
            crate::spotify_membership::SpotifyActionFailureKind::Other => {
                ApplyFailureCode::ApplyFailed
            }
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

impl Service {
    pub(super) async fn enqueue_apply_plan(
        &self,
        plan: ApplyPlan,
        bulk_index: Option<usize>,
    ) -> Result<ImportStateView, String> {
        let job_id = format!("{}:{}", plan.session_id, plan.batch_id);
        log::info!(
            target: "lastfm_import",
            "apply enqueue job={} batch={} account={}",
            job_id,
            plan.batch_id,
            plan.spotify_account_id
        );
        self.mutate_sync(|state| {
            let failed = state
                .apply_queue
                .iter()
                .find(|job| job.id == job_id && job.status == ApplyJobStatus::Failed)
                .cloned();
            if let Some(failed) = &failed {
                if failed.plan != plan {
                    return Err(
                        "Apply choices are frozen; retry the failed batch with the same choices."
                            .into(),
                    );
                }
            } else if state
                .apply_queue
                .iter()
                .any(|job| job.status == ApplyJobStatus::Failed && job.id != job_id)
            {
                return Err(
                    "Retry the failed Last.fm apply batch before queuing another batch.".into(),
                );
            }
            if state.accept_all.is_some() && bulk_index.is_none() && failed.is_none() {
                return Err("Accept All is already applying this Last.fm review.".into());
            }
            if state.apply_queue.iter().any(|job| {
                job.id == job_id
                    && matches!(job.status, ApplyJobStatus::Queued | ApplyJobStatus::Running)
            }) {
                return Err("This Last.fm review batch is already queued for application.".into());
            }
            if let Some(failed) = &failed {
                if let Some(bulk_index) = failed.bulk_index {
                    state.accept_all.get_or_insert_with(|| AcceptAllCursor {
                        session_id: failed.plan.session_id.clone(),
                        lastfm_username: failed.plan.lastfm_username.clone(),
                        spotify_account_id: failed.plan.spotify_account_id.clone(),
                        next_batch_index: bulk_index,
                    });
                }
            }
            if let Some(job) = state.apply_queue.iter_mut().find(|job| job.id == job_id) {
                let failed = failed.expect("the queued/running duplicate was rejected above");
                job.plan = failed.plan;
                job.status = ApplyJobStatus::Queued;
                job.error = None;
                job.error_code = None;
                job.retry_at = None;
                job.bulk_index = failed.bulk_index.or(bulk_index);
            } else {
                state.apply_queue.push(ReviewApplyJob {
                    id: job_id,
                    plan,
                    status: ApplyJobStatus::Queued,
                    stage: ApplyJobStage::Upstream,
                    attempt: 0,
                    error: None,
                    error_code: None,
                    retry_at: None,
                    bulk_index,
                });
            }
            Ok(())
        })
        .await?;
        Ok(self.state().await)
    }

    pub(super) async fn retry_failed_apply(
        &self,
        session_id: &str,
        batch_id: u32,
        lastfm_username: &str,
        spotify_account_id: &str,
    ) -> Result<ImportStateView, String> {
        let job_id = format!("{session_id}:{batch_id}");
        let plan = self
            .sync_snapshot()
            .await
            .apply_queue
            .into_iter()
            .find(|job| job.id == job_id && job.status == ApplyJobStatus::Failed)
            .ok_or_else(|| "This Last.fm apply batch is not failed and retryable.".to_string())?
            .plan;
        if plan.lastfm_username != lastfm_username || plan.spotify_account_id != spotify_account_id
        {
            return Err("The failed Last.fm apply batch belongs to another account.".into());
        }
        self.enqueue_apply_plan(plan, None).await
    }

    pub(super) async fn next_apply_job(&self) -> Option<ReviewApplyJob> {
        let queue = self.sync_snapshot().await.apply_queue;
        for job in queue {
            if job.status == ApplyJobStatus::Failed {
                return None;
            }
            if matches!(job.status, ApplyJobStatus::Queued | ApplyJobStatus::Running) {
                return Some(job);
            }
        }
        None
    }

    pub(super) async fn claim_apply_job(&self, id: &str) -> Result<Option<ReviewApplyJob>, String> {
        self.mutate_sync(|state| {
            let Some(job) = state.apply_queue.iter_mut().find(|job| job.id == id) else {
                return Ok(None);
            };
            if !matches!(job.status, ApplyJobStatus::Queued | ApplyJobStatus::Running) {
                return Ok(None);
            }
            job.status = ApplyJobStatus::Running;
            job.attempt = job.attempt.saturating_add(1);
            job.error = None;
            job.error_code = None;
            job.retry_at = None;
            log::info!(
                target: "lastfm_import",
                "apply claim job={} attempt={} stage={:?}",
                job.id,
                job.attempt,
                job.stage
            );
            Ok(Some(job.clone()))
        })
        .await
    }

    pub(super) async fn mark_apply_stage(
        &self,
        id: &str,
        stage: ApplyJobStage,
    ) -> Result<(), String> {
        self.mutate_sync(|state| {
            let Some(job) = state.apply_queue.iter_mut().find(|job| job.id == id) else {
                return Err("Last.fm apply job disappeared before its stage checkpoint.".into());
            };
            if job.status != ApplyJobStatus::Running {
                return Err("Last.fm apply job is no longer running.".into());
            }
            job.stage = stage;
            Ok(())
        })
        .await
    }

    #[cfg(test)]
    pub(super) async fn fail_apply_job(&self, id: &str, message: String) -> Result<(), String> {
        self.fail_apply_job_with(id, ApplyFailure::apply_failed(message))
            .await
    }

    pub(super) async fn fail_apply_job_with(
        &self,
        id: &str,
        failure: ApplyFailure,
    ) -> Result<(), String> {
        log::warn!(
            target: "lastfm_import",
            "apply failure job={} code={:?} family={:?} ambiguous={} message={}",
            id,
            failure.code,
            failure.endpoint_family,
            failure.ambiguous_outcome,
            failure.message
        );
        self.mutate_sync(|state| {
            let bulk_job = state
                .apply_queue
                .iter()
                .find(|job| job.id == id)
                .filter(|job| job.bulk_index.is_some())
                .map(|job| job.plan.session_id.clone());
            if let Some(job) = state.apply_queue.iter_mut().find(|job| job.id == id) {
                job.status = ApplyJobStatus::Failed;
                job.error = Some(failure.message.clone());
                job.error_code = Some(failure.code);
                job.retry_at = failure.retry_at;
            }
            if state
                .accept_all
                .as_ref()
                .is_some_and(|cursor| bulk_job.as_deref() == Some(cursor.session_id.as_str()))
            {
                // Park the bulk cursor with the frozen failed job. This makes the
                // failed batch visible and retryable after a restart; a successful
                // retry restores the cursor from its persisted bulk index.
                state.accept_all = None;
            }
            Ok(())
        })
        .await
    }

    pub(super) async fn remove_apply_job(
        &self,
        id: &str,
    ) -> Result<Option<ReviewApplyJob>, String> {
        self.mutate_sync(|state| {
            let index = state.apply_queue.iter().position(|job| job.id == id);
            let Some(index) = index else {
                return Ok(None);
            };
            let job = state.apply_queue.remove(index);
            if let Some(bulk_index) = job.bulk_index {
                if let Some(cursor) = state.accept_all.as_mut() {
                    if cursor.session_id == job.plan.session_id
                        && cursor.next_batch_index <= bulk_index
                    {
                        cursor.next_batch_index = bulk_index.saturating_add(1);
                    }
                }
            }
            Ok(Some(job))
        })
        .await
    }

    pub(super) fn claim_apply_runner(&self) -> Option<super::RunnerGuard> {
        super::RunnerGuard::claim(&self.apply_running, &self.self_weak)
    }
}

pub(super) async fn apply_page(
    service: &Service,
    batch_id: u32,
    (artist, album): (&str, &str),
    selected_ids: &[String],
    archive_batch: bool,
    archive_remainder: bool,
    options: PageOptions,
) -> Result<ImportStateView, String> {
    let (plan, _lease) = service
        .with_review_jobs(|session, jobs| {
            prepare_apply(
                session,
                jobs,
                batch_id,
                (artist, album),
                selected_ids,
                archive_batch,
                archive_remainder,
                options,
            )
        })
        .await?;
    let username = plan.lastfm_username.clone();
    let view = service.enqueue_apply_plan(plan, None).await?;
    log::info!(
        target: "lastfm_import",
        "apply enqueued batch={} user={}",
        batch_id,
        username
    );
    Ok(view)
}

/// A failed final checkpoint can outlive a successful decision. Only retire
/// displaced, fully accounted-for jobs. Earlier effects must never be replayed.
pub(super) fn retire_displaced_decisions(
    session: &LastFmImportSessionV2,
    sync: &mut super::LastFmSyncState,
) -> bool {
    if !review_phase_allowed(session.phase) || sync.accept_all.is_some() {
        return false;
    }
    let before = sync.apply_queue.len();
    sync.apply_queue.retain(|job| {
        let plan = &job.plan;
        if job.status != ApplyJobStatus::Failed
            || job.stage != ApplyJobStage::Decision
            || job.bulk_index.is_some()
            || plan.session_id != session.cache_id
            || session.lastfm_username != plan.lastfm_username
            || session.spotify_account_id.as_deref() != Some(plan.spotify_account_id.as_str())
            || sync
                .lastfm_username
                .as_ref()
                .is_some_and(|name| name != &plan.lastfm_username)
            || sync
                .spotify_account_id
                .as_ref()
                .is_some_and(|id| id != &plan.spotify_account_id)
            || !plan.committed_ids.iter().all(|id| {
                session
                    .decisions
                    .get(id)
                    .is_some_and(|d| d.status == RowStatus::Done)
            })
        {
            return true;
        }
        let Some(batch) = decision_batch(session, plan) else {
            return true;
        };
        batch.page == plan.batch_id
            || batch.source_ids.len() != plan.committed_ids.len()
            || (plan.archive_remainder
                && !batch
                    .source_ids
                    .iter()
                    .all(|id| session.archived_source_ids.contains(id)))
    });
    sync.apply_queue.len() != before
}

pub(super) async fn commit_apply_plan(service: &Service, plan: &ApplyPlan) -> Result<(), String> {
    service
        .mutate_session(|current| finish_decision(current, plan).map(|session| (Some(session), ())))
        .await
}

fn cached_collection_tracks_for_apply(
    session: &LastFmImportSessionV2,
    plan: &ApplyPlan,
    added_at: u64,
) -> Vec<retune_core::model::NewTrack> {
    let wanted = plan.metadata_uris.iter().collect::<BTreeSet<_>>();
    let category = plan
        .options
        .genre
        .as_deref()
        .map(str::trim)
        .filter(|genre| !genre.is_empty())
        .unwrap_or(retune_core::UNCATEGORIZED)
        .to_owned();
    let mut tracks = BTreeMap::new();
    for album in collection_selected_albums(session, plan.batch_id) {
        for (index, uri) in album.matching.track_uris.iter().enumerate() {
            if !wanted.contains(uri) || tracks.contains_key(uri) {
                continue;
            }
            let Some(name) = album
                .matching
                .track_names
                .get(index)
                .filter(|name| !name.is_empty())
            else {
                continue;
            };
            tracks.insert(
                uri.clone(),
                retune_core::model::NewTrack {
                    uri: uri.clone(),
                    source: retune_core::model::SourceId::Music,
                    cat: category.clone(),
                    art: album
                        .matching
                        .track_artists
                        .get(index)
                        .filter(|artist| !artist.is_empty())
                        .unwrap_or(&album.matching.artist)
                        .clone(),
                    alb: album
                        .matching
                        .track_albums
                        .get(index)
                        .filter(|name| !name.is_empty())
                        .unwrap_or(&album.matching.name)
                        .clone(),
                    name: name.clone(),
                    duration: std::time::Duration::from_secs(
                        album
                            .matching
                            .track_durations
                            .get(index)
                            .copied()
                            .unwrap_or_default(),
                    ),
                    track_no: album.track_numbers.get(index).copied().flatten(),
                    disc_no: None,
                    added_at: Some(added_at),
                    release_date: album.release_date.clone(),
                    kind: Some("Spotify".into()),
                    bitrate_kbps: None,
                },
            );
        }
    }
    tracks.into_values().collect()
}

pub(super) type ApplyEffectFuture = Pin<Box<dyn Future<Output = Result<(), ApplyFailure>> + Send>>;

pub(super) async fn run_apply_upstream_effect<T: retune_spotify::client::Transport>(
    service: &Service,
    membership: &mut crate::spotify_membership::SpotifyMembershipGuard,
    library_owner: &crate::library_state::LibraryOwner,
    cooldown_store: &crate::store::FsCooldownStore,
    provider: &retune_spotify::client::SpotifyClient<T>,
    plan: &ApplyPlan,
    added_at: u64,
) -> Result<(), ApplyFailure> {
    match &plan.membership {
        ApplyMembership::None => {}
        ApplyMembership::Album { uri, name, artist } => {
            let saved = crate::spotify_membership::save_album_locked(
                provider,
                membership,
                library_owner,
                cooldown_store,
                uri,
                name,
                artist,
                added_at,
            )
            .await?;
            if saved.album_uri != *uri {
                return Err("Spotify returned a different album than the selected match.".into());
            }
        }
        ApplyMembership::Tracks(uris) => {
            let cached_tracks = service
                .snapshot_for_work()
                .await?
                .as_ref()
                .map(|snapshot| {
                    cached_collection_tracks_for_apply(&snapshot.session, plan, added_at)
                })
                .unwrap_or_default();
            crate::spotify_membership::save_tracks_locked(
                provider,
                membership,
                library_owner,
                cooldown_store,
                uris.clone(),
                cached_tracks,
                added_at,
            )
            .await?;
        }
        ApplyMembership::AlbumsAndTracks { albums, tracks } => {
            for album in albums {
                let saved = crate::spotify_membership::save_album_locked(
                    provider,
                    membership,
                    library_owner,
                    cooldown_store,
                    &album.uri,
                    &album.name,
                    &album.artist,
                    added_at,
                )
                .await?;
                if saved.album_uri != album.uri {
                    return Err(
                        "Spotify returned a different album than the selected match.".into(),
                    );
                }
            }
            if !tracks.is_empty() {
                let cached_tracks = service
                    .snapshot_for_work()
                    .await?
                    .as_ref()
                    .map(|snapshot| {
                        cached_collection_tracks_for_apply(&snapshot.session, plan, added_at)
                    })
                    .unwrap_or_default();
                crate::spotify_membership::save_tracks_locked(
                    provider,
                    membership,
                    library_owner,
                    cooldown_store,
                    tracks.clone(),
                    cached_tracks,
                    added_at,
                )
                .await?;
            }
        }
    }
    log::info!(target: "lastfm_import", "apply upstream complete batch={}", plan.batch_id);
    Ok(())
}

pub(super) async fn execute_apply_job<F>(
    service: &Service,
    job: &ReviewApplyJob,
    mut effect: F,
) -> Result<(), ApplyFailure>
where
    F: FnMut(ApplyJobStage, ApplyPlan) -> ApplyEffectFuture,
{
    for (stage, next_stage) in [
        (ApplyJobStage::Upstream, ApplyJobStage::Local),
        (ApplyJobStage::Local, ApplyJobStage::Mappings),
        (ApplyJobStage::Mappings, ApplyJobStage::Decision),
        (ApplyJobStage::Decision, ApplyJobStage::Decision),
    ] {
        if job.stage > stage {
            continue;
        }
        effect(stage, job.plan.clone()).await?;
        if stage == ApplyJobStage::Decision {
            service.remove_apply_job(&job.id).await?;
        } else {
            service.mark_apply_stage(&job.id, next_stage).await?;
        }
    }
    Ok(())
}

pub(super) fn apply_failure_event(batch_id: u32, failure: &ApplyFailure) -> ImportApplyFinished {
    ImportApplyFinished::Failed {
        batch_id,
        code: failure.code,
        message: failure.message.clone(),
        retry_at: failure.retry_at,
    }
}

pub(super) async fn apply_work_pending(service: &Service) -> bool {
    let sync = service.sync_snapshot().await;
    service.next_apply_job().await.is_some()
        || (sync
            .apply_queue
            .iter()
            .all(|job| job.status != ApplyJobStatus::Failed)
            && sync.accept_all.is_some())
}
