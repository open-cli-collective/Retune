//! Last.fm account changes and the importer's background workers. Only one
//! download, sync and apply worker runs at a time, however often these start.
use super::{spotify::stored_connection_state, AppEvent, Services};
use crate::{
    lastfm::{
        connection::LastFmState,
        history_worker::{resume_history, HistoryResume},
        importer::{
            check_progress_owner, different_account_connected, execute_apply_job, lastfm_username,
            model::{ApplyFailure, ImportDefaults, ImportPhase, ImportStateView, ReviewApplyJob},
            recover_before_apply_job, run_import, Owners, ReviewBatchKey, ReviewTarget,
            RunnerGuard, UseCases,
        },
        reconciliation::POLL_SECONDS,
        review::{ReviewControls, ReviewReceipt},
        service::should_poll,
        worker::{drain_apply, Handoff},
    },
    message::{MessageCode, UserMessage},
    spotify_session::Provider,
    unix_now,
};
use std::{sync::Arc, time::Duration};

impl Services {
    pub(super) fn importer(
        &self,
    ) -> UseCases<
        '_,
        impl Fn() -> Result<Arc<Provider>, UserMessage> + '_,
        impl Fn() -> Result<bool, UserMessage> + '_,
    > {
        UseCases::new(
            Owners {
                service: &self.lastfm_import,
                lastfm: &self.lastfm,
                membership: &self.spotify_membership,
                library: &self.library,
                settings: &self.settings,
                cooldown_store: &self.cooldown_store,
            },
            || self.provider(),
            || stored_connection_state(&self.token_store).map(|state| state.connected),
        )
    }

    pub(super) fn import_changed(&self) {
        let _ = self.emit(AppEvent::ImportChanged);
    }

    async fn import_progressed(&self) {
        if check_progress_owner(&self.lastfm_import, &self.lastfm)
            .await
            .is_ok()
        {
            self.import_changed();
        }
    }

    pub async fn lastfm(&self) -> LastFmState {
        self.lastfm.state().await
    }

    pub async fn disconnect_lastfm(&self) -> Result<LastFmState, UserMessage> {
        self.lastfm.disconnect().await
    }

    /// How far reading new plays from Last.fm has come.
    pub async fn play_sync_status(&self) -> crate::lastfm::importer::model::SyncStatus {
        self.lastfm_import.sync_status().await
    }

    /// While nobody looks at the importer, its session can leave memory.
    pub fn set_importer_open(&self, open: bool) {
        self.lastfm_import.set_importer_window_open(open);
    }

    /// Returns the Last.fm page where the user approves access. Open it, then
    /// call `finish_lastfm` once they have.
    pub async fn connect_lastfm(&self) -> Result<LastFmState, UserMessage> {
        let (url, state) = self.lastfm.connect().await?;
        (self.open_url)(url.as_str()).map_err(|_| {
            MessageCode::BrowserNotOpened.saying("Could not open Last.fm in the system browser.")
        })?;
        Ok(state)
    }

    pub async fn finish_lastfm(self: &Arc<Self>) -> Result<LastFmState, UserMessage> {
        self.lastfm.finish().await?;
        let marker = self.app_data_dir.join("restored-lastfm.json");
        let restored = crate::tasks::spawn_blocking(move || -> Result<bool, String> {
            if !marker.try_exists().map_err(|e| e.to_string())? {
                return Ok(false);
            }
            crate::durable_file::durable_remove(&marker).map_err(|e| e.to_string())?;
            Ok(true)
        })
        .await
        .map_err(|e| e.to_string())??;
        let enabled = !restored || self.settings.shared().lastfm_scrobbling;
        self.lastfm.set_enabled(enabled).await;
        self.set_lastfm_scrobbling(enabled).await?;
        self.lastfm.activate_connection().await;
        let services = Arc::clone(self);
        crate::tasks::spawn(async move {
            // Same order as startup: a paused import continues before new plays sync.
            services.resume_import().await;
            let _ = services.sync_plays().await;
        });

        Ok(self.lastfm.state().await)
    }

