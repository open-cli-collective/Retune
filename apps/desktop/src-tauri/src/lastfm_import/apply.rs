use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
};

use super::{
    collection_selected_albums,
    model::{
        AlbumCandidate, ApplyFailure, ApplyFailureCode, ApplyJobStage, ApplyMembership, ApplyPlan,
        ImportStateView, LastFmImportSessionV2, ReviewApplyJob,
    },
    Service,
};
use retune_app::lastfm::review::{
    due_limit_retries, finish_decision_with_page, prepare_apply, retry_plan, waits_for_limit,
};
use retune_core::model::NewTrack;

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

    /// Retry what a Spotify limit stopped, once that limit has ended.
    pub(super) async fn resume_limited_applies(&self, now: u64) -> Result<usize, String> {
        if !self
            .inspect_sync(|state| {
                state
                    .apply_queue
                    .iter()
                    .any(|job| waits_for_limit(job, now))
            })
            .await
        {
            return Ok(0);
        }
        let _transition = self.begin_review_transition().await?;
        let (due, _lease) = self
            .with_review_jobs(|session, jobs| Ok(due_limit_retries(session, jobs, now)))
            .await?;
        for retry in &due {
            self.mutate_sync(|state| state.review_jobs().resume_failed(retry))
                .await?;
            log::info!(
                target: "lastfm_import",
                "apply retry batch={} after its Spotify limit ended",
                retry.original.batch_id
            );
        }
        Ok(due.len())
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
        super::PreparedApply::Retry(retry) => {
            service
                .mutate_sync(|state| state.review_jobs().resume_failed(&retry))
                .await?
        }
    };
    log::info!(
        target: "lastfm_import",
        "apply enqueued batch={}",batch_id
    );
    Ok(step)
}

pub(super) async fn commit_apply_plan(service: &Service, plan: &ApplyPlan) -> Result<(), String> {
    service
        .mutate_session_with_edit(|current| {
            finish_decision_with_page(current, plan)
                .map(|(session, page)| (Some(session), (), super::service::QueueEdit::Batch(page)))
        })
        .await
}

fn plan_category(plan: &ApplyPlan) -> &str {
    plan.options
        .genre
        .as_deref()
        .map(str::trim)
        .filter(|genre| !genre.is_empty())
        .unwrap_or(retune_core::UNCATEGORIZED)
}

fn add_cached_tracks(
    tracks: &mut BTreeMap<String, NewTrack>,
    wanted: &BTreeSet<&String>,
    matching: &AlbumCandidate,
    category: &str,
    added_at: u64,
    details: impl Fn(usize) -> (Option<u32>, Option<String>),
) {
    for (index, uri) in matching.track_uris.iter().enumerate() {
        if !wanted.contains(uri) || tracks.contains_key(uri) {
            continue;
        }
        let Some(name) = matching
            .track_names
            .get(index)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let (track_no, release_date) = details(index);
        tracks.insert(
            uri.clone(),
            NewTrack {
                uri: uri.clone(),
                source: retune_core::model::SourceId::Music,
                cat: category.to_owned(),
                art: matching
                    .track_artists
                    .get(index)
                    .filter(|artist| !artist.is_empty())
                    .unwrap_or(&matching.artist)
                    .clone(),
                alb: matching
                    .track_albums
                    .get(index)
                    .filter(|name| !name.is_empty())
                    .unwrap_or(&matching.name)
                    .clone(),
                name: name.clone(),
                duration: std::time::Duration::from_secs(
                    matching
                        .track_durations
                        .get(index)
                        .copied()
                        .unwrap_or_default(),
                ),
                track_no,
                disc_no: None,
                added_at: Some(added_at),
                release_date,
                kind: Some("Spotify".into()),
                bitrate_kbps: None,
            },
        );
    }
}

fn cached_collection_tracks_for_apply(
    session: &LastFmImportSessionV2,
    plan: &ApplyPlan,
    added_at: u64,
) -> Vec<NewTrack> {
    let wanted = plan.metadata_uris.iter().collect::<BTreeSet<_>>();
    let mut tracks = BTreeMap::new();
    let Some(batch) = super::decision_batch(session, plan) else {
        return Vec::new();
    };
    for album in collection_selected_albums(session, batch.page) {
        add_cached_tracks(
            &mut tracks,
            &wanted,
            &album.matching,
            plan_category(plan),
            added_at,
            |index| {
                (
                    album.track_numbers.get(index).copied().flatten(),
                    album.release_date.clone(),
                )
            },
        );
    }
    tracks.into_values().collect()
}

