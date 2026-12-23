use std::{path::PathBuf, sync::Arc, time::Duration};

use crate::{
    auth, emit_connection_state_async, emit_main, emit_main_event, empty_player_state, main_events,
    playlist_commands,
    provider::{self, ArtistAlbumsPage, SearchResults, SpotifySyncProvider},
    provider_from, resolve_track_artwork,
    settings_commands::set_auto_connect,
    spotify_membership::{self, SpotifyActionFailure},
    store::{self, FsCooldownStore, SpotifyLibraryState},
    stored_connection_state, unix_now, AppState, ConnectionState, LoopbackListener, OpenerExt,
    Pkce,
};
#[cfg(test)]
pub(super) use browse::mark_album_membership;
#[cfg(test)]
pub(super) fn mark_track_membership(
    library: &Library,
    state: &SpotifyLibraryState,
    tracks: &mut [browse::SearchTrack],
) {
    browse::mark_track_membership(
        &retune_app::library::LibrarySession::new(library.clone()).browse_snapshot(None),
        state,
        tracks,
    )
}
use librespot_core::{authentication::Credentials, config::SessionConfig, session::Session};
use retune_app::spotify_actions as actions;
use retune_app::spotify_browse::{self as browse, AlbumPageView, ArtistPageView};
#[cfg(test)]
use retune_app::{library_view::rating_view, spotify_browse::required_artist_follow_state};
use retune_core::model::Library;
#[cfg(test)]
use retune_spotify::client::{SpotifyClient, Transport};
use retune_spotify::{
    client::{HttpTransport, Track as SpotifyTrack},
    tokens::{PlaybackCredentials, TokenStore, Tokens},
};
use serde::{Deserialize, Serialize};
use tauri::Manager;

#[cfg(test)]
use retune_app::spotify_session::SpotifySession;

pub(super) async fn sync_spotify(app: &tauri::AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let Some(run) = state.sync_orchestrator.begin() else {
        return Ok(());
    };
    let _ = emit_spotify_sync_status(app);
    run_sync_loop(app, run).await
}

const SPOTIFY_SYNC_ERROR: &str = "Retune couldn’t sync Spotify; your cached library is unchanged. The network may be blocking Spotify. Try another network or VPN, then sync again.";
const SPOTIFY_SYNC_FAILURE_LOG_CATEGORY: &str = "spotify_sync_failed";

/// Every sync starts with `/me`, so its refusal pauses syncing. It says nothing
/// about browsing or playback, so it stays out of the shared cooldown store.
fn sync_refused_until(state: &AppState) -> Option<u64> {
    provider_from(state).ok()?.limited_until("/me", unix_now())
}

fn sync_pause(
    stored: Option<store::Cooldown>,
    refused_until: Option<u64>,
) -> Option<store::Cooldown> {
    let refused = refused_until.map(|deadline| store::Cooldown {
        kind: store::CooldownKind::Transient,
        deadline,
    });
    stored
        .into_iter()
        .chain(refused)
        .max_by_key(|cooldown| cooldown.deadline)
}

fn active_sync_pause(state: &AppState, now: u64) -> Result<Option<store::Cooldown>, String> {
    let stored = state
        .cooldown_store
        .effective_cooldown(now)
        .map_err(|error| error.to_string())?;
    Ok(sync_pause(stored, sync_refused_until(state)))
}

/// The status bar explains a refused sync and when it resumes. Nothing the user
/// does can end it sooner, so it is not an error.
fn translate_spotify_sync_result<T>(
    result: Result<T, String>,
    refused: bool,
) -> Result<(), String> {
    match result {
        Err(_) if !refused => Err(SPOTIFY_SYNC_ERROR.to_string()),
        _ => Ok(()),
    }
}

async fn run_sync_loop(
    app: &tauri::AppHandle,
    run: retune_app::spotify_sync::SyncRun,
) -> Result<(), String> {
    let result = run
        .until_idle(|| async {
            let result = sync_spotify_inner(app).await;
            if !result.as_ref().is_ok_and(|completion| completion.partial) {
                let _ = emit_main(app, "sync-progress", "");
            }
            result
        })
        .await;
    let fallback_deadline = if result.is_err() {
        record_failed_sync_schedule(app).await
    } else {
        None
    };
    let _ = emit_spotify_sync_status(app);
    if let Ok(SyncCompletion {
        auto_resume: Some(deadline),
        ..
    }) = &result
    {
        schedule_auto_resume(app, *deadline);
    } else if let Some(deadline) = fallback_deadline {
        schedule_auto_resume(app, deadline);
    }
    if result.is_err() {
        log::error!("Spotify sync failed ({SPOTIFY_SYNC_FAILURE_LOG_CATEGORY})");
    }
    let refused = sync_refused_until(&app.state::<AppState>()).is_some();
    translate_spotify_sync_result(result, refused)
}

