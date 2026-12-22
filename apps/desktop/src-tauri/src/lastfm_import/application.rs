use std::sync::Arc;

#[cfg(test)]
use super::model::ImportQueueItem;
use super::model::{ApplyFailure, ApplyFailureCode, ApplyMembership, ApplyPlan};
use super::{
    apply::{
        apply_page, cached_tracks_without_spotify, commit_apply_plan, edited_uris,
        run_apply_upstream_effect, save_cooldown,
    },
    apply_frozen_mappings, current_account_binding, ensure_import_readable, lastfm_username,
    lazy_match_page, prepare_accept_all_batches, run_incremental_sync, set_sync_problem,
    AcceptAllCursor, AcceptAllSummary, ApplyJobStage, CollectionAlbumCandidate, CountMode,
    ImportDefaults, ImportMatchSelection, ImportPageView, ImportQueuePage, ImportStateView,
    ReviewAction, ReviewBatchKey, ReviewControls, Service,
};

pub(super) struct UseCases<'a, Provider, Connected> {
    service: &'a Arc<Service>,
    lastfm: &'a Arc<crate::lastfm::Service>,
    membership: &'a crate::spotify_membership::SpotifyMembership,
    library: &'a crate::library_state::LibraryState,
    settings: &'a crate::store::SettingsState,
    cooldown_store: &'a crate::store::FsCooldownStore,
    provider: Provider,
    connected: Connected,
    receipt_budget: std::time::Duration,
}

pub(super) struct Owners<'a> {
    pub(super) service: &'a Arc<Service>,
    pub(super) lastfm: &'a Arc<crate::lastfm::Service>,
    pub(super) membership: &'a crate::spotify_membership::SpotifyMembership,
    pub(super) library: &'a crate::library_state::LibraryState,
    pub(super) settings: &'a crate::store::SettingsState,
    pub(super) cooldown_store: &'a crate::store::FsCooldownStore,
}

impl<Provider, Connected> retune_app::lastfm::service::ImportHost
    for UseCases<'_, Provider, Connected>
