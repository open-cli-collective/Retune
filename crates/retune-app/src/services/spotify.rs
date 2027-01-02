//! Spotify connection, playback authorization and library sync.
use super::{AppEvent, Services, SharedTokenStore};
use crate::{
    message::{MessageCode, UserMessage},
    playback::{is_refusal, PlaybackBackend},
    playlist_lifecycle::PlaylistLifecycle,
    restore_latch::RestoreMutationState,
    spotify_provider::SpotifySyncProvider,
    spotify_session::{Provider, SpotifyOAuthAttempt},
    spotify_sync::{
        schedule_next_sync, scheduled_sync_deadline, SpotifySyncApplication, SpotifySyncResult,
        SyncEvent, SyncRun,
    },
    spotify_sync_commit::SyncFiles,
    store::{Cooldown, CooldownKind, FsPlaylistStore, SpotifyLibraryState},
    unix_now,
};
use librespot_core::{authentication::Credentials, config::SessionConfig, session::Session};
use retune_spotify::{
    auth::{self, LoopbackListener, Pkce},
    client::HttpTransport,
    tokens::{PlaybackCredentials, TokenStore, Tokens},
};
use serde::Serialize;
use std::{sync::Arc, time::Duration};

#[derive(Clone, Debug, Default, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionState {
    /// Process-local generation, never an account identifier.
    pub session_revision: u64,
    pub connected: bool,
    pub needs_reauth: bool,
    pub playback_authorized: bool,
    pub missing_scopes: Vec<String>,
}

impl ConnectionState {
    pub(crate) fn from_tokens(tokens: Option<Tokens>) -> Self {
        let missing_scopes = tokens
            .as_ref()
            .map(Tokens::missing_scopes)
            .unwrap_or_default()
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>();
        Self {
            session_revision: 0,
            connected: tokens.is_some(),
            needs_reauth: !missing_scopes.is_empty(),
            playback_authorized: tokens
                .as_ref()
                .and_then(|tokens| tokens.playback_credentials.as_ref())
                .is_some_and(|credentials| {
                    !credentials.username.is_empty() && !credentials.auth_data.is_empty()
                }),
            missing_scopes,
        }
    }

    /// Built-in playback needs the user's permission in a browser. Connected
    /// Spotify devices play without it.
    pub fn needs_playback_permission(&self, backend: PlaybackBackend) -> bool {
        self.connected && !self.playback_authorized && backend == PlaybackBackend::Local
    }
}

pub(super) fn stored_connection_state(
    token_store: &SharedTokenStore,
) -> Result<ConnectionState, UserMessage> {
    token_store
        .load()
        .map(ConnectionState::from_tokens)
        .map_err(Into::into)
}

const SPOTIFY_SYNC_FAILURE_LOG_CATEGORY: &str = "spotify_sync_failed";

fn sync_pause(stored: Option<Cooldown>, refused_until: Option<u64>) -> Option<Cooldown> {
    let refused = refused_until.map(|deadline| Cooldown {
        kind: CooldownKind::Transient,
        deadline,
    });
    stored
        .into_iter()
        .chain(refused)
        .max_by_key(|cooldown| cooldown.deadline)
}

/// The status bar explains a refused sync and when it resumes. Nothing the user
/// does can end it sooner, so it is not an error.
fn translate_spotify_sync_result<T>(
    result: Result<T, UserMessage>,
    refused: bool,
) -> Result<(), UserMessage> {
    match result {
        Err(_) if !refused => Err(MessageCode::SpotifySyncFailed.into()),
        _ => Ok(()),
    }
}

pub fn effective_sync_deadline(
    next_sync: Option<u64>,
    cooldown: Option<Cooldown>,
    now: u64,
) -> Option<u64> {
    cooldown
        .filter(|cooldown| cooldown.deadline > now)
        .map(|cooldown| cooldown.deadline)
        .or_else(|| next_sync.filter(|deadline| *deadline > now))
}

