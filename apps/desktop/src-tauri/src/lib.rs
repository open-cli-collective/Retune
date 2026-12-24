mod diagnostics;
mod external_links;
mod lastfm;
mod lastfm_import;
mod library_commands;
mod library_track_commands;
mod main_events;
mod media_keys;
use retune_app::playback;
pub(crate) use retune_app::{
    fixture, restore_latch, spotify_provider as provider,
    startup::{self, StartupFiles},
    store, unix_now,
};
mod playback_commands;
use retune_app::playback_resources;
mod playlist_commands;
mod settings_commands;
mod spotify_commands;
mod spotify_membership;

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    },
    time::Duration,
};

use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine};
use retune_app::artwork::{authorized_local_artwork_path, LocalArtworkCache};

use playback::PlayerStateEvent;
#[cfg(test)]
use provider::SyncBatch;
use retune_core::model::Library;
#[cfg(test)]
use retune_core::model::{AlbumKey, Rating, SourceId};
#[cfg(test)]
use retune_spotify::client::{Album, Track as SpotifyTrack};
use retune_spotify::client::{HttpTransport, SpotifyClient, Transport};
#[cfg(test)]
use spotify_commands::{
    artist_albums_outcome, mark_album_membership, mark_track_membership, record_full_sync,
    SyncProgressState,
};
#[cfg(test)]
use spotify_commands::{
    spotify_item_link, spotify_track_destination, SpotifyDestination, SpotifyNavigation,
    SpotifyOpenTarget,
};
#[cfg(test)]
use store::{OverlayStore, SpotifyLibraryState};
use store::{Settings, Theme};
use tauri::{
    menu::{CheckMenuItem, CheckMenuItemBuilder, MenuBuilder, MenuItemBuilder, SubmenuBuilder},
    Emitter, Manager,
};
use tauri_plugin_opener::OpenerExt;

type SpotifyProvider = SpotifyClient<HttpTransport>;
use retune_app::services::{AppEvent, Background, BackupImport, ConnectionState, Host, Services};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ExitAction {
    StartDrain,
    WaitForDrain,
    Allow,
}

fn exit_action(state: &AtomicU8) -> ExitAction {
    loop {
        match state.load(Ordering::Acquire) {
            0 => {
                if state
                    .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    return ExitAction::StartDrain;
                }
            }
            1 => return ExitAction::WaitForDrain,
            _ => return ExitAction::Allow,
        }
    }
}

/// The shared services plus what only a windowed app has.
struct AppState {
    services: Arc<Services>,
    menu_checks: Option<MenuChecks>,
    main_events: main_events::MainEventSink,
    media_keys: media_keys::MediaKeys,
    shutdown_state: AtomicU8,
}

impl std::ops::Deref for AppState {
    type Target = Services;
    fn deref(&self) -> &Services {
        &self.services
    }
}

#[cfg(test)]
impl std::ops::DerefMut for AppState {
    fn deref_mut(&mut self) -> &mut Services {
        Arc::get_mut(&mut self.services).expect("test services are not shared yet")
    }
}

/// Maps shared events to windows, menus and system media controls.
fn show_event(app: &tauri::AppHandle, event: AppEvent) -> Result<(), String> {
    // A service may report while the state is still being built.
    let Some(state) = app.try_state::<AppState>() else {
        return Ok(());
    };
    let text = |error: tauri::Error| error.to_string();
    let send = |event| emit_main_event(app, event).map_err(text);
    match event {
        AppEvent::LibraryChanged => emit_main(app, "library-changed", ()).map_err(text),
        AppEvent::PlaylistsChanged => emit_main(app, "playlists-changed", ()).map_err(text),
        AppEvent::SettingsChanged(theme) => settings_commands::emit_settings_changed(app, theme),
        AppEvent::ConnectionChanged(connection) => {
            if let Some(menu_checks) = &state.menu_checks {
                menu_checks.sync_connection(&connection).map_err(text)?;
            }
            emit_main(app, "connection-changed", ()).map_err(text)
        }
        AppEvent::SyncStatusChanged => {
            emit_main(app, "spotify-sync-status-changed", ()).map_err(text)
        }
        AppEvent::SyncProgress(message) => emit_main(app, "sync-progress", message).map_err(text),
        AppEvent::SyncProgressCount(count) => {
            emit_main(app, "sync-progress-count", count).map_err(text)
        }
        AppEvent::SyncFailed => send(main_events::MainEvent::SpotifySyncError),
        AppEvent::LastfmChanged => {
            for window in ["main", "preferences", "lastfm-importer"] {
                let _ = app.emit_to(window, "lastfm-changed", ());
            }
            Ok(())
        }
        AppEvent::ImportChanged => lastfm_import::commands::emit_import_invalidated(app),
        AppEvent::ImportApplyFinished(result) => {
            lastfm_import::commands::emit_apply_finished(app, result)
        }
        AppEvent::Player(event) => {
            let sent = send(main_events::MainEvent::PlayerState(event.clone()));
            if state.media_keys.update(&event) && event.uri.is_some() {
                tauri::async_runtime::spawn(publish_media_artwork(app.clone(), event));
            }
            sent
        }
        AppEvent::PlaybackAuthorizationRequired(prompt) => send(
            main_events::MainEvent::PlaybackAuthorizationRequired(prompt),
        ),
        AppEvent::LocalImportStarted => emit_main(app, "local-import-started", ()).map_err(text),
        AppEvent::LocalImportFailed => emit_main(app, "local-import-failed", ()).map_err(text),
        AppEvent::LocalImportComplete(summary) => {
            send(main_events::MainEvent::LocalImportComplete(summary))
        }
        AppEvent::Notice(notice) => send(main_events::MainEvent::StartupNotice(notice)),
        AppEvent::OperationError(error) => send(main_events::MainEvent::OperationError(error)),
        AppEvent::OperationRecovered => send(main_events::MainEvent::OperationRecovered),
    }
}

#[cfg(test)]
pub(crate) fn test_app_state(
    app_data_dir: impl AsRef<std::path::Path>,
    library: Library,
    spotify_library: SpotifyLibraryState,
    lastfm: Arc<lastfm::Service>,
    lastfm_import: Arc<retune_app::lastfm::importer::Service>,
) -> AppState {
    AppState {
        services: Arc::new(Services::for_test(
            app_data_dir,
            library,
            spotify_library,
            lastfm,
            lastfm_import,
        )),
        menu_checks: None,
        main_events: main_events::MainEventSink::default(),
        media_keys: media_keys::MediaKeys::disabled(),
        shutdown_state: AtomicU8::new(0),
    }
}

struct MenuChecks {
    zebra: CheckMenuItem<tauri::Wry>,
    theme_system: CheckMenuItem<tauri::Wry>,
    theme_light: CheckMenuItem<tauri::Wry>,
    theme_dark: CheckMenuItem<tauri::Wry>,
    account_status: tauri::menu::MenuItem<tauri::Wry>,
    connect: tauri::menu::MenuItem<tauri::Wry>,
    disconnect: tauri::menu::MenuItem<tauri::Wry>,
}

impl MenuChecks {
    fn sync(&self, settings: &Settings) -> tauri::Result<()> {
        self.zebra.set_checked(settings.zebra)?;
        self.theme_system
            .set_checked(settings.theme == Theme::System)?;
        self.theme_light
            .set_checked(settings.theme == Theme::Light)?;
        self.theme_dark.set_checked(settings.theme == Theme::Dark)
    }

    fn sync_connection(&self, connection: &ConnectionState) -> tauri::Result<()> {
        self.account_status.set_text(if connection.needs_reauth {
            "Reconnect required"
        } else if connection.connected {
            "Connected"
        } else {
            "Not connected"
        })?;
        self.connect
            .set_enabled(!connection.connected || connection.needs_reauth)?;
        self.disconnect.set_enabled(connection.connected)
    }
}

#[tauri::command]
async fn finish_lastfm(state: tauri::State<'_, AppState>) -> Result<lastfm::LastFmState, String> {
    state.services.finish_lastfm().await
}

#[tauri::command]
async fn disconnect_lastfm(app: tauri::AppHandle) -> Result<lastfm::LastFmState, String> {
    let state = app.state::<AppState>();
    state.lastfm.disconnect().await
}