where
    Provider: Fn() -> Result<Arc<crate::SpotifyProvider>, String>,
    Connected: Fn() -> Result<bool, String>,
{
    type Guard = super::RunnerGuard;
    type View = ImportStateView;

    async fn user(&self) -> Result<String, String> {
        lastfm_username(self.lastfm).await
    }
    async fn view(&self) -> ImportStateView {
        self.service.state().await
    }
    async fn history_cutoff(&self, user: &str) -> Result<u64, String> {
        crate::settings_commands::history_cutoff_for_import(self.settings, user).await
    }
    async fn owner(&self) -> Option<super::service::ImportOwnerPhase> {
        self.service.owner_phase().await
    }
    async fn verify_owner(&self) -> Result<bool, String> {
        let Some(owner) = self.service.owner_phase().await else {
            return Ok(true);
        };
        Ok(!super::different_account_connected(&owner, self.lastfm, self.membership).await)
    }
    async fn open_history(
        &self,
        user: &str,
        cutoff: u64,
        defaults: Option<ImportDefaults>,
    ) -> Result<ImportStateView, String> {
        self.service.start_or_resume(user, cutoff, defaults).await
    }
    fn claim_history(&self) -> Option<Self::Guard> {
        self.service.claim_runner()
    }
    fn claim_sync(&self) -> Option<Self::Guard> {
        self.service.claim_sync_runner()
    }
    async fn set_problem(&self, problem: Option<String>) -> Result<(), String> {
        set_sync_problem(self.service, problem).await
    }
    async fn apply_pending(&self) -> bool {
        super::apply::apply_work_pending(self.service).await
    }
    async fn settle(&self) {
        self.lastfm.settle_before_import().await
    }
    async fn identity_missing(&self) -> bool {
        self.service
            .inspect_sync(|s| s.spotify_account_id.is_some())
            .await
            && super::cached_spotify_account(self.membership).is_none()
    }
    fn connected(&self) -> Result<bool, String> {
        (self.connected)()
    }
    async fn recover_identity(&self) -> Result<(), String> {
        super::incremental::recover_sync_identity(self.membership, &self.provider).await
    }
    async fn reconcile(&self, user: &str) -> Result<(), String> {
        run_incremental_sync(
            self.library,
            self.membership,
            self.lastfm,
            self.service,
            user,
        )
        .await
    }
}
impl<'a, Provider, Connected> UseCases<'a, Provider, Connected>
where
    Provider: Fn() -> Result<Arc<crate::SpotifyProvider>, String>,
    Connected: Fn() -> Result<bool, String>,
{
    pub(super) fn new(owners: Owners<'a>, provider: Provider, connected: Connected) -> Self {
        Self {
            service: owners.service,
            lastfm: owners.lastfm,
            membership: owners.membership,
            library: owners.library,
            settings: owners.settings,
            cooldown_store: owners.cooldown_store,
            provider,
            connected,
            receipt_budget: std::time::Duration::from_millis(5),
        }
    }

    #[cfg(test)]
    pub(super) fn with_receipt_budget(mut self, budget: std::time::Duration) -> Self {
        self.receipt_budget = budget;
        self
    }

    async fn readable(&self) -> Result<bool, String> {
        if !self.service.is_hydrated() || !self.lastfm.is_hydrated() {
            return Ok(false);
        }
        ensure_import_readable(self.service, self.lastfm, self.membership).await
    }

    fn with_library_metadata(&self, mut page: Option<ImportPageView>) -> Option<ImportPageView> {
        if let Some(page) = &mut page {
            let snapshot = super::review::collection_membership_from(self.library, self.membership);
            super::review::project_snapshot_matches(page, &snapshot);
        }
        page
    }

    pub(super) async fn state(&self, now: u64) -> Result<ImportStateView, String> {
        let loading = !self.service.is_hydrated() || !self.lastfm.is_hydrated();
        if !loading && self.service.has_session().await {
            let _ = self.readable().await?;
        }
        let mut view = self.service.state().await;
        if loading {
            view.sync_problem = Some("Retune is still loading Last.fm import state.".into());
        }
        if view.phase.is_none() {
            view.username = lastfm_username(self.lastfm).await.ok();
        }
        view.spotify_limit = self
            .cooldown_store
            .effective_cooldown(now)
            .map_err(|error| error.to_string())?;
        Ok(view)
    }

    pub(super) async fn queue_view(
        &self,
        request: super::QueueRequest,
    ) -> Result<Option<super::QueueWindow>, String> {
        if !self.readable().await? {
            return Ok(None);
        }
        let cooldown = if matches!(request, super::QueueRequest::Open { .. }) {
            self.cooldown_store
                .effective_cooldown(crate::unix_now())
                .map_err(|error| error.to_string())?
        } else {
            None
        };
        self.service.queue_view(request, cooldown).await
    }

    pub(super) async fn queue(
        &self,
        cursor: usize,
        limit: usize,
    ) -> Result<ImportQueuePage, String> {
        if !self.readable().await? {
            if cursor != 0 {
                return Err("Last.fm import queue cursor is out of range.".into());
            }
            return Ok(ImportQueuePage {
                items: Vec::new(),
                cursor,
                next_cursor: None,
                total: 0,
            });
        }
        let mut page = self.service.queue_page(cursor, limit).await?;
        let cooldown = self
            .cooldown_store
            .effective_cooldown(crate::unix_now())
            .map_err(|error| error.to_string())?;
        project_authoritative_retry_at(&mut page, cooldown);
        Ok(page)
    }

    pub(super) async fn page(
        &self,
        key: ReviewBatchKey,
    ) -> Result<(Option<ImportPageView>, bool, bool), String> {
        self.detail(key, super::DetailIntent::Open).await
    }

    pub(super) async fn detail(
        &self,
        key: ReviewBatchKey,
        intent: super::DetailIntent,
    ) -> Result<(Option<ImportPageView>, bool, bool), String> {
        if !self.readable().await? {
            return Ok((None, false, false));
        }
        lazy_match_page(
            self.service,
            self.lastfm,
            self.membership,
            self.library,
            self.cooldown_store,
            &self.provider,
            &self.connected,
            key,
            intent,
        )
        .await
        .map(|(page, changed, searched)| (self.with_library_metadata(page), changed, searched))
    }

    pub(super) async fn combine_batches(
        &self,
        batch_ids: &[u32],
    ) -> Result<Option<ImportPageView>, String> {
        if !self.readable().await? {
            return Err("The Last.fm import is not available for this account.".into());
        }
        super::ensure_review_mutable(self.service).await?;
        let owner = self
            .service
            .owner_phase()
            .await
            .ok_or_else(|| "No Last.fm import session is active.".to_string())?;
        let spotify_account_id = owner
            .spotify_account_id
            .as_deref()
            .ok_or_else(|| "Connect Spotify before changing Last.fm batches.".to_string())?;
        let (batch_id, artist, album) = self
            .service
            .combine_batches(&owner.lastfm_username, spotify_account_id, batch_ids)
            .await?;
        Ok(self.with_library_metadata(
            self.service
                .page_for_work(batch_id, &artist, &album)
                .await?,
        ))
    }

    pub(super) async fn rename_batch(&self, key: ReviewBatchKey, name: &str) -> Result<(), String> {
        if !self.readable().await? {
            return Err("The Last.fm import is not available for this account.".into());
        }
        super::ensure_review_mutable(self.service).await?;
        let owner = self
            .service
            .owner_phase()
            .await
            .ok_or_else(|| "No Last.fm import session is active.".to_string())?;
        let spotify_account_id = owner
            .spotify_account_id
            .as_deref()
            .ok_or_else(|| "Connect Spotify before renaming Last.fm batches.".to_string())?;
        self.service
            .rename_batch(
                &owner.lastfm_username,
                spotify_account_id,
                key.batch_id,
                &key.artist,
                &key.album,
                name,
            )
            .await
    }

    pub(super) async fn review(
        &self,
        key: ReviewBatchKey,
        action: ReviewAction,
    ) -> Result<ImportStateView, String> {
        super::review_import(
            self.service,
            self.lastfm,
            self.membership,
            self.library,
            &self.provider,
            &self.connected,
            key,
            action,
        )
        .await
    }

    pub(super) async fn options(
        &self,
        key: ReviewBatchKey,
        options: ReviewControls,
    ) -> Result<(), String> {
        super::update_import_options(
            self.service,
            self.lastfm,
            self.membership,
            &self.provider,
            &self.connected,
            key,
            options,
        )
        .await
    }

    pub(super) async fn count_mode(
        &self,
        target_uri: &str,
        mode: CountMode,
    ) -> Result<ImportStateView, String> {
        super::update_import_count_mode(
            self.service,
            self.lastfm,
            self.membership,
            &self.provider,
            &self.connected,
            target_uri,
            mode,
        )
        .await
    }

    pub(super) async fn search_terms(&self, show: bool) -> Result<ImportStateView, String> {
        super::update_import_search_terms(
            self.service,
            self.lastfm,
            self.membership,
            &self.provider,
            &self.connected,
            show,
        )
        .await
    }

    pub(super) async fn select_matches(
        &self,
        batch_id: u32,
        selections: Vec<ImportMatchSelection>,
    ) -> Result<Option<ImportPageView>, String> {
        let selections = selections
            .into_iter()
            .map(|selection| (selection.id, selection.uri))
            .collect::<Vec<_>>();
        super::select_import_matches(
            self.service,
            self.lastfm,
            self.membership,
            &self.provider,
            &self.connected,
            batch_id,
            &selections,
        )
        .await
        .map(|page| self.with_library_metadata(page))
    }

    pub(super) async fn search_collection_albums(
        &self,
        batch_id: u32,
        artist: &str,
        query: &str,
    ) -> Result<(Vec<CollectionAlbumCandidate>, bool), String> {
        let (albums, source) = super::search_collection_albums_with_source(
            self.service,
            self.lastfm,
            self.membership,
            &self.provider,
            &self.connected,
            batch_id,
            artist,
            query,
        )
        .await?;
        super::clear_search_quota(self.cooldown_store, source)?;
        Ok((
            albums,
            source == retune_spotify::client::SearchSource::Network,
        ))
    }

    pub(super) async fn preview_or_add_collection_album(
        &self,
        batch_id: u32,
        artist: &str,
        uri: &str,
        add: bool,
    ) -> Result<Option<ImportPageView>, String> {
        super::preview_or_add_collection_album(
            self.service,
            self.lastfm,
            self.membership,
            self.library,
            &self.provider,
            &self.connected,
            batch_id,
            artist,
            uri,
            add,
        )
        .await
        .map(|(page, _)| self.with_library_metadata(page))
    }

    pub(super) async fn remove_collection_album(
        &self,
        batch_id: u32,
        artist: &str,
        uri: &str,
    ) -> Result<Option<ImportPageView>, String> {
        super::remove_collection_album(
            self.service,
            self.lastfm,
            self.membership,
            self.library,
            &self.provider,
            &self.connected,
            batch_id,
            artist,
            uri,
        )
        .await
        .map(|(page, _)| self.with_library_metadata(page))
    }

    pub(super) async fn set_collection_album_import(
        &self,
        batch_id: u32,
        artist: &str,
        uri: &str,
        enabled: bool,
    ) -> Result<Option<ImportPageView>, String> {
        super::set_collection_album_import(
            self.service,
            self.lastfm,
            self.membership,
            &self.provider,
            &self.connected,
            batch_id,
            artist,
            uri,
            enabled,
        )
        .await
        .map(|(page, _)| self.with_library_metadata(page))
    }

    pub(super) async fn change_track(
        &self,
        batch_id: u32,
        id: &str,
        query: &str,
    ) -> Result<(Option<ImportPageView>, bool), String> {
        let (page, source) = super::change_import_track_with_source(
            self.service,
            self.lastfm,
            self.membership,
            self.library,
            &self.provider,
            &self.connected,
            batch_id,
            id,
            query,
        )
        .await?;
        super::clear_search_quota(self.cooldown_store, source)?;
        Ok((
            self.with_library_metadata(page),
            source == retune_spotify::client::SearchSource::Network,
        ))
    }

    pub(super) async fn change_album(
        &self,
        batch_id: u32,
        id: &str,
        query: &str,
        preview: impl FnOnce(&[retune_app::SearchAlbum]),
    ) -> Result<(Option<ImportPageView>, bool), String> {
        let (page, source) = super::change_import_album_with_source(
            self.service,
            self.lastfm,
            self.membership,
            &self.provider,
            &self.connected,
            batch_id,
            id,
            query,
            preview,
        )
        .await?;
        super::clear_search_quota(self.cooldown_store, source)?;
        Ok((
            self.with_library_metadata(page),
            source == retune_spotify::client::SearchSource::Network,
        ))
    }

    pub(super) async fn activate_collection(
        &self,
        key: ReviewBatchKey,
    ) -> Result<Option<ImportPageView>, String> {
        super::activate_collection(
            self.service,
            self.lastfm,
            self.membership,
            self.library,
            &self.provider,
            &self.connected,
            key,
        )
        .await
        .map(|(page, _)| self.with_library_metadata(page))
    }

    pub(super) async fn start_import<Spawn, Changed>(
        &self,
        defaults: Option<ImportDefaults>,
        spawn: Spawn,
        changed: Changed,
    ) -> Result<ImportStateView, String>
    where
        Spawn:
            FnOnce(super::service::RunnerGuard, Arc<crate::lastfm::Service>, Arc<Service>, String),
        Changed: FnMut(),
    {
        retune_app::lastfm::service::start_history(
            self,
            defaults,
            |run, username| {
                spawn(run, self.lastfm.clone(), self.service.clone(), username);
            },
            changed,
        )
        .await
    }

    pub(super) async fn sync<StartWorker, Changed>(
        &self,
        start_worker: StartWorker,
        changed: Changed,
    ) -> Result<ImportStateView, String>
    where
        StartWorker: FnMut(),
        Changed: FnMut(),
    {
        retune_app::lastfm::service::sync(self, start_worker, changed).await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn apply<StartWorker, Changed>(
        &self,
        key: ReviewBatchKey,
        selected_ids: &[String],
        archive_batch: bool,
        archive_remainder: bool,
        options: ReviewControls,
        next: Option<ReviewBatchKey>,
        mut start_worker: StartWorker,
        mut changed: Changed,
    ) -> Result<retune_app::lastfm::review::ReviewReceipt, String>
    where
        StartWorker: FnMut(),
        Changed: FnMut(),
    {
        let membership = self.membership.lock().await;
        current_account_binding(
            self.service,
            self.lastfm,
            &membership,
            &self.provider,
            &self.connected,
            false,
            true,
            false,
        )
        .await?;
        drop(membership);
        let step = apply_page(
            self.service,
            key.batch_id,
            (&key.artist, &key.album),
            selected_ids,
            archive_batch,
            archive_remainder,
            options,
        )
        .await?;
        start_worker();
        changed();
        let mut receipt = retune_app::lastfm::review::ReviewReceipt {
            step,
            prepared: None,
        };
        let Some(key) = next.filter(|_| step != super::ReviewStep::Stay) else {
            return Ok(receipt);
        };
        // Never report a failed enqueue because the optional read missed its budget.
        receipt.prepared = tokio::time::timeout(self.receipt_budget, async {
            let user = lastfm_username(self.lastfm).await.ok()?;
            // Acquiring the catalog and projecting a large batch can both
            // block. Keep them off the accepting task, even on a cache hit.
            let service = self.service.clone();
            let library = self.library.clone();
            let membership = self.membership.clone();
            tokio::task::spawn_blocking(move || {
                let catalog = super::review::collection_membership_from(&library, &membership);
                service.ready_neighbor(key, &user, catalog)
            })
            .await
            .ok()?
        })
        .await
        .unwrap_or_default();
        Ok(receipt)
    }

    pub(super) async fn retry_apply<StartWorker, Changed>(
        &self,
        batch_id: u32,
        mut start_worker: StartWorker,
        mut changed: Changed,
    ) -> Result<ImportStateView, String>
    where
        StartWorker: FnMut(),
        Changed: FnMut(),
    {
        let membership = self.membership.lock().await;
        let (binding, _) = current_account_binding(
            self.service,
            self.lastfm,
            &membership,
            &self.provider,
            &self.connected,
            false,
            true,
            false,
        )
        .await?;
        drop(membership);
        let session_id = self
            .service
            .owner_phase()
            .await
            .map(|owner| owner.cache_id)
            .ok_or_else(|| "No Last.fm import session is active.".to_string())?;
        let view = self
            .service
            .retry_failed_apply(
                &session_id,
                batch_id,
                &binding.lastfm_username,
                &binding.spotify_account_id,
            )
            .await?;
        start_worker();
        changed();
        Ok(view)
    }

    pub(super) async fn prepare_accept_all(
        &self,
    ) -> Result<(AcceptAllSummary, bool, bool), String> {
        if !self.readable().await? {
            return Ok((
                AcceptAllSummary {
                    album_entities: 0,
                    track_entities: 0,
                },
                false,
                false,
            ));
        }
        let changed_any = std::sync::atomic::AtomicBool::new(false);
        let network_search_any = std::sync::atomic::AtomicBool::new(false);
        let summary = prepare_accept_all_batches(self.service, |batch_id, artist, album| {
            let changed_any = &changed_any;
            let network_search_any = &network_search_any;
            async move {
                let (_, changed, network_search) = self
                    .detail(
                        ReviewBatchKey {
                            batch_id,
                            artist,
                            album,
                        },
                        super::DetailIntent::Prepare,
                    )
                    .await?;
                changed_any.fetch_or(changed, std::sync::atomic::Ordering::Relaxed);
                network_search_any.fetch_or(network_search, std::sync::atomic::Ordering::Relaxed);
                Ok(())
            }
        })
        .await?;
        Ok((
            summary,
            changed_any.load(std::sync::atomic::Ordering::Relaxed),
            network_search_any.load(std::sync::atomic::Ordering::Relaxed),
        ))
    }

    pub(super) async fn accept_all<StartWorker, Changed>(
        &self,
        mut start_worker: StartWorker,
        mut changed: Changed,
    ) -> Result<ImportStateView, String>
    where
        StartWorker: FnMut(),
        Changed: FnMut(),
    {
        let transition = self.service.begin_review_transition().await?;
        let owner = self
            .service
            .owner_phase()
            .await
            .ok_or_else(|| "No Last.fm import session is active.".to_string())?;
        let username = owner.lastfm_username.clone();
        let spotify_account_id = owner
            .spotify_account_id
            .clone()
            .ok_or_else(|| "Prepare Spotify matches before accepting all imports.".to_string())?;
        if self.service.sync_state.lock().await.accept_all.is_some() {
            return Err("Accept All is already applying this Last.fm review.".into());
        }
        self.service
            .mutate_sync(|sync| {
                sync.accept_all = Some(AcceptAllCursor {
                    session_id: owner.cache_id.clone(),
                    lastfm_username: username.clone(),
                    spotify_account_id: spotify_account_id.clone(),
                    next_batch_index: 0,
                });
                Ok(())
            })
            .await?;
        drop(transition);
        start_worker();
        let view = self.service.state().await;
        changed();
        Ok(view)
    }

    pub(super) async fn validate_apply_account(
        &self,
        membership: &crate::spotify_membership::SpotifyMembershipGuard,
        plan: &ApplyPlan,
        require_provider: bool,
        changed_message: &str,
    ) -> Result<Option<Arc<crate::SpotifyProvider>>, ApplyFailure> {
        let (binding, provider) = current_account_binding(
            self.service,
            self.lastfm,
            membership,
            &self.provider,
            &self.connected,
            require_provider,
            true,
            false,
        )
        .await?;
        if binding.lastfm_username != plan.lastfm_username
            || binding.spotify_account_id != plan.spotify_account_id
        {
            return Err(changed_message.into());
        }
        Ok(provider)
    }

    /// Play counts and edits are local, so a Spotify limit only postpones the
    /// save. A track Retune cannot describe yet still has to wait for Spotify.
    async fn defer_spotify_save(
        &self,
        plan: &ApplyPlan,
        limited: ApplyFailure,
    ) -> Result<(), ApplyFailure> {
        let mut missing = self.library.owner().read(|library| {
            let known = library
                .known_tracks()
                .map(|track| track.uri.as_str())
                .collect::<std::collections::HashSet<_>>();
            edited_uris(plan)
                .into_iter()
                .filter(|uri| {
                    !known.contains(uri.as_str()) && !known.contains(library.canonical_uri(uri))
                })
                .cloned()
                .collect::<Vec<_>>()
        })?;
        if !missing.is_empty() {
            let mut cached = self
                .service
                .snapshot_for_work()
                .await?
                .as_ref()
                .map(|snapshot| {
                    cached_tracks_without_spotify(&snapshot.session, plan, crate::unix_now())
                })
                .unwrap_or_default();
            let tracks = missing
                .iter()
                .filter_map(|uri| cached.remove(uri))
                .collect::<Vec<_>>();
            missing.retain(|uri| !tracks.iter().any(|track| track.uri == *uri));
            if !missing.is_empty() {
                log::warn!(
                    target: "lastfm_import",
                    "batch={} must wait for Spotify: no saved details for {missing:?}",
                    plan.batch_id
                );
                return Err(limited);
            }
            self.library
                .mutate_async(move |library| {
                    library.upsert_all(tracks);
                    Ok(())
                })
                .await?;
        }
        let save = ApplyPlan {
            batch_source_ids: Vec::new(),
            updates: Vec::new(),
            mappings: Vec::new(),
            ..plan.clone()
        };
        self.service
            .mutate_sync(|sync| {
                if !sync.deferred_saves.contains(&save) {
                    sync.deferred_saves.push(save);
                }
                Ok(())
            })
            .await?;
        log::warn!(
            target: "lastfm_import",
            "batch={} applied without its Spotify save, which waits for the limit to end (until {:?}): {}",
            plan.batch_id,
            limited.retry_at,
            limited.message
        );
        Ok(())
    }

    pub(super) async fn send_deferred_saves(&self) -> Result<usize, String> {
        super::apply::send_deferred_saves(
            self.service,
            self.membership,
            &self.library.owner(),
            self.cooldown_store,
            &self.provider,
        )
        .await
    }

    pub(super) async fn run_apply_effect<LibraryChanged>(
        &self,
        stage: ApplyJobStage,
        plan: &ApplyPlan,
        mut library_changed: LibraryChanged,
    ) -> Result<(), ApplyFailure>
    where
        LibraryChanged: FnMut() -> Result<(), String>,
    {
        let mut membership = self.membership.lock().await;
        match stage {
            ApplyJobStage::Upstream => {
                let limit = save_cooldown(self.cooldown_store)?;
                if let (Some(limit), true) = (limit, plan.membership != ApplyMembership::None) {
                    self.validate_apply_account(
                        &membership,
                        plan,
                        false,
                        "The connected account changed before Spotify membership was applied.",
                    )
                    .await?;
                    let limited = ApplyFailure {
                        code: match limit.kind {
                            crate::store::CooldownKind::Transient => {
                                ApplyFailureCode::SpotifyRateLimited
                            }
                            crate::store::CooldownKind::Quota => {
                                ApplyFailureCode::SpotifyQuotaExhausted
                            }
                        },
                        retry_at: Some(limit.deadline),
                        ..ApplyFailure::apply_failed("Spotify is still limiting library saves.")
                    };
                    return self.defer_spotify_save(plan, limited).await;
                }
                let provider = self
                    .validate_apply_account(
                        &membership,
                        plan,
                        true,
                        "The connected account changed before Spotify membership was applied.",
                    )
                    .await?
                    .expect("upstream apply resolves a provider");
                let library_owner = self.library.owner();
                let saved = run_apply_upstream_effect(
                    self.service,
                    &mut membership,
                    &library_owner,
                    self.cooldown_store,
                    provider.as_ref(),
                    plan,
                    crate::unix_now(),
                )
                .await;
                match saved {
                    Err(limited) if limited.is_spotify_limit() => {
                        self.defer_spotify_save(plan, limited).await?
                    }
                    saved => saved?,
                }
            }
            ApplyJobStage::Local => {
                self.validate_apply_account(
                    &membership,
                    plan,
                    false,
                    "The connected account changed while applying this review batch.",
                )
                .await?;
                if let Some(edits) = plan.local_edits() {
                    self.library
                        .mutate_async(move |library| edits.apply(library))
                        .await?;
                    library_changed()?;
                }
                log::info!(target: "lastfm_import", "apply local complete batch={}", plan.batch_id);
            }
            ApplyJobStage::Mappings => {
                self.validate_apply_account(
                    &membership,
                    plan,
                    false,
                    "The connected account changed while applying this review batch.",
                )
                .await?;
                let mappings = self
                    .service
                    .mappings_for(&plan.lastfm_username, Some(&plan.spotify_account_id))
                    .await?;
                let before = mappings.clone();
                let mut mappings = mappings;
                apply_frozen_mappings(&mut mappings, plan);
                if mappings != before {
                    self.service
                        .save_mappings_for(
                            &plan.lastfm_username,
                            Some(&plan.spotify_account_id),
                            mappings,
                        )
                        .await?;
                }
                log::info!(target: "lastfm_import", "apply mappings complete batch={}", plan.batch_id);
            }
            ApplyJobStage::Decision => {
                self.validate_apply_account(
                    &membership,
                    plan,
                    false,
                    "The connected account changed while applying this review batch.",
                )
                .await?;
                commit_apply_plan(self.service, plan).await?;
                log::info!(target: "lastfm_import", "apply decision complete batch={}", plan.batch_id);
            }
        }
        Ok(())
    }
}

fn project_authoritative_retry_at(
    page: &mut ImportQueuePage,
    cooldown: Option<crate::store::Cooldown>,
) {
    let retry_at = cooldown.map(|cooldown| cooldown.deadline);
    for item in &mut page.items {
        item.apply_cooldown(retry_at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue_item(code: ApplyFailureCode, retry_at: Option<u64>) -> ImportQueueItem {
        ImportQueueItem {
            source_search: "artist album".into(),
            page: 1,
            name: "Album".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            custom_batch: false,
            collection_shaped: false,
            album_label_count: 0,
            play_count: 0,
            imported_play_count: 0,
            remaining_play_count: 0,
            latest: 0,
            source_count: 1,
            remaining: true,
            archived: false,
            album_entities: 0,
            track_entities: 0,
            status: Some(super::super::model::QueueStatus::Failed),
            error: Some("Spotify rate limited".into()),
            error_code: Some(code),
            retry_at,
        }
    }

    #[test]
    fn queue_retry_at_projects_the_authoritative_effective_deadline() {
        let mut page = ImportQueuePage {
            items: vec![
                queue_item(ApplyFailureCode::SpotifyRateLimited, Some(999)),
                queue_item(ApplyFailureCode::SpotifyQuotaExhausted, Some(888)),
                queue_item(ApplyFailureCode::ApplyFailed, Some(777)),
            ],
            cursor: 0,
            next_cursor: None,
            total: 3,
        };
        project_authoritative_retry_at(
            &mut page,
            Some(crate::store::Cooldown {
                kind: crate::store::CooldownKind::Quota,
                deadline: 1_234,
            }),
        );
        assert_eq!(page.items[0].retry_at, Some(1_234));
        assert_eq!(page.items[1].retry_at, Some(1_234));
        assert_eq!(page.items[2].retry_at, Some(777));

        project_authoritative_retry_at(&mut page, None);
        assert_eq!(page.items[0].retry_at, None);
        assert_eq!(page.items[1].retry_at, None);
    }
}