    /// Continues an unfinished history download and returns when it stops.
    pub(super) async fn resume_import(self: &Arc<Self>) {
        let service = &self.lastfm_import;
        if let Some(owner) = service.owner_phase().await {
            if owner.phase == ImportPhase::Suspended
                && !different_account_connected(&owner, &self.lastfm, &self.spotify_membership)
                    .await
            {
                match service
                    .start_or_resume(&owner.lastfm_username, 0, None)
                    .await
                {
                    Ok(_) => self.import_changed(),
                    Err(error) => log::warn!("Could not resume the Last.fm import: {error}"),
                }
            }
        }
        match resume_history(service.owner_phase().await, lastfm_username(&self.lastfm)).await {
            HistoryResume::Idle => {}
            HistoryResume::Suspend => {
                if service.suspend_for_account_mismatch().await.is_ok() {
                    self.import_changed();
                }
            }
            HistoryResume::Run(username) => {
                if let Some(run) = service.claim_runner() {
                    self.run_history(run, username).await;
                }
            }
        }
    }

    async fn run_history(self: &Arc<Self>, _run: RunnerGuard, username: String) {
        run_import(
            Arc::clone(&self.lastfm),
            Arc::clone(&self.lastfm_import),
            username,
            || self.import_progressed(),
        )
        .await;
    }

    async fn run_apply_job(self: &Arc<Self>, job: &ReviewApplyJob) -> Result<(), ApplyFailure> {
        recover_before_apply_job(
            &self.library,
            &self.lastfm,
            &self.spotify_membership,
            &self.lastfm_import,
        )
        .await?;
        execute_apply_job(&self.lastfm_import, job, |stage, plan| async move {
            let result = self
                .importer()
                .run_apply_effect(stage, plan, || self.emit(AppEvent::LibraryChanged))
                .await;
            result
        })
        .await?;
        log::info!(target: "lastfm_import", "apply complete job={}", job.id);
        Ok(())
    }

    fn start_apply_worker(self: &Arc<Self>) {
        let Some(run) = self.lastfm_import.claim_apply_runner() else {
            return;
        };
        let services = Arc::clone(self);
        let running = Arc::clone(&self.apply_workers);
        crate::tasks::spawn(async move {
            // Held until a successor has its own.
            let _running = running;
            let outcome = drain_apply(
                services.lastfm_import.as_ref(),
                run,
                |job| {
                    let services = &services;
                    async move {
                        let result = services.run_apply_job(&job).await;
                        (job, result)
                    }
                },
                |event| {
                    if let Err(error) = services.emit(AppEvent::ImportApplyFinished(event)) {
                        log::warn!(target:"lastfm_import","apply notification failed: {error}");
                    }
                },
            )
            .await;
            if let Err(error) = &outcome {
                log::error!(target:"lastfm_import","apply worker stopped: {error}");
            }
            if outcome == Ok(Handoff::Restart) {
                services.start_apply_worker();
            } else {
                services.import_progressed().await;
            }
        });
    }

    pub(super) async fn resume_apply(self: &Arc<Self>) {
        if let Some(work) = self.lastfm_import.apply_work().await {
            log::info!(
                target: "lastfm_import",
                "apply resume queued_job={} accept_all={}",
                work.job_id.as_deref().unwrap_or("none"),
                work.bulk
            );
            self.start_apply_worker();
        }
    }

    pub(super) async fn poll_plays(self: Arc<Self>, cadence: super::startup::Cadence) {
        loop {
            cadence.after(Duration::from_secs(POLL_SECONDS)).await;
            match self.importer().send_deferred_saves().await {
                Ok(0) => {}
                Ok(_) => {
                    let _ = self.emit(AppEvent::LibraryChanged);
                    self.import_progressed().await;
                }
                Err(error) => {
                    log::warn!(target:"lastfm_import","could not send waiting Spotify saves: {error}")
                }
            }
            match self.lastfm_import.resume_failed_applies(unix_now()).await {
                Ok(0) => {}
                Ok(_) => {
                    self.start_apply_worker();
                    self.import_progressed().await;
                }
                Err(error) => {
                    log::warn!(target:"lastfm_import","could not retry failed batches: {error}")
                }
            }
            if !self.lastfm.state().await.connected {
                continue;
            }
            let status = self.lastfm_import.sync_status().await;
            let blocked = status
                .sync_problem
                .is_some_and(|problem| problem.reason == MessageCode::LastfmProRequired);
            if !should_poll(status.syncing, blocked) {
                continue;
            }
            let _ = self.sync_plays_with(true).await;
        }
    }

