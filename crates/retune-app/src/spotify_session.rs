//! Spotify client publication and authorization lifetime. The host owns
//! credentials, loopback consent and the executor for blocking calls.
use crate::message::{MessageCode, UserMessage};
use retune_spotify::{
    catalog::SpotifyCatalog,
    client::{HttpTransport, SpotifyClient},
    tokens::{CachedTokenStore, TokenStore},
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

pub type Provider = SpotifyClient<HttpTransport>;

#[derive(Default)]
pub struct SpotifySession {
    state: Mutex<SpotifySessionState>,
    commit_gate: Arc<tokio::sync::RwLock<()>>,
    changed: tokio::sync::Notify,
    cancel_preparation: tokio::sync::Notify,
    pub(crate) writes: crate::spotify_actions::writes::Writes,
    pub(crate) searches: crate::spotify_browse::reads::Reads<crate::spotify_browse::SearchResults>,
    pub(crate) albums: crate::spotify_browse::reads::Reads<retune_spotify::client::Album>,
    recent_artists: crate::spotify_browse::RecentArtists,
}

#[derive(Default)]
struct SpotifySessionState {
    provider: Option<Arc<SpotifyClient<HttpTransport>>>,
    // Preparation is fenced before persistence. UI generations advance only
    // after the credential change has actually committed.
    published_revision: u64,
    revision: u64,
    active_invalidations: u32,
    active_oauth: Option<Arc<AtomicBool>>,
    login_client: Option<String>,
    retiring_listener: std::sync::Weak<AtomicBool>,
}

pub struct SpotifyOAuthAttempt<'a> {
    owner: &'a SpotifySession,
    discard_on_failure: Option<&'a crate::playback::Playback>,
    revision: u64,
    identity: String,
    cancelled: Arc<AtomicBool>,
}

impl SpotifySession {
    pub fn configured(
        client_id: &str,
        tokens: Arc<CachedTokenStore<Box<dyn TokenStore>>>,
        catalog: Arc<Mutex<SpotifyCatalog>>,
    ) -> Self {
        let session = Self::default();
        session.configure(client_id, tokens, catalog);
        session
    }

    /// Cancel outstanding authorization and publish under the same gate
    /// that protects library and playlist commits.
    pub async fn reconfigure(
        &self,
        client_id: &str,
        tokens: Arc<CachedTokenStore<Box<dyn TokenStore>>>,
        catalog: Arc<Mutex<SpotifyCatalog>>,
    ) {
        self.invalidate_with(|| self.configure(client_id, tokens, catalog))
            .await;
    }

    /// Finish a replacement while its commit still owns this session's gate.
    pub fn publish_replacement(
        &self,
        commit: &tokio::sync::OwnedRwLockWriteGuard<()>,
        client_id: &str,
        tokens: Arc<CachedTokenStore<Box<dyn TokenStore>>>,
        catalog: Arc<Mutex<SpotifyCatalog>>,
    ) -> Result<(), UserMessage> {
        if !Arc::ptr_eq(
            tokio::sync::OwnedRwLockWriteGuard::rwlock(commit),
            &self.commit_gate,
        ) {
            return Err(MessageCode::SpotifyConnectionChanged.into());
        }
        self.configure(client_id, tokens, catalog);
        Ok(())
    }

    fn configure(
        &self,
        client_id: &str,
        tokens: Arc<CachedTokenStore<Box<dyn TokenStore>>>,
        catalog: Arc<Mutex<SpotifyCatalog>>,
    ) {
        let id = client_id.trim();
        let provider = (!id.is_empty()).then(|| {
            Arc::new(SpotifyClient::new_with_catalog(
                id,
                HttpTransport::new(),
                tokens,
                catalog,
            ))
        });
        let previous = {
            let mut state = self.state.lock().expect("Spotify session mutex poisoned");
            // Also fence operations started after replacement authorization
            // but before the new client was published.
            state.revision = state.revision.wrapping_add(1);
            self.recent_artists.retire_before(state.revision);
            self.cancel_preparation.notify_waiters();
            state.published_revision = state.revision;
            std::mem::replace(&mut state.provider, provider)
        };
        drop(previous);
    }