async fn record_failed_sync_schedule(app: &tauri::AppHandle) -> Option<u64> {
    let state = app.state::<AppState>();
    let token_store = Arc::clone(&state.token_store);
    let connected =
        match tauri::async_runtime::spawn_blocking(move || stored_connection_state(&token_store))
            .await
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
    let cooldown = match active_sync_pause(&state, now) {
        Ok(cooldown) => cooldown,
        Err(error) => {
            log::warn!("Could not inspect Spotify cooldown after sync failure: {error}");
            None
        }
    };
    let cooldown_deadline = cooldown.map(|cooldown| cooldown.deadline);
    let settings = match state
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

pub(super) fn schedule_auto_resume(app: &tauri::AppHandle, deadline: u64) {
    let now = unix_now();
    let delay = Duration::from_secs(deadline.saturating_sub(now));
    let handle = app.clone();
    app.state::<AppState>()
        .sync_orchestrator
        .schedule_retry(delay, move |run| async move {
            let _ = emit_spotify_sync_status(&handle);
            if Box::pin(run_sync_loop(&handle, run)).await.is_err() {
                crate::notify_spotify_sync_error(&handle);
            }
        });
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpotifySyncStatus {
    connected: bool,
    running: bool,
    last_full_sync: Option<u64>,
    next_sync: Option<u64>,
    cooldown: Option<store::Cooldown>,
}

pub(super) fn spotify_sync_status_snapshot(
    app: &tauri::AppHandle,
) -> Result<SpotifySyncStatus, String> {
    let state = app.state::<AppState>();
    let now = unix_now();
    let cooldown = active_sync_pause(&state, now)?;
    let settings = state.settings.shared();
    let next_sync = scheduled_sync_deadline(settings.next_spotify_sync, settings.last_full_sync);
    Ok(SpotifySyncStatus {
        connected: stored_connection_state(&state.token_store)?.connected,
        running: state.sync_orchestrator.running(),
        last_full_sync: settings.last_full_sync,
        next_sync: effective_sync_deadline(next_sync, cooldown, now),
        cooldown,
    })
}

pub(super) fn emit_spotify_sync_status(app: &tauri::AppHandle) -> Result<(), String> {
    emit_main(app, "spotify-sync-status-changed", ()).map_err(|error| error.to_string())
}

#[tauri::command]
pub(super) async fn spotify_sync_status(
    app: tauri::AppHandle,
) -> Result<SpotifySyncStatus, String> {
    let state = app.state::<AppState>();
    let now = unix_now();
    if state
        .settings
        .shared()
        .next_spotify_sync
        .is_some_and(|deadline| deadline <= now)
    {
        state
            .settings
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
    tauri::async_runtime::spawn_blocking(move || spotify_sync_status_snapshot(&app))
        .await
        .map_err(|error| error.to_string())?
}

struct SyncCompletion {
    partial: bool,
    auto_resume: Option<u64>,
}

#[cfg(test)]
pub(super) use retune_app::spotify_sync::record_sync_schedule;
use retune_app::spotify_sync::schedule_next_sync;
pub(super) use retune_app::spotify_sync::scheduled_sync_deadline;

pub(super) fn effective_sync_deadline(
    next_sync: Option<u64>,
    cooldown: Option<store::Cooldown>,
    now: u64,
) -> Option<u64> {
    cooldown
        .filter(|cooldown| cooldown.deadline > now)
        .map(|cooldown| cooldown.deadline)
        .or_else(|| next_sync.filter(|deadline| *deadline > now))
}

#[cfg(test)]
pub(super) use retune_app::spotify_sync::SyncProgressState;
const GENRES_DEGRADED_MSG: &str =
    "Imported without genres (Spotify rate limit) — genres will fill in on a later sync.";

pub(super) fn partial_import_message(
    detail: &str,
    quota_exhausted: bool,
    earliest_cooldown: Option<u64>,
    now: chrono::DateTime<chrono::Local>,
) -> String {
    earliest_cooldown.map_or_else(
        || {
            if quota_exhausted {
                if detail.is_empty() {
                    "Partial import — Spotify Development Mode quota is exhausted; sync again after Spotify resets it.".into()
                } else {
                    format!("Partial import ({detail}) — Spotify Development Mode quota is exhausted; sync again after Spotify resets it.")
                }
            } else if detail.is_empty() {
                "Partial import (Spotify rate limit) — run File → Sync later to finish.".into()
            } else {
                format!("Partial import ({detail}) — run File → Sync later to finish.")
            }
        },
        |deadline| {
            let time = provider::format_resume_time(deadline, now);
            if quota_exhausted && detail.is_empty() {
                format!("Partial import (Spotify Development Mode quota) — will finish automatically after {time}.")
            } else if quota_exhausted {
                format!("Partial import (Spotify Development Mode quota) — {detail} — will finish automatically after {time}.")
            } else if detail.is_empty() {
                format!("Partial import — will finish automatically after {time}.")
            } else {
                format!("Partial import — {detail} — will finish automatically after {time}.")
            }
        },
    )
}

async fn sync_spotify_inner(app: &tauri::AppHandle) -> Result<SyncCompletion, String> {
    log::info!("Starting Spotify sync");
    let state = app.state::<AppState>();
    let provider = provider_from(&state)?;
    let app_data_dir = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    let importer = &state.lastfm_import;
    let result =
        SpotifySyncApplication {
            session: &state.spotify_session,
            membership: &state.spotify_membership,
            library: &state.library,
            settings: &state.settings,
            restore_mutations: &state.restore_mutations,
            store: DesktopSyncStore {
                membership: state.sync_membership_store.clone(),
                dir: app_data_dir,
                #[cfg(test)]
                hook: None,
            },
        }
        .execute(
            provider.as_ref(),
            |client, account| {
                SpotifySyncProvider::for_account(
                    client,
                    &state.cooldown_store,
                    &state.artist_genres_store,
                    account,
                )
            },
            |legacy, account| async move {
                importer.migrate_spotify_account_id(&legacy, &account).await
            },
            |event| match event {
                SyncEvent::Phase(phase) => {
                    log::info!("{phase}");
                    emit_main(app, "sync-progress", phase).map_err(|e| e.to_string())
                }
                SyncEvent::Count(count) => {
                    emit_main(app, "sync-progress-count", count).map_err(|e| e.to_string())
                }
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
        let library = state.library.lock().expect("library mutex poisoned");
        log::info!(
            "Spotify sync applied; {} library tracks",
            library.tracks().len()
        );
    }
    if library_changed {
        emit_main(app, "library-changed", ()).map_err(|error| error.to_string())?;
    }
    if partial {
        let detail = progress
            .iter()
            .map(|progress| match progress.total {
                Some(total) => format!("{} of {total} {}", progress.done, progress.label),
                None => format!("{} pending", progress.label),
            })
            .collect::<Vec<_>>()
            .join(", ");
        let message = partial_import_message(
            &detail,
            quota_exhausted,
            earliest_cooldown,
            chrono::Local::now(),
        );
        log::warn!("{message}");
        if genres_degraded {
            log::warn!("{GENRES_DEGRADED_MSG}");
        }
        emit_main(app, "sync-progress", message).map_err(|error| error.to_string())?;
    } else if genres_degraded {
        log::warn!("{GENRES_DEGRADED_MSG}");
        emit_main(app, "sync-progress", GENRES_DEGRADED_MSG).map_err(|error| error.to_string())?;
    }
    log::info!(
        "sync requests:{}",
        request_counts
            .iter()
            .map(|(family, count)| format!(" {family}={count}"))
            .collect::<String>()
    );
    drop(session_commit);
    if let Err(error) = playlist_commands::sync_playlists(app, provider.as_ref()).await {
        log::warn!("Playlist sync failed: {error}");
    }
    let next_sync = effective_sync_deadline(
        state.settings.shared().next_spotify_sync,
        state
            .cooldown_store
            .effective_cooldown(unix_now())
            .map_err(|error| error.to_string())?,
        unix_now(),
    );
    Ok(SyncCompletion {
        partial,
        auto_resume: next_sync,
    })
}

use retune_app::spotify_sync::{SpotifySyncApplication, SpotifySyncResult, SyncEvent};
#[cfg(test)]
fn prepare_sync_library(
    library: &Library,
    first: bool,
    tracks: Vec<retune_core::model::NewTrack>,
    membership: Option<SpotifyLibraryState>,
) -> Result<(Library, Option<SpotifyLibraryState>), String> {
    retune_app::spotify_sync::prepare_sync_library(library, first, tracks, membership, unix_now)
}

#[cfg(test)]
use retune_app::spotify_sync::SyncCommitReceipt;
#[derive(Clone)]
struct DesktopSyncStore {
    membership: store::FsSpotifyLibraryStore,
    dir: PathBuf,
    #[cfg(test)]
    hook: Option<(usize, Arc<crate::store::SaveHook>)>,
}
impl retune_app::spotify_sync::SyncStore<crate::restore_latch::RestoreMutationState>
    for DesktopSyncStore
{
    fn files_present(&self) -> bool {
        crate::store::FsOverlayStore::new(&self.dir)
            .exists()
            .unwrap_or(false)
            && self.membership.exists().unwrap_or(false)
    }
    fn commit(
        self,
        changes: retune_app::spotify_sync::Changes,
        policy: &crate::restore_latch::RestoreMutationState,
    ) -> Result<(SpotifyLibraryState, Library, store::Settings), String> {
        use crate::spotify_sync_commit::{Journal, Store};
        #[cfg(test)]
        let store = if let Some((boundary, hook)) = self.hook {
            Store::pausing_before(&self.dir, boundary, hook)
        } else {
            Store::new(&self.dir)
        };
        #[cfg(not(test))]
        let store = Store::new(&self.dir);
        store
            .with_membership(self.membership)
            .commit(
                Journal::applying(changes.membership, changes.library, changes.settings),
                policy,
            )
            .map(|c| (c.membership.after, c.library.after, c.settings.after))
    }
}
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
async fn commit_sync_state(
    membership: crate::spotify_membership::SpotifyMembershipGuard,
    library: crate::library_state::LibraryState,
    settings: crate::store::SettingsState,
    restore_mutations: Arc<crate::restore_latch::RestoreMutationState>,
    app_data_dir: PathBuf,
    library_transaction: crate::library_state::LibraryTransactionGuard,
    next_membership: SpotifyLibraryState,
    next_library: Library,
    partial: bool,
    committed_at: u64,
    cooldown_deadline: Option<u64>,
    session_commit: tokio::sync::OwnedRwLockReadGuard<()>,
    #[cfg(test)] commit_hook: Option<(usize, Arc<crate::store::SaveHook>)>,
) -> Result<SyncCommitReceipt, String> {
    retune_app::spotify_sync::commit_sync_state(
        membership,
        library,
        settings,
        restore_mutations,
        DesktopSyncStore {
            membership: store::FsSpotifyLibraryStore::new(&app_data_dir),
            dir: app_data_dir,
            #[cfg(test)]
            hook: commit_hook,
        },
        library_transaction,
        next_membership,
        next_library,
        partial,
        committed_at,
        cooldown_deadline,
        session_commit,
    )
    .await
}

#[cfg(test)]
pub(super) use retune_app::spotify_sync::{
    rebase_sync_membership, reconcile_spotify_account, remember_playback_profile_id,
};
#[cfg(test)]
pub(super) fn record_full_sync(settings: &mut store::Settings, partial: bool, now: u64) -> bool {
    record_sync_schedule(settings, partial, now, None)
}

#[cfg(test)]
pub(super) async fn artist_albums_outcome<T: Transport>(
    provider: &SpotifyClient<T>,
    cooldown_store: &FsCooldownStore,
    artist_id: &str,
    offset: u32,
    now: u64,
    display_now: chrono::DateTime<chrono::Local>,
) -> Result<ArtistAlbumsPage, String> {
    browse::artist_releases(
        provider,
        cooldown_store,
        artist_id,
        offset,
        now,
        |deadline| provider::format_resume_time(deadline, display_now),
    )
    .await
}

impl browse::ArtistCooldowns for FsCooldownStore {
    async fn active(&self, now: u64) -> Result<Option<browse::Cooldown>, String> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            store
                .cooldown_for("/artists", now)
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }
    async fn record(
        &self,
        endpoint: &str,
        kind: browse::CooldownKind,
        deadline: u64,
        now: u64,
    ) -> Result<(), String> {
        let store = self.clone();
        let endpoint = endpoint.to_owned();
        tokio::task::spawn_blocking(move || {
            spotify_membership::record_cooldown(&store, &endpoint, kind, deadline, now)
        })
        .await
        .map_err(|e| e.to_string())?
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum SpotifyOpenTarget {
    App,
    Web,
}

pub(super) fn spotify_item_link(
    kind: &str,
    id: &str,
    target: SpotifyOpenTarget,
) -> Result<String, String> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        return Err("Invalid Spotify ID.".into());
    }
    Ok(match target {
        SpotifyOpenTarget::App => format!("spotify:{kind}:{id}"),
        SpotifyOpenTarget::Web => format!("https://open.spotify.com/{kind}/{id}"),
    })
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum SpotifyDestination {
    Album,
    Artist,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(super) enum SpotifyNavigation {
    Album { uri: String, highlight: String },
    Artist { id: String },
}

pub(super) fn spotify_track_destination(
    track: &SpotifyTrack,
    destination: SpotifyDestination,
) -> Result<SpotifyNavigation, String> {
    match destination {
        SpotifyDestination::Album => track
            .album
            .as_ref()
            .map(|album| SpotifyNavigation::Album {
                uri: album.uri.clone(),
                highlight: track.uri.clone(),
            })
            .ok_or_else(|| "Spotify album is unavailable.".into()),
        SpotifyDestination::Artist => track
            .artists
            .first()
            .map(|artist| SpotifyNavigation::Artist {
                id: artist.id.clone(),
            })
            .ok_or_else(|| "Spotify artist is unavailable.".into()),
    }
}

#[cfg(test)]
pub(super) fn album_page_view(
    library: &Library,
    membership: &SpotifyLibraryState,
    album: retune_spotify::client::Album,
) -> AlbumPageView {
    browse::album_page_view(
        &retune_app::library::LibrarySession::new(library.clone()).browse_snapshot(None),
        membership,
        album,
    )
}
#[cfg(test)]
use retune_app::spotify_actions::album_library_uris;

fn web_oauth_tokens(access: String, refresh: String, expires_at: u64, scopes: String) -> Tokens {
    Tokens {
        access,
        refresh,
        expires_at,
        scopes,
        playback_credentials: None,
    }
}

#[tauri::command]
pub(super) async fn connection_state(app: tauri::AppHandle) -> Result<ConnectionState, String> {
    let token_store = Arc::clone(&app.state::<AppState>().token_store);
    tauri::async_runtime::spawn_blocking(move || stored_connection_state(&token_store))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(super) async fn connect_spotify(app: tauri::AppHandle) -> Result<(), String> {
    let client_id = app
        .state::<AppState>()
        .settings
        .shared()
        .spotify_client_id
        .trim()
        .to_owned();
    if client_id.is_empty() {
        app.state::<AppState>().playback.login_failed();
        return Err("Spotify Client ID is missing. Add it in Preferences, then try again.".into());
    }
    let app_state = app.state::<AppState>();
    let Some(attempt) = app_state
        .spotify_session
        .begin_login(client_id.clone(), &app_state.playback)?
    else {
        return Ok(());
    };

    finish_connection(&app, &attempt, client_id).await?;
    let claim = attempt.finish_login();
    crate::playback_commands::resume_pending(&app, claim).await;
    sync_spotify(&app).await
}

async fn finish_connection(
    app: &tauri::AppHandle,
    attempt: &retune_app::spotify_session::SpotifyOAuthAttempt<'_>,
    client_id: String,
) -> Result<(), String> {
    // Fixed port: Spotify matches redirect URIs exactly, so the dashboard
    // registration must be http://127.0.0.1:8898/callback.
    let listener =
        LoopbackListener::bind_on(auth::OAUTH_LOOPBACK_PORT).map_err(|error| error.to_string())?;
    let redirect_uri = listener.redirect_uri().map_err(|error| error.to_string())?;
    let oauth_state = auth::random_state();
    let pkce = Pkce::generate();
    let url = auth::authorize_url(&client_id, &redirect_uri, &oauth_state, &pkce.challenge)
        .map_err(|error| error.to_string())?;
    app.opener()
        .open_url(url.to_string(), None::<String>)
        .map_err(|error| error.to_string())?;
    let cancelled = attempt.cancellation_flag();
    let callback = tauri::async_runtime::spawn_blocking(move || {
        listener.accept_path_cancelled(
            &oauth_state,
            auth::WEB_CALLBACK_PATH,
            Duration::from_secs(180),
            &cancelled,
        )
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())?;
    let token = auth::exchange_code(
        &HttpTransport::new(),
        &client_id,
        &callback.code,
        &redirect_uri,
        &pkce.verifier,
    )
    .await
    .map_err(|error| error.to_string())?;
    let refresh = token
        .refresh_token
        .ok_or_else(|| "Spotify did not return a refresh token".to_string())?;
    let now = unix_now();
    let state = app.state::<AppState>();
    let current_client_id = state.settings.shared().spotify_client_id.trim().to_owned();
    let mut commit = attempt.commit_replacement(&current_client_id).await?;
    let mut membership = state.spotify_membership.lock().await;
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
    let token_store = Arc::clone(&state.token_store);
    tauri::async_runtime::spawn_blocking(move || token_store.save(&tokens))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    state.spotify_session.publish_replacement(
        &commit,
        &client_id,
        Arc::clone(&state.token_store),
        Arc::clone(&state.spotify_catalog),
    )?;
    set_auto_connect(app, true).await?;
    emit_connection_state_async(app).await?;
    Ok(())
}

#[tauri::command]
pub(super) async fn authorize_spotify_playback(app: tauri::AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let provider = provider_from(&state)?;
    let expected_tokens = provider
        .load_tokens()
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "Connect to Spotify before authorizing playback.".to_string())?;
    let attempt = state
        .spotify_session
        .begin_oauth(expected_tokens.access.clone())?;
    let client_id = SessionConfig::default().client_id;
    let listener =
        LoopbackListener::bind_on(auth::OAUTH_LOOPBACK_PORT).map_err(|error| error.to_string())?;
    let redirect_uri = listener
        .redirect_uri_for(auth::PLAYBACK_CALLBACK_PATH)
        .map_err(|error| error.to_string())?;
    let oauth_state = auth::random_state();
    let pkce = Pkce::generate();
    let url = auth::authorize_url_with_scopes(
        &client_id,
        &redirect_uri,
        &oauth_state,
        &pkce.challenge,
        auth::PLAYBACK_SCOPE,
    )
    .map_err(|error| error.to_string())?;
    app.opener()
        .open_url(url.to_string(), None::<String>)
        .map_err(|error| error.to_string())?;
    let cancelled = attempt.cancellation_flag();
    let callback = tauri::async_runtime::spawn_blocking(move || {
        listener.accept_path_cancelled(
            &oauth_state,
            auth::PLAYBACK_CALLBACK_PATH,
            Duration::from_secs(180),
            &cancelled,
        )
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())?;
    let token = auth::exchange_code(
        provider.transport(),
        &client_id,
        &callback.code,
        &redirect_uri,
        &pkce.verifier,
    )
    .await
    .map_err(|error| error.to_string())?;

    let session = Session::new(SessionConfig::default(), None);
    session
        .connect(Credentials::with_access_token(token.access_token), false)
        .await
        .map_err(|error| error.to_string())?;
    if let Err(error) = session.login5().auth_token().await {
        session.shutdown();
        return Err(error.to_string());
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
                    format!("Could not identify the connected Spotify account: {error}")
                })?
                .id
        }
    };
    let playback_credentials =
        playback_credentials(&web_account_id, playback_username, playback_auth_data)?;
    let _commit = attempt.commit(&expected_tokens.access).await?;
    let _membership_guard = state.spotify_membership.lock().await;
    let mut tokens = provider
        .load_tokens()
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "Connect to Spotify before authorizing playback.".to_string())?;
    let expected = tokens.clone();
    tokens.playback_credentials = Some(playback_credentials);
    if !provider
        .replace_tokens_if_current(&expected, &tokens)
        .await
        .map_err(|error| error.to_string())?
    {
        return Err(
            "The Spotify connection changed during playback authorization. Try again.".into(),
        );
    }
    emit_connection_state_async(&app).await?;
    let claim = state.playback.take_retry(true, true);
    drop(_membership_guard);
    drop(_commit);
    drop(attempt);
    crate::playback_commands::resume_pending(&app, claim).await;
    Ok(())
}

fn playback_credentials(
    web_account_id: &str,
    username: String,
    auth_data: Vec<u8>,
) -> Result<PlaybackCredentials, String> {
    if username.is_empty() || auth_data.is_empty() {
        return Err("Spotify did not return reusable playback credentials.".into());
    }
    if username != web_account_id {
        return Err(
            "Playback authorization used a different Spotify account. Try again with the account connected to Retune."
                .into(),
        );
    }
    Ok(PlaybackCredentials {
        username,
        auth_data,
    })
}

#[tauri::command]
pub(super) async fn disconnect_spotify(app: tauri::AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    state.spotify_session.invalidate().await;
    state.sync_orchestrator.cancel_retry();
    let client = provider_from(&state).ok();
    state.playback.stop(client.as_deref()).await?;
    state.playback.switch_to_connect().await;
    set_auto_connect(&app, false).await?;
    let mut membership = state.spotify_membership.lock().await;
    membership
        .replace(SpotifyLibraryState::default())
        .await
        .map_err(|error| error.to_string())?;
    drop(membership);
    let token_store = Arc::clone(&state.token_store);
    tauri::async_runtime::spawn_blocking(move || token_store.clear())
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    emit_connection_state_async(&app).await?;
    let shuffle = state.settings.shared().shuffle;
    emit_main_event(
        &app,
        main_events::MainEvent::PlayerState(empty_player_state(shuffle)),
    )
    .map_err(|error| error.to_string())
}

fn local_cover_response(art: Option<retune_audio::Artwork>) -> tauri::ipc::Response {
    match art {
        Some(image) => tauri::ipc::Response::new(image.bytes),
        None => tauri::ipc::Response::new("null".to_owned()),
    }
}

#[cfg(test)]
#[test]
fn local_covers_use_raw_ipc_and_absence_is_json_null() {
    use tauri::ipc::{InvokeResponseBody, IpcResponse};
    let bytes = vec![0xff, 0xd8, 0xff, 0];
    let art = retune_audio::Artwork {
        bytes: bytes.clone(),
        mime: None,
    };
    assert!(
        matches!(local_cover_response(Some(art)).body().unwrap(),InvokeResponseBody::Raw(raw) if raw==bytes)
    );
    assert!(
        matches!(local_cover_response(None).body().unwrap(),InvokeResponseBody::Json(json) if json=="null")
    );
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn track_artwork(
    state: tauri::State<'_, AppState>,
    uri: String,
    min_width: Option<u32>,
) -> Result<tauri::ipc::Response, String> {
    let local_path = crate::authorized_local_artwork_path(
        &state.library.lock().expect("library mutex poisoned"),
        &uri,
    )?;
    if let Some(path) = local_path {
        let cache = state.local_artwork_cache.clone();
        return tauri::async_runtime::spawn_blocking(move || {
            cache
                .read(&uri, &path, min_width.unwrap_or(64))
                .map(local_cover_response)
        })
        .await
        .map_err(|error| error.to_string())?;
    }
    let provider = provider_from(&state).ok();
    let url = resolve_track_artwork(
        provider.as_deref(),
        &state.local_artwork_cache,
        Ok(None),
        &uri,
        min_width.unwrap_or(64).clamp(1, 2048),
    )
    .await?;
    serde_json::to_string(&url)
        .map(tauri::ipc::Response::new)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(super) async fn sync_from_spotify(app: tauri::AppHandle) -> Result<(), String> {
    sync_spotify(&app).await
}

#[tauri::command]
pub(super) async fn spotify_search(
    app: tauri::AppHandle,
    query: String,
    offset: u32,
) -> Result<SearchResults, String> {
    let state = app.state::<AppState>();
    browse::search_page(
        &state.spotify_session,
        &query,
        offset,
        |source| {
            let store = state.cooldown_store.clone();
            let app = app.clone();
            async move {
                tokio::task::spawn_blocking(move || {
                    store
                        .clear_quota_after_search(source, unix_now())
                        .map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| e.to_string())??;
                let _ = emit_spotify_sync_status(&app);
                Ok(())
            }
        },
        || {
            (
                state.library.browse_snapshot(None),
                state.spotify_membership.published(),
            )
        },
    )
    .await
}

#[tauri::command]
pub(super) async fn spotify_album_page(
    state: tauri::State<'_, AppState>,
    uri: String,
) -> Result<AlbumPageView, String> {
    browse::album_page(&state.spotify_session, &uri, || {
        (
            state.library.browse_snapshot(None),
            state.spotify_membership.published(),
        )
    })
    .await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn spotify_artist_page(
    state: tauri::State<'_, AppState>,
    artist_id: String,
) -> Result<ArtistPageView, String> {
    browse::artist_page(&state.spotify_session, &artist_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn spotify_artist_following(
    state: tauri::State<'_, AppState>,
    artist_id: String,
) -> Result<bool, String> {
    browse::artist_following(&state.spotify_session, &artist_id, unix_now()).await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn spotify_follow_artist(
    state: tauri::State<'_, AppState>,
    artist_id: String,
    follow: bool,
) -> Result<(), String> {
    let (provider, _grant) = actions::mutation_client(&state.spotify_session).await?;
    browse::follow_artist(
        &state.spotify_session,
        provider.as_ref(),
        &artist_id,
        follow,
        unix_now(),
    )
    .await
}

#[tauri::command(rename_all = "camelCase")]
pub(super) async fn spotify_artist_albums(
    app: tauri::AppHandle,
    artist_id: String,
    offset: u32,
) -> Result<ArtistAlbumsPage, String> {
    let state = app.state::<AppState>();
    let display_now = chrono::Local::now();
    let page = browse::artist_albums(
        &state.spotify_session,
        &state.cooldown_store,
        &artist_id,
        offset,
        unix_now(),
        |deadline| provider::format_resume_time(deadline, display_now),
        || {
            (
                state.library.browse_snapshot(None),
                state.spotify_membership.published(),
            )
        },
    )
    .await;
    let _ = emit_spotify_sync_status(&app);
    page
}

#[tauri::command]
pub(super) async fn add_spotify_album(
    app: tauri::AppHandle,
    uri: String,
    name: String,
    artist: String,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    let (provider, mut membership, _grant) =
        actions::membership_edit(&state.spotify_session, &state.spotify_membership).await?;
    let library_owner = state.library.owner();
    actions::save_album_locked(
        provider.as_ref(),
        &mut membership,
        &library_owner,
        &state.cooldown_store,
        &uri,
        &name,
        &artist,
        unix_now(),
    )
    .await
    .map_err(SpotifyActionFailure::into_message)?;
    emit_main(&app, "library-changed", ()).map_err(|error| error.to_string())
}

#[tauri::command]
pub(super) async fn remove_spotify_album(app: tauri::AppHandle, uri: String) -> Result<(), String> {
    let state = app.state::<AppState>();
    let (provider, mut membership, _grant) =
        actions::membership_edit(&state.spotify_session, &state.spotify_membership).await?;
    actions::remove_album(
        provider.as_ref(),
        &mut membership,
        &state.library.owner(),
        &state.cooldown_store,
        uri,
        unix_now,
    )
    .await
    .map_err(SpotifyActionFailure::into_message)?;
    drop(membership);
    drop(_grant);
    emit_main(&app, "library-changed", ()).map_err(|error| error.to_string())
}

#[tauri::command]
pub(super) async fn add_spotify_track(app: tauri::AppHandle, uri: String) -> Result<(), String> {
    add_spotify_tracks(app, vec![uri]).await.map(|_| ())
}

#[tauri::command]
pub(super) async fn add_spotify_tracks(
    app: tauri::AppHandle,
    uris: Vec<String>,
) -> Result<Vec<u64>, String> {
    validate_spotify_track_uris(&uris)?;
    let state = app.state::<AppState>();
    let library_owner = state.library.owner();
    let cached_tracks = state.playlists.cached_library_tracks(&uris);
    let ids = actions::save_tracks(
        &state.spotify_session,
        &state.spotify_membership,
        &library_owner,
        &state.cooldown_store,
        uris,
        cached_tracks,
        unix_now(),
    )
    .await
    .map_err(SpotifyActionFailure::into_message)?;
    emit_main(&app, "library-changed", ()).map_err(|error| error.to_string())?;
    Ok(ids)
}

use retune_app::spotify_actions::validate_spotify_track_uris;

#[tauri::command]
pub(super) async fn remove_spotify_track(app: tauri::AppHandle, uri: String) -> Result<(), String> {
    let state = app.state::<AppState>();
    let (provider, mut membership, _grant) =
        actions::membership_edit(&state.spotify_session, &state.spotify_membership).await?;
    let excluded = actions::remove_track(
        provider.as_ref(),
        &mut membership,
        &state.library.owner(),
        &state.cooldown_store,
        uri,
        unix_now,
    )
    .await
    .map_err(SpotifyActionFailure::into_message)?;
    drop(membership);
    drop(_grant);
    if let Some(id) = excluded {
        state.playback.exclude_track(id).await;
    }
    emit_main(&app, "library-changed", ()).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, sync::Arc, time::Duration};

    use retune_core::model::{AlbumKey, EffectiveRating, Library, NewTrack, Rating, SourceId};
    use retune_spotify::{
        client::{Album, FakeTransport, Image, Page, SimplifiedArtist, SpotifyClient, Track},
        tokens::InMemoryTokenStore,
    };

    use super::{
        album_page_view, commit_sync_state, playback_credentials, prepare_sync_library,
        rating_view, rebase_sync_membership, remember_playback_profile_id,
        required_artist_follow_state, sync_pause, translate_spotify_sync_result,
        validate_spotify_track_uris, web_oauth_tokens, SpotifySession, SPOTIFY_SYNC_ERROR,
        SPOTIFY_SYNC_FAILURE_LOG_CATEGORY,
    };
    use crate::{
        library_state::LibraryState,
        restore_latch::RestoreMutationState,
        spotify_membership::SpotifyMembership,
        store::{
            FsOverlayStore, FsSettingsStore, FsSpotifyLibraryStore, OverlayStore, SaveHook,
            SavedAlbumRecord, Settings, SettingsState, SpotifyLibraryState,
        },
    };

    #[tokio::test]
    #[ignore = "release sync contention audit with durable writes"]
    async fn audit_sync_contention() {
        use std::time::Instant;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let policy = Arc::new(RestoreMutationState::default());
        let mut initial = Library::new();
        let tracks = (0..10_000)
            .map(|i| {
                metadata_track(
                    &format!("spotify:track:{i:022}"),
                    "Genre",
                    "Artist",
                    "Album",
                )
            })
            .collect::<Vec<_>>();
        initial.add_all(tracks.clone());
        let id = initial.tracks()[0].id;
        let saved = SpotifyLibraryState {
            account_id: "account".into(),
            complete: true,
            saved_tracks: tracks.iter().map(|t| (t.uri.clone(), None)).collect(),
            ..Default::default()
        };
        for edits in [0, 10] {
            let mut current = saved.clone();
            for n in 0..edits {
                current
                    .saved_tracks
                    .remove(&format!("spotify:track:{n:022}"));
                current
                    .saved_tracks
                    .insert(format!("spotify:track:new{n}"), Some(20));
            }
            let mut timings = Vec::new();
            for _ in 0..21 {
                let incoming = saved.clone();
                let start = Instant::now();
                let result = rebase_sync_membership(&saved, &current, incoming);
                timings.push(start.elapsed());
                assert_eq!(result, current);
            }
            timings.sort();
            eprintln!("REBASE edits={edits} median={:?}", timings[10]);
        }
        let prefs = Settings {
            spotify_sync_completed: true,
            ..Default::default()
        };
        let overlay = FsOverlayStore::new(path);
        overlay.save(&initial).unwrap();
        FsSpotifyLibraryStore::new(path).save(&saved).unwrap();
        FsSettingsStore::new(path).save(&prefs).unwrap();
        let library = LibraryState::new_with_restore_state(initial, overlay, policy.clone());
        let membership = SpotifyMembership::new_with_restore_state(
            saved.clone(),
            FsSpotifyLibraryStore::new(path),
            policy.clone(),
        );
        let settings = SettingsState::new_with_restore_state(
            prefs,
            FsSettingsStore::new(path),
            policy.clone(),
        );
        let session = SpotifySession::default();
        let mut now = 100;
        for changed in [false, true] {
            let mut samples = [vec![], vec![], vec![], vec![]];
            for n in 0..9 {
                now += 1;
                let mut incoming = tracks.clone();
                if changed {
                    incoming[1].cat = format!("Genre {n}");
                }
                let next = saved.clone();
                let guard = membership.lock().await;
                let token = session.commit_revision(session.revision()).await.unwrap();
                let lock = library.begin_transaction().unwrap();
                let edit = library.clone();
                let enabled = !edit.read_snapshot().tracks()[0].enabled;
                let (tx, rx) = std::sync::mpsc::sync_channel(0);
                let worker = std::thread::spawn(move || {
                    tx.send(()).unwrap();
                    let start = Instant::now();
                    let snapshot = edit.read_snapshot();
                    let read = start.elapsed();
                    drop(snapshot);
                    edit.set_track_enabled(id, enabled).unwrap();
                    (read, start.elapsed())
                });
                rx.recv().unwrap();
                let start = Instant::now();
                let current = library.snapshot();
                let (candidate, next) = tokio::task::spawn_blocking(move || {
                    prepare_sync_library(&current, false, incoming, Some(next))
                })
                .await
                .unwrap()
                .unwrap();
                samples[0].push(start.elapsed());
                let receipt = commit_sync_state(
                    guard,
                    library.clone(),
                    settings.clone(),
                    policy.clone(),
                    path.into(),
                    lock,
                    next.unwrap(),
                    candidate,
                    false,
                    now,
                    None,
                    token,
                    None,
                )
                .await
                .unwrap();
                samples[1].push(start.elapsed());
                assert_eq!(receipt.library_changed, changed);
                let (read, elapsed) = worker.join().unwrap();
                samples[2].push(read);
                samples[3].push(elapsed);
                assert_eq!(library.read_snapshot().tracks()[0].enabled, enabled);
                assert_eq!(
                    FsOverlayStore::new(path).load().unwrap().unwrap(),
                    library.snapshot()
                );
            }
            eprintln!(
                "SYNC changed={changed} prep,total,read,edit {:?}",
                samples.map(|mut s| {
                    s.sort();
                    s[4]
                })
            );
        }
    }

    fn metadata_track(uri: &str, cat: &str, art: &str, alb: &str) -> NewTrack {
        NewTrack {
            uri: uri.into(),
            cat: cat.into(),
            art: art.into(),
            alb: alb.into(),
            name: uri.into(),
            duration: Duration::from_secs(1),
            ..NewTrack::default()
        }
    }

    #[test]
    #[ignore = "release Spotify projection timings"]
    fn audit_spotify_browse() {
        fn measure<T>(label: &str, mut f: impl FnMut() -> T) {
            use std::{hint::black_box, time::Instant};
            black_box(f());
            let mut samples = (0..15)
                .map(|_| {
                    let start = Instant::now();
                    black_box(f());
                    start.elapsed()
                })
                .collect::<Vec<_>>();
            samples.sort();
            eprintln!("BROWSE {label} {:?}", samples[7]);
        }
        let mut library = Library::new();
        library.add_all(
            (0..50000)
                .map(|i| metadata_track(&format!("spotify:track:{i}"), "Rock", "Artist", "Album")),
        );
        let membership = crate::spotify_membership::PublishedMembership::new(SpotifyLibraryState {
            account_id: "account".into(),
            complete: true,
            saved_tracks: library
                .tracks()
                .iter()
                .map(|t| (t.uri.clone(), None))
                .collect(),
            ..Default::default()
        });
        let mut album = spotify_album();
        let page = album.tracks.as_mut().unwrap();
        page.items = (0..12)
            .map(|i| Track {
                uri: format!("spotify:track:{}", 49988 + i),
                name: format!("Song {i}"),
                ..page.items[0].clone()
            })
            .collect();
        album.total_tracks = 12;
        page.total = 12;
        let mut tracks = page
            .items
            .iter()
            .take(10)
            .map(|t| crate::provider::SearchTrack {
                uri: t.uri.clone(),
                name: t.name.clone(),
                artist: "Artist".into(),
                alb: "Album".into(),
                duration_secs: 1,
                image_url: None,
                album_uri: None,
                in_library: false,
            })
            .collect::<Vec<_>>();
        let mut albums = (0..10)
            .map(|i| crate::provider::SearchAlbum {
                uri: format!("spotify:album:{i}"),
                name: format!("Album {i}"),
                artist: "Artist".into(),
                year: None,
                image_url: None,
                album_type: None,
                track_count: 12,
                in_library: false,
            })
            .collect::<Vec<_>>();
        let session = retune_app::library::LibrarySession::new(library.clone());
        let search = |state: &SpotifyLibraryState, albums: &mut [_], tracks: &mut [_]| {
            super::mark_album_membership(&library, state, albums);
            super::browse::mark_track_membership(&session.browse_snapshot(None), state, tracks);
            std::hint::black_box((albums, tracks));
        };
        measure("exact", || {
            search(membership.clone().state(), &mut albums, &mut tracks)
        });
        measure("fallback", || {
            search(&SpotifyLibraryState::default(), &mut albums, &mut tracks)
        });
        measure("album-cold", || {
            super::album_page_view(&library, membership.clone().state(), album.clone())
        });
        for hit in [true, false] {
            if !hit {
                for item in &mut album.tracks.as_mut().unwrap().items {
                    item.uri.push('x');
                }
            }
            measure(if hit { "album-hit" } else { "album-miss" }, || {
                retune_app::spotify_browse::album_page_view(
                    &session.browse_snapshot(None),
                    membership.clone().state(),
                    album.clone(),
                )
            });
        }
    }

    fn spotify_album() -> Album {
        Album {
            id: "album".into(),
            uri: "spotify:album:album".into(),
            name: "Album".into(),
            artists: vec![SimplifiedArtist {
                id: "artist".into(),
                name: "Artist".into(),
            }],
            images: vec![Image {
                url: "cover".into(),
                width: Some(300),
            }],
            release_date: Some("2024-02-03".into()),
            album_type: Some("compilation".into()),
            total_tracks: 2,
            tracks: Some(Page {
                items: vec![
                    Track {
                        uri: "spotify:track:one".into(),
                        name: "One".into(),
                        duration_ms: Some(1_500),
                        track_number: Some(1),
                        disc_number: Some(1),
                        artists: vec![],
                        album: None,
                    },
                    Track {
                        uri: "spotify:track:two".into(),
                        name: "Two".into(),
                        duration_ms: Some(2_500),
                        track_number: Some(2),
                        disc_number: Some(1),
                        artists: vec![],
                        album: None,
                    },
                ],
                next: None,
                skipped: 0,
                total: 2,
            }),
        }
    }

    #[test]
    fn album_page_uses_large_artwork_for_the_header_and_lightbox() {
        let mut album = spotify_album();
        album.images = [64, 640, 300]
            .map(|width| Image {
                url: format!("art-{width}"),
                width: Some(width),
            })
            .to_vec();
        let library = Library::new();
        let membership = SpotifyLibraryState::default();
        assert_eq!(
            album_page_view(&library, &membership, album.clone())
                .image_url
                .as_deref(),
            Some("art-640")
        );
        album.images.retain(|image| image.width != Some(640));
        assert_eq!(
            album_page_view(&library, &membership, album.clone())
                .image_url
                .as_deref(),
            Some("art-300")
        );
        album.images.clear();
        assert_eq!(
            album_page_view(&library, &membership, album).image_url,
            None
        );
    }

    #[test]
    fn hidden_merged_recordings_do_not_supply_stale_album_ids() {
        use retune_core::model::{MergePlayCount, TrackMergeOptions, TrackMergeTarget};
        let mut library = Library::new();
        let ids = ["spotify:track:one", "spotify:track:two"]
            .map(|uri| library.add(metadata_track(uri, "Rock", "Artist", "Album")));
        library
            .merge_tracks(
                &ids,
                TrackMergeTarget::Existing(ids[0]),
                TrackMergeOptions {
                    edit: Default::default(),
                    rating: Rating::new(5),
                    play_count: MergePlayCount::Sum,
                    merged_at: 1,
                },
            )
            .unwrap();
        library.remove_tracks(&ids[..1]).unwrap();
        let mut membership = SpotifyLibraryState {
            account_id: "account".into(),
            complete: true,
            ..Default::default()
        };
        membership.add_saved_track("spotify:track:two".into(), Some(1));
        let page = album_page_view(&library, &membership, spotify_album());
        assert!(!page.content_complete);
        assert!(page
            .tracks
            .iter()
            .all(|track| track.track_id.is_none() && track.rating.is_none()));
        assert!(!page.tracks[0].saved_individually);
        assert!(page.tracks[1].saved_individually);
        library.restore_track("spotify:track:two").unwrap();
        let page = album_page_view(&library, &membership, spotify_album());
        assert!(page
            .tracks
            .iter()
            .all(|track| track.track_id == Some(ids[0].0)));
    }

    #[test]
    fn album_page_resolves_library_ids_ratings_and_completeness() {
        let mut library = Library::new();
        let mut first = metadata_track("spotify:track:one", "Rock", "Artist", "Album");
        first.added_at = Some(42);
        let id = library.add(first);
        library.set_track_rating(id, Rating::new(4)).unwrap();
        library.set_album_rating(
            AlbumKey {
                source: SourceId::Music,
                art: "Artist".into(),
                alb: "Album".into(),
            },
            Rating::new(5),
        );

        let page = album_page_view(&library, &SpotifyLibraryState::default(), spotify_album());

        assert_eq!(page.album_type, "Compilation");
        assert_eq!(page.year.as_deref(), Some("2024"));
        assert_eq!(page.total_duration_secs, 4);
        assert!(!page.saved_album);
        assert!(!page.content_complete);
        assert_eq!(page.added_at, Some(42));
        assert_eq!(page.album_rating, None);
        assert_eq!(page.tracks[0].track_id, Some(id.0));
        assert_eq!(
            page.tracks[0].rating,
            Some(rating_view(EffectiveRating::Explicit(
                Rating::new(4).unwrap()
            )))
        );
        assert_eq!(page.tracks[1].track_id, None);

        library.add(metadata_track(
            "spotify:track:two",
            "Rock",
            "Artist",
            "Album",
        ));
        let page = album_page_view(&library, &SpotifyLibraryState::default(), spotify_album());
        assert!(page.saved_album);
        assert!(page.content_complete);
        assert_eq!(page.album_rating, Some(5));
    }

    #[test]
    fn album_page_resolves_alternate_track_uri_to_retained_overlay() {
        let mut library = Library::new();
        let mut retained = metadata_track("spotify:track:retained", "Rock", "Artist", "Album");
        retained.name = "One".into();
        retained.duration = Duration::from_millis(1_500);
        retained.track_no = Some(1);
        retained.disc_no = Some(1);
        retained.release_date = Some("2024-02-03".into());
        retained.kind = Some("Spotify".into());
        retained.added_at = Some(42);
        let mut hidden = retained.clone();
        hidden.uri = "spotify:track:one".into();
        let hidden = library.add(hidden);
        library.remove_tracks(&[hidden]).unwrap();
        let id = library.add(retained);
        library.set_track_rating(id, Rating::new(4)).unwrap();
        library.add(metadata_track(
            "spotify:track:two",
            "Rock",
            "Artist",
            "Album",
        ));
        library.set_album_rating(
            AlbumKey {
                source: SourceId::Music,
                art: "Artist".into(),
                alb: "Album".into(),
            },
            Rating::new(5),
        );

        let mut album = spotify_album();
        // Explicit removal wins over an identical active recording. A third
        // URI with no user decision may still use the active alternate.
        let original = album_page_view(&library, &SpotifyLibraryState::default(), album.clone());
        assert_eq!(original.tracks[0].track_id, None);
        album.tracks.as_mut().unwrap().items[0].uri = "spotify:track:alternate".into();
        let page = album_page_view(&library, &SpotifyLibraryState::default(), album);

        assert_eq!(page.tracks[0].track_id, Some(id.0));
        assert_eq!(
            page.tracks[0].rating,
            Some(rating_view(EffectiveRating::Explicit(
                Rating::new(4).unwrap()
            )))
        );
        assert!(page.content_complete);
        assert_eq!(page.album_rating, Some(5));
        assert_eq!(page.added_at, Some(42));
    }

    #[test]
    fn artist_follow_failure_remains_unavailable() {
        let error = required_artist_follow_state(
            "artist",
            Err(retune_spotify::Error::Transport("offline".into())),
        )
        .unwrap_err();

        assert!(error.contains("artist"));
        assert!(error.contains("offline"));
    }

    #[test]
    fn spotify_sync_result_translation_is_safe_and_actionable() {
        assert!(translate_spotify_sync_result::<()>(Ok(()), false).is_ok());

        let canary = "response-body-access-token";
        let error = translate_spotify_sync_result::<()>(Err(canary.to_owned()), false).unwrap_err();
        assert!(translate_spotify_sync_result::<()>(Err(canary.to_owned()), true).is_ok());

        assert_eq!(error, SPOTIFY_SYNC_ERROR);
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
    fn album_library_actions_use_only_the_album_uri() {
        assert_eq!(
            super::album_library_uris("spotify:album:album"),
            ["spotify:album:album"]
        );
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

        assert!(error.contains("different Spotify account"));
    }

    #[tokio::test]
    async fn sync_retains_profile_id_for_playback_authorization() {
        let store = InMemoryTokenStore::new(Some(web_oauth_tokens(
            "access".into(),
            "refresh".into(),
            10,
            "scope".into(),
        )));
        let client = SpotifyClient::new("client", FakeTransport::default(), store);

        remember_playback_profile_id(&client, "web-user")
            .await
            .unwrap();

        let cached = client
            .token_store()
            .load()
            .unwrap()
            .unwrap()
            .playback_credentials
            .unwrap();
        assert_eq!(cached.username, "web-user");
        assert!(cached.auth_data.is_empty());
    }

    #[test]
    fn bulk_track_input_accepts_any_number_of_valid_tracks() {
        let uri = format!("spotify:track:{}", "x".repeat(64));
        assert!(validate_spotify_track_uris(&vec![uri; 10_001]).is_ok());
        assert!(
            validate_spotify_track_uris(&[format!("spotify:track:{}", "x".repeat(65))]).is_err()
        );
    }

    #[test]
    fn album_dates_use_the_survivor_discovered_in_this_sync() {
        let mut song = metadata_track("spotify:track:first", "Genre", "Artist", "Album");
        song.added_at = Some(42);
        let mut second = song.clone();
        second.uri = "spotify:track:second".into();
        second.added_at = Some(48);
        let mut album = saved_album("spotify:album:release");
        album.track_uris.push(second.uri.clone());
        album.added_at = None;
        let state = SpotifyLibraryState {
            account_id: "test".into(),
            complete: true,
            saved_albums: BTreeMap::from([(album.uri.clone(), album.into())]),
            ..Default::default()
        };
        let (library, membership) = retune_app::spotify_sync::prepare_sync_library(
            &Library::new(),
            false,
            vec![song, second],
            Some(state),
            || 99,
        )
        .unwrap();
        assert_eq!(library.tracks().len(), 1);
        assert_eq!(
            membership.unwrap().saved_albums["spotify:album:release"].added_at,
            Some(42)
        );
    }

    #[test]
    fn sync_fills_missing_album_dates_through_aliases_and_keeps_known_dates() {
        let mut original = metadata_track("spotify:track:original", "Genre", "Artist", "Album");
        original.added_at = Some(42);
        let mut library = Library::new();
        library.add(original.clone());
        let mut alias = original;
        alias.uri = "spotify:track:alias".into();
        for date in [Some(1), None] {
            let mut album = saved_album("spotify:album:release");
            album.track_uris.push(alias.uri.clone());
            album.added_at = date;
            let state = SpotifyLibraryState {
                saved_albums: BTreeMap::from([(album.uri.clone(), album.into())]),
                ..Default::default()
            };
            let (_, result) =
                prepare_sync_library(&library, false, vec![alias.clone()], Some(state)).unwrap();
            assert_eq!(
                result.unwrap().saved_albums["spotify:album:release"].added_at,
                date.or(Some(42))
            );
        }
    }

    fn saved_album(uri: &str) -> SavedAlbumRecord {
        SavedAlbumRecord {
            uri: uri.into(),
            name: uri.into(),
            artists: vec![],
            release_date: None,
            album_type: None,
            added_at: Some(1),
            track_uris: vec![],
        }
    }

    #[test]
    fn delayed_sync_rebases_explicit_membership_adds_and_removes() {
        let baseline = retune_app::spotify_sync::normalize_sync_baseline(
            SpotifyLibraryState {
                account_id: "legacy-profile-id".into(),
                complete: true,
                saved_tracks: BTreeMap::from([
                    ("spotify:track:kept".into(), Some(1)),
                    ("spotify:track:removed".into(), Some(1)),
                ]),
                saved_albums: BTreeMap::from([
                    (
                        "spotify:album:kept".into(),
                        saved_album("spotify:album:kept").into(),
                    ),
                    (
                        "spotify:album:removed".into(),
                        saved_album("spotify:album:removed").into(),
                    ),
                ]),
            },
            "legacy-profile-id",
            "account",
        );
        assert_eq!(baseline.account_id, "account");
        let mut current = baseline.clone();
        current.saved_tracks.remove("spotify:track:removed");
        current
            .saved_tracks
            .insert("spotify:track:added".into(), Some(2));
        current.saved_albums.remove("spotify:album:removed");
        current.saved_albums.insert(
            "spotify:album:added".into(),
            saved_album("spotify:album:added").into(),
        );
        let mut incoming = baseline.clone();
        incoming
            .saved_tracks
            .insert("spotify:track:remote".into(), Some(3));
        incoming.saved_albums.insert(
            "spotify:album:remote".into(),
            saved_album("spotify:album:remote").into(),
        );

        let rebased = rebase_sync_membership(&baseline, &current, incoming);

        assert_eq!(
            rebased.saved_tracks.keys().cloned().collect::<Vec<_>>(),
            [
                "spotify:track:added",
                "spotify:track:kept",
                "spotify:track:remote"
            ]
        );
        assert_eq!(
            rebased.saved_albums.keys().cloned().collect::<Vec<_>>(),
            [
                "spotify:album:added",
                "spotify:album:kept",
                "spotify:album:remote"
            ]
        );
    }

    #[test]
    fn repeat_sync_requires_both_persisted_data_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        use retune_app::spotify_sync::SyncStore;
        let present = || {
            super::DesktopSyncStore {
                membership: FsSpotifyLibraryStore::new(path),
                dir: path.into(),
                hook: None,
            }
            .files_present()
        };
        assert!(!present());
        FsOverlayStore::new(path).save(&Library::new()).unwrap();
        assert!(!present());
        FsSpotifyLibraryStore::new(path)
            .save(&SpotifyLibraryState::default())
            .unwrap();
        assert!(present());
        std::fs::remove_file(path.join("library.json")).unwrap();
        assert!(!present());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn repeat_sync_releases_edits_before_schedule_io_and_preserves_published_views() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let policy = Arc::new(RestoreMutationState::default());
        let catalog = FsOverlayStore::new(path);
        let mut initial = Library::new();
        initial.add(metadata_track(
            "spotify:track:one",
            "Genre",
            "Artist",
            "Album",
        ));
        catalog.save(&initial).unwrap();
        let library = LibraryState::new_with_restore_state(initial, catalog, policy.clone());
        let member_store = FsSpotifyLibraryStore::new(path);
        let saved = SpotifyLibraryState {
            account_id: "account".into(),
            complete: true,
            ..Default::default()
        };
        member_store.save(&saved).unwrap();
        let membership =
            SpotifyMembership::new_with_restore_state(saved, member_store, policy.clone());
        let prefs = Settings {
            spotify_sync_completed: true,
            ..Default::default()
        };
        let store = FsSettingsStore::new(path);
        store.save(&prefs).unwrap();
        let settings = SettingsState::new_with_restore_state(prefs, store.clone(), policy.clone());
        let session = SpotifySession::default();
        let published = library.read_snapshot();
        let before = membership.published();
        for fail in [true, false] {
            let hook = SaveHook::new(fail);
            store.arm_save(hook.clone());
            let task = tokio::spawn(commit_sync_state(
                membership.lock().await,
                library.clone(),
                settings.clone(),
                policy.clone(),
                path.into(),
                library.begin_transaction().unwrap(),
                membership.snapshot(),
                library.snapshot(),
                false,
                42,
                None,
                session.commit_revision(session.revision()).await.unwrap(),
                None,
            ));
            let reached = tokio::time::timeout(Duration::from_secs(5), async {
                while !hook.is_reached() {
                    tokio::task::yield_now().await;
                }
            })
            .await;
            reached.unwrap();
            hook.wait_until_reached();
            let available = library.begin_transaction().is_ok();
            hook.release();
            let result = task.await.unwrap();
            assert!(available);
            assert_eq!(result.is_err(), fail);
            assert_eq!(settings.snapshot().last_full_sync, (!fail).then_some(42));
            assert_eq!(store.load().unwrap(), Some(settings.snapshot()));
            assert!(Arc::ptr_eq(&published, &library.read_snapshot()));
            assert!(Arc::ptr_eq(&before, &membership.published()));
            assert!(!path.join("spotify-sync-journal.json").exists());
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn cancelled_sync_commit_finishes_atomically_and_reports_invalidation_decision() {
        let directory = tempfile::tempdir().unwrap();
        let restore_mutations = Arc::new(RestoreMutationState::default());
        let before_membership = SpotifyLibraryState::default();
        let after_membership = SpotifyLibraryState {
            account_id: "account".into(),
            complete: true,
            ..SpotifyLibraryState::default()
        };
        let before_library = Library::new();
        let mut after_library = Library::new();
        after_library.add(metadata_track(
            "spotify:track:new",
            "Artist",
            "Artist",
            "Album",
        ));
        let before_settings = Settings::default();
        FsSpotifyLibraryStore::new(directory.path())
            .save(&before_membership)
            .unwrap();
        FsOverlayStore::new(directory.path())
            .save(&before_library)
            .unwrap();
        FsSettingsStore::new(directory.path())
            .save(&before_settings)
            .unwrap();
        let membership = SpotifyMembership::new_with_restore_state(
            before_membership,
            FsSpotifyLibraryStore::new(directory.path()),
            Arc::clone(&restore_mutations),
        );
        let library = LibraryState::new_with_restore_state(
            before_library,
            FsOverlayStore::new(directory.path()),
            Arc::clone(&restore_mutations),
        );
        let settings = SettingsState::new_with_restore_state(
            before_settings,
            FsSettingsStore::new(directory.path()),
            Arc::clone(&restore_mutations),
        );
        let session = SpotifySession::default();
        let hook = SaveHook::new(false);
        let task = tokio::spawn(commit_sync_state(
            membership.lock().await,
            library.clone(),
            settings.clone(),
            Arc::clone(&restore_mutations),
            directory.path().to_owned(),
            library.begin_transaction().unwrap(),
            after_membership.clone(),
            after_library.clone(),
            false,
            42,
            None,
            session.commit_revision(session.revision()).await.unwrap(),
            Some((1, Arc::clone(&hook))),
        ));
        while !hook.is_reached() {
            tokio::task::yield_now().await;
        }
        hook.wait_until_reached();
        task.abort();
        hook.release();

        tokio::time::timeout(Duration::from_secs(2), async {
            while library.snapshot() != after_library {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(membership.snapshot(), after_membership);
        assert!(settings.snapshot().spotify_sync_completed);
        assert_eq!(
            FsOverlayStore::new(directory.path()).load().unwrap(),
            Some(after_library.clone())
        );
        assert!(!directory.path().join("spotify-sync-journal.json").exists());

        let mut changed_again = after_library;
        changed_again.add(metadata_track(
            "spotify:track:second",
            "Artist",
            "Artist",
            "Album",
        ));
        let receipt = commit_sync_state(
            membership.lock().await,
            library.clone(),
            settings.clone(),
            restore_mutations,
            directory.path().to_owned(),
            library.begin_transaction().unwrap(),
            after_membership,
            changed_again,
            false,
            43,
            None,
            session.commit_revision(session.revision()).await.unwrap(),
            None,
        )
        .await
        .unwrap();
        assert!(
            receipt.library_changed,
            "committed library change must invalidate"
        );
    }
}
