//! The connected Last.fm account: authorization, scrobbling and the durable
//! scrobble queue. Hosts open the returned authorization URL themselves.
use crate::message::{MessageCode, UserMessage};
use std::{
    collections::VecDeque,
    future::Future,
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::Mutex;
use url::Url;

mod api;
mod listening;
mod store;

#[cfg(test)]
pub use api::FakeRequestExecutor;
#[cfg(test)]
use api::{collect_response_body_with_limit, error_code, signature, RESPONSE_BODY_LIMIT};
pub use api::{credentials_from, Credentials};
use api::{response_text, Failure, HttpRequestExecutor, RequestExecutor};
pub use listening::AcceptedScrobbleReceipt;
#[cfg(test)]
pub use listening::ScrobbleMetadata;
use listening::*;
use store::*;

const AUTH_URL: &str = "https://www.last.fm/api/auth";
pub const CREDENTIAL_SERVICE: &str = "com.rianjs.retune";
pub const SESSION_ACCOUNT: &str = "lastfm-session";
fn storage_failed() -> UserMessage {
    MessageCode::LastfmStorageFailed.into()
}
/// Only this problem ends when the user connects again.
fn can_reconnect(problem: &UserMessage) -> bool {
    problem.reason == MessageCode::LastfmSessionExpired
}
const RETRY_DELAYS: &[Duration] = &[
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(60),
    Duration::from_secs(300),
];
pub const LASTFM_PAGE_LIMIT: u32 = 200;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LastFmState {
    pub available: bool,
    pub connected: bool,
    pub username: Option<String>,
    pub pending: bool,
    pub reconnect_required: bool,
    pub problem: Option<UserMessage>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportFetchError {
    pub message: UserMessage,
    pub retryable: bool,
    pub account_mismatch: bool,
}

fn import_recent_tracks_params(
    username: &str,
    page: u32,
    from: u64,
    to: u64,
) -> Vec<(String, String)> {
    vec![
        ("user".into(), username.into()),
        ("page".into(), page.to_string()),
        ("limit".into(), LASTFM_PAGE_LIMIT.to_string()),
        ("from".into(), from.to_string()),
        ("to".into(), to.to_string()),
    ]
}

struct Runtime {
    enabled: bool,
    session: Option<LastFmSession>,
    pending: Option<String>,
    queue: VecDeque<Scrobble>,
    queue_owner: Option<String>,
    reconnect_required: bool,
    build_problem: bool,
    storage_problem: bool,
    flushing: bool,
    queue_revision: u64,
}

const HYDRATION_LOADING: u8 = 0;
const HYDRATION_READY: u8 = 1;

pub struct Service {
    credentials: Option<Credentials>,
    request_executor: Arc<dyn RequestExecutor>,
    session_store: Arc<dyn SessionStore>,
    pending_store: PendingTokenStore,
    queue_store: QueueStore,
    runtime: Mutex<Runtime>,
    accepted_receipts: Mutex<Arc<Vec<AcceptedScrobbleReceipt>>>,
    reconciliation_io: Mutex<()>,
    queue_io: Mutex<()>,
    credential_io: Mutex<()>,
    flush_changed: tokio::sync::Notify,
    lifecycle_changed: tokio::sync::Notify,
    lifecycle_generation: AtomicU64,
    shutting_down: AtomicBool,
    flush_task: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    listening: std::sync::Mutex<ListeningState>,
    emit: Arc<dyn Fn(LastFmState) + Send + Sync>,
    hydration: std::sync::atomic::AtomicU8,
}

type LoadedLastFm = (
    Option<LastFmSession>,
    Option<String>,
    VecDeque<Scrobble>,
    Arc<Vec<AcceptedScrobbleReceipt>>,
    Option<String>,
    bool,
);

pub(crate) fn validate_backup(root: &Path) -> Result<Option<String>, String> {
    let (ledger, _) = QueueStore::new(root)
        .load_ledger_with_migration()
        .map_err(|e| e.to_string())?;
    let owner = ledger
        .owner
        .or_else(|| queue_owner(&ledger.pending).map(str::to_owned));
    if ledger
        .pending
        .iter()
        .any(|s| Some(&s.owner) != owner.as_ref())
    {
        return Err("Ambiguous owner of pending scrobbles".into());
    }
    Ok(owner)
}

fn load_persisted_lastfm(
    credentials_available: bool,
    session_store: Arc<dyn SessionStore>,
    pending_store: PendingTokenStore,
    queue_store: QueueStore,
) -> LoadedLastFm {
    let mut storage_problem = false;
    // Restored submissions must never drain into a pre-existing session.
    let restored = queue_store.path.with_file_name("restored-lastfm.json");
    let session = if credentials_available && !restored.try_exists().unwrap_or(true) {
        match session_store.load() {
            Ok(session) => session.filter(valid_session),
            Err(error) => {
                storage_problem = true;
                log::error!("Last.fm local persistence failed while loading the session: {error}");
                None
            }
        }
    } else {
        None
    };
    let pending = match pending_store.load() {
        Ok(token) => token.filter(|token| !token.is_empty()),
        Err(error) => {
            log::error!(
                "Last.fm local persistence failed while loading authorization state: {error}"
            );
            None
        }
    };
    let (ledger, migrated) = match queue_store.load_ledger_with_migration() {
        Ok(result) => result,
        Err(error) => {
            storage_problem = true;
            log::error!(
                "Last.fm local persistence failed; queued scrobbles may be unavailable: {error}"
            );
            (ScrobbleLedgerV2::empty(), false)
        }
    };
    let mut queue = ledger.pending;
    let mut accepted = ledger.accepted;
    let mut owner = queue_owner(&queue).map(ToOwned::to_owned).or(ledger.owner);
    if let Some(session) = session.as_ref() {
        if (!queue.is_empty() || !accepted.is_empty())
            && owner.as_deref() != Some(session.username.as_str())
        {
            match queue_store.save_ledger(&ScrobbleLedgerV2::empty()) {
                Ok(()) => {
                    queue.clear();
                    accepted = Arc::default();
                    owner = None;
                }
                Err(error) => {
                    storage_problem = true;
                    log::error!("Last.fm local persistence failed while isolating queued account state: {error}");
                }
            }
        }
    }
    if migrated {
        let migrated = ScrobbleLedgerV2 {
            version: SCROBBLE_LEDGER_VERSION,
            pending: queue.clone(),
            accepted: accepted.clone(),
            owner: owner.clone(),
        };
        if let Err(error) = queue_store.save_ledger(&migrated) {
            storage_problem = true;
            log::error!(
                "Last.fm local persistence failed while migrating the scrobble queue: {error}"
            );
        }
    }
    (session, pending, queue, accepted, owner, storage_problem)
}

impl Service {
    pub fn new_unhydrated(
        app_data_dir: impl AsRef<Path>,
        dev_store: bool,
        enabled: bool,
        credentials: Option<Credentials>,
        host_version: &str,
        emit: Arc<dyn Fn(LastFmState) + Send + Sync>,
    ) -> Arc<Self> {
        Self::new_unhydrated_with_effects(
            app_data_dir,
            dev_store,
            enabled,
            credentials,
            Arc::new(HttpRequestExecutor::new(host_version)),
            emit,
        )
    }

    fn new_unhydrated_with_effects(
        app_data_dir: impl AsRef<Path>,
        dev_store: bool,
        enabled: bool,
        credentials: Option<Credentials>,
        request_executor: Arc<dyn RequestExecutor>,
        emit: Arc<dyn Fn(LastFmState) + Send + Sync>,
    ) -> Arc<Self> {
        let (session_store, storage_problem): (Arc<dyn SessionStore>, bool) = if dev_store {
            (Arc::new(FileSessionStore::new(&app_data_dir)), false)
        } else {
            match KeyringSessionStore::new(app_data_dir.as_ref()) {
                Ok(store) => (Arc::new(store), false),
                Err(_) => (Arc::new(FailedSessionStore), true),
            }
        };
        Arc::new(Self {
            credentials,
            request_executor,
            session_store,
            pending_store: PendingTokenStore::new(&app_data_dir),
            queue_store: QueueStore::new(&app_data_dir),
            runtime: Mutex::new(Runtime {
                enabled,
                session: None,
                pending: None,
                queue: VecDeque::new(),
                queue_owner: None,
                reconnect_required: false,
                build_problem: false,
                storage_problem,
                flushing: false,
                queue_revision: 0,
            }),
            accepted_receipts: Mutex::new(Arc::default()),
            reconciliation_io: Mutex::new(()),
            queue_io: Mutex::new(()),
            credential_io: Mutex::new(()),
            flush_changed: tokio::sync::Notify::new(),
            lifecycle_changed: tokio::sync::Notify::new(),
            lifecycle_generation: AtomicU64::new(0),
            shutting_down: AtomicBool::new(false),
            flush_task: std::sync::Mutex::new(None),
            listening: std::sync::Mutex::new(ListeningState::default()),
            emit,
            hydration: std::sync::atomic::AtomicU8::new(HYDRATION_LOADING),
        })
    }

    pub async fn hydrate(&self) -> Result<(), UserMessage> {
        let credentials_available = self.credentials.is_some();
        let session_store = Arc::clone(&self.session_store);
        let pending_store = self.pending_store.clone();
        let queue_store = self.queue_store.clone();
        let (session, pending, queue, accepted, owner, storage_problem) =
            crate::tasks::spawn_blocking(move || {
                load_persisted_lastfm(
                    credentials_available,
                    session_store,
                    pending_store,
                    queue_store,
                )
            })
            .await
            .map_err(|error| error.to_string())?;
        let _credential_io = self.credential_io.lock().await;
        let mut runtime = self.runtime.lock().await;
        runtime.session = session;
        runtime.pending = pending;
        runtime.queue = queue;
        runtime.queue_owner = owner;
        runtime.storage_problem |= storage_problem;
        drop(runtime);
        *self.accepted_receipts.lock().await = accepted;
        self.hydration.store(HYDRATION_READY, Ordering::Release);
        self.emit_state().await;
        Ok(())
    }

    pub fn is_hydrated(&self) -> bool {
        self.hydration.load(Ordering::Acquire) == HYDRATION_READY
    }

    #[cfg(test)]
    fn hydrate_for_test(mut service: Arc<Self>) -> Arc<Self> {
        let (session, pending, queue, accepted, owner, storage_problem) = load_persisted_lastfm(
            service.credentials.is_some(),
            Arc::clone(&service.session_store),
            service.pending_store.clone(),
            service.queue_store.clone(),
        );
        let service_mut = Arc::get_mut(&mut service).expect("test service is not shared yet");
        let runtime = service_mut.runtime.get_mut();
        runtime.session = session;
        runtime.pending = pending;
        runtime.queue = queue;
        runtime.queue_owner = owner;
        runtime.storage_problem |= storage_problem;
        *service_mut.accepted_receipts.get_mut() = accepted;
        service_mut
            .hydration
            .store(HYDRATION_READY, Ordering::Release);
        service
    }

    #[cfg(test)]
    pub fn new_for_test(
        app_data_dir: impl AsRef<Path>,
        dev_store: bool,
        enabled: bool,
    ) -> Arc<Self> {
        Self::hydrate_for_test(Self::new_unhydrated(
            app_data_dir,
            dev_store,
            enabled,
            credentials_from(Some("test-api-key"), Some("test-shared-secret")),
            "test",
            Arc::new(|_| {}),
        ))
    }

    #[cfg(test)]
    pub fn new_with_fake_executor(
        app_data_dir: impl AsRef<Path>,
        dev_store: bool,
        enabled: bool,
    ) -> (Arc<Self>, Arc<FakeRequestExecutor>) {
        let executor = Arc::new(FakeRequestExecutor::default());
        let service = Self::hydrate_for_test(Self::new_unhydrated_with_effects(
            app_data_dir,
            dev_store,
            enabled,
            credentials_from(Some("test-api-key"), Some("test-shared-secret")),
            executor.clone(),
            Arc::new(|_| {}),
        ));
        (service, executor)
    }

    async fn persist_queue(&self, queue: VecDeque<Scrobble>) -> Result<(), UserMessage> {
        let accepted = self.accepted_receipts.lock().await.clone();
        let owner = self.runtime.lock().await.queue_owner.clone();
        self.persist_ledger(queue, accepted, owner).await
    }

    async fn record_storage_result<T>(
        &self,
        result: Result<T, UserMessage>,
    ) -> Result<T, UserMessage> {
        if result.is_err() {
            self.runtime.lock().await.storage_problem = true;
        }
        // Last.fm stays unavailable until a restart, whether it was read or written.
        result.map_err(|error| MessageCode::LastfmStorageFailed.saying(error.message))
    }

    async fn persist_ledger(
        &self,
        pending: VecDeque<Scrobble>,
        accepted: Arc<Vec<AcceptedScrobbleReceipt>>,
        owner: Option<String>,
    ) -> Result<(), UserMessage> {
        let store = self.queue_store.clone();
        let result = crate::tasks::spawn_blocking(move || {
            store.save_ledger(&ScrobbleLedgerV2 {
                version: SCROBBLE_LEDGER_VERSION,
                pending,
                accepted,
                owner,
            })
        })
        .await
        .map_err(|error| format!("Last.fm queue persistence task stopped: {error}").into())
        .and_then(|result| result);
        self.record_storage_result(result).await
    }

    async fn load_pending(&self) -> Result<Option<String>, UserMessage> {
        let store = self.pending_store.clone();
        let result = crate::tasks::spawn_blocking(move || store.load())
            .await
            .map_err(|error| format!("Last.fm pending-token task stopped: {error}").into())
            .and_then(|result| result);
        self.record_storage_result(result).await
    }

    async fn save_pending(&self, token: String) -> Result<(), UserMessage> {
        let store = self.pending_store.clone();
        let result = crate::tasks::spawn_blocking(move || store.save(&token))
            .await
            .map_err(|error| format!("Last.fm pending-token task stopped: {error}").into())
            .and_then(|result| result);
        self.record_storage_result(result).await
    }

    async fn clear_pending(&self) -> Result<(), UserMessage> {
        let store = self.pending_store.clone();
        let result = crate::tasks::spawn_blocking(move || store.clear())
            .await
            .map_err(|error| format!("Last.fm pending-token task stopped: {error}").into())
            .and_then(|result| result);
        self.record_storage_result(result).await
    }

    async fn save_session(&self, session: LastFmSession) -> Result<(), UserMessage> {
        let store = Arc::clone(&self.session_store);
        let result = crate::tasks::spawn_blocking(move || store.save(&session))
            .await
            .map_err(|error| format!("Last.fm session-store task stopped: {error}").into())
            .and_then(|result| result);
        self.record_storage_result(result).await
    }

    async fn clear_session(&self) -> Result<(), UserMessage> {
        let store = Arc::clone(&self.session_store);
        let result = crate::tasks::spawn_blocking(move || store.clear())
            .await
            .map_err(|error| format!("Last.fm session-store task stopped: {error}").into())
            .and_then(|result| result);
        self.record_storage_result(result).await
    }

    /// What keeps Last.fm from working, once its state is loaded.
    fn problem(&self, runtime: &Runtime) -> Option<UserMessage> {
        if self.credentials.is_none() {
            Some(MessageCode::LastfmNotConfigured.into())
        } else if runtime.storage_problem {
            Some(storage_failed())
        } else if runtime.build_problem {
            Some(MessageCode::LastfmAppRejected.into())
        } else if runtime.reconnect_required {
            Some(MessageCode::LastfmSessionExpired.into())
        } else {
            None
        }
    }

    pub async fn state(&self) -> LastFmState {
        if self.hydration.load(Ordering::Acquire) != HYDRATION_READY {
            return LastFmState {
                available: false,
                connected: false,
                username: None,
                pending: false,
                reconnect_required: false,
                problem: Some(
                    MessageCode::LastfmLoading.saying("Retune is still loading Last.fm state."),
                ),
            };
        }
        let runtime = self.runtime.lock().await;
        let problem = self.problem(&runtime);
        let available = problem.as_ref().is_none_or(can_reconnect);
        LastFmState {
            available,
            connected: available && runtime.session.is_some(),
            username: available
                .then(|| {
                    runtime
                        .session
                        .as_ref()
                        .map(|session| session.username.clone())
                })
                .flatten(),
            pending: available && runtime.pending.is_some(),
            reconnect_required: available && runtime.reconnect_required,
            problem,
        }
    }

    pub async fn accepted_receipts(&self) -> Arc<Vec<AcceptedScrobbleReceipt>> {
        self.accepted_receipts.lock().await.clone()
    }

    async fn ensure_storage_available(&self) -> Result<(), UserMessage> {
        if self.runtime.lock().await.storage_problem {
            Err(storage_failed())
        } else {
            Ok(())
        }
    }

    pub async fn activation_guard(&self) -> impl Send + '_ {
        // Match disconnect's lock order. Credential changes include session
        // invalidation, which need not change the receipt ledger.
        let credentials = self.credential_io.lock().await;
        let reconciliation = self.reconciliation_guard().await;
        (reconciliation, credentials)
    }

    pub async fn reconciliation_guard(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.reconciliation_io.lock().await
    }

    pub async fn prune_accepted_receipts_locked(
        &self,
        consumed: &[AcceptedScrobbleReceipt],
        through: Option<u64>,
    ) -> Result<(), UserMessage> {
        if consumed.is_empty() && through.is_none() {
            return Ok(());
        }
        let _queue_io = self.queue_io.lock().await;
        self.ensure_storage_available().await?;
        let original = self.accepted_receipts().await;
        let Some(next) = crate::lastfm::receipts::pruned_receipts(&original, consumed, through)
        else {
            return Ok(());
        };
        let (pending, owner) = {
            let runtime = self.runtime.lock().await;
            (runtime.queue.clone(), runtime.queue_owner.clone())
        };
        let next = Arc::new(next);
        self.persist_ledger(pending, next.clone(), owner).await?;
        *self.accepted_receipts.lock().await = next;
        Ok(())
    }

    #[cfg(test)]
    async fn prune_accepted_receipts(
        &self,
        consumed: &[AcceptedScrobbleReceipt],
        through: Option<u64>,
    ) -> Result<(), UserMessage> {
        let _reconciliation_io = self.reconciliation_guard().await;
        self.prune_accepted_receipts_locked(consumed, through).await
    }

    pub async fn with_import_owner<F, Fut, T>(
        &self,
        username: &str,
        operation: F,
    ) -> Result<Option<T>, UserMessage>
    where
        F: FnOnce() -> Fut + Send,
        Fut: Future<Output = Result<T, UserMessage>> + Send,
        T: Send,
    {
        self.ensure_available().await?;
        let _credential_io = self.credential_io.lock().await;
        self.ensure_storage_available().await?;
        let other_account = self
            .runtime
            .lock()
            .await
            .session
            .as_ref()
            .is_some_and(|session| session.username != username);
        if other_account {
            return Ok(None);
        }
        Ok(Some(operation().await?))
    }

    pub fn import_generation(&self) -> u64 {
        self.lifecycle_generation.load(Ordering::Acquire)
    }

    fn signal_lifecycle_change(&self) {
        self.lifecycle_generation.fetch_add(1, Ordering::AcqRel);
        self.lifecycle_changed.notify_waiters();
        self.flush_changed.notify_waiters();
    }

    /// Why an import request must stop. Quitting or signing out pauses the
    /// import; only a different account is a mismatch.
    async fn import_lifecycle_error(&self, username: &str) -> Option<ImportFetchError> {
        let connected = self
            .runtime
            .lock()
            .await
            .session
            .as_ref()
            .map(|session| session.username == username);
        let (message, account_mismatch) = if self.shutting_down.load(Ordering::Acquire) {
            let message = "Retune closed during the Last.fm download. It continues from here.";
            (message.into(), false)
        } else {
            match connected {
                Some(true) => return None,
                Some(false) => (
                    MessageCode::ImportAccountMismatch
                        .saying("A different Last.fm account is connected."),
                    true,
                ),
                None => (
                    MessageCode::LastfmNotConnected
                        .saying("Last.fm is disconnected. Reconnect it to continue."),
                    false,
                ),
            }
        };
        Some(ImportFetchError {
            message,
            retryable: false,
            account_mismatch,
        })
    }

    pub async fn wait_for_import_retry(
        &self,
        username: &str,
        delay: Duration,
    ) -> Result<(), ImportFetchError> {
        let notified = self.lifecycle_changed.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if let Some(error) = self.import_lifecycle_error(username).await {
            return Err(error);
        }
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            () = &mut notified => {}
        }
        match self.import_lifecycle_error(username).await {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    pub async fn set_enabled(self: &Arc<Self>, enabled: bool) {
        let should_flush = {
            let mut runtime = self.runtime.lock().await;
            runtime.enabled = enabled;
            flush_ready(&runtime)
        };
        self.flush_changed.notify_one();
        if should_flush {
            Arc::clone(self).schedule_flush().await;
        }
    }

    pub async fn settle_before_import(self: &Arc<Self>) {
        let should_flush = {
            let runtime = self.runtime.lock().await;
            flush_ready(&runtime) && !runtime.flushing
        };
        if should_flush {
            Arc::clone(self).schedule_flush().await;
        }
        loop {
            let notified = self.flush_changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let waiting = {
                let runtime = self.runtime.lock().await;
                runtime.flushing || flush_ready(&runtime)
            };
            if !waiting {
                return;
            }
            notified.await;
        }
    }

    pub async fn connect(self: &Arc<Self>) -> Result<(Url, LastFmState), UserMessage> {
        self.ensure_available().await?;
        let payload = match self.post("auth.getToken", vec![], None).await {
            Ok(payload) => payload,
            Err(error) => return Err(self.handle_failure(error).await),
        };
        let token = response_text(&payload, &["token"])
            .filter(|token| !token.is_empty())
            .ok_or_else(|| {
                MessageCode::LastfmSignInFailed
                    .saying("Last.fm did not return an authorization token.")
            })?;
        let _credential_io = self.credential_io.lock().await;
        self.ensure_storage_available().await?;
        self.save_pending(token.clone()).await?;
        {
            let mut runtime = self.runtime.lock().await;
            runtime.pending = Some(token.clone());
            runtime.reconnect_required = false;
        }
        let mut url = Url::parse(AUTH_URL).map_err(|_| {
            MessageCode::LastfmSignInFailed.saying("Last.fm authorization URL is invalid.")
        })?;
        url.query_pairs_mut()
            .append_pair(
                "api_key",
                self.credentials
                    .as_ref()
                    .expect("checked above")
                    .api_key
                    .as_str(),
            )
            .append_pair("token", &token);
        self.emit_state().await;
        Ok((url, self.state().await))
    }

    pub async fn finish(self: &Arc<Self>) -> Result<bool, UserMessage> {
        self.ensure_available().await?;
        let token = self
            .current_pending()
            .await?
            .ok_or(MessageCode::LastfmSignInNotStarted)?;
        let payload = match self
            .post(
                "auth.getSession",
                vec![("token".into(), token.clone())],
                None,
            )
            .await
        {
            Ok(payload) => payload,
            Err(Failure::Api(14)) => return Err(MessageCode::LastfmSignInNotAllowed.into()),
            // This token will never work, so the next step is a new one.
            Err(Failure::Api(4 | 15)) => {
                self.discard_pending(token).await?;
                return Err(MessageCode::LastfmSignInExpired.into());
            }
            Err(error) => return Err(self.handle_failure(error).await),
        };
        let session = LastFmSession {
            username: response_text(&payload, &["session", "name"])
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    MessageCode::LastfmSignInFailed.saying("Last.fm did not return a username.")
                })?,
            key: response_text(&payload, &["session", "key"])
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    MessageCode::LastfmSignInFailed.saying("Last.fm did not return a session key.")
                })?,
        };
        self.finish_authentication(token, session).await
    }

    async fn current_pending(&self) -> Result<Option<String>, UserMessage> {
        let pending = self.runtime.lock().await.pending.clone();
        let pending = match pending {
            Some(token) => Some(token),
            None => self.load_pending().await?,
        };
        Ok(pending.filter(|token| !token.is_empty()))
    }

    /// Forgets a token that Last.fm refused, unless a newer one replaced it.
    async fn discard_pending(self: &Arc<Self>, token: String) -> Result<(), UserMessage> {
        let service = Arc::clone(self);
        // A cancelled caller must not let a new sign-in save its token before
        // this one is deleted.
        crate::tasks::spawn(async move {
            let _credential_io = service.credential_io.lock().await;
            if service.current_pending().await? == Some(token) {
                service.clear_pending_locked().await?;
            }
            Ok(())
        })
        .await
        .map_err(|error| error.to_string())?
    }

    // Caller holds credential_io and has checked that this is still the
    // pending token. A consumed authorization cannot be completed again.
    async fn clear_pending_locked(&self) -> Result<(), UserMessage> {
        self.clear_pending().await?;
        self.runtime.lock().await.pending = None;
        self.emit_state().await;
        Ok(())
    }

    pub async fn activate_connection(self: &Arc<Self>) {
        log::info!("Last.fm connected");
        self.emit_state().await;
        Arc::clone(self).schedule_flush().await;
    }

    async fn finish_authentication(
        self: &Arc<Self>,
        token: String,
        session: LastFmSession,
    ) -> Result<bool, UserMessage> {
        let service = Arc::clone(self);
        crate::tasks::spawn(async move {
            let _credential_io = service.credential_io.lock().await;
            service.ensure_storage_available().await?;
            // The user may have disconnected or started over while Last.fm answered.
            if service.current_pending().await? != Some(token) {
                return Err(MessageCode::LastfmSignInReplaced.into());
            }
            let previous_username = service
                .runtime
                .lock()
                .await
                .session
                .as_ref()
                .map(|session| session.username.clone());
            service.commit_session(session.clone()).await?;
            Ok(previous_username.as_deref() != Some(session.username.as_str()))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    async fn commit_session(&self, session: LastFmSession) -> Result<(), UserMessage> {
        let marker = self.queue_store.path.with_file_name("restored-lastfm.json");
        let restored = crate::tasks::spawn_blocking(move || -> Result<_, String> {
            match std::fs::read(&marker) {
                Ok(bytes) => {
                    serde_json::from_slice::<Option<String>>(&bytes).map_err(|e| e.to_string())
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.to_string()),
            }
        })
        .await
        .map_err(|e| e.to_string())??;
        if let Some(owner) = restored {
            if owner != session.username {
                self.clear_pending_locked().await?;
                return Err(format!(
                    "Reconnect Last.fm as {owner} to resume your restored history."
                )
                .into());
            }
        }
        let previous_session = self.runtime.lock().await.session.clone();
        self.save_session(session.clone()).await?;
        if let Err(error) = self.reconcile_queue_owner(&session.username).await {
            let rollback = match previous_session {
                Some(previous) => self.save_session(previous).await,
                None => self.clear_session().await,
            };
            if let Err(rollback_error) = rollback {
                self.runtime.lock().await.storage_problem = true;
                return Err(error.worded(|error| format!("{error} {rollback_error}")));
            }
            return Err(error);
        }
        let mut runtime = self.runtime.lock().await;
        runtime.session = Some(session.clone());
        runtime.pending = None;
        runtime.reconnect_required = false;
        runtime.build_problem = false;
        runtime.queue_owner = Some(session.username);
        drop(runtime);
        self.signal_lifecycle_change();
        if let Err(error) = self.clear_pending().await {
            log::error!(
                "Last.fm local persistence failed while clearing completed authorization: {error}"
            );
        }
        Ok(())
    }

    pub async fn disconnect(self: &Arc<Self>) -> Result<LastFmState, UserMessage> {
        self.ensure_available().await?;
        let service = Arc::clone(self);
        crate::tasks::spawn(async move { service.disconnect_owned().await })
            .await
            .map_err(|error| error.to_string())?
    }

    async fn disconnect_owned(&self) -> Result<LastFmState, UserMessage> {
        let empty = VecDeque::new();
        let _credential_io = self.credential_io.lock().await;
        let _reconciliation_io = self.reconciliation_guard().await;
        let _queue_io = self.queue_io.lock().await;
        self.ensure_storage_available().await?;
        let (previous_queue, previous_owner, revision) = {
            let mut runtime = self.runtime.lock().await;
            let previous_queue = runtime.queue.clone();
            let previous_owner = runtime.queue_owner.clone();
            runtime.queue.clear();
            runtime.queue_owner = None;
            runtime.queue_revision = runtime.queue_revision.wrapping_add(1);
            (previous_queue, previous_owner, runtime.queue_revision)
        };
        let previous_receipts = self.accepted_receipts.lock().await.clone();
        if let Err(error) = self
            .persist_ledger(empty.clone(), Arc::default(), None)
            .await
        {
            let mut runtime = self.runtime.lock().await;
            if runtime.queue_revision == revision {
                runtime.queue = previous_queue;
                runtime.queue_owner = previous_owner;
                runtime.queue_revision = runtime.queue_revision.wrapping_add(1);
            }
            *self.accepted_receipts.lock().await = previous_receipts;
            log::error!("Last.fm local persistence failed while disconnecting; session retained");
            drop(runtime);
            self.emit_state().await;
            return Err(error);
        }
        *self.accepted_receipts.lock().await = Arc::default();

        let session_error = self.clear_session().await.err();
        let pending_error = self.clear_pending().await.err();
        let session_cleared = session_error.is_none();
        let rollback_error = if session_cleared {
            None
        } else {
            self.persist_ledger(
                previous_queue.clone(),
                previous_receipts.clone(),
                previous_owner.clone(),
            )
            .await
            .err()
        };
        let mut runtime = self.runtime.lock().await;
        let mut restore_receipts = false;
        if session_cleared {
            runtime.session = None;
            runtime.reconnect_required = false;
            runtime.build_problem = false;
        } else if rollback_error.is_none() && runtime.queue_revision == revision {
            runtime.queue = previous_queue;
            runtime.queue_owner = previous_owner;
            runtime.queue_revision = runtime.queue_revision.wrapping_add(1);
            restore_receipts = true;
        } else {
            runtime.storage_problem = true;
        }
        if pending_error.is_none() {
            runtime.pending = None;
        }
        let errors = session_error
            .into_iter()
            .chain(pending_error)
            .chain(rollback_error)
            .collect::<Vec<_>>();
        drop(runtime);
        if restore_receipts {
            *self.accepted_receipts.lock().await = previous_receipts;
        }
        if session_cleared {
            self.signal_lifecycle_change();
        }
        if !errors.is_empty() {
            log::error!("Last.fm local persistence failed while disconnecting");
            self.emit_state().await;
            let errors = errors.iter().map(|error| error.message.as_str());
            return Err(
                MessageCode::LastfmStorageFailed.saying(errors.collect::<Vec<_>>().join(" "))
            );
        }
        log::info!("Last.fm disconnected");
        self.emit_state().await;
        Ok(self.state().await)
    }

    pub async fn handle_listening_fact(self: &Arc<Self>, fact: crate::playback::ListeningFact) {
        if self.hydration.load(Ordering::Acquire) != HYDRATION_READY {
            return;
        }
        let actions = self
            .listening
            .lock()
            .expect("Last.fm listening mutex poisoned")
            .apply(fact, crate::unix_now());
        for action in actions {
            match action {
                ListeningAction::NowPlaying(scrobble) => {
                    let service = Arc::clone(self);
                    crate::tasks::spawn(async move {
                        service.send_now_playing(scrobble).await;
                    });
                }
                ListeningAction::Enqueue(scrobble) => {
                    log::debug!("Last.fm scrobble eligible");
                    self.enqueue(scrobble).await;
                }
            }
        }
    }

    async fn ensure_available(&self) -> Result<(), UserMessage> {
        if self.hydration.load(Ordering::Acquire) != HYDRATION_READY {
            return Err(MessageCode::LastfmLoading.saying("Retune is still loading Last.fm state."));
        }
        match self.problem(&*self.runtime.lock().await) {
            Some(problem) if !can_reconnect(&problem) => Err(problem),
            _ => Ok(()),
        }
    }

    pub async fn import_recent_tracks_page(
        self: &Arc<Self>,
        username: &str,
        page: u32,
        from: u64,
        to: u64,
    ) -> Result<Value, ImportFetchError> {
        if let Err(message) = self.ensure_available().await {
            return Err(ImportFetchError {
                message,
                retryable: false,
                account_mismatch: false,
            });
        }
        if let Some(error) = self.import_lifecycle_error(username).await {
            return Err(error);
        }
        let params = import_recent_tracks_params(username, page, from, to);
        for attempt in 0..=RETRY_DELAYS.len() {
            if let Some(error) = self.import_lifecycle_error(username).await {
                return Err(error);
            }
            match self
                .post("user.getRecentTracks", params.clone(), None)
                .await
            {
                Ok(value) => {
                    if let Some(error) = self.import_lifecycle_error(username).await {
                        return Err(error);
                    }
                    return Ok(value);
                }
                Err(failure) if is_retryable(failure) && attempt < RETRY_DELAYS.len() => {
                    self.wait_for_import_retry(username, retry_delay(attempt))
                        .await?;
                }
                Err(failure) => {
                    let retryable = is_retryable(failure);
                    return Err(ImportFetchError {
                        message: self.handle_failure(failure).await,
                        retryable,
                        account_mismatch: false,
                    });
                }
            }
        }
        unreachable!("the Last.fm import retry loop always returns")
    }

    async fn send_now_playing(self: &Arc<Self>, scrobble: Scrobble) {
        let session = {
            let runtime = self.runtime.lock().await;
            if !runtime.enabled
                || runtime.session.is_none()
                || runtime.build_problem
                || runtime.storage_problem
            {
                return;
            }
            runtime.session.clone().expect("checked above")
        };
        let result = self
            .post(
                "track.updateNowPlaying",
                scrobble.now_playing_params(),
                Some(&session.key),
            )
            .await;
        match result {
            Ok(_) => log::debug!("Last.fm Now Playing accepted"),
            Err(Failure::Api(9)) => {
                if self.invalidate_session(&session).await {
                    log::info!("Last.fm reconnect required");
                    log::warn!("Last.fm session expired; reconnect required");
                    self.emit_state().await;
                }
            }
            Err(error) if is_build_failure(error) => {
                let mut runtime = self.runtime.lock().await;
                if runtime.session.as_ref() != Some(&session) {
                    return;
                }
                runtime.build_problem = true;
                log_build_failure(error);
                drop(runtime);
                self.emit_state().await;
            }
            Err(_) => log::warn!("Last.fm Now Playing request failed; it will not be retried"),
        }
    }

    async fn enqueue(self: &Arc<Self>, mut scrobble: Scrobble) {
        let _queue_io = self.queue_io.lock().await;
        let (queue, previous, revision) = {
            let mut runtime = self.runtime.lock().await;
            if !runtime.enabled
                || runtime.build_problem
                || runtime.storage_problem
                || (runtime.session.is_none() && !runtime.reconnect_required)
            {
                return;
            }
            let Some(owner) = runtime
                .session
                .as_ref()
                .map(|session| session.username.clone())
                .or_else(|| runtime.queue_owner.clone())
            else {
                return;
            };
            if !runtime.queue.is_empty() && queue_owner(&runtime.queue) != Some(owner.as_str()) {
                return;
            }
            scrobble.owner = owner.clone();
            let previous = runtime.queue.clone();
            runtime.queue.push_back(scrobble);
            runtime.queue_owner = Some(owner);
            runtime.queue_revision = runtime.queue_revision.wrapping_add(1);
            (runtime.queue.clone(), previous, runtime.queue_revision)
        };
        if let Err(error) = self.persist_queue(queue.clone()).await {
            let mut runtime = self.runtime.lock().await;
            if runtime.queue_revision == revision {
                runtime.queue = previous;
                runtime.queue_owner = queue_owner(&runtime.queue).map(ToOwned::to_owned);
                runtime.queue_revision = runtime.queue_revision.wrapping_add(1);
            }
            log::error!("Last.fm local persistence failed; queued scrobble may be lost: {error}");
            return;
        }
        drop(_queue_io);
        log::debug!("Last.fm scrobble eligible; queue count={}", queue.len());
        let should_flush = {
            let runtime = self.runtime.lock().await;
            flush_ready(&runtime)
        };
        if should_flush {
            Arc::clone(self).schedule_flush().await;
        }
    }

    async fn schedule_flush(self: Arc<Self>) {
        if self.shutting_down.load(Ordering::Acquire) {
            return;
        }
        let should_spawn = {
            let mut runtime = self.runtime.lock().await;
            if !flush_ready(&runtime) || runtime.flushing {
                false
            } else {
                runtime.flushing = true;
                true
            }
        };
        if !should_spawn {
            return;
        }
        let mut task_slot = self
            .flush_task
            .lock()
            .expect("Last.fm flush-task mutex poisoned");
        if self.shutting_down.load(Ordering::Acquire) {
            drop(task_slot);
            self.runtime.lock().await.flushing = false;
            self.flush_changed.notify_waiters();
            return;
        }
        let service = Arc::clone(&self);
        let task = crate::tasks::spawn(async move { service.flush_loop().await });
        *task_slot = Some(task);
    }

    async fn wait_for_flush_retry(&self, generation: u64, delay: Duration) -> bool {
        let notified = self.flush_changed.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let ready = {
            let runtime = self.runtime.lock().await;
            flush_ready(&runtime)
        };
        if !ready
            || self.shutting_down.load(Ordering::Acquire)
            || self.import_generation() != generation
        {
            return false;
        }
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            () = &mut notified => {}
        }
        true
    }

    async fn flush_loop(self: Arc<Self>) {
        let mut attempt = 0;
        loop {
            let mut stopped = false;
            loop {
                if self.shutting_down.load(Ordering::Acquire) {
                    break;
                }
                let generation = self.import_generation();
                match self.flush_once().await {
                    FlushOutcome::Done => break,
                    FlushOutcome::Continue => {
                        attempt = 0;
                        continue;
                    }
                    FlushOutcome::Retry => {
                        let delay = retry_delay(attempt);
                        attempt = attempt.saturating_add(1);
                        log::debug!("Last.fm retry scheduled in {}s", delay.as_secs());
                        if !self.wait_for_flush_retry(generation, delay).await {
                            break;
                        }
                    }
                    FlushOutcome::Stop => {
                        stopped = true;
                        break;
                    }
                }
            }
            let should_restart = {
                let mut runtime = self.runtime.lock().await;
                runtime.flushing = false;
                flush_ready(&runtime) && !self.shutting_down.load(Ordering::Acquire)
            };
            if !should_restart || stopped {
                break;
            }
            let claimed_restart = {
                let mut runtime = self.runtime.lock().await;
                if flush_ready(&runtime)
                    && !runtime.flushing
                    && !self.shutting_down.load(Ordering::Acquire)
                {
                    runtime.flushing = true;
                    true
                } else {
                    false
                }
            };
            if !claimed_restart {
                break;
            }
            attempt = 0;
        }
        self.flush_changed.notify_waiters();
    }

    pub async fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        self.signal_lifecycle_change();
        let task = self
            .flush_task
            .lock()
            .expect("Last.fm flush-task mutex poisoned")
            .take();
        if let Some(task) = task {
            let _ = task.await;
        }
        self.flush_changed.notify_waiters();
    }

    async fn flush_once(self: &Arc<Self>) -> FlushOutcome {
        let (batch, session) = {
            let runtime = self.runtime.lock().await;
            if !flush_ready(&runtime) {
                return FlushOutcome::Done;
            }
            let batch = next_batch(&runtime.queue);
            let session = runtime.session.clone().expect("checked above");
            (batch, session)
        };
        let count = batch.len();
        log::debug!("Last.fm scrobble batch count={count}");
        let params = batch
            .iter()
            .enumerate()
            .flat_map(|(index, item)| item.scrobble_params(index))
            .collect();
        match self
            .post("track.scrobble", params, Some(&session.key))
            .await
        {
            Ok(payload) => {
                let Some(results) = scrobble_results(&payload, count, Some(&batch)) else {
                    log::warn!(
                        "Last.fm returned an unusable scrobble response; preserving the queue"
                    );
                    return FlushOutcome::Retry;
                };
                let codes = results.iter().map(|result| result.code).collect::<Vec<_>>();
                let new_receipts = results
                    .iter()
                    .filter_map(|result| result.receipt.clone())
                    .collect::<Vec<_>>();
                let _reconciliation_io = self.reconciliation_guard().await;
                let _queue_io = self.queue_io.lock().await;
                let (original, queue, removed, revision, owner) = {
                    let mut runtime = self.runtime.lock().await;
                    if runtime.storage_problem {
                        return FlushOutcome::Stop;
                    }
                    if !queue_starts_with(&runtime.queue, &batch)
                        || runtime.session.as_ref() != Some(&session)
                    {
                        return FlushOutcome::Done;
                    }
                    let original = runtime.queue.clone();
                    let removed = apply_scrobble_results(&mut runtime.queue, &batch, &codes);
                    runtime.queue_revision = runtime.queue_revision.wrapping_add(1);
                    (
                        original,
                        runtime.queue.clone(),
                        removed,
                        runtime.queue_revision,
                        runtime.queue_owner.clone(),
                    )
                };
                let original_receipts = self.accepted_receipts.lock().await.clone();
                let mut receipts = original_receipts.clone();
                if !new_receipts.is_empty() {
                    Arc::make_mut(&mut receipts).extend(new_receipts);
                }
                *self.accepted_receipts.lock().await = receipts.clone();
                if let Err(error) = self.persist_ledger(queue.clone(), receipts, owner).await {
                    let mut runtime = self.runtime.lock().await;
                    if runtime.queue_revision == revision {
                        runtime.queue = original;
                        runtime.queue_revision = runtime.queue_revision.wrapping_add(1);
                    }
                    *self.accepted_receipts.lock().await = original_receipts;
                    log::error!(
                        "Last.fm local persistence failed after scrobble response; queue retained: {error}"
                    );
                    return FlushOutcome::Stop;
                }
                for (item, code) in removed {
                    if code == 0 {
                        log::info!(
                            "Last.fm scrobble accepted: {} - {}",
                            item.artist,
                            item.track
                        );
                    } else {
                        log::info!(
                            "Last.fm scrobble ignored (code {code}): {} - {}",
                            item.artist,
                            item.track
                        );
                    }
                }
                if queue.is_empty() {
                    FlushOutcome::Done
                } else {
                    FlushOutcome::Continue
                }
            }
            Err(Failure::Api(9)) => {
                if self.invalidate_session(&session).await {
                    log::info!("Last.fm reconnect required");
                    log::warn!("Last.fm session expired; reconnect required");
                    self.emit_state().await;
                }
                FlushOutcome::Stop
            }
            Err(error) if is_build_failure(error) => {
                let mut runtime = self.runtime.lock().await;
                if runtime.session.as_ref() != Some(&session) {
                    return FlushOutcome::Done;
                }
                runtime.build_problem = true;
                log_build_failure(error);
                drop(runtime);
                self.emit_state().await;
                FlushOutcome::Stop
            }
            Err(error) if is_retryable(error) => {
                log::warn!("Last.fm service or network request failed; queued scrobbles retained");
                FlushOutcome::Retry
            }
            Err(error) => {
                let _queue_io = self.queue_io.lock().await;
                let (original, queue, removed, revision) = {
                    let mut runtime = self.runtime.lock().await;
                    if runtime.storage_problem {
                        return FlushOutcome::Stop;
                    }
                    if !queue_starts_with(&runtime.queue, &batch)
                        || runtime.session.as_ref() != Some(&session)
                    {
                        return FlushOutcome::Done;
                    }
                    let original = runtime.queue.clone();
                    let removed = batch
                        .iter()
                        .filter_map(|item| runtime.queue.pop_front().map(|_| item.clone()))
                        .collect::<Vec<_>>();
                    runtime.queue_revision = runtime.queue_revision.wrapping_add(1);
                    (
                        original,
                        runtime.queue.clone(),
                        removed,
                        runtime.queue_revision,
                    )
                };
                if let Err(save_error) = self.persist_queue(queue.clone()).await {
                    let mut runtime = self.runtime.lock().await;
                    if runtime.queue_revision == revision {
                        runtime.queue = original;
                        runtime.queue_revision = runtime.queue_revision.wrapping_add(1);
                    }
                    log::error!(
                        "Last.fm local persistence failed after permanent rejection; queue retained: {save_error}"
                    );
                    return FlushOutcome::Stop;
                }
                for item in removed {
                    log::warn!(
                        "Last.fm scrobble permanently rejected (code {:?}): {} - {}",
                        error.code(),
                        item.artist,
                        item.track
                    );
                }
                if queue.is_empty() {
                    FlushOutcome::Done
                } else {
                    FlushOutcome::Continue
                }
            }
        }
    }

    async fn invalidate_session(self: &Arc<Self>, expected: &LastFmSession) -> bool {
        let service = Arc::clone(self);
        let expected = expected.clone();
        crate::tasks::spawn(async move { service.invalidate_session_owned(expected).await })
            .await
            .is_ok_and(|invalidated| invalidated)
    }

    async fn invalidate_session_owned(&self, expected: LastFmSession) -> bool {
        let _credential_io = self.credential_io.lock().await;
        if self.ensure_storage_available().await.is_err() {
            return false;
        }
        let current = self.runtime.lock().await.session.clone();
        if current.as_ref() != Some(&expected) {
            return false;
        }
        let clear_error = self.clear_session().await.err();
        let mut runtime = self.runtime.lock().await;
        if runtime.session.as_ref() != Some(&expected) {
            return false;
        }
        if runtime.queue_owner.is_none() {
            runtime.queue_owner = Some(expected.username.clone());
        }
        runtime.session = None;
        runtime.reconnect_required = true;
        drop(runtime);
        self.signal_lifecycle_change();
        if let Some(error) = clear_error {
            log::error!(
                "Last.fm local persistence failed while clearing an invalid session: {error}"
            );
        }
        true
    }

    async fn handle_failure(self: &Arc<Self>, failure: Failure) -> UserMessage {
        match failure {
            Failure::Api(10 | 13 | 26) => {
                let mut runtime = self.runtime.lock().await;
                runtime.build_problem = true;
                drop(runtime);
                log_build_failure(failure);
                self.emit_state().await;
                MessageCode::LastfmAppRejected.into()
            }
            Failure::Api(11 | 16 | 29) | Failure::Network | Failure::Http(500..=599) => {
                log::warn!("Last.fm temporary service or network error");
                MessageCode::LastfmUnavailable.into()
            }
            Failure::Api(33) => {
                log::warn!("Last.fm API key owner requires Pro for this method (33)");
                MessageCode::LastfmProRequired.into()
            }
            Failure::Api(9) => {
                let session = self.runtime.lock().await.session.clone();
                if let Some(session) = session {
                    self.invalidate_session(&session).await;
                }
                log::info!("Last.fm reconnect required");
                log::warn!("Last.fm session expired; reconnect required");
                self.emit_state().await;
                MessageCode::LastfmSessionExpired.into()
            }
            failure @ (Failure::Api(_) | Failure::Http(_) | Failure::Response) => {
                log::warn!(
                    "Last.fm request permanently rejected (code {:?})",
                    failure.code()
                );
                MessageCode::LastfmRefused.into()
            }
        }
    }

    async fn reconcile_queue_owner(&self, username: &str) -> Result<(), UserMessage> {
        let _reconciliation_io = self.reconciliation_guard().await;
        let _queue_io = self.queue_io.lock().await;
        self.ensure_storage_available().await?;
        let (revision, queue_owned) = {
            let runtime = self.runtime.lock().await;
            (
                runtime.queue_revision,
                runtime.queue_owner.as_deref() == Some(username),
            )
        };
        let has_receipts = !self.accepted_receipts.lock().await.is_empty();
        let has_queue = !self.runtime.lock().await.queue.is_empty();
        if !queue_owned && (has_queue || has_receipts) {
            self.persist_ledger(VecDeque::new(), Arc::default(), None)
                .await?;
            let mut runtime = self.runtime.lock().await;
            if runtime.queue_revision == revision {
                runtime.queue.clear();
                runtime.queue_owner = None;
                runtime.queue_revision = runtime.queue_revision.wrapping_add(1);
            }
            *self.accepted_receipts.lock().await = Arc::default();
        }
        self.runtime.lock().await.queue_owner = Some(username.to_owned());
        Ok(())
    }

    async fn emit_state(&self) {
        (self.emit)(self.state().await);
    }
}

