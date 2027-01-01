use std::sync::Arc;

#[cfg(test)]
use super::model::ImportQueueItem;
use super::model::{ApplyFailure, ApplyPlan};
use super::{
    apply::{apply_page, commit_apply_plan, run_apply_upstream_effect, save_limit},
    apply_frozen_mappings, current_account_binding, ensure_import_readable, lastfm_username,
    lazy_match_page, prepare_accept_all_batches, run_incremental_sync, set_sync_problem,
    AcceptAllCursor, AcceptAllSummary, ApplyJobStage, CollectionAlbumCandidate, CountMode,
    ImportDefaults, ImportMatchSelection, ImportPageView, ImportQueuePage, ImportStateView,
    ReviewAction, ReviewBatchKey, ReviewControls, ReviewTarget, Service,
};

use crate::{
    lastfm::deferred::{self, SaveHost, UpstreamHost},
    message::{MessageCode, UserMessage},
};

pub struct UseCases<'a, Provider, Connected> {
    service: &'a Arc<Service>,
    lastfm: &'a Arc<crate::lastfm::connection::Service>,
    membership: &'a crate::spotify_membership::SpotifyMembership,
    library: &'a crate::store::LibraryState,
    settings: &'a crate::store::SettingsState,
    cooldown_store: &'a crate::store::FsCooldownStore,
    provider: Provider,
    connected: Connected,
    receipt_budget: std::time::Duration,
}

pub struct Owners<'a> {
    pub service: &'a Arc<Service>,
    pub lastfm: &'a Arc<crate::lastfm::connection::Service>,
    pub membership: &'a crate::spotify_membership::SpotifyMembership,
    pub library: &'a crate::store::LibraryState,
    pub settings: &'a crate::store::SettingsState,
    pub cooldown_store: &'a crate::store::FsCooldownStore,
}