fn web_oauth_tokens(access: String, refresh: String, expires_at: u64, scopes: String) -> Tokens {
    Tokens {
        access,
        refresh,
        expires_at,
        scopes,
        playback_credentials: None,
    }
}

fn playback_credentials(
    web_account_id: &str,
    username: String,
    auth_data: Vec<u8>,
) -> Result<PlaybackCredentials, UserMessage> {
    if username.is_empty() || auth_data.is_empty() {
        return Err(MessageCode::SpotifySignInFailed
            .saying("Spotify did not return reusable playback credentials."));
    }
    if username != web_account_id {
        return Err(MessageCode::SpotifyAccountMismatch.into());
    }
    Ok(PlaybackCredentials {
        username,
        auth_data,
    })
}

fn connect_before_playback() -> UserMessage {
    MessageCode::SpotifyNotConnected.saying("Connect to Spotify before authorizing playback.")
}

/// The browser allowed playback, but no session could be opened with that.
fn playback_permission_failed(error: librespot_core::Error) -> UserMessage {
    let code = if is_refusal(&error) {
        MessageCode::PlaybackRejected
    } else {
        MessageCode::SpotifyUnreachable
    };
    code.saying(error.to_string())
}

/// There is no earlier sign-in that could have expired.
fn sign_in_rejected(error: retune_spotify::Error) -> UserMessage {
    let message = UserMessage::from(error);
    match message.reason {
        MessageCode::SpotifySignInExpired => {
            MessageCode::SpotifySignInFailed.saying(message.message)
        }
        _ => message,
    }
}