pub(crate) fn emit_main<R: tauri::Runtime, S: serde::Serialize + Clone>(
    app: &tauri::AppHandle<R>,
    event: &str,
    payload: S,
) -> tauri::Result<()> {
    app.emit_to("main", event, payload)
}

fn provider_from(state: &AppState) -> Result<Arc<SpotifyProvider>, String> {
    state.provider()
}

fn track_id(uri: &str) -> Option<&str> {
    provider::spotify_id(uri, "track").ok()
}

#[cfg(test)]
use retune_app::spotify_actions::album_id;

async fn resolve_track_artwork<T: Transport>(
    client: Option<&SpotifyClient<T>>,
    cache: &LocalArtworkCache,
    local_path: Result<Option<PathBuf>, String>,
    uri: &str,
    min_width: u32,
) -> Result<Option<String>, String> {
    let local_cache = cache.clone();
    let local_uri = uri.to_owned();
    resolve_track_artwork_with(client, local_path, uri, min_width, move |path| {
        local_cache
            .read(&local_uri, &path, min_width)
            .and_then(|artwork| artwork.map(local_artwork_data_url).transpose())
    })
    .await
}

async fn resolve_track_artwork_with<T, F>(
    client: Option<&SpotifyClient<T>>,
    local_path: Result<Option<PathBuf>, String>,
    uri: &str,
    min_width: u32,
    read_local: F,
) -> Result<Option<String>, String>
where
    T: Transport,
    F: FnOnce(PathBuf) -> Result<Option<String>, String> + Send + 'static,
{
    let local_path = local_path?;
    let id = local_path.is_none().then(|| track_id(uri)).flatten();
    if local_path.is_none() && id.is_none() {
        return Ok(None);
    }
    let artwork = if let Some(path) = local_path {
        tauri::async_runtime::spawn_blocking(move || read_local(path))
            .await
            .map_err(|error| error.to_string())??
    } else {
        let client = client.ok_or_else(|| "Connect to Spotify to load artwork.".to_string())?;
        retune_app::artwork::spotify_cover(
            client,
            id.expect("validated Spotify track URI"),
            min_width,
        )
        .await
    };
    Ok(artwork)
}

fn local_artwork_data_url(artwork: retune_audio::Artwork) -> Result<String, String> {
    let mime = artwork
        .mime
        .as_deref()
        .unwrap_or("application/octet-stream");
    let mut data_url = String::with_capacity(13 + mime.len() + artwork.bytes.len().div_ceil(3) * 4);
    data_url.push_str("data:");
    data_url.push_str(mime);
    data_url.push_str(";base64,");
    BASE64_STANDARD.encode_string(&artwork.bytes, &mut data_url);
    Ok(data_url)
}

pub(crate) async fn publish_media_artwork(app: tauri::AppHandle, event: PlayerStateEvent) {
    let state = app.state::<AppState>();
    let provider = provider_from(&state).ok();
    let local_path = authorized_local_artwork_path(
        &state.library.lock().expect("library mutex poisoned"),
        event.uri.as_deref().unwrap_or_default(),
    )
    .ok()
    .flatten();
    let Ok(Some(url)) = resolve_track_artwork(
        provider.as_deref(),
        &state.local_artwork_cache,
        Ok(local_path),
        event.uri.as_deref().unwrap_or_default(),
        300,
    )
    .await
    else {
        return;
    };
    state.media_keys.update_artwork(&event, &url);
}

fn initial_library(debug: bool) -> Library {
    if debug {
        fixture::library()
    } else {
        Library::new()
    }
}

fn import_local_paths(app: &tauri::AppHandle, paths: Vec<PathBuf>) {
    let services = Arc::clone(&app.state::<AppState>().services);
    // Results and errors reach the window as events.
    tauri::async_runtime::spawn(async move { services.import_local_files(paths).await });
}

fn import_local_files(app: &tauri::AppHandle) {
    let handle = app.clone();
    app.dialog()
        .file()
        .add_filter(
            "Audio",
            &[
                "aac", "aif", "aiff", "flac", "m4a", "mp3", "mp4", "oga", "ogg", "opus", "wav",
                "webm",
            ],
        )
        .pick_files(move |paths| {
            let Some(paths) = paths else { return };
            let paths = paths
                .into_iter()
                .map(|path| path.into_path().map_err(|error| error.to_string()))
                .collect::<Result<Vec<_>, _>>();
            match paths {
                Ok(paths) => import_local_paths(&handle, paths),
                Err(error) => {
                    notify_error(&handle, error);
                    let _ = emit_main(&handle, "local-import-failed", ());
                }
            }
        });
}

fn export_library(app: &tauri::AppHandle) {
    let handle = app.clone();
    app.dialog()
        .file()
        .set_file_name("Retune Library.json")
        .add_filter("Retune Library", &["json"])
        .save_file(move |path| {
            let Some(path) = path else { return };
            tauri::async_runtime::spawn(async move {
                let services = Arc::clone(&handle.state::<AppState>().services);
                let result = match path.into_path() {
                    Ok(path) => services.export_backup(path).await,
                    Err(error) => Err(error.to_string()),
                };
                if let Err(error) = result {
                    services.notify_error(error);
                }
            });
        });
}

fn import_library(app: &tauri::AppHandle, replace: bool) {
    let handle = app.clone();
    app.dialog()
        .file()
        .add_filter("Retune Library", &["json", "json.gz", "gz"])
        .pick_file(move |path| {
            let Some(path) = path else { return };
            tauri::async_runtime::spawn(async move {
                let services = Arc::clone(&handle.state::<AppState>().services);
                let backup = match path.into_path() {
                    Ok(path) => services.read_backup(path, replace).await,
                    Err(error) => Err(error.to_string()),
                };
                match backup {
                    Ok(backup) if backup.replaces_library() => {
                        let confirmed = handle.clone();
                        handle
                            .dialog()
                            .message("Replace your library? This cannot be undone.")
                            .buttons(MessageDialogButtons::OkCancelCustom(
                                "Replace".into(),
                                "Cancel".into(),
                            ))
                            .show(move |replace| {
                                if replace {
                                    tauri::async_runtime::spawn(apply_backup(confirmed, backup));
                                }
                            });
                    }
                    Ok(backup) => apply_backup(handle, backup).await,
                    Err(error) => services.notify_error(error),
                }
            });
        });
}

async fn apply_backup(app: tauri::AppHandle, backup: BackupImport) {
    let state = app.state::<AppState>();
    if let Err(error) = state.services.apply_backup(backup).await {
        state.notify_error(error);
        return;
    }
    if let Some(menu_checks) = &state.menu_checks {
        if let Err(error) = menu_checks.sync(&state.settings.shared()) {
            log::warn!("Could not refresh restored settings: {error}");
        }
    }
}

fn import_local_folder(app: &tauri::AppHandle) {
    let handle = app.clone();
    app.dialog().file().pick_folder(move |path| {
        let Some(path) = path else { return };
        match path.into_path() {
            Ok(path) => import_local_paths(&handle, vec![path]),
            Err(error) => {
                notify_error(&handle, error.to_string());
                let _ = emit_main(&handle, "local-import-failed", ());
            }
        }
    });
}

fn handle_local_drag_event(app: &tauri::AppHandle, label: &str, event: &tauri::WindowEvent) {
    if label != "main" || app.try_state::<AppState>().is_none() {
        return;
    }
    let tauri::WindowEvent::DragDrop(event) = event else {
        return;
    };
    match event {
        // Drags that start inside the window carry no file paths.
        tauri::DragDropEvent::Enter { paths, .. } if !paths.is_empty() => {
            let _ = app.emit_to("main", "local-drag-changed", true);
        }
        tauri::DragDropEvent::Drop { paths, .. } => {
            let _ = app.emit_to("main", "local-drag-changed", false);
            if !paths.is_empty() {
                import_local_paths(app, paths.clone());
            }
        }
        tauri::DragDropEvent::Leave => {
            let _ = app.emit_to("main", "local-drag-changed", false);
        }
        tauri::DragDropEvent::Over { .. } => {}
        _ => {}
    }
}