    pub fn provider(&self) -> Result<Arc<SpotifyClient<HttpTransport>>, UserMessage> {
        self.state
            .lock()
            .expect("Spotify session mutex poisoned")
            .provider
            .clone()
            .ok_or_else(|| MessageCode::SpotifyClientIdMissing.into())
    }

    /// Bind work to the actual client the host captured. A delayed task
    /// must not borrow a replacement client's current revision.
    pub fn revision_for(&self, client: &SpotifyClient<HttpTransport>) -> Result<u64, UserMessage> {
        let state = self.state.lock().expect("Spotify session mutex poisoned");
        state
            .provider
            .as_deref()
            .filter(|current| std::ptr::eq(*current, client))
            .map(|_| state.revision)
            .ok_or_else(|| MessageCode::SpotifyConnectionChanged.into())
    }

    pub(crate) fn recent_artists(&self) -> &crate::spotify_browse::RecentArtists {
        &self.recent_artists
    }

    pub(crate) fn published_revision(&self) -> u64 {
        self.state
            .lock()
            .expect("Spotify session mutex poisoned")
            .published_revision
    }

    pub(crate) async fn connection_read(&self) -> tokio::sync::OwnedRwLockReadGuard<()> {
        self.commit_gate.clone().read_owned().await
    }

    pub(crate) async fn disconnect_commit(
        &self,
        revision: u64,
    ) -> Result<tokio::sync::OwnedRwLockWriteGuard<()>, UserMessage> {
        let guard = self.exclusive().await;
        self.ensure_revision(revision)?;
        Ok(guard)
    }

    pub(crate) fn publish_disconnect(&self, _guard: &tokio::sync::OwnedRwLockWriteGuard<()>) {
        self.bump_revision();
        let mut state = self.state.lock().expect("Spotify session mutex poisoned");
        state.published_revision = state.revision;
    }

    pub fn revision(&self) -> u64 {
        self.state
            .lock()
            .expect("Spotify session mutex poisoned")
            .revision
    }

    fn ensure_revision(&self, revision: u64) -> Result<(), UserMessage> {
        (self.revision() == revision)
            .then_some(())
            .ok_or_else(|| MessageCode::SpotifyConnectionChanged.into())
    }

    /// A credential replacement can be waiting on the membership gate held
    /// by preparation. Never wait for its write lease while holding that gate.
    pub(crate) async fn prepare_edit<T, E: From<UserMessage>>(
        &self,
        revision: u64,
        preparation: impl std::future::Future<Output = Result<T, E>>,
    ) -> Result<(T, tokio::sync::OwnedRwLockReadGuard<()>), E> {
        let changed = self.cancel_preparation.notified();
        // Do not start new work behind a queued account change.
        drop(
            self.commit_gate
                .try_read()
                .map_err(|_| connection_changing())?,
        );
        self.ensure_revision(revision)?;
        let prepared = tokio::select! {
            biased;
            _=changed=>return Err(UserMessage::from(MessageCode::SpotifyConnectionChanged).into()),
            result=preparation=>result?,
        };
        let grant = self
            .commit_gate
            .clone()
            .try_read_owned()
            .map_err(|_| connection_changing())?;
        self.ensure_revision(revision)?;
        Ok((prepared, grant))
    }

    pub async fn commit_revision(
        &self,
        revision: u64,
    ) -> Result<tokio::sync::OwnedRwLockReadGuard<()>, UserMessage> {
        // Each domain serializes its own writes. Only credential changes need exclusivity.
        let guard = Arc::clone(&self.commit_gate).read_owned().await;
        self.ensure_revision(revision)?;
        Ok(guard)
    }