    /// Adds plays recorded by Last.fm since the last sync.
    pub async fn sync_plays(self: &Arc<Self>) -> Result<ImportStateView, UserMessage> {
        self.sync_plays_with(false).await
    }

    async fn sync_plays_with(
        self: &Arc<Self>,
        background: bool,
    ) -> Result<ImportStateView, UserMessage> {
        let mut publications = self.library.subscribe();
        let before = publications.current();
        let mut starting = true;
        let result = self
            .importer()
            .sync(
                || self.start_apply_worker(),
                || {
                    if !background || !starting {
                        self.import_changed();
                    }
                    starting = false;
                },
            )
            .await;
        // A recovered journal or a backlog sweep can publish before a later
        // request fails. The library still needs to see those committed counts.
        if publications.current() != before {
            if let Err(error) = self.emit(AppEvent::LibraryChanged) {
                log::warn!("Could not refresh Last.fm play counts: {error}");
            }
        }
        match &result {
            Ok(view) if !view.syncing => {
                log::info!(target: crate::DIAGNOSTICS_LOG_TARGET, "Last.fm sync completed; {} plays pending review.", view.pending_review)
            }
            Ok(_) => {}
            Err(error) => {
                log::warn!(target: crate::DIAGNOSTICS_LOG_TARGET, "Last.fm sync failed: {error}");
            }
        }
        result
    }

    /// Starts or continues the full history download in the background.
    pub async fn start_import(
        self: &Arc<Self>,
        defaults: Option<ImportDefaults>,
    ) -> Result<ImportStateView, UserMessage> {
        let services = Arc::clone(self);
        self.importer()
            .start_import(
                defaults,
                move |run, _, _, username| {
                    crate::tasks::spawn(async move { services.run_history(run, username).await });
                },
                || self.import_changed(),
            )
            .await
    }

    /// Queues one reviewed batch. The result arrives as `ImportApplyFinished`.
    #[allow(clippy::too_many_arguments)]
    pub async fn apply_import(
        self: &Arc<Self>,
        batch: ReviewBatchKey,
        selected_ids: &[String],
        archive_batch: bool,
        archive_remainder: bool,
        options: ReviewControls,
        next: Option<ReviewTarget>,
    ) -> Result<ReviewReceipt, UserMessage> {
        let batch_id = batch.batch_id;
        let selected_ids = selected_ids.to_vec();
        let services = Arc::clone(self);
        let task = self.review_activity.dispatch(move |turn| async move {
            let next = next.filter(|_| turn.current());
            services
                .importer()
                .apply(
                    batch,
                    &selected_ids,
                    archive_batch,
                    archive_remainder,
                    options,
                    next,
                    || services.start_apply_worker(),
                    || services.import_changed(),
                )
                .await
                .map(|mut receipt| {
                    if !turn.current() {
                        receipt.prepared = None;
                        receipt.advance = None;
                    }
                    receipt
                })
        });
        task.await.map_err(|e| e.to_string())?.inspect_err(
            |error| log::warn!(target: "lastfm_import", "accept refused batch={batch_id}: {error}"),
        )
    }

    pub async fn retry_import(
        self: &Arc<Self>,
        batch_id: u32,
    ) -> Result<ImportStateView, UserMessage> {
        let services = Arc::clone(self);
        let task = self.review_activity.dispatch(move |turn| async move {
            let _guard = turn;
            services
                .importer()
                .retry_apply(
                    batch_id,
                    || services.start_apply_worker(),
                    || services.import_changed(),
                )
                .await
        });
        task.await.map_err(|e| e.to_string())?.inspect_err(
            |error| log::warn!(target: "lastfm_import", "retry refused batch={batch_id}: {error}"),
        )
    }

    /// Waits until no download, sync or apply is running. For a host that has
    /// to exit when the work is done; windows follow the events instead.
    pub async fn import_finished(&self) {
        // A download or sync can hand over to the next step, so a single quiet
        // moment is not enough.
        let mut quiet = 0;
        while quiet < 3 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let applying = Arc::strong_count(&self.apply_workers) > 1;
            quiet = if applying || self.lastfm_import.is_working() {
                0
            } else {
                quiet + 1
            };
        }
    }

    /// Queues every batch with a confident match.
    pub async fn accept_all_imports(self: &Arc<Self>) -> Result<ImportStateView, UserMessage> {
        self.importer()
            .accept_all(|| self.start_apply_worker(), || self.import_changed())
            .await
    }
}