impl<Provider, Connected> crate::lastfm::service::ImportHost for UseCases<'_, Provider, Connected>
where
    Provider: Fn() -> Result<Arc<crate::spotify_session::Provider>, UserMessage>,
    Connected: Fn() -> Result<bool, UserMessage>,
{
    type Guard = super::RunnerGuard;
    type View = ImportStateView;

    async fn user(&self) -> Result<String, UserMessage> {
        lastfm_username(self.lastfm).await
    }
    async fn view(&self) -> ImportStateView {
        self.service.state().await
    }
    async fn history_cutoff(&self, user: &str) -> Result<u64, UserMessage> {
        crate::lastfm::importer::history_cutoff(self.settings, user).await
    }
    async fn owner(&self) -> Option<super::service::ImportOwnerPhase> {
        self.service.owner_phase().await
    }
    async fn verify_owner(&self) -> Result<bool, UserMessage> {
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
    ) -> Result<ImportStateView, UserMessage> {
        self.service.start_or_resume(user, cutoff, defaults).await
    }
    fn claim_history(&self) -> Option<Self::Guard> {
        self.service.claim_runner()
    }
    fn claim_sync(&self) -> Option<Self::Guard> {
        self.service.claim_sync_runner()
    }
    async fn set_problem(&self, problem: Option<UserMessage>) -> Result<(), UserMessage> {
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
    fn connected(&self) -> Result<bool, UserMessage> {
        (self.connected)()
    }
    async fn recover_identity(&self) -> Result<(), UserMessage> {
        super::incremental::recover_sync_identity(self.membership, &self.provider).await
    }
    async fn reconcile(&self, user: &str) -> Result<(), UserMessage> {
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

const ACCOUNT_CHANGED: &str =
    "The connected account changed before Spotify membership was applied.";

impl<Provider, Connected> SaveHost for UseCases<'_, Provider, Connected>
where
    Provider: Fn() -> Result<Arc<crate::spotify_session::Provider>, UserMessage> + Sync,
    Connected: Fn() -> Result<bool, UserMessage> + Sync,
{
    type Account = crate::spotify_membership::SpotifyMembershipGuard;

    fn limit(&self) -> Result<Option<ApplyFailure>, UserMessage> {
        save_limit(self.cooldown_store)
    }
    async fn save(
        &self,
        account: &mut Self::Account,
        plan: &ApplyPlan,
    ) -> Result<(), ApplyFailure> {
        let provider = self
            .validate_apply_account(account, plan, true, ACCOUNT_CHANGED)
            .await?
            .expect("upstream apply resolves a provider");
        run_apply_upstream_effect(
            self.service,
            account,
            &self.library.owner(),
            self.cooldown_store,
            provider.as_ref(),
            plan,
            crate::unix_now(),
        )
        .await
    }
}

impl<Provider, Connected> UpstreamHost for UseCases<'_, Provider, Connected>
where
    Provider: Fn() -> Result<Arc<crate::spotify_session::Provider>, UserMessage> + Sync,
    Connected: Fn() -> Result<bool, UserMessage> + Sync,
{
    type Review = super::service::SessionSnapshot;

    async fn verify_accounts(
        &self,
        account: &Self::Account,
        plan: &ApplyPlan,
    ) -> Result<(), ApplyFailure> {
        self.validate_apply_account(account, plan, false, ACCOUNT_CHANGED)
            .await
            .map(drop)
    }
    async fn review(&self) -> Result<Option<Self::Review>, UserMessage> {
        self.service.snapshot_for_work().await
    }
    fn now(&self) -> u64 {
        crate::unix_now()
    }
}

impl<'a, Provider, Connected> UseCases<'a, Provider, Connected>
where
    Provider: Fn() -> Result<Arc<crate::spotify_session::Provider>, UserMessage>,
    Connected: Fn() -> Result<bool, UserMessage>,
{
    pub fn new(owners: Owners<'a>, provider: Provider, connected: Connected) -> Self {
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
    pub fn with_receipt_budget(mut self, budget: std::time::Duration) -> Self {
        self.receipt_budget = budget;
        self
    }

    async fn readable(&self) -> Result<bool, UserMessage> {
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

    pub async fn state(&self, now: u64) -> Result<ImportStateView, UserMessage> {
        let loading = !self.service.is_hydrated() || !self.lastfm.is_hydrated();
        if !loading && self.service.has_session().await {
            let _ = self.readable().await?;
        }
        let mut view = self.service.state().await;
        if loading && view.sync_problem.is_none() {
            view.sync_problem = Some(MessageCode::LastfmLoading.into());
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

    pub async fn review_window(
        &self,
        request: super::QueueRequest,
        state: &mut ImportStateView,
    ) -> Result<Option<super::QueueWindow>, UserMessage> {
        if !self.readable().await? {
            return Ok(None);
        }
        let store = self.cooldown_store.clone();
        state.spotify_limit =
            crate::tasks::spawn_blocking(move || store.effective_cooldown(crate::unix_now()))
                .await
                .map_err(|error| error.to_string())?
                .map_err(|error| error.to_string())?;
        self.service.queue_view(request, state.spotify_limit).await
    }

    pub async fn queue_view(
        &self,
        request: super::QueueRequest,
    ) -> Result<Option<super::QueueWindow>, UserMessage> {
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

    pub async fn queue(&self, cursor: usize, limit: usize) -> Result<ImportQueuePage, UserMessage> {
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

    pub async fn page(
        &self,
        key: ReviewBatchKey,
    ) -> Result<(Option<ImportPageView>, bool, bool), UserMessage> {
        self.detail(key, super::DetailIntent::Open).await
    }

    pub async fn detail(
        &self,
        key: ReviewBatchKey,
        intent: super::DetailIntent,
    ) -> Result<(Option<ImportPageView>, bool, bool), UserMessage> {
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

    pub async fn combine_batches(
        &self,
        batch_ids: &[u32],
    ) -> Result<Option<ImportPageView>, UserMessage> {
        if !self.readable().await? {
            return Err(MessageCode::ImportAccountMismatch
                .saying("The Last.fm import is not available for this account."));
        }
        super::ensure_review_mutable(self.service).await?;
        let owner = self
            .service
            .owner_phase()
            .await
            .ok_or(MessageCode::ImportNotActive)?;
        let spotify_account_id = owner.spotify_account_id.as_deref().ok_or_else(|| {
            MessageCode::SpotifyNotConnected
                .saying("Connect Spotify before changing Last.fm batches.")
        })?;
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

    pub async fn rename_batch(&self, key: ReviewBatchKey, name: &str) -> Result<(), UserMessage> {
        if !self.readable().await? {
            return Err(MessageCode::ImportAccountMismatch
                .saying("The Last.fm import is not available for this account."));
        }
        super::ensure_review_mutable(self.service).await?;
        let owner = self
            .service
            .owner_phase()
            .await
            .ok_or(MessageCode::ImportNotActive)?;
        let spotify_account_id = owner.spotify_account_id.as_deref().ok_or_else(|| {
            MessageCode::SpotifyNotConnected
                .saying("Connect Spotify before renaming Last.fm batches.")
        })?;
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

    pub async fn review<R: Send + 'static>(
        &self,
        key: ReviewBatchKey,
        action: ReviewAction,
        publish: impl FnOnce() -> R + Send + 'static,
    ) -> Result<(ImportStateView, R), UserMessage> {
        super::review_import(
            self.service,
            self.lastfm,
            self.membership,
            self.library,
            &self.provider,
            &self.connected,
            key,
            action,
            publish,
        )
        .await
    }

    pub async fn options(
        &self,
        key: ReviewBatchKey,
        options: ReviewControls,
    ) -> Result<(), UserMessage> {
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

    pub async fn count_mode(
        &self,
        target_uri: &str,
        mode: CountMode,
    ) -> Result<ImportStateView, UserMessage> {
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

    pub async fn search_terms(&self, show: bool) -> Result<ImportStateView, UserMessage> {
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

    pub async fn select_matches(
        &self,
        batch_id: u32,
        selections: Vec<ImportMatchSelection>,
    ) -> Result<Option<ImportPageView>, UserMessage> {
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

    pub async fn search_collection_albums(
        &self,
        batch_id: u32,
        artist: &str,
        query: &str,
    ) -> Result<(Vec<CollectionAlbumCandidate>, bool), UserMessage> {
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

    pub async fn preview_or_add_collection_album(
        &self,
        batch_id: u32,
        artist: &str,
        uri: &str,
        add: bool,
    ) -> Result<Option<ImportPageView>, UserMessage> {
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

    pub async fn remove_collection_album(
        &self,
        batch_id: u32,
        artist: &str,
        uri: &str,
    ) -> Result<Option<ImportPageView>, UserMessage> {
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

    pub async fn set_collection_album_import(
        &self,
        batch_id: u32,
        artist: &str,
        uri: &str,
        enabled: bool,
    ) -> Result<Option<ImportPageView>, UserMessage> {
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

    pub async fn change_track(
        &self,
        batch_id: u32,
        id: &str,
        query: &str,
    ) -> Result<(Option<ImportPageView>, bool), UserMessage> {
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

    pub async fn change_album(
        &self,
        batch_id: u32,
        id: &str,
        query: &str,
        preview: impl FnOnce(&[crate::spotify_browse::SearchAlbum]),
    ) -> Result<(Option<ImportPageView>, bool), UserMessage> {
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

    pub async fn activate_collection(
        &self,
        key: ReviewBatchKey,
    ) -> Result<Option<ImportPageView>, UserMessage> {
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

    pub async fn start_import<Spawn, Changed>(
        &self,
        defaults: Option<ImportDefaults>,
        spawn: Spawn,
        changed: Changed,
    ) -> Result<ImportStateView, UserMessage>
    where
        Spawn: FnOnce(
            super::service::RunnerGuard,
            Arc<crate::lastfm::connection::Service>,
            Arc<Service>,
            String,
        ),
        Changed: FnMut(),
    {
        crate::lastfm::service::start_history(
            self,
            defaults,
            |run, username| {
                spawn(run, self.lastfm.clone(), self.service.clone(), username);
            },
            changed,
        )
        .await
    }

    pub async fn sync<StartWorker, Changed>(
        &self,
        start_worker: StartWorker,
        changed: Changed,
    ) -> Result<ImportStateView, UserMessage>
    where
        StartWorker: FnMut(),
        Changed: FnMut(),
    {
        crate::lastfm::service::sync(self, start_worker, changed).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn apply<StartWorker, Changed>(
        &self,
        key: ReviewBatchKey,
        selected_ids: &[String],
        archive_batch: bool,
        archive_remainder: bool,
        options: ReviewControls,
        next: Option<ReviewTarget>,
        mut start_worker: StartWorker,
        mut changed: Changed,
    ) -> Result<crate::lastfm::review::ReviewReceipt, UserMessage>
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
        let (next, advance) = match next {
            Some(ReviewTarget::View(view)) => {
                let advance = self.service.advance_hint(&key, view);
                let next = advance
                    .as_ref()
                    .and_then(|hint| hint.next.as_ref())
                    .map(|row| ReviewBatchKey {
                        batch_id: row.page,
                        artist: row.artist.clone(),
                        album: row.album.clone(),
                    });
                (next, advance)
            }
            Some(ReviewTarget::Batch(key)) => (Some(key), None),
            None => (None, None),
        };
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
        let mut receipt = crate::lastfm::review::ReviewReceipt {
            step,
            prepared: None,
            advance: advance.filter(|_| step != super::ReviewStep::Stay),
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

    pub async fn retry_apply<StartWorker, Changed>(
        &self,
        batch_id: u32,
        mut start_worker: StartWorker,
        mut changed: Changed,
    ) -> Result<ImportStateView, UserMessage>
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
            .ok_or(MessageCode::ImportNotActive)?;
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

    pub async fn prepare_accept_all(&self) -> Result<(AcceptAllSummary, bool, bool), UserMessage> {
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

    pub async fn accept_all<StartWorker, Changed>(
        &self,
        mut start_worker: StartWorker,
        mut changed: Changed,
    ) -> Result<ImportStateView, UserMessage>
    where
        StartWorker: FnMut(),
        Changed: FnMut(),
    {
        let transition = self.service.begin_review_transition().await?;
        let owner = self
            .service
            .owner_phase()
            .await
            .ok_or(MessageCode::ImportNotActive)?;
        let username = owner.lastfm_username.clone();
        let spotify_account_id = owner.spotify_account_id.clone().ok_or_else(|| {
            MessageCode::ImportMatchNeeded
                .saying("Prepare Spotify matches before accepting all imports.")
        })?;
        if self.service.sync_state.lock().await.accept_all.is_some() {
            return Err(MessageCode::ImportAcceptAllRunning.into());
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

    pub async fn validate_apply_account(
        &self,
        membership: &crate::spotify_membership::SpotifyMembershipGuard,
        plan: &ApplyPlan,
        require_provider: bool,
        changed_message: &str,
    ) -> Result<Option<Arc<crate::spotify_session::Provider>>, ApplyFailure> {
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

    pub async fn send_deferred_saves(&self) -> Result<usize, UserMessage>
    where
        Provider: Sync,
    {
        let host = super::apply::WaitingSaves {
            service: self.service,
            membership: self.membership,
            library: self.library,
            cooldown_store: self.cooldown_store,
            provider: &self.provider,
        };
        deferred::send_waiting(&host, &self.service.deferred_saves).await
    }

    pub async fn run_apply_effect<LibraryChanged>(
        &self,
        stage: ApplyJobStage,
        plan: &ApplyPlan,
        mut library_changed: LibraryChanged,
    ) -> Result<(), ApplyFailure>
    where
        LibraryChanged: FnMut() -> Result<(), String>,
        Provider: Sync,
        Connected: Sync,
    {
        let mut membership = self.membership.lock().await;
        match stage {
            ApplyJobStage::Upstream => {
                deferred::save_or_postpone(
                    self,
                    self.library,
                    &self.service.deferred_saves,
                    &mut membership,
                    plan,
                )
                .await?;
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

    fn queue_item(reason: MessageCode, retry_at: Option<u64>) -> ImportQueueItem {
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
            problem: Some(reason.into()),
            retry_at,
        }
    }

    #[test]
    fn queue_retry_at_projects_the_authoritative_effective_deadline() {
        let limited = |quota_exhausted, resume_at| MessageCode::SpotifyLimited {
            quota_exhausted,
            resume_at,
        };
        let reason = |item: &ImportQueueItem| item.problem.clone().unwrap().reason;
        let mut page = ImportQueuePage {
            items: vec![
                queue_item(limited(false, Some(999)), Some(999)),
                queue_item(limited(true, Some(888)), Some(888)),
                queue_item(MessageCode::Other, Some(777)),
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
        assert_eq!(reason(&page.items[0]), limited(false, Some(1_234)));
        assert_eq!(reason(&page.items[1]), limited(true, Some(1_234)));
        assert_eq!(page.items[2].retry_at, Some(777));

        project_authoritative_retry_at(&mut page, None);
        assert_eq!(page.items[0].retry_at, None);
        assert_eq!(page.items[1].retry_at, None);
        assert_eq!(reason(&page.items[1]), limited(true, None));
    }
}