    pub fn begin_oauth(&self, identity: String) -> Result<SpotifyOAuthAttempt<'_>, UserMessage> {
        self.admit_oauth(identity, None)?
            .ok_or_else(|| MessageCode::SpotifySignInRunning.into())
    }

    /// Only another active web login for this client can service a new play
    /// request. A retiring listener or playback grant cannot.
    pub fn begin_login<'a>(
        &'a self,
        identity: String,
        playback: &'a crate::playback::Playback,
    ) -> Result<Option<SpotifyOAuthAttempt<'a>>, UserMessage> {
        self.admit_oauth(identity, Some(playback))
    }

    fn admit_oauth<'a>(
        &'a self,
        identity: String,
        login: Option<&'a crate::playback::Playback>,
    ) -> Result<Option<SpotifyOAuthAttempt<'a>>, UserMessage> {
        let mut state = self.state.lock().expect("Spotify session mutex poisoned");
        if state.active_invalidations != 0
            || state.active_oauth.is_some()
            || state.retiring_listener.upgrade().is_some()
        {
            if let Some(playback) = login {
                if let Some(flag) = state.active_oauth.as_ref().filter(|flag| {
                    state.active_invalidations == 0
                        && state.login_client.as_ref() == Some(&identity)
                        && !flag.load(Ordering::Acquire)
                }) {
                    playback.join_login(flag);
                    return Ok(None);
                }
                playback.login_failed();
            }
            return Err(MessageCode::SpotifySignInRunning.into());
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        state.active_oauth = Some(Arc::clone(&cancelled));
        state.login_client = login.map(|playback| {
            playback.join_login(&cancelled);
            identity.clone()
        });
        Ok(Some(SpotifyOAuthAttempt {
            owner: self,
            discard_on_failure: login,
            revision: state.revision,
            identity,
            cancelled,
        }))
    }

    fn invalidate_state(&self) {
        let mut state = self.state.lock().expect("Spotify session mutex poisoned");
        state.active_invalidations = state.active_invalidations.saturating_add(1);
        if let Some(cancelled) = &state.active_oauth {
            cancelled.store(true, Ordering::Release);
        }
        state.revision = state.revision.wrapping_add(1);
        self.recent_artists.retire_before(state.revision);
        self.cancel_preparation.notify_waiters();
    }

    fn bump_revision(&self) {
        let mut state = self.state.lock().expect("Spotify session mutex poisoned");
        state.revision = state.revision.wrapping_add(1);
        self.recent_artists.retire_before(state.revision);
        self.cancel_preparation.notify_waiters();
    }

    fn oauth_active(&self) -> bool {
        self.state
            .lock()
            .expect("Spotify session mutex poisoned")
            .active_oauth
            .is_some()
    }

    pub async fn invalidate(&self) {
        self.invalidate_with(|| {}).await;
    }

    async fn exclusive(&self) -> tokio::sync::OwnedRwLockWriteGuard<()> {
        // Queue the writer first. This closes admission to new preparations
        // before waking existing ones, even if a sync still holds a read lease.
        let writer = self.commit_gate.clone().write_owned();
        tokio::pin!(writer);
        tokio::select! {
            biased;
            guard = &mut writer => {
                self.cancel_preparation.notify_waiters();
                return guard;
            },
            _ = std::future::ready(()) => {}
        }
        self.cancel_preparation.notify_waiters();
        writer.await
    }

    async fn invalidate_with(&self, publish: impl FnOnce()) {
        let commit = self.exclusive().await;
        self.invalidate_state();
        // Waiting for a browser callback can be cancelled by the host.
        // Release this waiter's block even when the future is dropped.
        let _pending = Invalidation(self);
        publish();
        drop(commit);
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if !self.oauth_active() {
                break;
            }
            changed.await;
        }
    }
}

fn connection_changing() -> UserMessage {
    MessageCode::SpotifyConnectionChanged.saying("The Spotify connection is changing. Try again.")
}

struct Invalidation<'a>(&'a SpotifySession);

impl Drop for Invalidation<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().expect("Spotify session mutex poisoned");
        state.active_invalidations -= 1;
    }
}

