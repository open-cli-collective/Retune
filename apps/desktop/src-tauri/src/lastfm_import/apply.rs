use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    pin::Pin,
};

use super::{
    collection_selected_albums,
    model::{
        ApplyFailure, ApplyFailureCode, ApplyJobStage, ApplyMembership, ApplyPlan,
        ImportApplyFinished, ImportStateView, LastFmImportSessionV2, ReviewApplyJob,
    },
    Service,
};
use retune_app::lastfm::review::{
    finish_decision_with_page, prepare_apply, retry_plan, ReviewJobs,
};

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

impl super::LastFmSyncState {
    pub(super) fn review_jobs(&mut self) -> ReviewJobs<'_> {
        ReviewJobs {
            apply_queue: &mut self.apply_queue,
            accept_all: &mut self.accept_all,
        }
    }
}
impl Service {
    pub(super) async fn enqueue_apply_plan(
        &self,
        plan: ApplyPlan,
        bulk_index: Option<usize>,
    ) -> Result<(), String> {
        log::info!(
            target: "lastfm_import",
            "apply enqueue batch={} account={}",
            plan.batch_id,
            plan.spotify_account_id
        );
        self.mutate_sync(|state| state.review_jobs().enqueue(plan, bulk_index))
            .await
    }

    pub(super) async fn retry_failed_apply(
        &self,
        session_id: &str,
        batch_id: u32,
        lastfm_username: &str,
        spotify_account_id: &str,
    ) -> Result<ImportStateView, String> {
        let _transition = self.begin_review_transition().await?;
        let (plan, _lease) = self
            .with_review_jobs(|session, jobs| {
                retry_plan(
                    session,
                    jobs,
                    session_id,
                    batch_id,
                    lastfm_username,
                    spotify_account_id,
                )
            })
            .await?;
        self.mutate_sync(|state| state.review_jobs().resume_failed(&plan))
            .await?;
        Ok(self.state().await)
    }

    async fn resume_failed_plan(&self, plan: &ApplyPlan) -> Result<(), String> {
        self.mutate_sync(|state| state.review_jobs().retry(plan))
            .await
    }

    // Events address the current view. The persisted ID and frozen plan stay unchanged.
    pub(super) async fn apply_event_page(&self, plan: &ApplyPlan) -> u32 {
        self.with_review_jobs(|session, _| {
            Ok(super::decision_batch(session, plan).map(|batch| batch.page))
        })
        .await
        .ok()
        .and_then(|(page, _)| page)
        .unwrap_or(plan.batch_id)
    }

    pub(super) async fn apply_work(&self) -> Option<super::ApplyWork> {
        self.inspect_sync(|state| {
            let bulk = state.accept_all.is_some();
            super::work_pending(&state.apply_queue, bulk)
                .then(|| super::ApplyWork::read(&state.apply_queue, bulk))
        })
        .await
    }

    #[cfg(test)]
    pub(super) async fn next_apply_job(&self) -> Option<ReviewApplyJob> {
        super::next_job(&self.sync_state.lock().await.apply_queue).cloned()
    }

    pub(super) async fn claim_apply_job(&self, id: &str) -> Result<Option<ReviewApplyJob>, String> {
        let claimed = self
            .mutate_sync(|state| Ok(state.review_jobs().claim(id)))
            .await?;
        if let Some(job) = &claimed {
            log::info!(target: "lastfm_import", "apply claim job={} attempt={} stage={:?}",job.id,job.attempt,job.stage);
        }
        Ok(claimed)
    }

    pub(super) async fn mark_apply_stage(
        &self,
        id: &str,
        stage: ApplyJobStage,
    ) -> Result<(), String> {
        self.mutate_sync(|state| state.review_jobs().checkpoint(id, stage))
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
            state
                .review_jobs()
                .fail(id, failure.message, failure.code, failure.retry_at);
            Ok(())
        })
        .await
    }

    pub(super) async fn remove_apply_job(
        &self,
        id: &str,
    ) -> Result<Option<ReviewApplyJob>, String> {
        self.mutate_sync(|state| Ok(state.review_jobs().remove(id)))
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
    options: super::ReviewControls,
) -> Result<super::ReviewStep, String> {
    let _transition = service.begin_review_transition().await?;
    let ((plan, step), _lease) = service
        .with_review_jobs(|session, jobs| {
            let options = options.options(session, batch_id, artist, album, Some(selected_ids))?;
            let plan = prepare_apply(
                session,
                jobs,
                batch_id,
                (artist, album),
                selected_ids,
                archive_batch,
                archive_remainder,
                options,
            )?;
            let step = plan.next_step(session);
            Ok((plan, step))
        })
        .await?;
    match plan {
        super::PreparedApply::Enqueue(plan) => service.enqueue_apply_plan(plan, None).await?,
        super::PreparedApply::Retry(plan) => service.resume_failed_plan(&plan).await?,
    };
    log::info!(
        target: "lastfm_import",
        "apply enqueued batch={}",batch_id
    );
    Ok(step)
}

pub(super) fn retire_displaced_decisions(
    session: &LastFmImportSessionV2,
    sync: &mut super::LastFmSyncState,
) -> bool {
    retune_app::lastfm::review::retire_displaced_decisions(
        session,
        &mut sync.apply_queue,
        sync.accept_all.is_some(),
        sync.lastfm_username.as_deref(),
        sync.spotify_account_id.as_deref(),
    )
}
pub(super) async fn commit_apply_plan(service: &Service, plan: &ApplyPlan) -> Result<(), String> {
    service
        .mutate_session_with_edit(|current| {
            finish_decision_with_page(current, plan)
                .map(|(session, page)| (Some(session), (), super::service::QueueEdit::Batch(page)))
        })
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
    let Some(batch) = super::decision_batch(session, plan) else {
        return Vec::new();
    };
    for album in collection_selected_albums(session, batch.page) {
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
    let sync = service.sync_state.lock().await;
    retune_app::lastfm::review::work_pending(&sync.apply_queue, sync.accept_all.is_some())
}