/// The port is fixed: Spotify matches redirect URIs exactly, so the dashboard
/// registration must be http://127.0.0.1:8898/callback.
fn sign_in_listener() -> Result<LoopbackListener, UserMessage> {
    let port = auth::OAUTH_LOOPBACK_PORT;
    LoopbackListener::bind_on(port)
        .map_err(|error| MessageCode::SpotifySignInPortTaken { port }.saying(error.to_string()))
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpotifySyncStatus {
    pub connected: bool,
    pub running: bool,
    pub last_full_sync: Option<u64>,
    pub next_sync: Option<u64>,
    pub cooldown: Option<Cooldown>,
}

struct SyncCompletion {
    partial: bool,
    auto_resume: Option<u64>,
}

impl Services {
    pub(crate) fn provider(&self) -> Result<Arc<Provider>, UserMessage> {
        self.spotify_session.provider()
    }

    /// Reads the token store, which may ask the system credential store.
    pub async fn connection(&self) -> Result<ConnectionState, UserMessage> {
        let _lease = self.spotify_session.connection_read().await;
        self.read_connection_locked().await
    }

    async fn read_connection_locked(&self) -> Result<ConnectionState, UserMessage> {
        let token_store = Arc::clone(&self.token_store);
        let mut connection =
            crate::tasks::spawn_blocking(move || stored_connection_state(&token_store))
                .await
                .map_err(|error| error.to_string())??;
        connection.session_revision = self.spotify_session.published_revision();
        Ok(connection)
    }

    pub(super) async fn publish_connection(&self) -> Result<(), UserMessage> {
        let _lease = self.spotify_session.connection_read().await;
        self.publish_snapshot(self.read_connection_locked().await?)
    }

    fn publish_snapshot(&self, mut connection: ConnectionState) -> Result<(), UserMessage> {
        connection.session_revision = self.spotify_session.published_revision();
        let authorized = connection.connected && connection.playback_authorized;
        self.shadow_authorized
            .send_if_modified(|previous| std::mem::replace(previous, authorized) != authorized);
        self.emit(AppEvent::ConnectionChanged(connection))?;
        self.emit(AppEvent::SyncStatusChanged)?;
        Ok(())
    }

    pub(super) fn playlist_lifecycle(
        &self,
    ) -> PlaylistLifecycle<
        '_,
        FsPlaylistStore,
        RestoreMutationState,
        impl Fn() -> Result<(), String> + Clone + Send + 'static,
    > {
        let events = Arc::clone(&self.events);
        PlaylistLifecycle {
            state: &self.playlists,
            session: &self.spotify_session,
            changed: move || events(AppEvent::PlaylistsChanged),
        }
    }

    pub(super) async fn sync_playlists(&self, client: &Provider) -> Result<(), UserMessage> {
        self.playlist_lifecycle()
            // The connection snapshot already drives the reconnect notice.
            .sync(client, |hint| log::warn!("{hint}"))
            .await
    }

    /// Returns at once when a sync is already running.
    pub async fn sync_spotify(self: &Arc<Self>) -> Result<(), UserMessage> {
        let Some(run) = self.sync_orchestrator.begin() else {
            return Ok(());
        };
        let _ = self.emit(AppEvent::SyncStatusChanged);
        self.run_sync_loop(run).await
    }

    /// Every sync starts with `/me`, so its refusal pauses syncing. It says nothing
    /// about browsing or playback, so it stays out of the shared cooldown store.
    fn sync_refused_until(&self) -> Option<u64> {
        self.provider().ok()?.limited_until("/me", unix_now())
    }

    fn active_sync_pause(&self, now: u64) -> Result<Option<Cooldown>, UserMessage> {
        let stored = self
            .cooldown_store
            .effective_cooldown(now)
            .map_err(|error| error.to_string())?;
        Ok(sync_pause(stored, self.sync_refused_until()))
    }

    async fn run_sync_loop(self: &Arc<Self>, run: SyncRun) -> Result<(), UserMessage> {
        let result = run
            .until_idle(|| async {
                let result = self.sync_once().await;
                if !result.as_ref().is_ok_and(|completion| completion.partial) {
                    let _ = self.emit(AppEvent::SyncProgress(None));
                }
                result
            })
            .await;
        let fallback_deadline = if result.is_err() {
            self.record_failed_sync_schedule().await
        } else {
            None
        };
        let _ = self.emit(AppEvent::SyncStatusChanged);
        if let Ok(SyncCompletion {
            auto_resume: Some(deadline),
            ..
        }) = &result
        {
            self.schedule_auto_resume(*deadline);
        } else if let Some(deadline) = fallback_deadline {
            self.schedule_auto_resume(deadline);
        }
        if result.is_err() {
            log::error!("Spotify sync failed ({SPOTIFY_SYNC_FAILURE_LOG_CATEGORY})");
        }
        let refused = self.sync_refused_until().is_some();
        translate_spotify_sync_result(result, refused)
    }

    async fn record_failed_sync_schedule(&self) -> Option<u64> {
        let token_store = Arc::clone(&self.token_store);
        let connected =
            match crate::tasks::spawn_blocking(move || stored_connection_state(&token_store)).await
            {
                Ok(Ok(connection)) => connection.connected,
                Ok(Err(error)) => {
                    log::warn!("Could not inspect Spotify connection after sync failure: {error}");
                    false
                }
                Err(error) => {
                    log::warn!("Could not inspect Spotify connection after sync failure: {error}");
                    false
                }
            };
        if !connected {
            return None;
        }
        let now = unix_now();
        let cooldown = match self.active_sync_pause(now) {
            Ok(cooldown) => cooldown,
            Err(error) => {
                log::warn!("Could not inspect Spotify cooldown after sync failure: {error}");
                None
            }
        };
        let cooldown_deadline = cooldown.map(|cooldown| cooldown.deadline);
        let settings = match self
            .settings
            .mutate_private(|settings| {
                schedule_next_sync(settings, now, cooldown_deadline);
                Ok(())
            })
            .await
        {
            Ok((_, settings)) => settings,
            Err(error) => {
                log::warn!("Could not persist Spotify retry schedule after sync failure: {error}");
                return None;
            }
        };
        effective_sync_deadline(
            scheduled_sync_deadline(settings.next_spotify_sync, settings.last_full_sync),
            cooldown,
            now,
        )
    }

    pub(super) fn schedule_auto_resume(self: &Arc<Self>, deadline: u64) {
        let delay = Duration::from_secs(deadline.saturating_sub(unix_now()));
        let services = Arc::clone(self);
        self.sync_orchestrator
            .schedule_retry(delay, move |run| async move {
                let _ = services.emit(AppEvent::SyncStatusChanged);
                if Box::pin(services.run_sync_loop(run)).await.is_err() {
                    let _ = services.emit(AppEvent::SyncFailed);
                }
            });
    }

    fn sync_status_snapshot(&self) -> Result<SpotifySyncStatus, UserMessage> {
        let now = unix_now();
        let cooldown = self.active_sync_pause(now)?;
        let settings = self.settings.shared();
        let next_sync =
            scheduled_sync_deadline(settings.next_spotify_sync, settings.last_full_sync);
        Ok(SpotifySyncStatus {
            connected: stored_connection_state(&self.token_store)?.connected,
            running: self.sync_orchestrator.running(),
            last_full_sync: settings.last_full_sync,
            next_sync: effective_sync_deadline(next_sync, cooldown, now),
            cooldown,
        })
    }

    pub async fn sync_status(self: &Arc<Self>) -> Result<SpotifySyncStatus, UserMessage> {
        let now = unix_now();
        if self
            .settings
            .shared()
            .next_spotify_sync
            .is_some_and(|deadline| deadline <= now)
        {
            self.settings
                .mutate_private(|settings| {
                    if settings
                        .next_spotify_sync
                        .is_some_and(|deadline| deadline <= now)
                    {
                        settings.next_spotify_sync = None;
                    }
                    Ok(())
                })
                .await?;
        }
        let services = Arc::clone(self);
        crate::tasks::spawn_blocking(move || services.sync_status_snapshot())
            .await
            .map_err(|error| error.to_string())?
    }

    async fn sync_once(&self) -> Result<SyncCompletion, UserMessage> {
        log::info!("Starting Spotify sync");
        let provider = self.provider()?;
        let importer = &self.lastfm_import;
        let result = SpotifySyncApplication {
            session: &self.spotify_session,
            membership: &self.spotify_membership,
            library: &self.library,
            settings: &self.settings,
            restore_mutations: &self.restore_mutations,
            store: SyncFiles::new(&self.app_data_dir, self.sync_membership_store.clone()),
        }
        .execute(
            provider.as_ref(),
            |client, account| {
                SpotifySyncProvider::for_account(
                    client,
                    &self.cooldown_store,
                    &self.artist_genres_store,
                    account,
                )
            },
            |legacy, account| async move {
                importer
                    .migrate_spotify_account_id(&legacy, &account)
                    .await
                    .map_err(|error| error.message)
            },
            |event| match event {
                SyncEvent::Phase(phase) => {
                    let message = UserMessage::from(phase);
                    log::info!("{message}");
                    self.emit(AppEvent::SyncProgress(Some(message)))
                }
                SyncEvent::Count(count) => self.emit(AppEvent::SyncProgressCount(count)),
            },
            unix_now,
        )
        .await?;
        let SpotifySyncResult {
            genres_degraded,
            partial,
            quota_exhausted,
            progress,
            earliest_cooldown,
            request_counts,
            library_changed,
            session_commit,
        } = result;
        {
            let library = self.library.lock().expect("library mutex poisoned");
            log::info!(
                "Spotify sync applied; {} library tracks",
                library.tracks().len()
            );
        }
        if library_changed {
            self.emit(AppEvent::LibraryChanged)?;
        }
        let without_genres = UserMessage::from(MessageCode::SyncedWithoutGenres);
        if partial {
            let message = UserMessage::from(MessageCode::SyncPartial {
                progress,
                quota_exhausted,
                resume_at: earliest_cooldown,
            });
            log::warn!("{message}");
            if genres_degraded {
                log::warn!("{without_genres}");
            }
            self.emit(AppEvent::SyncProgress(Some(message)))?;
        } else if genres_degraded {
            log::warn!("{without_genres}");
            self.emit(AppEvent::SyncProgress(Some(without_genres)))?;
        }
        log::info!(
            "sync requests:{}",
            request_counts
                .iter()
                .map(|(family, count)| format!(" {family}={count}"))
                .collect::<String>()
        );
        drop(session_commit);
        if let Err(error) = self.sync_playlists(provider.as_ref()).await {
            log::warn!("Playlist sync failed: {error}");
        }
        let next_sync = effective_sync_deadline(
            self.settings.shared().next_spotify_sync,
            self.cooldown_store
                .effective_cooldown(unix_now())
                .map_err(|error| error.to_string())?,
            unix_now(),
        );
        Ok(SyncCompletion {
            partial,
            auto_resume: next_sync,
        })
    }

    /// Opens the browser, waits for the user, then syncs the library. If
    /// built-in playback still needs permission, the browser asks for that
    /// next. Without it the account stays connected, and playing asks again.
    pub async fn connect_spotify(self: &Arc<Self>) -> Result<(), UserMessage> {
        let client_id = self.settings.shared().spotify_client_id.trim().to_owned();
        if client_id.is_empty() {
            self.playback.login_failed();
            return Err(MessageCode::SpotifyClientIdMissing.into());
        }
        let Some(attempt) = self
            .spotify_session
            .begin_login(client_id.clone(), &self.playback)?
        else {
            return Ok(());
        };

        self.finish_connection(&attempt, client_id).await?;
        let claim = attempt.finish_login();
        let allow_playback = async {
            let backend = self.settings.shared().playback_backend;
            match self.connection().await {
                Ok(connection) if connection.needs_playback_permission(backend) => {
                    // The error can quote what Spotify answered to the sign-in.
                    if self.authorize_spotify_playback().await.is_err() {
                        log::warn!("Spotify playback was not allowed yet");
                    }
                }
                Ok(_) => {}
                Err(error) => log::warn!("Could not read the Spotify connection: {error}"),
            }
            // After the permission, so that waiting music does not ask for it.
            self.resume_pending(claim).await;
        };
        tokio::join!(self.sync_spotify(), allow_playback).0
    }

    async fn finish_connection(
        self: &Arc<Self>,
        attempt: &SpotifyOAuthAttempt<'_>,
        client_id: String,
    ) -> Result<(), UserMessage> {
        let listener = sign_in_listener()?;
        let redirect_uri = listener.redirect_uri()?;
        let oauth_state = auth::random_state();
        let pkce = Pkce::generate();
        let url = auth::authorize_url(&client_id, &redirect_uri, &oauth_state, &pkce.challenge)?;
        (self.open_url)(url.as_str())
            .map_err(|error| MessageCode::BrowserNotOpened.saying(error))?;
        let cancelled = attempt.cancellation_flag();
        let callback = crate::tasks::spawn_blocking(move || {
            listener.accept_path_cancelled(
                &oauth_state,
                auth::WEB_CALLBACK_PATH,
                Duration::from_secs(180),
                &cancelled,
            )
        })
        .await
        .map_err(|error| error.to_string())??;
        let token = auth::exchange_code(
            &HttpTransport::new(),
            &client_id,
            &callback.code,
            &redirect_uri,
            &pkce.verifier,
        )
        .await
        .map_err(sign_in_rejected)?;
        let refresh = token.refresh_token.ok_or_else(|| {
            MessageCode::SpotifySignInFailed.saying("Spotify did not return a refresh token")
        })?;
        let now = unix_now();
        let current_client_id = self.settings.shared().spotify_client_id.trim().to_owned();
        let mut commit = attempt.commit_replacement(&current_client_id).await?;
        let mut membership = self.spotify_membership.lock().await;
        let granted_scopes = token.scope.unwrap_or_else(|| auth::SCOPES.clone());
        commit = membership
            .replace_owned(SpotifyLibraryState::default(), commit)
            .await
            .map_err(|error| error.to_string())?;
        let tokens = web_oauth_tokens(
            token.access_token,
            refresh,
            now.saturating_add(token.expires_in),
            granted_scopes,
        );
        let services = Arc::clone(self);
        // The credential worker retains the lease through publication if its caller goes away.
        crate::tasks::spawn_blocking(move || -> Result<(), UserMessage> {
            services.token_store.save(&tokens)?;
            services.spotify_session.publish_replacement(
                &commit,
                &client_id,
                Arc::clone(&services.token_store),
                Arc::clone(&services.spotify_catalog),
            )?;
            services.publish_snapshot(ConnectionState::from_tokens(Some(tokens)))
        })
        .await
        .map_err(|error| error.to_string())??;
        drop(membership);
        self.set_auto_connect(true).await?;
        Ok(())
    }

    /// Opens the browser to allow playback inside Retune.
    pub async fn authorize_spotify_playback(self: &Arc<Self>) -> Result<(), UserMessage> {
        let provider = self.provider()?;
        let expected_tokens = provider
            .load_tokens()
            .await?
            .ok_or_else(connect_before_playback)?;
        let attempt = self
            .spotify_session
            .begin_oauth(expected_tokens.access.clone())?;
        let client_id = SessionConfig::default().client_id;
        let listener = sign_in_listener()?;
        let redirect_uri = listener.redirect_uri_for(auth::PLAYBACK_CALLBACK_PATH)?;
        let oauth_state = auth::random_state();
        let pkce = Pkce::generate();
        let url = auth::authorize_url_with_scopes(
            &client_id,
            &redirect_uri,
            &oauth_state,
            &pkce.challenge,
            auth::PLAYBACK_SCOPE,
        )?;
        (self.open_url)(url.as_str())
            .map_err(|error| MessageCode::BrowserNotOpened.saying(error))?;
        let cancelled = attempt.cancellation_flag();
        let callback = crate::tasks::spawn_blocking(move || {
            listener.accept_path_cancelled(
                &oauth_state,
                auth::PLAYBACK_CALLBACK_PATH,
                Duration::from_secs(180),
                &cancelled,
            )
        })
        .await
        .map_err(|error| error.to_string())??;
        let token = auth::exchange_code(
            provider.transport(),
            &client_id,
            &callback.code,
            &redirect_uri,
            &pkce.verifier,
        )
        .await
        .map_err(sign_in_rejected)?;

        let session = Session::new(SessionConfig::default(), None);
        session
            .connect(Credentials::with_access_token(token.access_token), false)
            .await
            .map_err(playback_permission_failed)?;
        if let Err(error) = session.login5().auth_token().await {
            session.shutdown();
            return Err(playback_permission_failed(error));
        }
        let playback_username = session.username();
        let playback_auth_data = session.auth_data();
        session.shutdown();

        let web_account_id = match expected_tokens
            .playback_credentials
            .as_ref()
            .map(|credentials| credentials.username.trim())
            .filter(|username| !username.is_empty())
        {
            Some(username) => username.to_owned(),
            None => {
                provider
                    .me()
                    .await
                    .map_err(|error| {
                        UserMessage::from(error).worded(|error| {
                            format!("Could not identify the connected Spotify account: {error}")
                        })
                    })?
                    .id
            }
        };
        let playback_credentials =
            playback_credentials(&web_account_id, playback_username, playback_auth_data)?;
        let _commit = attempt.commit(&expected_tokens.access).await?;
        let _membership_guard = self.spotify_membership.lock().await;
        let mut tokens = provider
            .load_tokens()
            .await?
            .ok_or_else(connect_before_playback)?;
        let expected = tokens.clone();
        tokens.playback_credentials = Some(playback_credentials);
        if !provider
            .replace_tokens_if_current(&expected, &tokens)
            .await?
        {
            return Err(MessageCode::SpotifyConnectionChanged.saying(
                "The Spotify connection changed during playback authorization. Try again.",
            ));
        }
        self.publish_snapshot(ConnectionState::from_tokens(Some(tokens)))?;
        let claim = self.playback.take_retry(true, true);
        drop(_membership_guard);
        drop(_commit);
        drop(attempt);
        self.resume_pending(claim).await;
        Ok(())
    }

    pub async fn disconnect_spotify(self: &Arc<Self>) -> Result<(), UserMessage> {
        self.spotify_session.invalidate().await;
        let revision = self.spotify_session.revision();
        self.sync_orchestrator.cancel_retry();
        let client = self.provider().ok();
        let (stopped, intent) = self.playback.clear(client.as_deref()).await?;
        // Now, because something else can play before the rest is done.
        let told = self.emit(AppEvent::Player(stopped));
        self.abandon_start(intent, MessageCode::SpotifyDisconnected);
        self.playback.switch_to_connect().await;
        self.set_auto_connect(false).await?;
        let commit = self.spotify_session.disconnect_commit(revision).await?;
        let mut membership = self.spotify_membership.lock().await;
        let commit = membership
            .replace_owned(SpotifyLibraryState::default(), commit)
            .await
            .map_err(|error| error.to_string())?;
        let services = Arc::clone(self);
        crate::tasks::spawn_blocking(move || -> Result<(), UserMessage> {
            services.token_store.clear()?;
            services.spotify_session.publish_disconnect(&commit);
            services.publish_snapshot(ConnectionState::from_tokens(None))
        })
        .await
        .map_err(|error| error.to_string())??;
        told.map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retune_spotify::tokens::{CachedTokenStore, InMemoryTokenStore};

    fn shared_token_store(tokens: Option<Tokens>) -> SharedTokenStore {
        Arc::new(CachedTokenStore::new(
            Box::new(InMemoryTokenStore::new(tokens)) as Box<dyn TokenStore>,
        ))
    }

    #[test]
    fn only_playback_on_this_computer_asks_for_a_second_permission() {
        let mut connection = ConnectionState::default();
        assert!(!connection.needs_playback_permission(PlaybackBackend::Local));
        connection.connected = true;
        assert!(connection.needs_playback_permission(PlaybackBackend::Local));
        assert!(!connection.needs_playback_permission(PlaybackBackend::Connect));
        connection.playback_authorized = true;
        assert!(!connection.needs_playback_permission(PlaybackBackend::Local));
    }

    #[test]
    fn connection_state_reports_missing_scopes() {
        let legacy = Tokens {
            access: String::new(),
            refresh: String::new(),
            expires_at: 0,
            scopes: "user-library-read".into(),
            playback_credentials: None,
        };
        let current = Tokens {
            scopes: auth::SCOPES.clone(),
            playback_credentials: Some(retune_spotify::tokens::PlaybackCredentials {
                username: "user".into(),
                auth_data: vec![1, 2, 3],
            }),
            ..legacy.clone()
        };

        assert_eq!(
            stored_connection_state(&shared_token_store(Some(legacy))).unwrap(),
            ConnectionState {
                session_revision: 0,
                connected: true,
                needs_reauth: true,
                playback_authorized: false,
                missing_scopes: auth::REQUIRED_SCOPES
                    .into_iter()
                    .filter(|scope| *scope != "user-library-read")
                    .map(String::from)
                    .collect(),
            }
        );
        assert_eq!(
            stored_connection_state(&shared_token_store(Some(current.clone()))).unwrap(),
            ConnectionState {
                session_revision: 0,
                connected: true,
                needs_reauth: false,
                playback_authorized: true,
                missing_scopes: vec![],
            }
        );
        let empty_playback = Tokens {
            playback_credentials: Some(retune_spotify::tokens::PlaybackCredentials {
                username: String::new(),
                auth_data: vec![],
            }),
            ..current
        };
        assert!(
            !stored_connection_state(&shared_token_store(Some(empty_playback)))
                .unwrap()
                .playback_authorized
        );
    }

    #[test]
    fn spotify_sync_result_translation_is_safe_and_actionable() {
        assert!(translate_spotify_sync_result::<()>(Ok(()), false).is_ok());

        let canary = "response-body-access-token";
        let error = translate_spotify_sync_result::<()>(Err(canary.into()), false).unwrap_err();
        assert!(translate_spotify_sync_result::<()>(Err(canary.into()), true).is_ok());

        assert_eq!(error.reason, MessageCode::SpotifySyncFailed);
        assert!(!error.message.contains(canary));
        let log_message = format!("Spotify sync failed ({SPOTIFY_SYNC_FAILURE_LOG_CATEGORY})");
        assert!(!log_message.contains(canary));
        assert!(!SPOTIFY_SYNC_FAILURE_LOG_CATEGORY.contains(canary));
    }

    #[test]
    fn sync_pause_lasts_until_the_later_refusal() {
        let stored = crate::store::Cooldown {
            kind: crate::store::CooldownKind::Quota,
            deadline: 200,
        };
        assert_eq!(sync_pause(None, None), None);
        assert_eq!(sync_pause(Some(stored), None), Some(stored));
        assert_eq!(sync_pause(Some(stored), Some(100)), Some(stored));
        assert_eq!(sync_pause(Some(stored), Some(300)).unwrap().deadline, 300);
        assert_eq!(sync_pause(None, Some(300)).unwrap().deadline, 300);
    }

    #[test]
    fn web_oauth_replacement_requires_playback_reauthorization() {
        let tokens = web_oauth_tokens(
            "new-access".into(),
            "new-refresh".into(),
            10,
            "scope".into(),
        );

        assert!(tokens.playback_credentials.is_none());
    }

    #[test]
    fn playback_credentials_require_both_session_parts() {
        assert!(playback_credentials("user", String::new(), vec![1]).is_err());
        assert!(playback_credentials("user", "user".into(), vec![]).is_err());
        assert_eq!(
            playback_credentials("user", "user".into(), vec![1, 2, 3])
                .unwrap()
                .auth_data,
            [1, 2, 3]
        );
    }

    #[test]
    fn playback_credentials_reject_a_different_web_account() {
        let error = playback_credentials("web-user", "playback-user".into(), vec![1])
            .err()
            .unwrap();

        assert_eq!(error.reason, MessageCode::SpotifyAccountMismatch);
    }

    /// The system credential store may wait on a prompt.
    #[tokio::test(flavor = "current_thread")]
    async fn a_slow_credential_store_does_not_block_the_caller() {
        struct Slow(
            std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
            Arc<tokio::sync::Notify>,
        );
        impl TokenStore for Slow {
            fn load(&self) -> retune_spotify::Result<Option<Tokens>> {
                self.1.notify_one();
                self.0.lock().unwrap().recv().unwrap();
                Ok(None)
            }
            fn save(&self, _: &Tokens) -> retune_spotify::Result<()> {
                unreachable!()
            }
            fn clear(&self) -> retune_spotify::Result<()> {
                unreachable!()
            }
            fn replace_if_current(&self, _: &Tokens, _: &Tokens) -> retune_spotify::Result<bool> {
                unreachable!()
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let mut services = Services::for_test(
            directory.path(),
            retune_core::model::Library::new(),
            SpotifyLibraryState::default(),
            crate::lastfm::connection::Service::new_for_test(directory.path(), true, false),
            crate::lastfm::importer::Service::new(directory.path()),
        );
        let (release, released) = std::sync::mpsc::channel();
        let started = Arc::new(tokio::sync::Notify::new());
        services.token_store = Arc::new(CachedTokenStore::new(Box::new(Slow(
            std::sync::Mutex::new(released),
            Arc::clone(&started),
        ))));
        let load = tokio::spawn(async move { services.connection().await });
        started.notified().await;
        assert!(!load.is_finished());
        release.send(()).unwrap();
        assert!(!load.await.unwrap().unwrap().connected);
    }
}