impl SpotifyOAuthAttempt<'_> {
    /// Consume the successful attempt and release admission before retrying.
    pub fn finish_login(mut self) -> Option<crate::playback::PendingRetry> {
        self.claim_and_close_login()
    }

    fn claim_and_close_login(&mut self) -> Option<crate::playback::PendingRetry> {
        let state = self
            .owner
            .state
            .lock()
            .expect("Spotify session mutex poisoned");
        if state.active_invalidations != 0 || self.cancelled.load(Ordering::Acquire) {
            return None;
        }
        // Close admission before extracting the request. A caller arriving
        // before Drop retires the listener must never join a consumed flow.
        self.cancelled.store(true, Ordering::Release);
        let claim = self.discard_on_failure.take()?.claim_login(&self.cancelled);
        drop(state);
        claim
    }

    /// Move this flag into the blocking listener and release it when the
    /// socket closes. A detached listener keeps the fixed port reserved.
    pub fn cancellation_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancelled)
    }

    fn ensure_current(&self, identity: &str) -> Result<(), UserMessage> {
        if self.cancelled.load(Ordering::Acquire)
            || self.identity != identity
            || self.owner.revision() != self.revision
        {
            return Err(MessageCode::SpotifyConnectionChanged
                .saying("The Spotify connection changed during authorization. Try again."));
        }
        Ok(())
    }

    pub async fn commit(
        &self,
        identity: &str,
    ) -> Result<tokio::sync::OwnedRwLockWriteGuard<()>, UserMessage> {
        let guard = self.owner.exclusive().await;
        self.ensure_current(identity)?;
        Ok(guard)
    }

    pub async fn commit_replacement(
        &self,
        identity: &str,
    ) -> Result<tokio::sync::OwnedRwLockWriteGuard<()>, UserMessage> {
        let guard = self.commit(identity).await?;
        self.owner.bump_revision();
        Ok(guard)
    }
}