enum FlushOutcome {
    Done,
    Continue,
    Retry,
    Stop,
}

fn flush_ready(runtime: &Runtime) -> bool {
    runtime.enabled
        && runtime
            .session
            .as_ref()
            .is_some_and(|session| queue_owner(&runtime.queue) == Some(session.username.as_str()))
        && !runtime.queue.is_empty()
        && !runtime.build_problem
        && !runtime.storage_problem
}

fn valid_session(session: &LastFmSession) -> bool {
    !session.username.trim().is_empty() && !session.key.trim().is_empty()
}

fn is_build_failure(failure: Failure) -> bool {
    matches!(failure, Failure::Api(10 | 13 | 26))
}

fn log_build_failure(failure: Failure) {
    match failure {
        Failure::Api(26) => {
            log::warn!("Last.fm API key is suspended; automatic scrobbling is paused")
        }
        Failure::Api(10 | 13) => {
            log::warn!("Last.fm app identity was rejected; automatic scrobbling is paused")
        }
        _ => {}
    }
}

fn is_retryable(failure: Failure) -> bool {
    matches!(
        failure,
        Failure::Network
            | Failure::Response
            | Failure::Http(500..=599)
            | Failure::Api(11 | 16 | 29)
    )
}

fn retry_delay(attempt: usize) -> Duration {
    RETRY_DELAYS[attempt.min(RETRY_DELAYS.len() - 1)]
}