fn install_file_menu(app: &tauri::AppHandle, settings: &Settings) -> tauri::Result<MenuChecks> {
    let preferences = MenuItemBuilder::with_id("preferences", "Preferences…")
        .accelerator("CmdOrCtrl+,")
        .build(app)?;
    let app_menu = SubmenuBuilder::new(app, "Retune")
        .item(&preferences)
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .quit()
        .build()?;
    let window_menu = SubmenuBuilder::new(app, "Window")
        .minimize()
        .maximize()
        .separator()
        .close_window()
        .build()?;
    let get_info = MenuItemBuilder::with_id("get_info", "Get Info")
        .accelerator("CmdOrCtrl+I")
        .build(app)?;
    let file = SubmenuBuilder::new(app, "File")
        .text("setup_library", "Set Up Library…")
        .separator()
        .item(&get_info)
        .separator()
        .text("sync_spotify", "Sync from Spotify")
        .separator()
        .text("add_local_files", "Add Local Files…")
        .text("add_local_folder", "Add Local Folder…")
        .separator()
        .text("export_library", "Export Library…")
        .separator()
        .text("restore_library", "Restore Library…")
        .text("merge_library", "Merge Library…")
        .build()?;
    let edit = SubmenuBuilder::new(app, "Edit")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;
    let zoom_in = MenuItemBuilder::with_id("zoom_in", "Zoom In")
        .accelerator("CmdOrCtrl+=")
        .build(app)?;
    let zoom_out = MenuItemBuilder::with_id("zoom_out", "Zoom Out")
        .accelerator("CmdOrCtrl+-")
        .build(app)?;
    let actual_size = MenuItemBuilder::with_id("actual_size", "Actual Size")
        .accelerator("CmdOrCtrl+0")
        .build(app)?;
    let zebra = CheckMenuItemBuilder::with_id("toggle_zebra", "Toggle Zebra Striping")
        .checked(settings.zebra)
        .build(app)?;
    let browser = MenuItemBuilder::with_id("toggle_browser", "Show/Hide Column Browser")
        .accelerator("CmdOrCtrl+B")
        .build(app)?;
    let theme_system = CheckMenuItemBuilder::with_id("theme_system", "System")
        .checked(settings.theme == Theme::System)
        .build(app)?;
    let theme_light = CheckMenuItemBuilder::with_id("theme_light", "Light")
        .checked(settings.theme == Theme::Light)
        .build(app)?;
    let theme_dark = CheckMenuItemBuilder::with_id("theme_dark", "Dark")
        .checked(settings.theme == Theme::Dark)
        .build(app)?;
    let theme = SubmenuBuilder::new(app, "Theme")
        .items(&[&theme_system, &theme_light, &theme_dark])
        .build()?;
    let view = SubmenuBuilder::new(app, "View")
        .items(&[&zoom_in, &zoom_out, &actual_size])
        .separator()
        .item(&theme)
        .item(&browser)
        .item(&zebra)
        .build()?;
    let controls = SubmenuBuilder::new(app, "Controls")
        .text("play_pause", "Play/Pause\tSpace")
        .text("previous", "Previous")
        .text("next", "Next")
        .build()?;
    let connect = MenuItemBuilder::with_id("connect_spotify", "Connect to Spotify…").build(app)?;
    let disconnect = MenuItemBuilder::with_id("disconnect_spotify", "Disconnect").build(app)?;
    let account_status = MenuItemBuilder::with_id("spotify_status", "Not connected")
        .enabled(false)
        .build(app)?;
    let account = SubmenuBuilder::new(app, "Account")
        .items(&[&connect, &disconnect])
        .separator()
        .item(&account_status)
        .build()?;
    let help = SubmenuBuilder::new(app, "Help")
        .text("about_retune", "About Retune")
        .build()?;
    let menu = MenuBuilder::new(app).items(&[
        &app_menu,
        &file,
        &edit,
        &view,
        &controls,
        &account,
        &window_menu,
    ]);
    let menu = menu.item(&help).build()?;
    app.set_menu(menu)?;
    app.on_menu_event(|app, event| {
        if app.try_state::<AppState>().is_none() {
            return;
        }
        match event.id().as_ref() {
            "get_info" => {
                let _ = emit_main(app, "get-info", ());
            }
            "setup_library" => {
                let _ = emit_main(app, "open-setup", ());
            }
            "add_local_files" => import_local_files(app),
            "add_local_folder" => import_local_folder(app),
            "export_library" => export_library(app),
            "restore_library" => import_library(app, true),
            "merge_library" => import_library(app, false),
            "sync_spotify" => {
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    let services = Arc::clone(&handle.state::<AppState>().services);
                    if services.sync_spotify().await.is_err() {
                        let _ = services.emit(AppEvent::SyncFailed);
                    }
                });
            }
            "connect_spotify" => {
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = spotify_commands::connect_spotify(handle.clone()).await {
                        notify_error(&handle, error);
                    }
                });
            }
            "disconnect_spotify" => {
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = spotify_commands::disconnect_spotify(handle.clone()).await {
                        notify_error(&handle, error);
                    }
                });
            }
            "about_retune" => {
                app.dialog()
                    .message(format!(
                        "Retune {}\n\nOverlay edits stay local",
                        app.package_info().version
                    ))
                    .title("About Retune")
                    .show(|_| {});
            }
            "preferences" => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = settings_commands::open_preferences(app.clone()).await {
                        notify_error(&app, error);
                    }
                });
            }
            "zoom_in" | "zoom_out" | "actual_size" | "toggle_zebra" | "toggle_browser"
            | "theme_system" | "theme_light" | "theme_dark" => {
                let _ = emit_main(app, "view-action", event.id().as_ref());
            }
            "play_pause" | "previous" | "next" => {
                let _ = emit_main(app, "player-action", event.id().as_ref());
            }
            _ => {}
        }
    });
    Ok(MenuChecks {
        zebra,
        theme_system,
        theme_light,
        theme_dark,
        account_status,
        connect,
        disconnect,
    })
}

fn notify_error(app: &tauri::AppHandle, error: String) {
    app.state::<AppState>().notify_error(error);
}

pub(crate) fn emit_main_event<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    event: main_events::MainEvent,
) -> tauri::Result<()> {
    let state = app.state::<AppState>();
    if let main_events::MainEvent::PlayerState(player) = &event {
        if let Some(snapshot) = state.main_events.update_importer_playback(player) {
            let _ = app.emit_to("lastfm-importer", "lastfm-import-playback", snapshot);
        }
    }
    state.main_events.send(event)
}