impl Drop for SpotifyOAuthAttempt<'_> {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        let mut state = self
            .owner
            .state
            .lock()
            .expect("Spotify session mutex poisoned");
        if state
            .active_oauth
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, &self.cancelled))
        {
            // Admission cannot join this attempt between cleanup and retirement.
            // Dropping a cancelled future uses the same path as an OAuth error.
            if let Some(playback) = self.discard_on_failure {
                playback.discard_login(Some(&self.cancelled));
            }
            state.retiring_listener = Arc::downgrade(&self.cancelled);
            state.active_oauth = None;
            state.login_client = None;
            self.owner.changed.notify_waiters();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::atomic::AtomicUsize, time::Duration};
    #[tokio::test]
    async fn cancelling_invalidation_releases_only_its_own_admission_block() {
        let session = Arc::new(SpotifySession::default());
        let attempt = session.begin_oauth("old".into()).unwrap();
        let pending = Arc::clone(&session);
        let task = tokio::spawn(async move { pending.invalidate().await });
        while !attempt.cancelled.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(attempt.commit("old").await.is_err());
        assert!(session.begin_oauth("new".into()).is_err());
        drop(attempt);
        assert!(session.begin_oauth("new".into()).is_ok());
    }

    #[tokio::test]
    async fn disconnect_interrupts_preparation_but_waits_for_publication() {
        let session = SpotifySession::default();
        let edit = session.prepare_edit(
            session.revision(),
            std::future::pending::<Result<(), UserMessage>>(),
        );
        tokio::pin!(edit);
        tokio::select! {
            biased;
            _ = &mut edit => panic!("pending lookup completed"),
            _ = std::future::ready(()) => {}
        }
        // A sync can already hold a read lease while waiting for the same membership.
        let reader = session.commit_revision(session.revision()).await.unwrap();
        let invalidate = session.invalidate();
        tokio::pin!(invalidate);
        tokio::select! {
            biased;
            _ = &mut invalidate => panic!("invalidated a committed reader"),
            _ = std::future::ready(()) => {}
        }
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(1), edit)
                .await
                .unwrap()
                .is_err()
        );
        drop(reader);
        invalidate.await;
        let ((), grant) = session
            .prepare_edit(session.revision(), async { Ok::<(), UserMessage>(()) })
            .await
            .unwrap();
        let disconnect = session.invalidate();
        tokio::pin!(disconnect);
        tokio::select! {
            biased;
            _ = &mut disconnect => panic!("disconnected during a write"),
            _ = std::future::ready(()) => {}
        }
        drop(grant);
        disconnect.await;
    }

    #[tokio::test]
    async fn credentials_and_public_revision_change_together_even_after_failed_replacement() {
        let session = SpotifySession::default();
        let initial = session.published_revision();
        let attempt = session.begin_oauth("client".into()).unwrap();
        let commit = attempt.commit_replacement("client").await.unwrap();
        let read = session.connection_read();
        tokio::pin!(read);
        assert!(futures_util::poll!(&mut read).is_pending());
        drop(commit); // token save failed
        drop(attempt);
        drop(read.await);
        let grant = session.commit_revision(session.revision()).await.unwrap();
        assert_eq!(session.published_revision(), initial);
        drop(grant);
        session.invalidate().await;
        let interim = session.revision();
        let old = session.recent_artists().followed(interim);
        let guard = session.disconnect_commit(interim).await.unwrap();
        let read = session.connection_read();
        tokio::pin!(read);
        assert!(futures_util::poll!(&mut read).is_pending());
        session.publish_disconnect(&guard);
        drop(guard);
        drop(read.await);
        assert!(session.published_revision() > initial);
        assert!(session.commit_revision(interim).await.is_err());
        assert_eq!(Arc::strong_count(&old), 1);
    }

    #[tokio::test]
    async fn disconnect_releases_artist_views_without_another_visit() {
        let session = SpotifySession::default();
        let old = session.revision();
        let visit = session.recent_artists().visit(old, "artist");
        let weak = Arc::downgrade(&visit);
        drop(visit);
        assert!(weak.upgrade().is_some());
        session.invalidate().await;
        assert!(weak.upgrade().is_none());
        let stale = session.recent_artists().visit(old, "artist");
        assert_eq!(Arc::strong_count(&stale), 1);
    }

    #[tokio::test]
    async fn stale_client_cannot_borrow_a_replacement_revision() {
        use retune_spotify::tokens::InMemoryTokenStore;
        let session = SpotifySession::default();
        let configure = || {
            session.configure(
                "client",
                Arc::new(CachedTokenStore::new(Box::new(
                    InMemoryTokenStore::default(),
                ))),
                Arc::default(),
            )
        };
        configure();
        let old = session.provider().unwrap();
        let revision = session.revision_for(&old).unwrap();
        configure();
        assert!(session.revision_for(&old).is_err());
        assert!(session.commit_revision(revision).await.is_err());
        let current = session.provider().unwrap();
        assert_eq!(session.revision_for(&current), Ok(session.revision()));
    }

    #[tokio::test]
    async fn a_different_sessions_guard_cannot_publish_a_replacement() {
        let other = SpotifySession::default();
        let guard = other.commit_gate.clone().write_owned().await;
        let session = SpotifySession::default();
        assert!(session
            .publish_replacement(
                &guard,
                "client",
                Arc::new(CachedTokenStore::new(Box::new(
                    retune_spotify::tokens::InMemoryTokenStore::default()
                ))),
                Arc::default()
            )
            .is_err());
        assert!(session.provider().is_err());
    }

    #[test]
    fn detached_callback_is_cancelled_and_holds_admission_until_it_exits() {
        let session = SpotifySession::default();
        let attempt = session.begin_oauth("first".into()).unwrap();
        let listener = attempt.cancellation_flag();
        assert!(!listener.load(Ordering::Acquire));
        drop(attempt);
        assert!(listener.load(Ordering::Acquire));
        assert!(session.begin_oauth("next".into()).is_err());
        drop(listener);
        assert!(session.begin_oauth("next".into()).is_ok());
    }

    #[test]
    fn consumed_login_cannot_be_joined_before_drop() {
        use crate::playback::{PlayRequest, Playback, QueueRequest};
        use crate::playback_resources::PlaybackResource;
        let session = SpotifySession::default();
        let player = Playback::default();
        let login = || session.begin_login("client".into(), &player);
        let mut attempt = login().unwrap().unwrap();
        assert!(attempt.claim_and_close_login().is_none());
        let uri = "spotify:track:2";
        let request = PlayRequest {
            queue: QueueRequest::Resources(vec![PlaybackResource {
                id: 2,
                uri: uri.into(),
            }]),
            start: None,
        };
        assert!(player.begin_request(request, Some(uri)).unwrap().is_none());
        assert!(login().is_err());
        drop(attempt);
        assert!(login().unwrap().unwrap().finish_login().is_none());
    }

    #[test]
    fn oauth_is_single_flight() {
        let session = SpotifySession::default();
        let attempt = session.begin_oauth("web-client".into()).unwrap();

        assert!(session.begin_oauth("playback-account".into()).is_err());
        drop(attempt);
        assert!(session.begin_oauth("playback-account".into()).is_ok());
    }

    #[tokio::test]
    async fn invalidation_cancels_waits_and_allows_an_immediate_new_attempt() {
        let session = Arc::new(SpotifySession::default());
        let attempt = session.begin_oauth("old-client".into()).unwrap();
        let invalidating = Arc::clone(&session);
        let invalidation = tokio::spawn(async move { invalidating.invalidate().await });
        while !attempt.cancelled.load(std::sync::atomic::Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
        assert!(attempt.ensure_current("old-client").is_err());
        drop(attempt);
        tokio::time::timeout(Duration::from_secs(1), invalidation)
            .await
            .unwrap()
            .unwrap();

        assert!(session.begin_oauth("new-client".into()).is_ok());
    }

    #[tokio::test]
    async fn oauth_cannot_slip_past_invalidation_waiting_for_the_commit_gate() {
        let session = Arc::new(SpotifySession::default());
        let held_commit = session.commit_gate.write().await;
        let invalidating = Arc::clone(&session);
        let invalidation = tokio::spawn(async move { invalidating.invalidate().await });
        tokio::task::yield_now().await;
        let slipped_attempt = session.begin_oauth("client".into()).unwrap();
        drop(held_commit);
        while !slipped_attempt
            .cancelled
            .load(std::sync::atomic::Ordering::Acquire)
        {
            tokio::task::yield_now().await;
        }
        assert!(session.begin_oauth("other".into()).is_err());
        drop(slipped_attempt);

        tokio::time::timeout(Duration::from_secs(1), invalidation)
            .await
            .unwrap()
            .unwrap();
        assert!(session.begin_oauth("new-client".into()).is_ok());
    }

    #[tokio::test]
    async fn concurrent_invalidations_keep_new_oauth_blocked_until_both_finish() {
        let session = Arc::new(SpotifySession::default());
        let attempt = session.begin_oauth("client".into()).unwrap();
        let first = {
            let session = Arc::clone(&session);
            tokio::spawn(async move { session.invalidate().await })
        };
        let second = {
            let session = Arc::clone(&session);
            tokio::spawn(async move { session.invalidate().await })
        };
        while !attempt.cancelled.load(std::sync::atomic::Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
        while session.state.lock().unwrap().active_invalidations != 2 {
            tokio::task::yield_now().await;
        }
        assert!(session.begin_oauth("blocked".into()).is_err());
        drop(attempt);
        first.await.unwrap();
        second.await.unwrap();

        assert!(session.begin_oauth("new-client".into()).is_ok());
    }

    #[tokio::test]
    async fn stale_oauth_and_sync_revisions_make_zero_commits() {
        let session = Arc::new(SpotifySession::default());
        let revision = session.revision();
        let attempt = session.begin_oauth("old-client".into()).unwrap();
        let invalidating = Arc::clone(&session);
        let invalidation = tokio::spawn(async move { invalidating.invalidate().await });
        while !attempt.cancelled.load(std::sync::atomic::Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
        let commits = AtomicUsize::new(0);
        if attempt.commit("old-client").await.is_ok() {
            commits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        drop(attempt);
        invalidation.await.unwrap();
        if session.commit_revision(revision).await.is_ok() {
            commits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }

        assert_eq!(commits.load(std::sync::atomic::Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn client_id_change_during_exchange_makes_zero_commits() {
        let session = SpotifySession::default();
        let attempt = session.begin_oauth("old-client".into()).unwrap();
        let commits = AtomicUsize::new(0);

        if attempt.commit("new-client").await.is_ok() {
            commits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }

        assert_eq!(commits.load(std::sync::atomic::Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn replacement_oauth_invalidates_an_in_flight_sync() {
        let session = SpotifySession::default();
        let sync_revision = session.revision();
        let attempt = session.begin_oauth("client".into()).unwrap();
        let commit = attempt.commit_replacement("client").await.unwrap();
        drop(commit);

        assert!(session.commit_revision(sync_revision).await.is_err());
        drop(attempt);
        let current_revision = session.revision();
        assert!(tokio::time::timeout(
            Duration::from_millis(100),
            session.commit_revision(current_revision)
        )
        .await
        .unwrap()
        .is_ok());
    }

    #[tokio::test]
    async fn stale_playlist_sync_revision_cannot_enter_its_commit() {
        let session = SpotifySession::default();
        let playlist_revision = session.revision();
        session.invalidate().await;

        assert!(session.commit_revision(playlist_revision).await.is_err());
    }
}