/// Every track this plan edits that the saved matches can describe.
pub(super) fn cached_tracks_without_spotify(
    session: &LastFmImportSessionV2,
    plan: &ApplyPlan,
    added_at: u64,
) -> BTreeMap<String, NewTrack> {
    let mut tracks = cached_collection_tracks_for_apply(session, plan, added_at)
        .into_iter()
        .map(|track| (track.uri.clone(), track))
        .collect();
    let wanted = edited_uris(plan);
    for result in plan
        .committed_ids
        .iter()
        .filter_map(|id| session.matches.get(id))
    {
        for candidate in result.candidates.iter() {
            add_cached_tracks(
                &mut tracks,
                &wanted,
                candidate,
                plan_category(plan),
                added_at,
                |_| (None, None),
            );
        }
    }
    tracks
}

pub(super) fn edited_uris(plan: &ApplyPlan) -> BTreeSet<&String> {
    plan.metadata_uris
        .iter()
        .chain(plan.updates.iter().map(|update| &update.uri))
        .collect()
}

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

pub(super) fn save_cooldown(
    cooldown_store: &crate::store::FsCooldownStore,
) -> Result<Option<crate::store::Cooldown>, String> {
    cooldown_store
        .cooldown_for("/me/library", crate::unix_now())
        .map_err(|error| error.to_string())
}

/// Send saves that a Spotify limit postponed. Returns how many were sent.
pub(super) async fn send_deferred_saves<T: retune_spotify::client::Transport>(
    service: &Service,
    membership: &crate::spotify_membership::SpotifyMembership,
    library_owner: &crate::library_state::LibraryOwner,
    cooldown_store: &crate::store::FsCooldownStore,
    provider: impl Fn() -> Result<std::sync::Arc<retune_spotify::client::SpotifyClient<T>>, String>,
) -> Result<usize, String> {
    let mut sent = 0;
    loop {
        let mut guard = membership.lock().await;
        let account = guard.snapshot().account_id;
        let next = service
            .inspect_sync(|sync| {
                sync.deferred_saves
                    .iter()
                    .find(|save| save.spotify_account_id == account)
                    .cloned()
            })
            .await;
        let Some(save) = next else {
            return Ok(sent);
        };
        if save_cooldown(cooldown_store)?.is_some() {
            return Ok(sent);
        }
        let failed = run_apply_upstream_effect(
            service,
            &mut guard,
            library_owner,
            cooldown_store,
            provider()?.as_ref(),
            &save,
            crate::unix_now(),
        )
        .await
        .err();
        drop(guard);
        let batch_id = save.batch_id;
        let keep = failed.is_some();
        service
            .mutate_sync(|sync| {
                sync.deferred_saves.retain(|entry| *entry != save);
                // A save that fails goes last, so it cannot hold up the rest.
                if keep {
                    sync.deferred_saves.push(save);
                }
                Ok(())
            })
            .await?;
        if let Some(failure) = failed {
            log::warn!(
                target: "lastfm_import",
                "waiting Spotify save batch={batch_id} failed and stays queued: code={:?} retry_at={:?} {}",
                failure.code,
                failure.retry_at,
                failure.message
            );
            return Ok(sent);
        }
        log::info!(target: "lastfm_import", "waiting Spotify save sent batch={batch_id}");
        sent += 1;
    }
}

pub(super) async fn execute_apply_job<'a, F>(
    service: &Service,
    job: &'a ReviewApplyJob,
    effect: impl FnMut(ApplyJobStage, &'a ApplyPlan) -> F,
) -> Result<(), ApplyFailure>
where
    F: Future<Output = Result<(), ApplyFailure>>,
{
    retune_app::lastfm::review::run_claimed_job(job, effect, |id, next| async move {
        match next {
            Some(stage) => service.mark_apply_stage(id, stage).await?,
            None => {
                service.remove_apply_job(id).await?;
            }
        }
        Ok(())
    })
    .await
}

pub(super) async fn apply_work_pending(service: &Service) -> bool {
    let sync = service.sync_state.lock().await;
    retune_app::lastfm::review::work_pending(&sync.apply_queue, sync.accept_all.is_some())
}

impl retune_app::lastfm::worker::ApplyHost for Service {
    async fn work(&self) -> Option<super::ApplyWork> {
        self.apply_work().await
    }
    async fn plan_bulk(&self) -> Result<bool, String> {
        super::enqueue_next_accept_all_job(self).await
    }
    async fn claim(&self, id: &str) -> Result<Option<ReviewApplyJob>, String> {
        self.claim_apply_job(id).await
    }
    async fn fail(&self, id: &str, error: ApplyFailure) -> Result<(), String> {
        self.fail_apply_job_with(id, error).await
    }
    async fn page(&self, plan: &ApplyPlan) -> u32 {
        self.apply_event_page(plan).await
    }
    async fn pending(&self) -> bool {
        apply_work_pending(self).await
    }
}