async fn start_startup_load(app_data_dir: PathBuf) -> Result<StartupFiles, String> {
    tauri::async_runtime::spawn_blocking(move || {
        load_startup_files(app_data_dir).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

async fn await_startup(
    mut ready: tokio::sync::watch::Receiver<Option<Result<(), String>>>,
) -> Result<(), String> {
    ready
        .wait_for(Option::is_some)
        .await
        .map_err(|_| "Startup task ended before initialization completed.".to_string())?
        .clone()
        .unwrap()
}

fn load_startup_files(
    app_data_dir: PathBuf,
) -> Result<StartupFiles, Box<dyn std::error::Error + Send + Sync>> {
    startup::load(&app_data_dir, || initial_library(cfg!(debug_assertions)))
}

fn finish_startup(
    app: &tauri::AppHandle,
    app_data_dir: PathBuf,
    files: StartupFiles,
) -> Result<(), Box<dyn std::error::Error>> {
    let menu_checks = install_file_menu(app, &files.settings)?;
    menu_checks.sync_connection(&ConnectionState::from_tokens(None))?;
    let event_app = app.clone();
    let opener = app.clone();
    let services = Services::open(
        &app_data_dir,
        files,
        Host {
            version: env!("CARGO_PKG_VERSION").into(),
            development_credentials: cfg!(any(debug_assertions, feature = "dev-token-store")),
            lastfm: lastfm::credentials_from(
                option_env!("RETUNE_LASTFM_API_KEY"),
                option_env!("RETUNE_LASTFM_SHARED_SECRET"),
            ),
            events: Arc::new(move |event| show_event(&event_app, event)),
            open_url: Arc::new(move |url| {
                opener
                    .opener()
                    .open_url(url, None::<String>)
                    .map_err(|error| error.to_string())
            }),
        },
    )
    .map_err(|error| error as Box<dyn std::error::Error>)?;
    let media_control_app = app.clone();
    let media_keys = media_keys::MediaKeys::spawn(app, move |control| {
        let app = media_control_app.clone();
        tauri::async_runtime::spawn(async move {
            if app.try_state::<AppState>().is_none() {
                return;
            }
            if let Err(error) = playback_commands::handle_media_control(&app, control).await {
                notify_error(&app, error);
            }
        });
    });
    app.manage(library_commands::BrowseRevision::startup(
        services
            .take_initial_music()
            .expect("the first view is reserved once"),
    ));
    app.manage(AppState {
        services: Arc::clone(&services),
        menu_checks: Some(menu_checks),
        main_events: main_events::MainEventSink::default(),
        media_keys,
        shutdown_state: AtomicU8::new(0),
    });
    // Events reach the windows from here on.
    services.start(Background::Full);
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    retune_app::tasks::use_runtime(tauri::async_runtime::handle().inner().clone());
    let builder = tauri::Builder::default();
    // Retune installs its own menu as soon as settings are available. Avoid
    // making AppKit initialize a temporary Edit menu during window creation.
    #[cfg(target_os = "macos")]
    let builder = builder.enable_macos_default_menu(false);
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
    }));
    let builder = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init());
    #[cfg(all(desktop, not(test)))]
    let builder = builder.plugin(
        tauri_plugin_window_state::Builder::default()
            .with_denylist(&["lastfm-importer", "preferences"])
            .with_state_flags(
                tauri_plugin_window_state::StateFlags::SIZE
                    | tauri_plugin_window_state::StateFlags::POSITION
                    | tauri_plugin_window_state::StateFlags::MAXIMIZED,
            )
            .build(),
    );
    let (startup_completion, startup_ready) = tokio::sync::watch::channel(None);
    let invoke_ready = startup_ready.clone();
    let commands: Arc<dyn Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync> =
        Arc::new(tauri::generate_handler![
            library_commands::browse,
            library_commands::set_library_display_order,
            library_commands::metadata_values,
            library_commands::genre_values,
            library_commands::click_track_star,
            library_commands::set_track_enabled,
            library_commands::set_album_rating,
            library_commands::get_track,
            library_track_commands::get_track_merge,
            library_track_commands::merge_library_tracks,
            library_track_commands::undo_track_merge,
            library_track_commands::remove_retune_tracks,
            library_track_commands::removed_retune_tracks,
            library_track_commands::restore_retune_track,
            library_commands::edit_track,
            library_commands::set_track_infos,
            main_events::subscribe_main_events,
            main_events::unsubscribe_main_events,
            settings_commands::get_settings,
            settings_commands::open_preferences,
            settings_commands::audio_cache_usage,
            settings_commands::clear_audio_cache,
            settings_commands::get_appearance,
            settings_commands::update_settings,
            spotify_commands::connection_state,
            spotify_commands::connect_spotify,
            spotify_commands::authorize_spotify_playback,
            spotify_commands::disconnect_spotify,
            spotify_commands::sync_from_spotify,
            spotify_commands::spotify_sync_status,
            spotify_commands::spotify_search,
            spotify_commands::spotify_album_page,
            spotify_commands::spotify_artist_page,
            spotify_commands::spotify_artist_following,
            spotify_commands::spotify_follow_artist,
            spotify_commands::spotify_artist_albums,
            spotify_commands::add_spotify_album,
            spotify_commands::remove_spotify_album,
            spotify_commands::add_spotify_track,
            spotify_commands::add_spotify_tracks,
            spotify_commands::remove_spotify_track,
            playlist_commands::playlists_list,
            playlist_commands::discover_shadow_playlists,
            playlist_commands::shadow_playlist,
            playlist_commands::stop_shadowing_playlist,
            playlist_commands::refresh_shadow_playlists,
            playlist_commands::open_spotify_playlist,
            playlist_commands::resolve_spotify_track_destination,
            playlist_commands::reorder_playlists,
            playlist_commands::playlist_unfollow,
            playlist_commands::playlist_create,
            playlist_commands::playlist_tracks,
            playlist_commands::playlist_add,
            playlist_commands::playlist_add_album,
            playlist_commands::playlist_reorder,
            playlist_commands::playlist_remove,
            playback_commands::preload_player_step,
            playback_commands::preload_library_track,
            playback_commands::preload_playlist_track,
            playback_commands::play_tracks,
            playback_commands::pending_playback,
            playback_commands::player_toggle,
            playback_commands::player_next,
            playback_commands::player_prev,
            playback_commands::player_seek,
            playback_commands::player_set_volume,
            playback_commands::set_repeat,
            playback_commands::set_shuffle,
            spotify_commands::track_artwork,
            lastfm::lastfm_state,
            lastfm::connect_lastfm,
            finish_lastfm,
            disconnect_lastfm,
            lastfm_import::commands::open_lastfm_importer,
            lastfm_import::commands::lastfm_import_state,
            lastfm_import::commands::lastfm_import_queue,
            lastfm_import::commands::lastfm_import_page,
            lastfm_import::commands::lastfm_import_combine_batches,
            lastfm_import::commands::lastfm_import_rename_batch,
            lastfm_import::commands::start_lastfm_import,
            lastfm_import::commands::sync_lastfm_plays,
            lastfm_import::commands::lastfm_sync_status,
            lastfm_import::commands::lastfm_import_review,
            lastfm_import::commands::lastfm_import_options,
            lastfm_import::commands::lastfm_import_count_mode,
            lastfm_import::commands::lastfm_import_search_terms,
            lastfm_import::commands::lastfm_import_select_match,
            lastfm_import::commands::lastfm_import_select_matches,
            lastfm_import::commands::lastfm_import_collection_search_albums,
            lastfm_import::commands::lastfm_import_collection_preview_album,
            lastfm_import::commands::lastfm_import_collection_add_album,
            lastfm_import::commands::lastfm_import_collection_remove_album,
            lastfm_import::commands::lastfm_import_collection_set_album_import,
            lastfm_import::commands::lastfm_import_activate_collection,
            main_events::lastfm_import_play_track,
            main_events::lastfm_import_playback,
            lastfm_import::commands::lastfm_import_change_track,
            lastfm_import::commands::lastfm_import_change_album,
            lastfm_import::commands::lastfm_import_apply,
            lastfm_import::commands::lastfm_import_retry_apply,
            lastfm_import::commands::lastfm_import_prepare_accept_all,
            lastfm_import::commands::lastfm_import_accept_all,
            diagnostics::load_diagnostics,
            diagnostics::email_diagnostics,
            external_links::open_external_destination
        ]);
    let app = builder
        .invoke_handler(move |invoke| {
            let readiness = invoke_ready.borrow().clone();
            if let Some(result) = readiness {
                return match result {
                    Ok(()) => commands(invoke),
                    Err(error) => {
                        invoke
                            .resolver
                            .reject(format!("Retune could not start: {error}"));
                        true
                    }
                };
            }
            let ready = invoke_ready.clone();
            let commands = Arc::clone(&commands);
            tauri::async_runtime::spawn(async move {
                match await_startup(ready).await {
                    Ok(()) => {
                        let resolver = invoke.resolver.clone();
                        if !commands(invoke) {
                            resolver.reject("Unknown Retune command");
                        }
                    }
                    Err(error) => invoke
                        .resolver
                        .reject(format!("Retune could not start: {error}")),
                }
            });
            true
        })
        .setup(move |app| {
            app.handle().plugin(
                tauri_plugin_log::Builder::default()
                    .level(log::LevelFilter::Info)
                    .max_file_size(5_000_000)
                    .timezone_strategy(tauri_plugin_log::TimezoneStrategy::UseLocal)
                    .build(),
            )?;
            log::info!(
                target: diagnostics::LOG_TARGET,
                "{}",
                diagnostics::SESSION_START_MARKER
            );
            let app_data_dir = app.path().app_data_dir()?;
            let handle = app.handle().clone();
            let completion = startup_completion.clone();
            tauri::async_runtime::spawn(async move {
                match start_startup_load(app_data_dir.clone()).await {
                    Ok(files) => {
                        let main_handle = handle.clone();
                        let main_completion = completion.clone();
                        if let Err(error) = handle.run_on_main_thread(move || {
                            let result = finish_startup(&main_handle, app_data_dir, files)
                                .map_err(|error| error.to_string());
                            main_completion.send_replace(Some(result));
                        }) {
                            completion.send_replace(Some(Err(error.to_string())));
                        }
                    }
                    Err(error) => {
                        completion.send_replace(Some(Err(error)));
                    }
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while running tauri application");
    #[cfg(target_os = "macos")]
    {
        // Keep Quit available if recovery is slow or startup fails before
        // install_file_menu. Check on the main thread to avoid replacing it.
        let handle = app.handle().clone();
        let ready = startup_ready.clone();
        tauri::async_runtime::spawn(async move {
            if matches!(
                tokio::time::timeout(Duration::from_secs(1), await_startup(ready)).await,
                Ok(Ok(()))
            ) {
                return;
            }
            let main = handle.clone();
            let _ = handle.run_on_main_thread(move || {
                if main.menu().is_none() {
                    if let Err(error) =
                        tauri::menu::Menu::default(&main).and_then(|menu| main.set_menu(menu))
                    {
                        log::warn!("Could not install fallback menu: {error}");
                    }
                }
            });
        });
    }
    let mut ready = false;
    app.run(move |app, event| match event {
        tauri::RunEvent::Ready => ready = true,
        tauri::RunEvent::WindowEvent { label, event, .. } => {
            handle_local_drag_event(app, &label, &event);
            if label == "lastfm-importer" && matches!(&event, tauri::WindowEvent::Destroyed) {
                if let Some(state) = app.try_state::<AppState>() {
                    state.lastfm_import.set_importer_window_open(false);
                }
            }
        }
        tauri::RunEvent::Resumed if ready => {
            let Some(state) = app.try_state::<AppState>() else {
                return;
            };
            let playback = Arc::clone(&state.playback);
            tauri::async_runtime::spawn(async move {
                playback.invalidate_local().await;
            });
        }
        tauri::RunEvent::ExitRequested { api, .. } => {
            let Some(state) = app.try_state::<AppState>() else {
                if startup_ready.borrow().is_none() {
                    api.prevent_exit();
                    let handle = app.clone();
                    let ready = startup_ready.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = await_startup(ready).await;
                        handle.exit(0);
                    });
                }
                return;
            };
            match exit_action(&state.shutdown_state) {
                ExitAction::Allow => return,
                ExitAction::WaitForDrain => {
                    api.prevent_exit();
                    return;
                }
                ExitAction::StartDrain => api.prevent_exit(),
            }
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                let state = handle.state::<AppState>();
                state.services.shutdown().await;
                state.shutdown_state.store(2, Ordering::Release);
                handle.exit(0);
            });
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    #[tokio::test]
    async fn startup_gate_waits_for_authoritative_success_and_preserves_failure() {
        let (complete, ready) = tokio::sync::watch::channel(None);
        let mut pending = Box::pin(super::await_startup(ready.clone()));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(1), &mut pending)
                .await
                .is_err()
        );
        complete.send_replace(Some(Ok(())));
        assert_eq!(pending.await, Ok(()));
        complete.send_replace(Some(Err("recovery conflict".into())));
        assert_eq!(
            super::await_startup(ready).await,
            Err("recovery conflict".into())
        );
        let (_, abandoned) = tokio::sync::watch::channel(None);
        assert!(super::await_startup(abandoned).await.is_err());
    }

    #[tokio::test]
    async fn startup_file_recovery_is_off_caller_thread_and_preserves_corrupt_evidence() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("library.json"), "invalid library").unwrap();
        let loaded = super::start_startup_load(dir.path().to_path_buf())
            .await
            .unwrap();
        assert!(loaded.library.tracks().is_empty());
        assert!(loaded.recovery_notice.is_some());
        assert!(std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| std::fs::read_to_string(entry.path())
                .is_ok_and(|bytes| bytes == "invalid library")));
        let (complete, ready) = tokio::sync::watch::channel(None);
        let path = dir.path().to_path_buf();
        std::fs::write(path.join("settings.json"), "invalid settings").unwrap();
        complete.send_replace(Some(
            super::start_startup_load(path.clone()).await.map(|_| ()),
        ));
        assert!(super::await_startup(ready).await.is_err());
        assert_eq!(
            std::fs::read_to_string(path.join("settings.json")).unwrap(),
            "invalid settings"
        );
    }

    #[tokio::test]
    #[ignore = "manual startup filesystem benchmark; generated fixture only"]
    async fn startup_files_performance() {
        let source = std::env::var_os("RETUNE_PERF_FIXTURE").expect("generated fixture directory");
        for sample in 1..=3 {
            let dir = tempfile::tempdir().unwrap();
            for name in ["library.json", "settings.json"] {
                std::fs::copy(
                    std::path::Path::new(&source).join(name),
                    dir.path().join(name),
                )
                .unwrap();
            }
            let started = std::time::Instant::now();
            let pending = super::start_startup_load(dir.path().to_path_buf());
            let dispatch_ms = started.elapsed().as_secs_f64() * 1000.;
            let loaded = pending.await.unwrap();
            let ready_ms = started.elapsed().as_secs_f64() * 1000.;
            assert_eq!(loaded.library.tracks().len(), 4000);
            println!(
                "{}",
                serde_json::json!({"sample":sample,"dispatchMs":dispatch_ms,"readyMs":ready_ms,"tracks":loaded.library.tracks().len()})
            );
        }
    }

    #[test]
    fn repeated_exit_requests_wait_until_the_drain_is_complete() {
        let state = AtomicU8::new(0);
        assert_eq!(exit_action(&state), ExitAction::StartDrain);
        assert_eq!(exit_action(&state), ExitAction::WaitForDrain);
        state.store(2, Ordering::Release);
        assert_eq!(exit_action(&state), ExitAction::Allow);
    }

    #[derive(Clone, Default)]
    struct RecordingOverlayStore(Arc<std::sync::Mutex<Vec<Library>>>);

    impl OverlayStore for RecordingOverlayStore {
        type Error = store::StoreError;
        fn load(&self) -> store::StoreResult<Option<Library>> {
            Ok(None)
        }

        fn save(&self, library: &Library) -> store::StoreResult<()> {
            self.0
                .lock()
                .expect("recording store mutex poisoned")
                .push(library.clone());
            Ok(())
        }
    }

    use crate::store::{
        FsCooldownStore, FsOverlayStore, FsPlaylistStore, LibraryState, PlaylistState,
    };
    use retune_core::model::NewTrack;
    use retune_spotify::{
        auth,
        client::{
            fake_client, FakeTransport, Image, Page, Response, SimplifiedArtist, SpotifyClient,
            Track,
        },
    };

    use super::*;
    use crate::store::LastFmScrobblingProfile;

    #[test]
    fn spotify_album_id_accepts_only_strict_album_uris() {
        assert_eq!(album_id("spotify:album:album"), Some("album"));
        assert_eq!(album_id("spotify:album:"), None);
        assert_eq!(album_id("spotify:album:album:extra"), None);
        assert_eq!(album_id("spotify:track:track"), None);
        assert_eq!(album_id("file:///tmp/album"), None);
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
    fn record_play_updates_known_uri_once_and_ignores_unknown_uri() {
        let mut library = Library::new();
        let id = library.add(metadata_track(
            "spotify:track:track",
            "Genre",
            "Artist",
            "Album",
        ));
        library.merge_history_absolute("spotify:track:track", Some(3), None, None);
        let store = RecordingOverlayStore::default();
        let library =
            retune_app::persistence::LibraryState::<_, restore_latch::RestoreMutationState>::new(
                library,
                store.clone(),
            );
        assert!(library.record_play("spotify:track:track", 123).unwrap());
        assert!(!library.record_play("spotify:track:missing", 456).unwrap());
        let current = library.read_snapshot();
        let track = current.get(id).unwrap();
        assert_eq!(track.play_count, 4);
        assert_eq!(track.last_played_at, Some(123));
        let saves = store.0.lock().unwrap();
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0], *current);
    }

    #[test]
    fn record_play_waits_for_library_transaction_and_wakes() {
        let directory = tempfile::tempdir().unwrap();
        let mut library = Library::new();
        let id = library.add(metadata_track(
            "spotify:track:track",
            "Genre",
            "Artist",
            "Album",
        ));
        let library = Arc::new(LibraryState::new(
            library,
            FsOverlayStore::new(directory.path()),
        ));
        let transaction = library.begin_transaction().unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (finished_tx, finished_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn({
            let library = Arc::clone(&library);
            move || {
                started_tx.send(()).unwrap();
                let result = library.record_play("spotify:track:track", 123);
                finished_tx.send(result).unwrap();
            }
        });
        started_rx.recv().unwrap();
        assert!(finished_rx.recv_timeout(Duration::from_millis(50)).is_err());
        drop(transaction);
        assert!(finished_rx
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
            .unwrap());
        worker.join().unwrap();

        assert_eq!(library.lock().unwrap().get(id).unwrap().play_count, 1);
        assert_eq!(
            FsOverlayStore::new(directory.path())
                .load()
                .unwrap()
                .unwrap(),
            *library.lock().unwrap()
        );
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

    fn playlist_cache() -> retune_app::playlists::PlaylistCache {
        retune_app::playlists::PlaylistCache {
            playlists: vec![retune_app::playlists::CachedPlaylist {
                id: "playlist".into(),
                name: "Playlist".into(),
                snapshot_id: "old".into(),
                owned: true,
                owner: None,
                track_count: 2,
                tracks: vec!["one".into(), "two".into()].into(),
                shadow: None,
                track_metadata_version: retune_app::playlists::TRACK_METADATA_VERSION,
                spotify_tracks: Default::default(),
            }],
        }
    }

    #[tokio::test]
    async fn playlist_sync_and_later_mutation_commit_in_gate_order() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(PlaylistState::new(
            playlist_cache(),
            FsPlaylistStore::new(directory.path()),
        ));

        let (sync_guard, mut synced) = state.begin_mutation().await.unwrap();
        synced.playlists[0].name = "Synced".into();

        let (mutation_started, mutation_waiting) = tokio::sync::oneshot::channel();
        let mutation = {
            let state = Arc::clone(&state);
            tokio::spawn(async move {
                mutation_started.send(()).unwrap();
                let (operation, mut next) = state.begin_mutation().await.unwrap();
                let mut created = next.playlists[0].clone();
                created.id = "created".into();
                created.name = "Created".into();
                next.playlists.push(created);
                state.commit(operation, next).await.unwrap();
            })
        };

        mutation_waiting.await.unwrap();
        state.commit(sync_guard, synced).await.unwrap();
        mutation.await.unwrap();

        let final_cache = state.snapshot().unwrap();
        assert_eq!(final_cache.playlists[0].name, "Synced");
        assert!(final_cache
            .playlists
            .iter()
            .any(|playlist| playlist.id == "created"));
        assert_eq!(
            FsPlaylistStore::new(directory.path()).load().unwrap(),
            final_cache
        );
    }

    #[tokio::test]
    async fn failed_playlist_save_makes_old_memory_non_authoritative() {
        let directory = tempfile::tempdir().unwrap();
        let before = playlist_cache();
        let store = FsPlaylistStore::new(directory.path());
        store.save(&before).unwrap();
        let control = store.clone();
        let state = PlaylistState::new(before.clone(), store);
        let hook = store::SaveHook::new(true);
        control.arm_save(Arc::clone(&hook));
        let mut next = before.clone();
        next.playlists[0].name = "Changed".into();

        let (operation, _) = state.begin_mutation().await.unwrap();
        let failed = state.commit(operation, next);
        let release = std::thread::spawn(move || {
            hook.wait_until_reached();
            hook.release();
        });
        assert!(failed.await.is_err());
        release.join().unwrap();
        assert!(state.snapshot().is_err());
        assert!(state.begin_mutation().await.is_err());
        let (_guard, refresh_base) = state.begin_sync().await.unwrap();
        assert_eq!(
            *refresh_base,
            retune_app::playlists::PlaylistCache::default()
        );
        assert_eq!(
            FsPlaylistStore::new(directory.path()).load().unwrap(),
            before
        );
    }

    fn playlist_client(
        responses: impl IntoIterator<Item = Response>,
    ) -> SpotifyClient<FakeTransport> {
        fake_client(responses, &auth::SCOPES)
    }

    #[tokio::test]
    async fn artist_albums_reports_persisted_quota_cooldown() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsCooldownStore::new(dir.path());
        store
            .save_cooldowns(&BTreeMap::from([(
                "/artists".into(),
                store::Cooldown {
                    kind: store::CooldownKind::Quota,
                    deadline: 200,
                },
            )]))
            .unwrap();
        let client = playlist_client([]);

        let error = artist_albums_outcome(&client, &store, "artist", 0, 100, chrono::Local::now())
            .await
            .unwrap_err();

        assert!(error.contains("quota is still exhausted"));
        assert!(client.transport().requests().is_empty());
        assert_eq!(
            store.cooldowns(100).unwrap()[store::GLOBAL_QUOTA_KEY].kind,
            store::CooldownKind::Quota
        );
    }

    #[tokio::test]
    async fn artist_albums_persists_live_quota_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsCooldownStore::new(dir.path());
        let client = playlist_client([Response::quota_exceeded(Some(120))]);

        let error = artist_albums_outcome(&client, &store, "artist", 0, 100, chrono::Local::now())
            .await
            .unwrap_err();

        assert!(error.contains("quota is exhausted; try artist albums again"));
        assert!(!error.contains("still exhausted"));
        assert_eq!(
            store.cooldowns(100).unwrap()[store::GLOBAL_QUOTA_KEY],
            store::Cooldown {
                kind: store::CooldownKind::Quota,
                deadline: 220,
            }
        );
    }

    #[tokio::test]
    async fn artist_albums_does_not_invent_live_quota_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsCooldownStore::new(dir.path());
        let client = playlist_client([Response::quota_exceeded(None)]);

        let error = artist_albums_outcome(&client, &store, "artist", 0, 100, chrono::Local::now())
            .await
            .unwrap_err();

        assert!(error.contains("after Spotify resets it"));
        assert!(store.cooldowns(100).unwrap().is_empty());
    }

    #[tokio::test]
    async fn track_artwork_resolves_requested_sizes_from_spotify_catalog() {
        let track = serde_json::json!({
            "uri": "spotify:track:track",
            "name": "Track",
            "album": {
                "id": "album",
                "uri": "spotify:album:album",
                "name": "Album",
                "images": [
                    {"url": "large", "width": 300},
                    {"url": "small", "width": 64},
                    {"url": "tiny", "width": 63}
                ]
            }
        });
        let client = playlist_client([
            Response::json(200, track.clone()),
            Response::json(
                200,
                serde_json::json!({"uri": "spotify:track:missing", "name": "Missing"}),
            ),
        ]);
        let local_cache = LocalArtworkCache::new("unused");
        assert_eq!(track_id("spotify:track:track"), Some("track"));
        assert_eq!(track_id("spotify:album:album"), None);
        assert_eq!(track_id("spotify:track:"), None);
        assert_eq!(track_id("spotify:track:../albums"), None);
        assert_eq!(
            resolve_track_artwork(
                Some(&client),
                &local_cache,
                Ok(None),
                "spotify:track:track",
                64
            )
            .await
            .unwrap()
            .as_deref(),
            Some("small")
        );
        assert_eq!(
            resolve_track_artwork(
                Some(&client),
                &local_cache,
                Ok(None),
                "spotify:track:track",
                64
            )
            .await
            .unwrap(),
            Some("small".into())
        );
        assert_eq!(
            resolve_track_artwork(
                Some(&client),
                &local_cache,
                Ok(None),
                "spotify:track:track",
                300
            )
            .await
            .unwrap(),
            Some("large".into())
        );
        assert_eq!(
            resolve_track_artwork(
                Some(&client),
                &local_cache,
                Ok(None),
                "spotify:album:album",
                64
            )
            .await
            .unwrap(),
            None
        );
        assert_eq!(
            resolve_track_artwork(
                Some(&client),
                &local_cache,
                Ok(None),
                "spotify:track:missing",
                64
            )
            .await
            .unwrap(),
            None
        );
        assert_eq!(
            resolve_track_artwork(
                Some(&client),
                &local_cache,
                Ok(None),
                "spotify:track:missing",
                64
            )
            .await
            .unwrap(),
            None
        );
        assert_eq!(
            resolve_track_artwork(
                Some(&client),
                &local_cache,
                Ok(None),
                "spotify:track:../albums",
                64
            )
            .await
            .unwrap(),
            None
        );
        assert_eq!(client.transport().requests().len(), 2);
    }

    #[tokio::test]
    async fn local_track_artwork_uses_disk_cache_across_requested_sizes() {
        let dir = tempfile::tempdir().unwrap();
        let cache = LocalArtworkCache::new(dir.path().join("artwork-cache"));
        let tagged = dir.path().join("tagged.mp3");
        let tagged_fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../crates/retune-audio/tests/fixtures/cc0-audio-tagged.mp3");
        std::fs::copy(&tagged_fixture, &tagged).unwrap();
        let uri = retune_app::local_files::file_uri(&tagged.canonicalize().unwrap());

        let artwork = resolve_track_artwork(
            None::<&SpotifyClient<FakeTransport>>,
            &cache,
            Ok(Some(tagged.clone())),
            &uri,
            64,
        )
        .await
        .unwrap()
        .unwrap();
        assert!(artwork.starts_with("data:image/png;base64,"));
        let encoded = artwork.split_once(',').unwrap().1;
        assert_eq!(
            BASE64_STANDARD.decode(encoded).unwrap(),
            retune_audio::read_tags(&tagged_fixture)
                .unwrap()
                .artwork
                .unwrap()
                .bytes
        );
        assert_eq!(
            resolve_track_artwork(
                None::<&SpotifyClient<FakeTransport>>,
                &cache,
                Ok(Some(tagged.clone())),
                &uri,
                300
            )
            .await
            .unwrap(),
            Some(artwork)
        );

        let wav = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../crates/retune-audio/tests/fixtures/cc0-audio.wav");
        assert_eq!(
            resolve_track_artwork(
                None::<&SpotifyClient<FakeTransport>>,
                &cache,
                Ok(Some(wav.clone())),
                &retune_app::local_files::file_uri(&wav),
                64
            )
            .await
            .unwrap(),
            None
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn slow_local_artwork_read_does_not_block_the_async_worker() {
        let started = Arc::new(tokio::sync::Notify::new());
        let (release, released) = std::sync::mpsc::channel();
        let resolver = {
            let started = Arc::clone(&started);
            tokio::spawn(async move {
                resolve_track_artwork_with(
                    None::<&SpotifyClient<FakeTransport>>,
                    Ok(Some(PathBuf::from("slow.mp3"))),
                    "file:///slow.mp3",
                    64,
                    move |_| {
                        started.notify_one();
                        released.recv().unwrap();
                        Ok(None)
                    },
                )
                .await
            })
        };
        started.notified().await;

        tokio::time::timeout(
            Duration::from_millis(100),
            tokio::time::sleep(Duration::from_millis(1)),
        )
        .await
        .expect("slow tag I/O must not block the Tokio worker");
        release.send(()).unwrap();
        assert_eq!(resolver.await.unwrap().unwrap(), None);
    }

    #[test]
    fn local_artwork_requires_membership() {
        let library = Library::new();
        assert!(authorized_local_artwork_path(&library, "file:///etc/passwd").is_err());
    }

    #[tokio::test]
    async fn rejected_local_artwork_never_reads_tags() {
        let dir = tempfile::tempdir().unwrap();
        let cache_dir = dir.path().join("artwork-cache");
        let cache = LocalArtworkCache::new(&cache_dir);

        let result = resolve_track_artwork(
            None::<&SpotifyClient<FakeTransport>>,
            &cache,
            Err("Local artwork resource is not in the library.".into()),
            "file:///etc/passwd",
            64,
        )
        .await;

        assert!(result.is_err());
        assert!(!cache_dir.exists());
    }

    #[test]
    fn spotify_links_and_track_destinations_are_canonical() {
        assert_eq!(
            spotify_item_link("playlist", "abc123", SpotifyOpenTarget::Web).unwrap(),
            "https://open.spotify.com/playlist/abc123"
        );
        assert_eq!(
            spotify_item_link("playlist", "abc123", SpotifyOpenTarget::App).unwrap(),
            "spotify:playlist:abc123"
        );
        assert!(spotify_item_link("playlist", "", SpotifyOpenTarget::App).is_err());
        assert!(spotify_item_link("playlist", "../account", SpotifyOpenTarget::Web).is_err());

        let track: SpotifyTrack = serde_json::from_value(serde_json::json!({
            "uri": "spotify:track:track1", "name": "Song", "artists": [{"id": "artist1", "name": "Artist"}],
            "album": {"id": "album1", "uri": "spotify:album:album1", "name": "Album"}
        })).unwrap();
        assert_eq!(
            spotify_track_destination(&track, SpotifyDestination::Album).unwrap(),
            SpotifyNavigation::Album {
                uri: "spotify:album:album1".into(),
                highlight: "spotify:track:track1".into()
            }
        );
        assert_eq!(
            spotify_track_destination(&track, SpotifyDestination::Artist).unwrap(),
            SpotifyNavigation::Artist {
                id: "artist1".into()
            }
        );
    }

    #[tokio::test]
    async fn playlist_album_add_reloads_canonical_tracks() {
        let client = playlist_client([
            Response::json(
                200,
                serde_json::json!({
                    "id": "album", "uri": "spotify:album:album", "name": "Album",
                    "artists": [], "release_date": "2024", "total_tracks": 2,
                    "tracks": {
                        "items": [
                            {"uri": "spotify:track:one", "name": "One", "artists": []},
                            {"uri": "spotify:track:two", "name": "Two", "artists": []}
                        ],
                        "next": null, "total": 2
                    }
                }),
            ),
            Response::json(201, serde_json::json!({"snapshot_id": "new"})),
            Response::json(
                200,
                serde_json::json!({
                    "items": [
                        {"is_local": false, "item": {
                            "uri": "spotify:track:external", "name": "External", "artists": []
                        }},
                        {"is_local": false, "item": {
                            "uri": "spotify:track:one", "name": "One", "artists": []
                        }},
                        {"is_local": false, "item": {
                            "uri": "spotify:track:two", "name": "Two", "artists": []
                        }}
                    ],
                    "next": null, "total": 3
                }),
            ),
        ]);
        let tracks = provider::album_tracks(&client, "spotify:album:album")
            .await
            .unwrap();
        let mut cache = playlist_cache();
        cache.playlists[0].track_count = 0;
        cache.playlists[0].tracks = Default::default();

        retune_app::playlist_remote::add(
            &client,
            &mut cache,
            &Library::new(),
            "playlist",
            tracks.into_iter().map(|track| track.uri).collect(),
        )
        .await
        .unwrap();

        assert_eq!(
            cache.playlists[0].tracks.iter().collect::<Vec<_>>(),
            [
                "spotify:track:external",
                "spotify:track:one",
                "spotify:track:two"
            ]
        );
        assert_eq!(
            cache.playlists[0]
                .spotify_tracks
                .iter()
                .map(|track| track.uri.as_str())
                .collect::<Vec<_>>(),
            [
                "spotify:track:external",
                "spotify:track:one",
                "spotify:track:two"
            ]
        );
        assert_eq!(client.transport().requests().len(), 3);
    }

    #[test]
    fn exact_membership_distinguishes_album_and_individual_track_states() {
        for (saved_album, saved_track) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            let mut library = Library::new();
            library.add(metadata_track(
                "spotify:track:one",
                "Rock",
                "Artist",
                "Album",
            ));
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
                Rating::new(4),
            );
            let mut spotify_library = SpotifyLibraryState {
                account_id: "account".into(),
                complete: true,
                ..SpotifyLibraryState::default()
            };
            if saved_track {
                spotify_library
                    .saved_tracks
                    .insert("spotify:track:one".into(), Some(10));
            }
            if saved_album {
                spotify_library.saved_albums.insert(
                    "spotify:album:album".into(),
                    store::SavedAlbumRecord {
                        uri: "spotify:album:album".into(),
                        name: "Album".into(),
                        artists: vec!["Artist".into()],
                        release_date: Some("2024-02-03".into()),
                        album_type: Some("album".into()),
                        added_at: Some(11),
                        track_uris: vec!["spotify:track:one".into(), "spotify:track:two".into()],
                    }
                    .into(),
                );
            }

            let mut albums = vec![provider::SearchAlbum {
                uri: "spotify:album:album".into(),
                name: "Album".into(),
                artist: "Artist".into(),
                year: Some("2024".into()),
                image_url: None,
                album_type: Some("Album".into()),
                track_count: 2,
                in_library: false,
            }];
            let mut tracks = vec![provider::SearchTrack {
                uri: "spotify:track:one".into(),
                name: "One".into(),
                artist: "Artist".into(),
                alb: "Album".into(),
                duration_secs: 1,
                image_url: None,
                album_uri: Some("spotify:album:album".into()),
                in_library: false,
            }];

            mark_album_membership(&library, &spotify_library, &mut albums);
            mark_track_membership(&library, &spotify_library, &mut tracks);
            let page =
                spotify_commands::album_page_view(&library, &spotify_library, spotify_album());

            assert_eq!(albums[0].in_library, saved_album);
            assert_eq!(tracks[0].in_library, saved_track);
            assert!(page.content_complete);
            assert_eq!(page.saved_album, saved_album);
            assert_eq!(page.tracks[0].saved_individually, saved_track);
            assert!(!page.tracks[1].saved_individually);
            assert_eq!(page.album_rating, Some(4));
        }
    }

    #[test]
    fn album_rows_reflect_library_album_identity() {
        let mut library = Library::new();
        library.add(metadata_track(
            "spotify:track:one",
            "Rock",
            "Sum 41",
            "All Killer No Filler",
        ));
        let mut albums = vec![
            provider::SearchAlbum {
                uri: "spotify:album:one".into(),
                name: "All Killer No Filler".into(),
                artist: "Sum 41".into(),
                year: None,
                image_url: None,
                album_type: Some("Album".into()),
                track_count: 2,
                in_library: false,
            },
            provider::SearchAlbum {
                uri: "spotify:album:two".into(),
                name: "Chuck".into(),
                artist: "Sum 41".into(),
                year: None,
                image_url: None,
                album_type: Some("Album".into()),
                track_count: 1,
                in_library: false,
            },
        ];

        mark_album_membership(&library, &SpotifyLibraryState::default(), &mut albums);

        assert!(!albums[0].in_library);
        assert!(!albums[1].in_library);

        library.add(metadata_track(
            "spotify:track:two",
            "Rock",
            "Sum 41",
            "All Killer No Filler",
        ));
        mark_album_membership(&library, &SpotifyLibraryState::default(), &mut albums);

        assert!(albums[0].in_library);
    }

    #[test]
    fn track_rows_reflect_library_track_identity() {
        let mut library = Library::new();
        library.add(metadata_track(
            "spotify:track:one",
            "Rock",
            "Artist",
            "Album",
        ));
        let mut tracks = vec![
            provider::SearchTrack {
                uri: "spotify:track:one".into(),
                name: "One".into(),
                artist: "Artist".into(),
                alb: "Album".into(),
                duration_secs: 1,
                image_url: None,
                album_uri: Some("spotify:album:one".into()),
                in_library: false,
            },
            provider::SearchTrack {
                uri: "spotify:track:two".into(),
                name: "Two".into(),
                artist: "Artist".into(),
                alb: "Album".into(),
                duration_secs: 1,
                image_url: None,
                album_uri: Some("spotify:album:one".into()),
                in_library: true,
            },
        ];

        mark_track_membership(&library, &SpotifyLibraryState::default(), &mut tracks);

        assert!(tracks[0].in_library);
        assert!(!tracks[1].in_library);
    }

    #[test]
    fn sync_progress_is_section_weighted_and_never_moves_backwards() {
        let mut progress = SyncProgressState::default();
        let first = progress.update(&SyncBatch {
            track_count: 2,
            done: 1,
            total: Some(2),
            section: provider::LibraryKind::Albums,
        });
        let second = progress.update(&SyncBatch {
            track_count: 0,
            done: 0,
            total: None,
            section: provider::LibraryKind::Albums,
        });

        assert_eq!(first.tracks, 2);
        assert!((first.fraction - 0.3).abs() < f64::EPSILON);
        assert_eq!(second.fraction, first.fraction);
    }

    #[test]
    fn spotify_account_reconciliation_migrates_legacy_ids_and_resets_true_mismatches() {
        let profile = retune_spotify::client::Profile {
            id: "legacy-profile".into(),
            account_id: Some("immutable-account".into()),
            product: None,
        };
        let mut legacy = SpotifyLibraryState {
            account_id: "legacy-profile".into(),
            complete: true,
            ..SpotifyLibraryState::default()
        };
        legacy
            .saved_tracks
            .insert("spotify:track:one".into(), Some(1));

        let (migrated, changed) =
            spotify_commands::reconcile_spotify_account(legacy, &profile).unwrap();
        assert!(!changed);
        assert_eq!(migrated.account_id, "immutable-account");
        assert!(migrated.saved_tracks.contains_key("spotify:track:one"));

        let (reset, changed) = spotify_commands::reconcile_spotify_account(
            SpotifyLibraryState {
                account_id: "another-account".into(),
                complete: true,
                ..SpotifyLibraryState::default()
            },
            &profile,
        )
        .unwrap();
        assert!(changed);
        assert_eq!(reset.account_id, "immutable-account");
        assert!(!reset.complete);

        let missing = retune_spotify::client::Profile {
            id: "profile".into(),
            account_id: None,
            product: None,
        };
        assert!(spotify_commands::reconcile_spotify_account(reset, &missing).is_err());
    }

    #[test]
    fn release_first_run_starts_empty() {
        assert!(initial_library(false).tracks().is_empty());
        assert!(!initial_library(true).tracks().is_empty());
    }

    #[test]
    fn partial_completion_records_the_sync_without_marking_it_complete() {
        let mut settings = Settings::default();
        assert!(!record_full_sync(&mut settings, true, 42));
        assert_eq!(settings.last_full_sync, Some(42));
        assert!(!settings.spotify_sync_completed);

        assert!(record_full_sync(&mut settings, false, 43));
        assert_eq!(settings.last_full_sync, Some(43));
        assert!(settings.spotify_sync_completed);
    }

    #[test]
    fn sync_schedule_uses_daily_deadline_and_authoritative_cooldown() {
        let mut settings = Settings::default();
        assert!(spotify_commands::record_sync_schedule(
            &mut settings,
            false,
            1_000,
            None
        ));
        assert_eq!(settings.next_spotify_sync, Some(1_000 + 24 * 60 * 60));

        let future = settings.next_spotify_sync;
        assert!(!spotify_commands::record_sync_schedule(
            &mut settings,
            true,
            1_100,
            None,
        ));
        assert_eq!(settings.next_spotify_sync, Some(1_100 + 24 * 60 * 60));
        assert_eq!(settings.last_full_sync, Some(1_100));
        assert_ne!(settings.next_spotify_sync, future);

        spotify_commands::record_sync_schedule(&mut settings, true, 1_100, Some(1_200));
        assert_eq!(settings.next_spotify_sync, Some(1_200));
        spotify_commands::record_sync_schedule(&mut settings, true, 1_300, Some(1_200));
        assert_eq!(settings.next_spotify_sync, Some(1_300 + 24 * 60 * 60));

        let mut unscheduled = Settings::default();
        spotify_commands::record_sync_schedule(&mut unscheduled, true, 2_000, None);
        assert_eq!(unscheduled.next_spotify_sync, Some(2_000 + 24 * 60 * 60));
    }

    #[test]
    fn lastfm_profile_is_account_bound_and_survives_toggles() {
        let mut settings = Settings::default();
        retune_app::settings::reconcile_lastfm_scrobbling_profile(&mut settings, "first-user", 10);
        assert_eq!(
            settings.lastfm_scrobbling_profile,
            Some(LastFmScrobblingProfile {
                username: "first-user".into(),
                started_at: 10,
            })
        );
        settings.lastfm_scrobbling = false;
        retune_app::settings::reconcile_lastfm_scrobbling_profile(&mut settings, "first-user", 20);
        assert_eq!(
            settings
                .lastfm_scrobbling_profile
                .as_ref()
                .unwrap()
                .started_at,
            10
        );
        retune_app::settings::reconcile_lastfm_scrobbling_profile(&mut settings, "second-user", 30);
        assert_eq!(
            settings.lastfm_scrobbling_profile,
            Some(LastFmScrobblingProfile {
                username: "second-user".into(),
                started_at: 30,
            })
        );
    }
}