pub fn import_retry_delay(attempt: usize) -> Duration {
    retry_delay(attempt)
}

impl super::publication::HistoryOwner for Service {
    async fn commit(
        &self,
        user: &str,
        write: impl std::future::Future<Output = Result<(), UserMessage>> + Send,
    ) -> Result<bool, UserMessage> {
        Ok(self.with_import_owner(user, || write).await?.is_some())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::thread;

    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::playback::SnapshotTrack;

    fn serve(response: Vec<u8>) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request);
            let _ = stream.write_all(&response);
        });
        (format!("http://{address}/"), handle)
    }

    fn track(artist: &str, album: &str) -> SnapshotTrack {
        SnapshotTrack {
            id: 1,
            uri: "file:///tmp/song.mp3".into(),
            name: "Song".into(),
            art: artist.into(),
            alb: album.into(),
            duration_secs: 180,
        }
    }

    #[test]
    fn only_the_desktop_folder_uses_the_original_credential_name() {
        let root = tempfile::tempdir().unwrap();
        let folder = |name: &str| {
            let path = root.path().join(name);
            std::fs::create_dir(&path).unwrap();
            path
        };
        let (desktop, backup) = (folder("app"), folder("backup"));
        let copy = folder("backup/app");
        let account = |path: &Path| store::session_account(path, Some(&desktop));
        assert_eq!(account(&desktop), SESSION_ACCOUNT);
        assert_eq!(account(&backup.join("../app")), SESSION_ACCOUNT);
        // The same name somewhere else is another folder.
        assert_ne!(account(&copy), SESSION_ACCOUNT);
        assert_ne!(account(&copy), account(&backup));
        assert_ne!(store::session_account(&desktop, None), SESSION_ACCOUNT);
    }

    fn queued_scrobble(timestamp: u64) -> Scrobble {
        Scrobble {
            artist: "Artist".into(),
            track: "Song".into(),
            album: None,
            duration_secs: 180,
            timestamp,
            owner: "user".into(),
        }
    }

    struct BlockingSessionStore {
        inner: FileSessionStore,
        save_blocker: Option<Arc<SaveBlocker>>,
        clear_blocker: Option<Arc<SaveBlocker>>,
    }

    impl SessionStore for BlockingSessionStore {
        fn load(&self) -> Result<Option<LastFmSession>, UserMessage> {
            self.inner.load()
        }

        fn save(&self, session: &LastFmSession) -> Result<(), UserMessage> {
            self.inner.save(session)?;
            if let Some(blocker) = &self.save_blocker {
                blocker.pause();
            }
            Ok(())
        }

        fn clear(&self) -> Result<(), UserMessage> {
            self.inner.clear()?;
            if let Some(blocker) = &self.clear_blocker {
                blocker.pause();
            }
            Ok(())
        }
    }

    fn save_blocker() -> (
        Arc<SaveBlocker>,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (entered, entered_rx) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel();
        (
            Arc::new(SaveBlocker {
                entered,
                release: std::sync::Mutex::new(release_rx),
            }),
            entered_rx,
            release,
        )
    }

    async fn wait_for_blocker(entered: std::sync::mpsc::Receiver<()>) {
        crate::tasks::spawn_blocking(move || {
            entered
                .recv_timeout(Duration::from_secs(1))
                .expect("persistence reached its durable-write blocker");
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn connector_projects_initializing_and_rejects_mutation_until_hydrated() {
        let directory = tempfile::tempdir().unwrap();
        let service = Service::new_unhydrated(
            directory.path(),
            true,
            true,
            credentials_from(Some("test-api-key"), Some("test-shared-secret")),
            "test",
            Arc::new(|_| {}),
        );
        let started = Arc::new(tokio::sync::Notify::new());
        let (release, released) = std::sync::mpsc::channel();
        let hydration = {
            let service = Arc::clone(&service);
            let started = Arc::clone(&started);
            tokio::spawn(async move {
                crate::tasks::spawn_blocking(move || {
                    started.notify_one();
                    released.recv().unwrap();
                })
                .await
                .unwrap();
                service.hydrate().await
            })
        };
        started.notified().await;
        assert!(!service.is_hydrated());
        let state = service.state().await;
        assert!(!state.available);
        assert_eq!(
            state
                .problem
                .as_ref()
                .map(|problem| problem.message.as_str()),
            Some("Retune is still loading Last.fm state.")
        );
        assert_eq!(
            service.disconnect().await.unwrap_err().reason,
            MessageCode::LastfmLoading
        );

        release.send(()).unwrap();
        hydration.await.unwrap().unwrap();
        assert!(service.is_hydrated());
        assert!(service.state().await.available);
    }

    struct FailingClearSessionStore;

    impl SessionStore for FailingClearSessionStore {
        fn load(&self) -> Result<Option<LastFmSession>, UserMessage> {
            Ok(None)
        }

        fn save(&self, _session: &LastFmSession) -> Result<(), UserMessage> {
            Ok(())
        }

        fn clear(&self) -> Result<(), UserMessage> {
            Err("session clear failed".into())
        }
    }

    struct FailingClearAndRollbackSessionStore {
        ledger_path: PathBuf,
    }

    impl SessionStore for FailingClearAndRollbackSessionStore {
        fn load(&self) -> Result<Option<LastFmSession>, UserMessage> {
            Ok(None)
        }

        fn save(&self, _session: &LastFmSession) -> Result<(), UserMessage> {
            Ok(())
        }

        fn clear(&self) -> Result<(), UserMessage> {
            fs::remove_file(&self.ledger_path).unwrap();
            fs::create_dir(&self.ledger_path).unwrap();
            Err("session clear failed".into())
        }
    }

    struct FailingSaveSessionStore {
        session: LastFmSession,
    }

    impl SessionStore for FailingSaveSessionStore {
        fn load(&self) -> Result<Option<LastFmSession>, UserMessage> {
            Ok(Some(self.session.clone()))
        }

        fn save(&self, _session: &LastFmSession) -> Result<(), UserMessage> {
            Err("session save failed".into())
        }

        fn clear(&self) -> Result<(), UserMessage> {
            Ok(())
        }
    }

    #[test]
    fn credentials_require_a_nonempty_pair() {
        assert!(credentials_from(None, Some("secret")).is_none());
        assert!(credentials_from(Some(""), Some("secret")).is_none());
        assert!(credentials_from(Some("key"), Some(" ")).is_none());
        assert!(credentials_from(Some(" key "), Some(" secret ")).is_some());
    }

    #[tokio::test]
    async fn response_body_limit_accepts_exact_json_and_rejects_plus_one() {
        const LIMIT: usize = 64;
        let mut exact = br#"{"ok":true}"#.to_vec();
        exact.resize(LIMIT, b' ');
        let headers = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            exact.len()
        )
        .into_bytes();
        let (url, server) = serve([headers, exact].concat());
        let response = reqwest::get(url).await.unwrap();
        let body = collect_response_body_with_limit(response, LIMIT)
            .await
            .unwrap();
        serde_json::from_slice::<Value>(&body).unwrap();
        server.join().unwrap();

        let headers = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            LIMIT + 1
        )
        .into_bytes();
        let (url, server) = serve([headers, vec![b' '; LIMIT + 1]].concat());
        let response = reqwest::get(url).await.unwrap();
        assert_eq!(
            collect_response_body_with_limit(response, LIMIT).await,
            Err(Failure::Response)
        );
        server.join().unwrap();

        let chunk = vec![b' '; LIMIT + 1];
        let mut response = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:X}\r\n",
            chunk.len()
        )
        .into_bytes();
        response.extend_from_slice(&chunk);
        response.extend_from_slice(b"\r\n0\r\n\r\n");
        let (url, server) = serve(response);
        let response = reqwest::get(url).await.unwrap();
        assert_eq!(
            collect_response_body_with_limit(response, LIMIT).await,
            Err(Failure::Response)
        );
        server.join().unwrap();

        assert_eq!(RESPONSE_BODY_LIMIT, 8 * 1024 * 1024);
    }

    #[tokio::test]
    async fn fake_executor_observes_signed_form_and_shared_response_failures() {
        let directory = tempfile::tempdir().unwrap();
        let (service, executor) = Service::new_with_fake_executor(directory.path(), true, true);
        executor.queue_json(serde_json::json!({"lfm": {"status": "ok"}}));

        service
            .post(
                "track.updateNowPlaying",
                vec![("artist".into(), "Artist".into())],
                Some("session-key"),
            )
            .await
            .unwrap();

        let requests = executor.requests();
        let params = &requests[0];
        let value = |key: &str| {
            params
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.as_str())
        };
        assert_eq!(value("api_key"), Some("test-api-key"));
        assert_eq!(value("method"), Some("track.updateNowPlaying"));
        assert_eq!(value("sk"), Some("session-key"));
        assert_eq!(value("format"), Some("json"));
        let expected_signature = signature(params, "test-shared-secret");
        assert_eq!(value("api_sig"), Some(expected_signature.as_str()));

        executor.queue_network_failure();
        assert_eq!(
            service.post("test", Vec::new(), None).await,
            Err(Failure::Network)
        );
        executor.queue_response(503, b"unavailable".as_slice());
        assert_eq!(
            service.post("test", Vec::new(), None).await,
            Err(Failure::Http(503))
        );
        executor.queue_response(200, b"not json".as_slice());
        assert_eq!(
            service.post("test", Vec::new(), None).await,
            Err(Failure::Response)
        );
        executor.queue_json(serde_json::json!({"error": {"code": 9}}));
        assert_eq!(
            service.post("test", Vec::new(), None).await,
            Err(Failure::Api(9))
        );
    }

    #[tokio::test]
    async fn injected_event_callback_receives_current_state() {
        let directory = tempfile::tempdir().unwrap();
        let executor = Arc::new(FakeRequestExecutor::default());
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = Arc::clone(&events);
        let service = Service::hydrate_for_test(Service::new_unhydrated_with_effects(
            directory.path(),
            true,
            true,
            credentials_from(Some("test-api-key"), Some("test-shared-secret")),
            executor,
            Arc::new(move |state| {
                captured
                    .lock()
                    .expect("Last.fm captured event mutex poisoned")
                    .push(state);
            }),
        ));

        service.emit_state().await;

        assert_eq!(events.lock().unwrap().len(), 1);
        assert!(events.lock().unwrap()[0].available);
    }

    #[tokio::test]
    async fn import_owner_guard_rejects_a_different_connected_account() {
        let directory = tempfile::tempdir().unwrap();
        let service = Service::new_for_test(directory.path(), true, true);
        service.runtime.lock().await.session = Some(LastFmSession {
            username: "user".into(),
            key: "session".into(),
        });

        assert_eq!(
            service
                .with_import_owner("user", || async { Ok::<_, UserMessage>(7) })
                .await
                .unwrap(),
            Some(7)
        );
        assert_eq!(
            service
                .with_import_owner("other", || async { Ok::<_, UserMessage>(7) })
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn disconnect_wakes_import_backoff_without_an_old_generation_request() {
        let directory = tempfile::tempdir().unwrap();
        let (service, executor) = Service::new_with_fake_executor(directory.path(), true, true);
        service.runtime.lock().await.session = Some(LastFmSession {
            username: "user".into(),
            key: "session".into(),
        });
        executor.queue_network_failure();
        executor.queue_json(serde_json::json!({"recenttracks": {"track": []}}));
        let task = {
            let service = Arc::clone(&service);
            tokio::spawn(async move { service.import_recent_tracks_page("user", 1, 0, 1).await })
        };
        while executor.requests().is_empty() {
            tokio::task::yield_now().await;
        }

        service.disconnect().await.unwrap();
        let error = tokio::time::timeout(Duration::from_millis(100), task)
            .await
            .expect("disconnect must wake the long retry")
            .unwrap()
            .unwrap_err();

        assert!(!error.account_mismatch);
        assert_eq!(executor.requests().len(), 1);
    }

    #[tokio::test]
    async fn cleared_session_wakes_import_backoff_even_if_pending_cleanup_fails() {
        let directory = tempfile::tempdir().unwrap();
        let (service, executor) = Service::new_with_fake_executor(directory.path(), true, true);
        fs::create_dir(&service.pending_store.path).unwrap();
        {
            let mut runtime = service.runtime.lock().await;
            runtime.session = Some(LastFmSession {
                username: "user".into(),
                key: "session".into(),
            });
            runtime.pending = Some("pending".into());
        }
        executor.queue_network_failure();
        let task = {
            let service = Arc::clone(&service);
            tokio::spawn(async move { service.import_recent_tracks_page("user", 1, 0, 1).await })
        };
        while executor.requests().is_empty() {
            tokio::task::yield_now().await;
        }

        assert!(service.disconnect().await.is_err());
        let error = tokio::time::timeout(Duration::from_millis(100), task)
            .await
            .expect("clearing the session must wake the long retry")
            .unwrap()
            .unwrap_err();

        assert!(!error.account_mismatch);
        assert_eq!(executor.requests().len(), 1);
    }

    #[tokio::test]
    async fn shutdown_wakes_import_backoff() {
        let directory = tempfile::tempdir().unwrap();
        let (service, executor) = Service::new_with_fake_executor(directory.path(), true, true);
        service.runtime.lock().await.session = Some(LastFmSession {
            username: "user".into(),
            key: "session".into(),
        });
        executor.queue_network_failure();
        let task = {
            let service = Arc::clone(&service);
            tokio::spawn(async move { service.import_recent_tracks_page("user", 1, 0, 1).await })
        };
        while executor.requests().is_empty() {
            tokio::task::yield_now().await;
        }

        service.shutdown().await;
        let error = tokio::time::timeout(Duration::from_millis(100), task)
            .await
            .expect("shutdown must wake the long retry")
            .unwrap()
            .unwrap_err();

        assert!(!error.account_mismatch);
        assert_eq!(executor.requests().len(), 1);
    }

    #[tokio::test]
    async fn import_owner_operation_does_not_hold_the_runtime_guard() {
        let directory = tempfile::tempdir().unwrap();
        let service = Service::new_for_test(directory.path(), true, true);
        service.runtime.lock().await.session = Some(LastFmSession {
            username: "user".into(),
            key: "session".into(),
        });
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let task = {
            let service = Arc::clone(&service);
            let started = Arc::clone(&started);
            let release = Arc::clone(&release);
            tokio::spawn(async move {
                service
                    .with_import_owner("user", || async move {
                        started.notify_one();
                        release.notified().await;
                        Ok::<_, UserMessage>(())
                    })
                    .await
            })
        };
        started.notified().await;

        tokio::time::timeout(Duration::from_millis(100), service.state())
            .await
            .expect("import persistence must not block Last.fm state reads");
        release.notify_one();
        assert_eq!(task.await.unwrap().unwrap(), Some(()));
    }

    #[tokio::test]
    async fn finish_reports_account_changes_without_application_state() {
        let directory = tempfile::tempdir().unwrap();
        let (service, executor) = Service::new_with_fake_executor(directory.path(), true, true);
        for expected_change in [true, false] {
            service.runtime.lock().await.pending = Some("token".into());
            executor.queue_json(serde_json::json!({
                "session": {"name": "user", "key": "session"}
            }));

            assert_eq!(service.finish().await.unwrap(), expected_change);
        }
        assert_eq!(service.state().await.username.as_deref(), Some("user"));
    }

    #[tokio::test]
    async fn cancelled_finish_publishes_the_durable_session() {
        let directory = tempfile::tempdir().unwrap();
        let (mut service, executor) = Service::new_with_fake_executor(directory.path(), true, true);
        let (blocker, entered, release) = save_blocker();
        Arc::get_mut(&mut service).unwrap().session_store = Arc::new(BlockingSessionStore {
            inner: FileSessionStore::new(directory.path()),
            save_blocker: Some(blocker),
            clear_blocker: None,
        });
        service.runtime.lock().await.pending = Some("token".into());
        executor.queue_json(serde_json::json!({
            "session": {"name": "user", "key": "session"}
        }));
        let finish = {
            let service = Arc::clone(&service);
            tokio::spawn(async move { service.finish().await })
        };

        wait_for_blocker(entered).await;
        finish.abort();
        release.send(()).unwrap();
        assert!(finish.await.unwrap_err().is_cancelled());
        tokio::time::timeout(Duration::from_secs(1), async {
            while service.state().await.username.as_deref() != Some("user") {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            FileSessionStore::new(directory.path())
                .load()
                .unwrap()
                .map(|session| session.username),
            Some("user".into())
        );
    }

    #[tokio::test]
    async fn cancelled_disconnect_finishes_ledger_credentials_and_runtime_publication() {
        let directory = tempfile::tempdir().unwrap();
        let mut service = Service::new_for_test(directory.path(), true, true);
        let session = LastFmSession {
            username: "user".into(),
            key: "session".into(),
        };
        FileSessionStore::new(directory.path())
            .save(&session)
            .unwrap();
        let (blocker, entered, release) = save_blocker();
        Arc::get_mut(&mut service).unwrap().queue_store.blocker = Some(blocker);
        {
            let mut runtime = service.runtime.lock().await;
            runtime.session = Some(session);
            runtime.pending = Some("pending".into());
            runtime.queue = VecDeque::from([queued_scrobble(1)]);
            runtime.queue_owner = Some("user".into());
        }
        service.pending_store.save("pending").unwrap();
        let disconnect = {
            let service = Arc::clone(&service);
            tokio::spawn(async move { service.disconnect().await })
        };

        wait_for_blocker(entered).await;
        disconnect.abort();
        release.send(()).unwrap();
        assert!(disconnect.await.unwrap_err().is_cancelled());
        tokio::time::timeout(Duration::from_secs(1), async {
            while service.state().await.connected {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(FileSessionStore::new(directory.path())
            .load()
            .unwrap()
            .is_none());
        let ledger = service.queue_store.load_ledger_with_migration().unwrap().0;
        assert!(ledger.pending.is_empty());
        assert!(ledger.accepted.is_empty());
        assert!(service.pending_store.load().unwrap().is_none());
    }

    #[tokio::test]
    async fn cancelled_invalidation_publishes_the_durable_clear() {
        let directory = tempfile::tempdir().unwrap();
        let mut service = Service::new_for_test(directory.path(), true, true);
        let session = LastFmSession {
            username: "user".into(),
            key: "session".into(),
        };
        FileSessionStore::new(directory.path())
            .save(&session)
            .unwrap();
        let (blocker, entered, release) = save_blocker();
        Arc::get_mut(&mut service).unwrap().session_store = Arc::new(BlockingSessionStore {
            inner: FileSessionStore::new(directory.path()),
            save_blocker: None,
            clear_blocker: Some(blocker),
        });
        service.runtime.lock().await.session = Some(session.clone());
        let invalidate = {
            let service = Arc::clone(&service);
            tokio::spawn(async move { service.invalidate_session(&session).await })
        };

        wait_for_blocker(entered).await;
        invalidate.abort();
        release.send(()).unwrap();
        assert!(invalidate.await.unwrap_err().is_cancelled());
        tokio::time::timeout(Duration::from_secs(1), async {
            while service.runtime.lock().await.session.is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(service.runtime.lock().await.reconnect_required);
        assert!(FileSessionStore::new(directory.path())
            .load()
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn connect_returns_authorization_and_persists_pending_without_tauri() {
        let directory = tempfile::tempdir().unwrap();
        let (service, executor) = Service::new_with_fake_executor(directory.path(), true, true);
        executor.queue_json(serde_json::json!({"token": "pending-token"}));

        let (url, state) = service.connect().await.unwrap();

        assert_eq!(
            url.as_str(),
            "https://www.last.fm/api/auth?api_key=test-api-key&token=pending-token"
        );
        assert!(state.pending);
        assert!(
            Service::new_for_test(directory.path(), true, true)
                .state()
                .await
                .pending
        );
    }

    #[tokio::test]
    async fn an_expired_sign_in_makes_way_for_a_new_one() {
        let directory = tempfile::tempdir().unwrap();
        let (service, executor) = Service::new_with_fake_executor(directory.path(), true, true);
        executor.queue_json(serde_json::json!({"token": "pending-token"}));
        service.connect().await.unwrap();

        // Not allowed yet: the same sign-in can still finish.
        executor.queue_json(serde_json::json!({"error": 14}));
        assert_eq!(
            service.finish().await.unwrap_err().reason,
            MessageCode::LastfmSignInNotAllowed
        );
        assert!(service.state().await.pending);

        for code in [15, 4] {
            executor.queue_json(serde_json::json!({"error": code}));
            assert_eq!(
                service.finish().await.unwrap_err().reason,
                MessageCode::LastfmSignInExpired
            );
            assert!(!service.state().await.pending);
            assert!(service.load_pending().await.unwrap().is_none());

            executor.queue_json(serde_json::json!({"token": "next-token"}));
            service.connect().await.unwrap();
            assert!(service.state().await.pending);
        }
    }

    /// Holds the answer to a finished sign-in until the test releases it.
    struct HeldSession {
        inner: Arc<FakeRequestExecutor>,
        asked: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }

    impl RequestExecutor for HeldSession {
        fn post(
            &self,
            params: Vec<(String, String)>,
        ) -> std::pin::Pin<
            Box<dyn Future<Output = Result<api::RequestResponse, Failure>> + Send + '_>,
        > {
            Box::pin(async move {
                if params.iter().any(|(_, value)| value == "auth.getSession") {
                    self.asked.notify_one();
                    self.release.notified().await;
                }
                self.inner.post(params).await
            })
        }
    }

    #[tokio::test]
    async fn a_late_answer_does_not_undo_a_disconnect_or_a_newer_sign_in() {
        for replaced in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let (mut service, executor) =
                Service::new_with_fake_executor(directory.path(), true, true);
            let held = Arc::new(HeldSession {
                inner: Arc::clone(&executor),
                asked: tokio::sync::Notify::new(),
                release: tokio::sync::Notify::new(),
            });
            Arc::get_mut(&mut service).unwrap().request_executor = held.clone();
            executor.queue_json(serde_json::json!({"token": "old-token"}));
            service.connect().await.unwrap();
            let finish = {
                let service = Arc::clone(&service);
                tokio::spawn(async move { service.finish().await })
            };
            held.asked.notified().await;

            if replaced {
                executor.queue_json(serde_json::json!({"token": "new-token"}));
                service.connect().await.unwrap();
            } else {
                service.disconnect().await.unwrap();
            }
            executor.queue_json(serde_json::json!({
                "session": {"name": "old-user", "key": "old-session"}
            }));
            held.release.notify_one();

            assert_eq!(
                finish.await.unwrap().unwrap_err().reason,
                MessageCode::LastfmSignInReplaced
            );
            let state = service.state().await;
            assert_eq!((state.connected, state.pending), (false, replaced));
            assert!(service.session_store.load().unwrap().is_none());
            assert_eq!(
                service.pending_store.load().unwrap().as_deref(),
                replaced.then_some("new-token")
            );
        }
    }

    #[tokio::test]
    async fn cancelling_an_expired_sign_in_keeps_the_next_one() {
        let directory = tempfile::tempdir().unwrap();
        let (mut service, executor) = Service::new_with_fake_executor(directory.path(), true, true);
        let (blocker, entered, release) = save_blocker();
        Arc::get_mut(&mut service)
            .unwrap()
            .pending_store
            .clear_blocker = Some(blocker);
        executor.queue_json(serde_json::json!({"token": "old-token"}));
        service.connect().await.unwrap();
        executor.queue_json(serde_json::json!({"error": 15}));
        let finish = {
            let service = Arc::clone(&service);
            tokio::spawn(async move { service.finish().await })
        };
        wait_for_blocker(entered).await;
        finish.abort();
        assert!(finish.await.unwrap_err().is_cancelled());

        executor.queue_json(serde_json::json!({"token": "new-token"}));
        let mut connect = {
            let service = Arc::clone(&service);
            tokio::spawn(async move { service.connect().await.map(|_| ()) })
        };
        let early = tokio::time::timeout(Duration::from_millis(200), &mut connect).await;
        release.send(()).unwrap();
        assert!(early.is_err(), "the old token must be deleted first");
        connect.await.unwrap().unwrap();
        assert!(service.state().await.pending);
        assert_eq!(
            service.pending_store.load().unwrap().as_deref(),
            Some("new-token")
        );
    }

    #[test]
    fn dev_session_store_round_trips_with_owner_only_permissions() {
        let directory = tempfile::tempdir().unwrap();
        let store = FileSessionStore::new(directory.path());
        let session = LastFmSession {
            username: "user".into(),
            key: "session".into(),
        };
        store.save(&session).unwrap();
        let loaded = store.load().unwrap();
        assert!(loaded
            .as_ref()
            .is_some_and(|value| value.username == session.username && value.key == session.key));
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(directory.path().join("dev-lastfm-session.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        store.clear().unwrap();
        assert!(store.load().unwrap().is_none());
    }

    #[test]
    fn signature_sorts_parameters_and_excludes_format() {
        let params = vec![
            ("token".into(), "YOUR_REQUESTED_TOKEN".into()),
            ("format".into(), "json".into()),
            ("method".into(), "auth.getSession".into()),
            ("api_key".into(), "YOUR_API_KEY".into()),
        ];
        assert_eq!(
            signature(&params, "YOUR_SECRET"),
            "94539006de89b3c6b3c030bb1e52b9c4"
        );
    }

    #[test]
    fn signature_uses_ascii_order_for_array_parameters() {
        let params = vec![
            ("artist[1]".into(), "one".into()),
            ("artist[10]".into(), "ten".into()),
        ];
        assert_eq!(
            signature(&params, "SECRET"),
            "5529e8d265523c2b48a5183272fcac8b"
        );
    }

    #[test]
    fn recent_tracks_import_params_keep_the_fixed_cutoff_and_page_limit() {
        assert_eq!(
            import_recent_tracks_params("last.fm-user", 7, 0, 1786804381),
            vec![
                ("user".into(), "last.fm-user".into()),
                ("page".into(), "7".into()),
                ("limit".into(), "200".into()),
                ("from".into(), "0".into()),
                ("to".into(), "1786804381".into()),
            ]
        );
    }

    #[test]
    fn metadata_filters_unknown_artist_and_album() {
        assert!(Scrobble::from_track(&track("Unknown Artist", "Album"), 1).is_none());
        let scrobble = Scrobble::from_track(&track("Artist", "Unknown Album"), 1).unwrap();
        assert_eq!(scrobble.album, None);
        assert_eq!(scrobble.artist, "Artist");
        assert_eq!(scrobble.track, "Song");
        assert_eq!(scrobble.duration_secs, 180);
        assert_eq!(
            scrobble
                .scrobble_params(0)
                .into_iter()
                .map(|(key, _)| key)
                .collect::<Vec<_>>(),
            vec![
                "artist[0]".to_string(),
                "track[0]".to_string(),
                "timestamp[0]".to_string(),
                "duration[0]".to_string(),
            ]
        );
        assert!(Scrobble::from_track(&track(" ", "Album"), 1).is_none());
    }

    #[test]
    fn threshold_matches_last_fm_boundaries() {
        assert_eq!(scrobble_threshold_ms(30), None);
        assert_eq!(scrobble_threshold_ms(31), Some(15_500));
        assert_eq!(scrobble_threshold_ms(60), Some(30_000));
        assert_eq!(scrobble_threshold_ms(180), Some(90_000));
        assert_eq!(scrobble_threshold_ms(480), Some(240_000));
        assert_eq!(scrobble_threshold_ms(1200), Some(240_000));
    }

    #[test]
    fn listening_provider_eligibility_keeps_the_30_001ms_boundary() {
        let track = SnapshotTrack {
            duration_secs: 31,
            ..track("Artist", "Album")
        };
        let mut state = ListeningState::default();
        assert!(matches!(
            state
                .apply(
                    crate::playback::ListeningFact::Started {
                        generation: 1,
                        track: track.clone(),
                    },
                    1234,
                )
                .as_slice(),
            [ListeningAction::NowPlaying(scrobble)] if scrobble.timestamp == 0
        ));
        assert!(state
            .apply(
                crate::playback::ListeningFact::Forward {
                    generation: 1,
                    track: track.clone(),
                    played_ms: 15_000,
                },
                0,
            )
            .is_empty());
        assert!(matches!(
            state
                .apply(
                    crate::playback::ListeningFact::Forward {
                        generation: 1,
                        track,
                        played_ms: 16_000,
                    },
                    0,
                )
                .as_slice(),
            [ListeningAction::Enqueue(scrobble)] if scrobble.timestamp == 1234
        ));
    }

    #[test]
    fn a_play_that_two_programs_share_is_scrobbled_once() {
        let track = SnapshotTrack {
            duration_secs: 200,
            ..track("Artist", "Album")
        };
        let scrobbles = |played_ms, skipped| {
            let mut state = ListeningState::default();
            state.apply(
                crate::playback::ListeningFact::Resumed {
                    generation: 1,
                    track: track.clone(),
                    played_ms,
                    skipped,
                },
                1_000,
            );
            let forward = crate::playback::ListeningFact::Forward {
                generation: 1,
                track: track.clone(),
                played_ms: 100_000,
            };
            let mut found = Vec::new();
            for action in state.apply(forward, 2_000) {
                if let ListeningAction::Enqueue(scrobble) = action {
                    found.push(scrobble.timestamp);
                }
            }
            found
        };
        assert_eq!(scrobbles(60_000, false), [940], "it began in the first");
        assert!(scrobbles(100_000, false).is_empty(), "the first did it");
        assert!(scrobbles(60_000, true).is_empty(), "part was skipped");
    }

    #[test]
    fn listening_provider_rejects_stale_and_discontinuous_progress() {
        let track = track("Artist", "Album");
        let mut state = ListeningState::default();
        state.apply(
            crate::playback::ListeningFact::Started {
                generation: 1,
                track: track.clone(),
            },
            1234,
        );
        assert!(state
            .apply(
                crate::playback::ListeningFact::Forward {
                    generation: 2,
                    track: track.clone(),
                    played_ms: 100_000,
                },
                0,
            )
            .is_empty());
        state.apply(
            crate::playback::ListeningFact::Discontinuity {
                generation: 1,
                track: track.clone(),
            },
            0,
        );
        assert!(state
            .apply(
                crate::playback::ListeningFact::Forward {
                    generation: 1,
                    track: track.clone(),
                    played_ms: 100_000,
                },
                0,
            )
            .is_empty());
        assert!(state
            .apply(
                crate::playback::ListeningFact::Completed {
                    generation: 1,
                    track,
                },
                0,
            )
            .is_empty());
    }

    #[test]
    fn listening_provider_scrobbles_completion_fallback_once_per_repeat_generation() {
        let track = track("Artist", "Album");
        let mut state = ListeningState::default();
        assert_eq!(
            state
                .apply(
                    crate::playback::ListeningFact::Started {
                        generation: 1,
                        track: track.clone(),
                    },
                    1234,
                )
                .len(),
            1
        );
        assert_eq!(
            state
                .apply(
                    crate::playback::ListeningFact::Completed {
                        generation: 1,
                        track: track.clone(),
                    },
                    0,
                )
                .len(),
            1
        );
        assert!(state
            .apply(
                crate::playback::ListeningFact::Completed {
                    generation: 1,
                    track: track.clone(),
                },
                0,
            )
            .is_empty());
        assert_eq!(
            state
                .apply(
                    crate::playback::ListeningFact::Started {
                        generation: 2,
                        track: track.clone(),
                    },
                    5678,
                )
                .len(),
            1
        );
        assert_eq!(
            state
                .apply(
                    crate::playback::ListeningFact::Completed {
                        generation: 2,
                        track,
                    },
                    0,
                )
                .len(),
            1
        );
    }

    #[test]
    fn batch_is_capped_and_response_codes_are_ordered() {
        let mut items = (0..51)
            .map(|index| Scrobble {
                artist: "Artist".into(),
                track: format!("Track {index}"),
                album: None,
                duration_secs: 60,
                timestamp: index,
                owner: "user".into(),
            })
            .collect::<VecDeque<_>>();
        let first_batch = next_batch(&items);
        assert_eq!(first_batch.len(), 50);
        assert_eq!(first_batch.first().map(|item| item.timestamp), Some(0));
        assert_eq!(first_batch.last().map(|item| item.timestamp), Some(49));
        let removed = apply_scrobble_results(&mut items, &first_batch, &vec![0; first_batch.len()]);
        assert_eq!(removed.len(), 50);
        let second_batch = next_batch(&items);
        assert_eq!(second_batch.len(), 1);
        assert_eq!(second_batch[0].timestamp, 50);
        let response = serde_json::json!({
            "lfm": {"status": "ok", "scrobbles": {"scrobble": [
                {"ignoredMessage": {"code": "0"}},
                {"ignoredMessage": {"@code": "3"}}
            ]}}
        });
        assert_eq!(scrobble_codes(&response, 2), Some(vec![0, 3]));
    }

    #[test]
    fn legacy_scrobble_array_migrates_to_v2_ledger() {
        let directory = tempfile::tempdir().unwrap();
        let store = QueueStore::new(directory.path());
        let queued = VecDeque::from([queued_scrobble(12)]);
        fs::write(&store.path, serde_json::to_vec(&queued).unwrap()).unwrap();

        let (ledger, migrated) = store.load_ledger_with_migration().unwrap();

        assert!(migrated);
        assert_eq!(ledger.pending, queued);
        assert!(ledger.accepted.is_empty());
        let _service = Service::new_for_test(directory.path(), true, true);
        let persisted: Value = serde_json::from_slice(&fs::read(&store.path).unwrap()).unwrap();
        assert_eq!(persisted["version"], SCROBBLE_LEDGER_VERSION);
        assert_eq!(persisted["pending"][0]["timestamp"], 12);
    }

    #[tokio::test]
    #[ignore = "release timing of receipt matching and durable retirement"]
    async fn audit_receipt_scaling() {
        use crate::lastfm::reconciliation::{reconcile_incremental, ExternalScrobble};
        use std::time::Instant;
        for (n, extra) in [(8u64, 0), (500, 0), (500, 20_000), (5000, 0)] {
            let directory = tempfile::tempdir().unwrap();
            let service = Service::new_for_test(directory.path(), true, true);
            service.runtime.lock().await.queue_owner = Some("user".into());
            let make = |timestamp| {
                let metadata = ScrobbleMetadata {
                    artist: "Artist".into(),
                    album: "Album".into(),
                    track: format!("Track {timestamp} "),
                };
                AcceptedScrobbleReceipt {
                    corrected: metadata.clone(),
                    submitted: metadata,
                    timestamp,
                }
            };
            let ledger = (1..=n + 1).map(make).collect::<Vec<_>>();
            let events = (1..=n)
                .rev()
                .chain(n + 2..n + 2 + extra)
                .map(|timestamp| ExternalScrobble {
                    artist: "Artist".into(),
                    album: "Album".into(),
                    track: format!("Track {timestamp} "),
                    timestamp,
                    submitted: None,
                })
                .collect::<Vec<_>>();
            let mut matching = Vec::new();
            let mut pruning = Vec::new();
            let mut unchanged = Vec::new();
            for _ in 0..12 {
                *service.accepted_receipts.lock().await = Arc::new(ledger.clone());
                let start = Instant::now();
                service.prune_accepted_receipts(&[], Some(1)).await.unwrap();
                unchanged.push(start.elapsed().as_nanos());
                let start = Instant::now();
                let result = {
                    let receipts = service.accepted_receipts().await;
                    reconcile_incremental(
                        &events,
                        &receipts,
                        &Default::default(),
                        &Default::default(),
                        0,
                        u64::MAX,
                    )
                };
                matching.push(start.elapsed().as_nanos());
                assert_eq!(result.consumed_receipts.len(), n as usize);
                assert_eq!(result.unresolved.len(), extra as usize);
                let start = Instant::now();
                service
                    .prune_accepted_receipts(&result.consumed_receipts, Some(n + 1))
                    .await
                    .unwrap();
                pruning.push(start.elapsed().as_nanos());
                assert_eq!(
                    service
                        .queue_store
                        .load_ledger_with_migration()
                        .unwrap()
                        .0
                        .accepted
                        .as_slice(),
                    &ledger[n as usize..]
                );
            }
            for (kind, mut times) in [("match", matching), ("prune", pruning), ("noop", unchanged)]
            {
                times.remove(0);
                times.sort_unstable();
                eprintln!("RECEIPT n={n} extra={extra} {kind} median_ns={}", times[5]);
            }
        }
    }

    #[tokio::test]
    async fn accepted_receipts_prune_through_a_checkpoint_as_a_multiset() {
        let directory = tempfile::tempdir().unwrap();
        let service = Service::new_for_test(directory.path(), true, true);
        let receipt = |timestamp| AcceptedScrobbleReceipt {
            corrected: ScrobbleMetadata {
                artist: "Artist".into(),
                album: "Album".into(),
                track: "Song".into(),
            },
            submitted: ScrobbleMetadata {
                artist: "Artist".into(),
                album: "Album".into(),
                track: "Song".into(),
            },
            timestamp,
        };
        let retained = receipt(20);
        {
            *service.accepted_receipts.lock().await = Arc::new(vec![receipt(10), retained.clone()]);
            service.runtime.lock().await.queue_owner = Some("user".into());
        }

        service
            .prune_accepted_receipts(&[], Some(20))
            .await
            .unwrap();
        assert_eq!(
            service.accepted_receipts().await.as_slice(),
            vec![retained.clone()]
        );
        service
            .prune_accepted_receipts(&[retained], Some(21))
            .await
            .unwrap();
        assert!(service.accepted_receipts().await.is_empty());
    }

    #[tokio::test]
    async fn failed_receipt_pruning_preserves_the_last_committed_ledger() {
        let dir = tempfile::tempdir().unwrap();
        let service = Service::new_for_test(dir.path(), true, true);
        let receipt = AcceptedScrobbleReceipt {
            timestamp: 10,
            corrected: Default::default(),
            submitted: Default::default(),
        };
        *service.accepted_receipts.lock().await = Arc::new(vec![receipt]);
        service.runtime.lock().await.queue_owner = Some("user".into());
        service.persist_queue(VecDeque::new()).await.unwrap();
        let before = service.queue_store.load_ledger_with_migration().unwrap().0;
        crate::durable_file::fail_next_atomic_write(
            &service.queue_store.path,
            crate::durable_file::FailureStage::Rename,
        );
        service
            .prune_accepted_receipts(&[], Some(10))
            .await
            .unwrap();
        assert!(service
            .prune_accepted_receipts(&[], Some(11))
            .await
            .is_err());
        assert_eq!(service.accepted_receipts().await, before.accepted);
        assert_eq!(
            service.queue_store.load_ledger_with_migration().unwrap().0,
            before
        );
        assert!(service.runtime.lock().await.storage_problem);
    }

    #[test]
    fn accepted_scrobble_results_capture_corrected_and_submitted_metadata() {
        let submitted = queued_scrobble(42);
        let response = serde_json::json!({
            "scrobbles": {"scrobble": [{
                "ignoredMessage": {"code": "0"},
                "artist": {"#text": "Corrected Artist"},
                "album": {"#text": "Corrected Album"},
                "track": "Corrected Song",
                "timestamp": "43"
            }]}
        });
        let results =
            scrobble_results(&response, 1, Some(std::slice::from_ref(&submitted))).unwrap();
        let receipt = results[0].receipt.as_ref().unwrap();
        assert_eq!(receipt.corrected.artist, "Corrected Artist");
        assert_eq!(receipt.corrected.album, "Corrected Album");
        assert_eq!(receipt.corrected.track, "Corrected Song");
        assert_eq!(receipt.submitted.artist, submitted.artist);
        assert_eq!(receipt.timestamp, 43);
    }

    #[tokio::test]
    async fn flush_once_persists_only_accepted_receipts_and_keeps_unflushed_queue() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("dev-lastfm-session.json"),
            br#"{"username":"user","key":"session"}"#,
        )
        .unwrap();
        let (service, executor) = Service::new_with_fake_executor(directory.path(), true, true);
        {
            let mut runtime = service.runtime.lock().await;
            runtime.queue = (0..51).map(queued_scrobble).collect();
            runtime.queue_owner = Some("user".into());
        }
        let mut response_items = vec![
            serde_json::json!({
                "ignoredMessage": {"code": "0"},
                "artist": {"#text": "Corrected Artist"},
                "album": {"#text": "Corrected Album"},
                "track": "Corrected Song",
                "timestamp": "100"
            }),
            serde_json::json!({"ignoredMessage": {"code": "3"}}),
        ];
        response_items
            .extend((2..50).map(|_| serde_json::json!({"ignoredMessage": {"code": "3"}})));
        executor.queue_json(serde_json::json!({
            "lfm": {"status": "ok", "scrobbles": {"scrobble": response_items}}
        }));

        assert!(matches!(service.flush_once().await, FlushOutcome::Continue));

        let (ledger, migrated) = QueueStore::new(directory.path())
            .load_ledger_with_migration()
            .unwrap();
        assert!(!migrated);
        assert_eq!(ledger.pending, VecDeque::from([queued_scrobble(50)]));
        assert_eq!(ledger.accepted.len(), 1);
        assert_eq!(ledger.accepted[0].corrected.artist, "Corrected Artist");
        assert_eq!(ledger.accepted[0].corrected.album, "Corrected Album");
        assert_eq!(ledger.accepted[0].corrected.track, "Corrected Song");
        assert_eq!(ledger.accepted[0].submitted.artist, "Artist");
        assert_eq!(ledger.accepted[0].submitted.album, "");
        assert_eq!(ledger.accepted[0].submitted.track, "Song");
        assert_eq!(service.accepted_receipts().await, ledger.accepted);
    }

    #[test]
    fn ignored_old_records_are_removed_oldest_first() {
        let first = queued_scrobble(1);
        let second = queued_scrobble(2);
        let mut queue = VecDeque::from([first.clone(), second.clone()]);
        let batch = vec![first, second];
        let removed = apply_scrobble_results(&mut queue, &batch, &[3, 0]);

        assert_eq!(removed.len(), 2);
        assert_eq!(removed[0].0.timestamp, 1);
        assert_eq!(removed[0].1, 3);
        assert!(queue.is_empty());
    }

    #[test]
    fn disabling_retains_queue_and_reenable_makes_it_flushable() {
        let mut runtime = Runtime {
            enabled: true,
            session: Some(LastFmSession {
                username: "user".into(),
                key: "session".into(),
            }),
            pending: None,
            queue: VecDeque::from([queued_scrobble(1)]),
            queue_owner: Some("user".into()),
            reconnect_required: false,
            build_problem: false,
            storage_problem: false,
            flushing: false,
            queue_revision: 0,
        };
        assert!(flush_ready(&runtime));
        let queued = runtime.queue.clone();
        runtime.enabled = false;
        assert!(!flush_ready(&runtime));
        assert_eq!(runtime.queue, queued);
        runtime.enabled = true;
        assert!(flush_ready(&runtime));
    }

    #[tokio::test]
    async fn account_change_wakes_a_flush_retry_and_new_session_can_restart_immediately() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("dev-lastfm-session.json"),
            br#"{"username":"user","key":"session"}"#,
        )
        .unwrap();
        let (service, executor) = Service::new_with_fake_executor(directory.path(), true, true);
        {
            let mut runtime = service.runtime.lock().await;
            runtime.queue = VecDeque::from([queued_scrobble(1)]);
            runtime.queue_owner = Some("user".into());
        }
        executor.queue_network_failure();
        Arc::clone(&service).schedule_flush().await;
        tokio::time::timeout(Duration::from_millis(100), async {
            while executor.requests().is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("flush entered retry backoff");

        service.runtime.lock().await.session = None;
        service.signal_lifecycle_change();
        tokio::time::timeout(Duration::from_millis(100), async {
            while service.runtime.lock().await.flushing {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("account change must wake retry without waiting for its timer");

        service.runtime.lock().await.session = Some(LastFmSession {
            username: "user".into(),
            key: "next-session".into(),
        });
        executor.queue_json(serde_json::json!({
            "scrobbles": {"scrobble": [{"ignoredMessage": {"code": "0"}}]}
        }));
        Arc::clone(&service).schedule_flush().await;
        tokio::time::timeout(Duration::from_millis(100), async {
            while !service.runtime.lock().await.queue.is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the current session must restart the sole flush worker immediately");
        assert_eq!(executor.requests().len(), 2);
    }

    #[tokio::test]
    async fn flush_retry_does_not_sleep_after_a_lifecycle_generation_change() {
        let directory = tempfile::tempdir().unwrap();
        let service = Service::new_for_test(directory.path(), true, true);
        {
            let mut runtime = service.runtime.lock().await;
            runtime.session = Some(LastFmSession {
                username: "user".into(),
                key: "session".into(),
            });
            runtime.queue = VecDeque::from([queued_scrobble(1)]);
            runtime.queue_owner = Some("user".into());
        }
        let generation = service.import_generation();
        service.signal_lifecycle_change();

        assert!(
            !service
                .wait_for_flush_retry(generation, Duration::from_secs(300))
                .await
        );
    }

    #[tokio::test]
    async fn shutdown_prevents_a_flush_worker_from_being_started() {
        let directory = tempfile::tempdir().unwrap();
        let (service, executor) = Service::new_with_fake_executor(directory.path(), true, true);
        {
            let mut runtime = service.runtime.lock().await;
            runtime.session = Some(LastFmSession {
                username: "user".into(),
                key: "session".into(),
            });
            runtime.queue = VecDeque::from([queued_scrobble(1)]);
            runtime.queue_owner = Some("user".into());
        }

        service.shutdown().await;
        Arc::clone(&service).schedule_flush().await;

        assert!(executor.requests().is_empty());
        assert!(!service.runtime.lock().await.flushing);
        assert!(service.flush_task.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn shutdown_waits_for_a_successful_flush_ledger_commit() {
        let directory = tempfile::tempdir().unwrap();
        let (mut service, executor) = Service::new_with_fake_executor(directory.path(), true, true);
        let (blocker, entered, release) = save_blocker();
        Arc::get_mut(&mut service).unwrap().queue_store.blocker = Some(blocker);
        {
            let mut runtime = service.runtime.lock().await;
            runtime.session = Some(LastFmSession {
                username: "user".into(),
                key: "session".into(),
            });
            runtime.queue = VecDeque::from([queued_scrobble(1)]);
            runtime.queue_owner = Some("user".into());
        }
        executor.queue_json(serde_json::json!({
            "scrobbles": {"scrobble": [{"ignoredMessage": {"code": "0"}}]}
        }));
        Arc::clone(&service).schedule_flush().await;
        wait_for_blocker(entered).await;
        let shutdown = {
            let service = Arc::clone(&service);
            tokio::spawn(async move { service.shutdown().await })
        };
        tokio::task::yield_now().await;
        assert!(!shutdown.is_finished());

        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(1), shutdown)
            .await
            .unwrap()
            .unwrap();
        let ledger = service.queue_store.load_ledger_with_migration().unwrap().0;
        assert!(ledger.pending.is_empty());
        assert_eq!(ledger.accepted.len(), 1);
        assert!(service.runtime.lock().await.queue.is_empty());
        assert_eq!(service.accepted_receipts().await.len(), 1);
    }

    #[test]
    fn queue_persistence_does_not_hold_runtime_lock() {
        crate::tasks::block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let mut service = Service::new_for_test(directory.path(), true, true);
            let (entered, entered_rx) = std::sync::mpsc::channel();
            let (release, release_rx) = std::sync::mpsc::channel();
            Arc::get_mut(&mut service).unwrap().queue_store.blocker = Some(Arc::new(SaveBlocker {
                entered,
                release: std::sync::Mutex::new(release_rx),
            }));
            {
                let mut runtime = service.runtime.lock().await;
                runtime.queue_owner = Some("user".into());
                runtime.reconnect_required = true;
            }

            let task_service = Arc::clone(&service);
            let enqueue = crate::tasks::spawn(async move {
                task_service.enqueue(queued_scrobble(2)).await;
            });
            crate::tasks::spawn_blocking(move || {
                entered_rx
                    .recv_timeout(Duration::from_secs(1))
                    .expect("queue persistence started");
            })
            .await
            .unwrap();

            let runtime = service.runtime.lock().await;
            assert_eq!(runtime.queue.len(), 1);
            drop(runtime);

            release.send(()).unwrap();
            enqueue.await.unwrap();
        });
    }

    #[test]
    fn invalid_session_requires_reconnect_without_dropping_queue() {
        crate::tasks::block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let service = Service::new_for_test(directory.path(), true, true);
            let session = LastFmSession {
                username: "user".into(),
                key: "session".into(),
            };
            let queued = VecDeque::from([queued_scrobble(1)]);
            {
                let mut runtime = service.runtime.lock().await;
                runtime.session = Some(session.clone());
                runtime.queue = queued.clone();
                runtime.queue_owner = Some("user".into());
            }

            assert!(service.invalidate_session(&session).await);

            let runtime = service.runtime.lock().await;
            assert!(runtime.session.is_none());
            assert!(runtime.reconnect_required);
            assert_eq!(runtime.queue, queued);
        });
    }

    #[test]
    fn ownerless_restore_suppresses_existing_session_until_explicit_login() {
        crate::tasks::block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path();
            let service = Service::new_for_test(root, true, true);
            service
                .session_store
                .save(&LastFmSession {
                    username: "old".into(),
                    key: "key".into(),
                })
                .unwrap();
            drop(service);
            assert!(Service::new_for_test(root, true, true)
                .runtime
                .lock()
                .await
                .session
                .is_some());
            std::fs::write(root.join("restored-lastfm.json"), b"null").unwrap();
            let restored = Service::new_for_test(root, true, true);
            assert!(restored.runtime.lock().await.session.is_none());
            restored
                .commit_session(LastFmSession {
                    username: "new".into(),
                    key: "new-key".into(),
                })
                .await
                .unwrap();
            assert_eq!(
                restored
                    .runtime
                    .lock()
                    .await
                    .session
                    .as_ref()
                    .unwrap()
                    .username,
                "new"
            );
        });
    }

    #[tokio::test]
    async fn restored_account_rejects_consumed_login_without_losing_queue() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let marker = root.join("restored-lastfm.json");
        std::fs::write(&marker, r#""user""#).unwrap();
        let queued = VecDeque::from([queued_scrobble(1)]);
        QueueStore::new(root).save(&queued).unwrap();
        let (service, executor) = Service::new_with_fake_executor(root, true, true);
        executor.queue_json(serde_json::json!({"token":"pending-token"}));
        service.connect().await.unwrap();
        executor.queue_json(serde_json::json!({"session":{"name":"other","key":"session"}}));
        assert!(service.finish().await.is_err());
        assert!(!service.state().await.pending);
        drop(service);
        let restarted = Service::new_for_test(root, true, true);
        assert!(!restarted.state().await.pending);
        assert!(restarted.state().await.username.is_none());
        assert_eq!(std::fs::read_to_string(marker).unwrap(), r#""user""#);
        assert_eq!(restarted.queue_store.load().unwrap(), queued);
    }

    #[test]
    fn same_user_reconnect_preserves_durable_queue() {
        crate::tasks::block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let service = Service::new_for_test(directory.path(), true, true);
            let queued = VecDeque::from([queued_scrobble(1)]);
            service.queue_store.save(&queued).unwrap();
            {
                let mut runtime = service.runtime.lock().await;
                runtime.queue = queued.clone();
                runtime.queue_owner = Some("user".into());
            }

            service.reconcile_queue_owner("user").await.unwrap();

            let runtime = service.runtime.lock().await;
            assert_eq!(runtime.queue, queued);
            drop(runtime);
            assert_eq!(service.queue_store.load().unwrap(), queued);
        });
    }

    #[test]
    fn different_user_reconnect_clears_durable_queue_before_installing() {
        crate::tasks::block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let service = Service::new_for_test(directory.path(), true, true);
            let mut queued = VecDeque::from([queued_scrobble(1)]);
            queued.front_mut().unwrap().owner = "old-user".into();
            service.queue_store.save(&queued).unwrap();
            let old_session = LastFmSession {
                username: "old-user".into(),
                key: "old-session".into(),
            };
            {
                let mut runtime = service.runtime.lock().await;
                runtime.session = Some(old_session.clone());
                runtime.queue = queued.clone();
                runtime.queue_owner = Some("old-user".into());
            }

            service.reconcile_queue_owner("new-user").await.unwrap();

            let runtime = service.runtime.lock().await;
            assert!(runtime.queue.is_empty());
            assert!(runtime
                .session
                .as_ref()
                .is_some_and(|session| session == &old_session));
            drop(runtime);
            assert!(service.queue_store.load().unwrap().is_empty());
        });
    }

    #[test]
    fn different_user_reconnect_keeps_old_runtime_state_when_queue_clear_fails() {
        crate::tasks::block_on(async {
            let directory = tempfile::tempdir().unwrap();
            fs::create_dir(directory.path().join("lastfm-scrobbles.json")).unwrap();
            let service = Service::new_for_test(directory.path(), true, true);
            let mut queued = VecDeque::from([queued_scrobble(1)]);
            queued.front_mut().unwrap().owner = "old-user".into();
            let old_session = LastFmSession {
                username: "old-user".into(),
                key: "old-session".into(),
            };
            {
                let mut runtime = service.runtime.lock().await;
                runtime.session = Some(old_session.clone());
                runtime.queue = queued.clone();
                runtime.queue_owner = Some("old-user".into());
            }

            assert!(service.reconcile_queue_owner("new-user").await.is_err());
            let runtime = service.runtime.lock().await;
            assert_eq!(runtime.queue, queued);
            assert!(runtime
                .session
                .as_ref()
                .is_some_and(|session| session == &old_session));
        });
    }

    #[test]
    fn api_nine_failure_preserves_queue_and_requires_reconnect() {
        crate::tasks::block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let service = Service::new_for_test(directory.path(), true, true);
            let session = LastFmSession {
                username: "user".into(),
                key: "session".into(),
            };
            let queued = VecDeque::from([queued_scrobble(1)]);
            service.session_store.save(&session).unwrap();
            service.queue_store.save(&queued).unwrap();
            {
                let mut runtime = service.runtime.lock().await;
                runtime.session = Some(session.clone());
                runtime.queue = queued.clone();
                runtime.queue_owner = Some("user".into());
            }

            let message = service.handle_failure(Failure::Api(9)).await;

            assert!(message.message.contains("expired"));
            let runtime = service.runtime.lock().await;
            assert!(runtime.session.is_none());
            assert!(runtime.reconnect_required);
            assert_eq!(runtime.queue, queued);
            assert!(service.session_store.load().unwrap().is_none());
            assert_eq!(service.queue_store.load().unwrap(), queued);
        });
    }

    #[tokio::test]
    async fn an_expired_session_that_cannot_be_cleared_offers_no_reconnect() {
        let directory = tempfile::tempdir().unwrap();
        let mut service = Service::new_for_test(directory.path(), true, true);
        let inner = Arc::get_mut(&mut service).unwrap();
        inner.credentials = Some(Credentials {
            api_key: "test-key".into(),
            shared_secret: "test-secret".into(),
        });
        inner.session_store = Arc::new(FailingClearSessionStore);
        service.runtime.lock().await.session = Some(LastFmSession {
            username: "user".into(),
            key: "expired".into(),
        });

        let expired = service.handle_failure(Failure::Api(9)).await;
        assert_eq!(expired.reason, MessageCode::LastfmSessionExpired);
        assert!(service.runtime.lock().await.reconnect_required);
        let state = service.state().await;
        assert_eq!((state.available, state.reconnect_required), (false, false));
        assert_eq!(state.problem, Some(storage_failed()));
        let refused = service.connect().await.unwrap_err();
        assert_eq!(refused, storage_failed());
    }

    #[test]
    fn build_failure_stops_flush_without_dropping_session_or_queue() {
        crate::tasks::block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let mut service = Service::new_for_test(directory.path(), true, true);
            Arc::get_mut(&mut service).unwrap().credentials = Some(Credentials {
                api_key: "test-key".into(),
                shared_secret: "test-secret".into(),
            });
            let session = LastFmSession {
                username: "user".into(),
                key: "session".into(),
            };
            let queued = VecDeque::from([queued_scrobble(1)]);
            {
                let mut runtime = service.runtime.lock().await;
                runtime.session = Some(session.clone());
                runtime.queue = queued.clone();
                runtime.queue_owner = Some("user".into());
            }

            let message = service.handle_failure(Failure::Api(10)).await;

            assert!(message.message.contains("app identity"));
            let runtime = service.runtime.lock().await;
            assert!(runtime.build_problem);
            assert!(runtime
                .session
                .as_ref()
                .is_some_and(|value| value == &session));
            assert_eq!(runtime.queue, queued);
            assert!(!flush_ready(&runtime));
            drop(runtime);
            let state = service.state().await;
            assert!(!state.available);
            assert_eq!(
                state
                    .problem
                    .as_ref()
                    .map(|problem| problem.message.as_str()),
                Some("This Retune build cannot use Last.fm because its app identity was rejected.")
            );
        });
    }

    #[test]
    fn disconnect_keeps_session_and_queue_when_durable_clear_fails() {
        crate::tasks::block_on(async {
            let directory = tempfile::tempdir().unwrap();
            fs::create_dir(directory.path().join("lastfm-scrobbles.json")).unwrap();
            let service = Service::new_for_test(directory.path(), true, true);
            let session = LastFmSession {
                username: "old-user".into(),
                key: "old-session".into(),
            };
            service.session_store.save(&session).unwrap();
            let queued = VecDeque::from([queued_scrobble(1)]);
            {
                let mut runtime = service.runtime.lock().await;
                runtime.session = Some(session.clone());
                runtime.pending = Some("pending".into());
                runtime.queue = queued.clone();
            }

            assert!(service.disconnect().await.is_err());
            let runtime = service.runtime.lock().await;
            assert!(runtime
                .session
                .as_ref()
                .is_some_and(|value| value == &session));
            assert_eq!(runtime.pending.as_deref(), Some("pending"));
            assert_eq!(runtime.queue, queued);
            assert!(service
                .session_store
                .load()
                .unwrap()
                .as_ref()
                .is_some_and(|value| value == &session));
        });
    }

    #[test]
    fn disconnect_restores_ledger_when_credential_clear_fails() {
        crate::tasks::block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let mut service = Service::new_for_test(directory.path(), true, true);
            Arc::get_mut(&mut service).unwrap().session_store = Arc::new(FailingClearSessionStore);
            let session = LastFmSession {
                username: "old-user".into(),
                key: "old-session".into(),
            };
            let queued = VecDeque::from([queued_scrobble(1)]);
            let receipt = AcceptedScrobbleReceipt {
                corrected: ScrobbleMetadata {
                    artist: "Artist".into(),
                    album: "Album".into(),
                    track: "Song".into(),
                },
                submitted: ScrobbleMetadata {
                    artist: "Artist".into(),
                    album: "Album".into(),
                    track: "Song".into(),
                },
                timestamp: 1,
            };
            {
                let mut runtime = service.runtime.lock().await;
                runtime.session = Some(session.clone());
                runtime.queue = queued.clone();
                runtime.queue_owner = Some("old-user".into());
            }
            *service.accepted_receipts.lock().await = Arc::new(vec![receipt.clone()]);

            assert!(service.disconnect().await.is_err());
            let (ledger, _) = service.queue_store.load_ledger_with_migration().unwrap();
            assert_eq!(ledger.pending, queued);
            assert_eq!(ledger.accepted.as_slice(), vec![receipt.clone()]);
            assert_eq!(ledger.owner.as_deref(), Some("old-user"));
            let runtime = service.runtime.lock().await;
            assert!(runtime
                .session
                .as_ref()
                .is_some_and(|value| value == &session));
            assert_eq!(runtime.queue, queued);
            assert_eq!(runtime.queue_owner.as_deref(), Some("old-user"));
            drop(runtime);
            assert_eq!(service.accepted_receipts().await.as_slice(), vec![receipt]);
        });
    }

    #[test]
    fn disconnect_marks_storage_unavailable_when_ledger_rollback_fails() {
        crate::tasks::block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let mut service = Service::new_for_test(directory.path(), true, true);
            let ledger_path = service.queue_store.path.clone();
            Arc::get_mut(&mut service).unwrap().session_store =
                Arc::new(FailingClearAndRollbackSessionStore { ledger_path });
            let session = LastFmSession {
                username: "old-user".into(),
                key: "old-session".into(),
            };
            {
                let mut runtime = service.runtime.lock().await;
                runtime.session = Some(session.clone());
                runtime.queue = VecDeque::from([queued_scrobble(1)]);
                runtime.queue_owner = Some("old-user".into());
            }

            assert!(service.disconnect().await.is_err());

            let runtime = service.runtime.lock().await;
            assert!(runtime
                .session
                .as_ref()
                .is_some_and(|value| value == &session));
            assert!(runtime.queue.is_empty());
            assert!(runtime.storage_problem);
        });
    }

    #[test]
    fn cross_account_completion_commits_new_session_when_pending_clear_fails() {
        crate::tasks::block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let service = Service::new_for_test(directory.path(), true, true);
            let old_session = LastFmSession {
                username: "old-user".into(),
                key: "old-session".into(),
            };
            let new_session = LastFmSession {
                username: "new-user".into(),
                key: "new-session".into(),
            };
            let mut queued = VecDeque::from([queued_scrobble(1)]);
            queued.front_mut().unwrap().owner = "old-user".into();
            service.session_store.save(&old_session).unwrap();
            service.queue_store.save(&queued).unwrap();
            fs::create_dir(&service.pending_store.path).unwrap();
            {
                let mut runtime = service.runtime.lock().await;
                runtime.session = Some(old_session.clone());
                runtime.pending = Some("pending-token".into());
                runtime.queue = queued.clone();
                runtime.queue_owner = Some("old-user".into());
            }

            service.commit_session(new_session.clone()).await.unwrap();
            assert!(service
                .session_store
                .load()
                .unwrap()
                .as_ref()
                .is_some_and(|session| session == &new_session));
            let runtime = service.runtime.lock().await;
            assert!(runtime
                .session
                .as_ref()
                .is_some_and(|session| session == &new_session));
            assert!(runtime.pending.is_none());
            assert!(runtime.queue.is_empty());
            drop(runtime);
            assert!(service.queue_store.load().unwrap().is_empty());
        });
    }

    #[test]
    fn cross_account_completion_keeps_retry_state_when_session_save_fails() {
        crate::tasks::block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let mut service = Service::new_for_test(directory.path(), true, true);
            let old_session = LastFmSession {
                username: "old-user".into(),
                key: "old-session".into(),
            };
            let new_session = LastFmSession {
                username: "new-user".into(),
                key: "new-session".into(),
            };
            let mut queued = VecDeque::from([queued_scrobble(1)]);
            queued.front_mut().unwrap().owner = "old-user".into();
            Arc::get_mut(&mut service).unwrap().session_store = Arc::new(FailingSaveSessionStore {
                session: old_session.clone(),
            });
            service.pending_store.save("pending-token").unwrap();
            service.queue_store.save(&queued).unwrap();
            {
                let mut runtime = service.runtime.lock().await;
                runtime.session = Some(old_session.clone());
                runtime.pending = Some("pending-token".into());
                runtime.queue = queued.clone();
                runtime.queue_owner = Some("old-user".into());
            }

            assert!(service.commit_session(new_session).await.is_err());
            assert!(service
                .session_store
                .load()
                .unwrap()
                .as_ref()
                .is_some_and(|session| session == &old_session));
            assert_eq!(
                service.pending_store.load().unwrap().as_deref(),
                Some("pending-token")
            );
            assert_eq!(service.queue_store.load().unwrap(), queued);
            let runtime = service.runtime.lock().await;
            assert!(runtime
                .session
                .as_ref()
                .is_some_and(|session| session == &old_session));
            assert_eq!(runtime.pending.as_deref(), Some("pending-token"));
            assert_eq!(runtime.queue, queued);
        });
    }

    #[test]
    fn json_responses_support_last_fm_root_and_legacy_lfm_envelopes() {
        let response = serde_json::json!({
            "session": {"name": "user", "key": "session"}
        });
        assert_eq!(
            response_text(&response, &["session", "name"]).as_deref(),
            Some("user")
        );
        assert_eq!(error_code(&serde_json::json!({"error": 9})), Some(9));
        assert_eq!(
            scrobble_codes(
                &serde_json::json!({
                    "scrobbles": {"scrobble": {"ignoredMessage": {"code": 0}}}
                }),
                1
            ),
            Some(vec![0])
        );
    }

    #[test]
    fn retry_schedule_is_ordered_and_bounded() {
        assert_eq!(retry_delay(0), Duration::from_secs(1));
        assert_eq!(retry_delay(1), Duration::from_secs(5));
        assert_eq!(retry_delay(2), Duration::from_secs(15));
        assert_eq!(retry_delay(3), Duration::from_secs(60));
        assert_eq!(retry_delay(4), Duration::from_secs(300));
        assert!(retry_delay(0) < retry_delay(1));
        assert!(retry_delay(1) < retry_delay(2));
        assert_eq!(retry_delay(100), retry_delay(4));
    }

    #[test]
    fn failure_classification_does_not_return_sensitive_details() {
        assert!(is_build_failure(Failure::Api(10)));
        assert!(is_retryable(Failure::Api(16)));
        assert!(is_retryable(Failure::Response));
        let failure = Failure::Api(13);
        assert_eq!(failure.code(), Some(13));
    }
}
