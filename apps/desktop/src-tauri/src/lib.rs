// First, for its macro.
#[macro_use]
mod language;

#[cfg(test)]
mod api_coverage;
mod diagnostics;
mod external_links;
mod importer_program;
mod lastfm;
mod lastfm_import;
mod library_commands;
mod library_track_commands;
mod main_events;
mod menu;
mod playback_commands;
mod playlist_commands;
mod settings_commands;
mod spotify_commands;

use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc, Mutex,
    },
};

#[cfg(unix)]
use retune_app::api::chosen_frontend;
use retune_app::api::{
    credentials_from, data_folder, installed_frontend, load, saved_language, AppEvent, Background,
    BackupImport, ConnectionState, FirstLibrary, Host, MediaKeys, Services, SettingsView,
    StartupFiles, Theme, UserMessage, IMPORTER_WINDOW,
};
use tauri::{
    menu::{CheckMenuItem, CheckMenuItemBuilder, MenuBuilder, MenuItemBuilder, SubmenuBuilder},
    Emitter, Manager, WebviewWindowBuilder,
};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
use tauri_plugin_opener::OpenerExt;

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

/// The other player. Only the Mac app contains it.
const RETROAMP: &str = "retroamp";

/// The shared services plus what only a windowed app has.
struct AppState {
    services: Arc<Services>,
    menu: Mutex<Menu>,
    main_events: main_events::MainEventSink,
    media_keys: MediaKeys,
    shutdown_state: AtomicU8,
    backup_dialog: Arc<tokio::sync::Semaphore>,
}

impl AppState {
    /// Changing an item waits for the main thread, so the lock is not kept.
    fn menu(&self) -> Menu {
        self.menu.lock().expect("menu mutex poisoned").clone()
    }
}

impl std::ops::Deref for AppState {
    type Target = Services;
    fn deref(&self) -> &Services {
        &self.services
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
        AppEvent::SpotifyChanged(change) => emit_main(app, "spotify-changed", change).map_err(text),
        AppEvent::LibraryChanged => emit_main(app, "library-changed", ()).map_err(text),
        AppEvent::PlaylistsChanged => emit_main(app, "playlists-changed", ()).map_err(text),
        AppEvent::SettingsChanged(_) => {
            follow_language(app).map_err(text)?;
            settings_commands::emit_settings_changed(app, &state.settings())
        }
        AppEvent::ConnectionChanged(connection) => {
            state.menu().sync_connection(&connection).map_err(text)?;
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
        // Its importer is a window of this program, which has the settings.
        AppEvent::LastfmSettingsWanted => Ok(()),
        AppEvent::ImportReviewCommitted { revision } => {
            lastfm_import::commands::emit_review_commit(app, revision)
        }
        AppEvent::ImportChanged => lastfm_import::commands::emit_import_invalidated(app, None),
        AppEvent::ImportDetailReturned { editor, batch_id } => {
            lastfm_import::commands::emit_import_invalidated(app, Some((&editor, batch_id)))
        }
        AppEvent::ImportApplyFinished(result) => {
            lastfm_import::commands::emit_apply_finished(app, result)
        }
        AppEvent::Player(event) => {
            let sent = send(main_events::MainEvent::PlayerState(event.clone()));
            state.media_keys.update(&event);
            sent
        }
        AppEvent::PlaybackAuthorizationRequired(prompt) => send(
            main_events::MainEvent::PlaybackAuthorizationRequired(prompt),
        ),
        AppEvent::LocalImportStarted => emit_main(app, "local-import-started", ()).map_err(text),
        AppEvent::LocalImportFailed => emit_main(app, "local-import-failed", ()).map_err(text),
        AppEvent::LocalImportComplete(summary) => {
            send(main_events::MainEvent::LocalImportComplete(summary.into()))
        }
        AppEvent::Notice(notice) => send(main_events::MainEvent::StartupNotice(notice)),
        AppEvent::OperationError(error) => send(main_events::MainEvent::OperationError(error)),
        AppEvent::OperationRecovered => send(main_events::MainEvent::OperationRecovered),
    }
}

/// The items that show something, or that can be disabled.
#[derive(Clone)]
struct Menu {
    /// Retune, then Retroamp, if it is installed.
    players: Option<[CheckMenuItem<tauri::Wry>; 2]>,
    zebra: CheckMenuItem<tauri::Wry>,
    theme_system: CheckMenuItem<tauri::Wry>,
    theme_light: CheckMenuItem<tauri::Wry>,
    theme_dark: CheckMenuItem<tauri::Wry>,
    account_status: tauri::menu::MenuItem<tauri::Wry>,
    connect: tauri::menu::MenuItem<tauri::Wry>,
    disconnect: tauri::menu::MenuItem<tauri::Wry>,
}

impl Menu {
    fn sync(&self, settings: &SettingsView) -> tauri::Result<()> {
        self.zebra.set_checked(settings.zebra)?;
        self.theme_system
            .set_checked(settings.theme == Theme::System)?;
        self.theme_light
            .set_checked(settings.theme == Theme::Light)?;
        self.theme_dark.set_checked(settings.theme == Theme::Dark)
    }

    fn sync_connection(&self, connection: &ConnectionState) -> tauri::Result<()> {
        self.account_status.set_text(if connection.needs_reauth {
            text!("account-permissions")
        } else if connection.connected {
            text!("account-connected")
        } else {
            text!("account-disconnected")
        })?;
        self.connect
            .set_enabled(!connection.connected || connection.needs_reauth)?;
        self.disconnect.set_enabled(connection.connected)
    }
}

pub(crate) fn emit_main<R: tauri::Runtime, S: serde::Serialize + Clone>(
    app: &tauri::AppHandle<R>,
    event: &str,
    payload: S,
) -> tauri::Result<()> {
    app.emit_to("main", event, payload)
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
            text!("files-audio"),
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

fn relink_music(app: &tauri::AppHandle) {
    let Some(parent) = app.get_webview_window("main") else {
        return;
    };
    let handle = app.clone();
    app.dialog()
        .file()
        .set_title(text!("relink-folder"))
        .pick_folder(move |path| {
            let Some(path) = path else { return };
            tauri::async_runtime::spawn(async move {
                let services = Arc::clone(&handle.state::<AppState>().services);
                let path = match path.into_path() {
                    Ok(path) => path,
                    Err(e) => return services.notify_error(e.to_string()),
                };
                let plan = match services.locate_music_folder(path).await {
                    Ok(plan) => plan,
                    Err(e) => return services.notify_error(e),
                };
                let detail = text!(
                    "relink-detail",
                    matched = plan.matched(),
                    missing = plan.missing(),
                    conflicts = plan.conflicts()
                );
                if plan.matched() == 0 {
                    return handle.dialog().message(detail).parent(&parent).show(|_| {});
                }
                handle
                    .dialog()
                    .message(format!("{detail}\n\n{}", plan.example()))
                    .parent(&parent)
                    .buttons(MessageDialogButtons::OkCancelCustom(
                        text!("relink-action"),
                        text!("replace-no"),
                    ))
                    .show(move |yes| {
                        if yes {
                            tauri::async_runtime::spawn(async move {
                                match services.relink_music(plan).await {
                                    Ok(count) => handle
                                        .dialog()
                                        .message(text!("relink-done", count = count))
                                        .parent(&parent)
                                        .show(|_| {}),
                                    Err(e) => services.notify_error(e),
                                }
                            });
                        }
                    });
            });
        });
}

fn full_backup(app: &tauri::AppHandle, restore: bool) {
    // Hold through validation and the user's decision. A large import can
    // take several seconds to inspect after the file picker disappears.
    let Ok(permit) = Arc::clone(&app.state::<AppState>().backup_dialog).try_acquire_owned() else {
        return;
    };
    let Some(parent) = app.get_webview_window("main") else {
        return;
    };
    let handle = app.clone();
    let dialog = app
        .dialog()
        .file()
        .add_filter(text!("backup-label"), &["zip"]);
    let chosen = move |path: Option<tauri_plugin_dialog::FilePath>| {
        let Some(path) = path else { return };
        tauri::async_runtime::spawn(async move {
            let services = Arc::clone(&handle.state::<AppState>().services);
            let path = match path.into_path() {
                Ok(path) => path,
                Err(e) => return services.notify_error(e.to_string()),
            };
            if !restore {
                match services.back_up_retune(path).await {
                    Ok(()) => handle
                        .dialog()
                        .message(text!("backup-saved"))
                        .parent(&parent)
                        .show(move |_| drop(permit)),
                    Err(e) => services.notify_error(e),
                }
                return;
            }
            let backup = match services.inspect_retune_backup(path).await {
                Ok(backup) => backup,
                Err(e) => return services.notify_error(e),
            };
            let detail = text!(
                "restore-detail",
                date = backup.date.clone(),
                count = backup.tracks,
                account = backup.account_label()
            );
            handle
                .dialog()
                .message(detail)
                .parent(&parent)
                .buttons(MessageDialogButtons::OkCancelCustom(
                    text!("replace-yes"),
                    text!("replace-no"),
                ))
                .show(move |yes| {
                    if yes {
                        tauri::async_runtime::spawn(async move {
                            let _permit = permit;
                            match services.stage_retune_restore(backup).await {
                                Ok(()) => handle.exit(0),
                                Err(e) => services.notify_error(e),
                            }
                        });
                    }
                });
        });
    };
    if restore {
        dialog.pick_file(chosen)
    } else {
        dialog.set_file_name("Retune Backup.zip").save_file(chosen)
    }
}

fn export_library(app: &tauri::AppHandle) {
    let handle = app.clone();
    app.dialog()
        .file()
        .set_file_name(format!("{}.json", text!("file-name-library")))
        .add_filter(text!("files-library"), &["json"])
        .save_file(move |path| {
            let Some(path) = path else { return };
            tauri::async_runtime::spawn(async move {
                let services = Arc::clone(&handle.state::<AppState>().services);
                let result = match path.into_path() {
                    Ok(path) => services.export_backup(path).await,
                    Err(error) => Err(error.to_string().into()),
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
        .add_filter(text!("files-library"), &["json", "json.gz", "gz"])
        .pick_file(move |path| {
            let Some(path) = path else { return };
            tauri::async_runtime::spawn(async move {
                let services = Arc::clone(&handle.state::<AppState>().services);
                let backup = match path.into_path() {
                    Ok(path) => services.read_backup(path, replace).await,
                    Err(error) => Err(error.to_string().into()),
                };
                match backup {
                    Ok(backup) if backup.replaces_library() => {
                        let confirmed = handle.clone();
                        handle
                            .dialog()
                            .message(text!("replace-question"))
                            .buttons(MessageDialogButtons::OkCancelCustom(
                                text!("replace-yes"),
                                text!("replace-no"),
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
    if let Err(error) = state.menu().sync(&state.settings()) {
        log::warn!("Could not refresh restored settings: {error}");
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

/// In the current language, so a change of it installs the menu again.
fn install_menu(app: &tauri::AppHandle, settings: &SettingsView) -> tauri::Result<Menu> {
    let preferences = MenuItemBuilder::with_id("preferences", text!("menu-preferences"))
        .accelerator("CmdOrCtrl+,")
        .build(app)?;
    let get_info = MenuItemBuilder::with_id("get_info", text!("menu-get-info"))
        .accelerator("CmdOrCtrl+I")
        .build(app)?;
    let file = SubmenuBuilder::new(app, text!("menu-file"))
        .text("setup_library", text!("menu-setup-library"))
        .separator()
        .item(&get_info)
        .separator()
        .text("sync_spotify", text!("menu-sync"))
        .text("lastfm_importer", text!("menu-lastfm-importer"))
        .separator()
        .text("add_local_files", text!("menu-add-files"))
        .text("add_local_folder", text!("menu-add-folder"))
        .text("relink_music", text!("relink-folder"))
        .separator()
        .text("backup_retune", text!("backup-retune"))
        .text("restore_retune", text!("restore-retune"))
        .separator()
        .text("export_library", text!("menu-export"))
        .separator()
        .text("restore_library", text!("menu-restore"))
        .text("merge_library", text!("menu-merge"))
        .build()?;
    let zoom_in = MenuItemBuilder::with_id("zoom_in", text!("menu-zoom-in"))
        .accelerator("CmdOrCtrl+=")
        .build(app)?;
    let zoom_out = MenuItemBuilder::with_id("zoom_out", text!("menu-zoom-out"))
        .accelerator("CmdOrCtrl+-")
        .build(app)?;
    let actual_size = MenuItemBuilder::with_id("actual_size", text!("menu-actual-size"))
        .accelerator("CmdOrCtrl+0")
        .build(app)?;
    let zebra = CheckMenuItemBuilder::with_id("toggle_zebra", text!("menu-zebra"))
        .checked(settings.zebra)
        .build(app)?;
    let browser = MenuItemBuilder::with_id("toggle_browser", text!("menu-browser"))
        .accelerator("CmdOrCtrl+B")
        .build(app)?;
    let theme_system = CheckMenuItemBuilder::with_id("theme_system", text!("menu-theme-system"))
        .checked(settings.theme == Theme::System)
        .build(app)?;
    let theme_light = CheckMenuItemBuilder::with_id("theme_light", text!("menu-theme-light"))
        .checked(settings.theme == Theme::Light)
        .build(app)?;
    let theme_dark = CheckMenuItemBuilder::with_id("theme_dark", text!("menu-theme-dark"))
        .checked(settings.theme == Theme::Dark)
        .build(app)?;
    let theme = SubmenuBuilder::new(app, text!("menu-theme"))
        .items(&[&theme_system, &theme_light, &theme_dark])
        .build()?;
    let view = SubmenuBuilder::new(app, text!("menu-view"))
        .items(&[&zoom_in, &zoom_out, &actual_size])
        .separator()
        .item(&theme)
        .item(&browser)
        .item(&zebra);
    let (view, players) = if installed_frontend(RETROAMP).is_some() {
        let retune = CheckMenuItemBuilder::with_id("player_retune", "Retune")
            .checked(true)
            .build(app)?;
        // Items are checked unless they say otherwise.
        let retroamp = CheckMenuItemBuilder::with_id("player_retroamp", "Retroamp")
            .checked(false)
            .build(app)?;
        let player = SubmenuBuilder::new(app, text!("menu-player"))
            .items(&[&retune, &retroamp])
            .build()?;
        let view = view.separator().item(&player);
        (view, Some([retune, retroamp]))
    } else {
        (view, None)
    };
    let view = view.build()?;
    let controls = SubmenuBuilder::new(app, text!("menu-controls"))
        .text(
            "play_pause",
            format!("{}\t{}", text!("menu-play-pause"), text!("key-space")),
        )
        .text("previous", text!("menu-previous"))
        .text("next", text!("menu-next"))
        .build()?;
    let connect = MenuItemBuilder::with_id("connect_spotify", text!("menu-connect")).build(app)?;
    let disconnect =
        MenuItemBuilder::with_id("disconnect_spotify", text!("menu-disconnect")).build(app)?;
    let account_status = MenuItemBuilder::with_id("spotify_status", text!("account-disconnected"))
        .enabled(false)
        .build(app)?;
    let account = SubmenuBuilder::new(app, text!("menu-account"))
        .items(&[&connect, &disconnect])
        .separator()
        .item(&account_status)
        .build()?;
    let help = SubmenuBuilder::new(app, text!("menu-help"))
        .text("about_retune", text!("menu-about"))
        .build()?;
    let menu = MenuBuilder::new(app).items(&[
        &menu::app(app, Some(&preferences))?,
        &file,
        &menu::edit(app)?,
        &view,
        &controls,
        &account,
        &menu::window(app)?,
    ]);
    let menu = menu.item(&help).build()?;
    app.set_menu(menu)?;
    Ok(Menu {
        players,
        zebra,
        theme_system,
        theme_light,
        theme_dark,
        account_status,
        connect,
        disconnect,
    })
}

fn on_menu_event(app: &tauri::AppHandle, event: tauri::menu::MenuEvent) {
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
        "relink_music" => relink_music(app),
        "backup_retune" => full_backup(app, false),
        "restore_retune" => full_backup(app, true),
        "export_library" => export_library(app),
        "restore_library" => import_library(app, true),
        "merge_library" => import_library(app, false),
        "sync_spotify" => {
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                let services = Arc::clone(&handle.state::<AppState>().services);
                if services.sync_spotify().await.is_err() {
                    let _ = show_event(&handle, AppEvent::SyncFailed);
                }
            });
        }
        "lastfm_importer" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let opened = lastfm_import::commands::open_lastfm_importer(app.clone());
                if let Err(error) = opened.await {
                    notify_error(&app, error);
                }
            });
        }
        "connect_spotify" => spotify_commands::start_spotify_sign_in(app.clone()),
        "disconnect_spotify" => {
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) = spotify_commands::disconnect_spotify(handle.clone()).await {
                    notify_error(&handle, error);
                }
            });
        }
        "player_retune" => show_player(app),
        "player_retroamp" => {
            // Choosing an item checks it, but this is still Retune.
            show_player(app);
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                let services = Arc::clone(&handle.state::<AppState>().services);
                match services.switch_to(RETROAMP).await {
                    Ok(()) => handle.exit(0),
                    Err(error) => notify_error(&handle, error),
                }
            });
        }
        "about_retune" => {
            app.dialog()
                .message(text!(
                    "about-text",
                    version = app.package_info().version.to_string()
                ))
                .title(text!("menu-about"))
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
}

/// The windows translate what is in them. The menu and the titles are ours.
fn follow_language(app: &tauri::AppHandle) -> tauri::Result<()> {
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let state = handle.state::<AppState>();
        let settings = state.settings();
        if !language::show(settings.language.as_deref()) {
            return;
        }
        let translate = || -> tauri::Result<()> {
            *state.menu.lock().expect("menu mutex poisoned") = install_menu(&handle, &settings)?;
            let app = handle.clone();
            tauri::async_runtime::spawn(async move {
                let state = app.state::<AppState>();
                if let Ok(connection) = state.connection().await {
                    let _ = state.menu().sync_connection(&connection);
                }
            });
            for (label, title) in [
                ("preferences", text!("title-preferences")),
                ("lastfm-importer", text!("title-importer")),
            ] {
                if let Some(window) = handle.get_webview_window(label) {
                    window.set_title(&title)?;
                }
            }
            Ok(())
        };
        if let Err(error) = translate() {
            log::warn!("Could not change the language of the menu: {error}");
        }
    })
}

fn show_player(app: &tauri::AppHandle) {
    let state = app.state::<AppState>();
    if let Some([retune, retroamp]) = &state.menu().players {
        let _ = retune.set_checked(true);
        let _ = retroamp.set_checked(false);
    }
}

fn notify_error(app: &tauri::AppHandle, error: impl Into<UserMessage>) {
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

async fn await_startup(
    mut ready: tokio::sync::watch::Receiver<Option<Result<(), UserMessage>>>,
) -> Result<(), UserMessage> {
    ready
        .wait_for(Option::is_some)
        .await
        .map_err(|_| "Startup task ended before initialization completed.")?
        .clone()
        .unwrap()
}

/// Answers a command. The text is for a frontend that does not know the code.
fn not_started(error: UserMessage) -> UserMessage {
    UserMessage {
        message: format!("Retune could not start: {error}"),
        ..error
    }
}

async fn load_startup_files(app_data_dir: PathBuf) -> Result<StartupFiles, UserMessage> {
    let first_library = if cfg!(debug_assertions) {
        FirstLibrary::Demo
    } else {
        FirstLibrary::Empty
    };
    tauri::async_runtime::spawn_blocking(move || load(&app_data_dir, first_library))
        .await
        .map_err(|error| error.to_string())?
}

/// Its look is in `tauri.conf.json`, which says not to create it, so that it can
/// be told the language first.
fn open_main_window(app: &tauri::AppHandle, data_folder: &Path) -> tauri::Result<()> {
    let windows = &app.config().app.windows;
    let main = windows
        .iter()
        .find(|window| window.label == "main")
        .ok_or(tauri::Error::WindowNotFound)?;
    let window = WebviewWindowBuilder::from_config(app, main)?;
    let chosen = saved_language(data_folder);
    language::show(chosen.as_deref());
    language::tell(window, chosen.as_deref()).build()?;
    Ok(())
}

fn finish_startup(
    app: &tauri::AppHandle,
    files: StartupFiles,
) -> Result<(), Box<dyn std::error::Error>> {
    let menu = install_menu(app, &files.settings())?;
    menu.sync_connection(&ConnectionState::default())?;
    app.on_menu_event(on_menu_event);
    let event_app = app.clone();
    let opener = app.clone();
    let services = Services::open(
        files,
        Host {
            version: env!("CARGO_PKG_VERSION").into(),
            development_credentials: cfg!(any(debug_assertions, feature = "dev-token-store")),
            lastfm: credentials_from(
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
    #[cfg(target_os = "windows")]
    let window = app
        .get_webview_window("main")
        .and_then(|window| window.hwnd().ok())
        .map(|hwnd| hwnd.0 as usize as u64);
    #[cfg(not(target_os = "windows"))]
    let window = None;
    let media_keys = MediaKeys::new(&services, window);
    services.prepare_first_view();
    app.manage(AppState {
        services: Arc::clone(&services),
        menu: Mutex::new(menu),
        main_events: main_events::MainEventSink::default(),
        media_keys,
        shutdown_state: AtomicU8::new(0),
        backup_dialog: Arc::new(tokio::sync::Semaphore::new(1)),
    });
    // Events reach the windows from here on.
    services.start(Background::Full);
    if let Some(parent) = app
        .get_webview_window("main")
        .filter(|_| services.missing_after_restore())
    {
        let handle = app.clone();
        app.dialog()
            .message(text!("relink-question"))
            .parent(&parent)
            .buttons(MessageDialogButtons::OkCancelCustom(
                text!("relink-action"),
                text!("replace-no"),
            ))
            .show(move |yes| {
                if yes {
                    relink_music(&handle);
                }
            });
    }
    tauri::async_runtime::spawn(async move {
        if let Err(error) = services.remember_frontend().await {
            log::warn!("Could not remember this player: {error}");
        }
    });
    Ok(())
}

/// Becomes the player that was used last, before this one costs any memory.
/// Returns if that is this one.
#[cfg(unix)]
fn open_chosen_player(data: &std::path::Path) {
    use std::os::unix::process::CommandExt;
    if let Some(mut player) = chosen_frontend(data, &[RETROAMP]) {
        eprintln!("Could not open the other player: {}", player.exec());
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let context = tauri::generate_context!();
    if std::env::args_os().any(|argument| argument == IMPORTER_WINDOW) {
        return importer_program::run(context);
    }
    let data = data_folder(&context.config().identifier);
    #[cfg(unix)]
    if let Some(data) = &data {
        open_chosen_player(data);
    }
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
            main_events::set_main_progress_visible,
            settings_commands::get_settings,
            settings_commands::open_preferences,
            settings_commands::audio_cache_usage,
            settings_commands::clear_audio_cache,
            settings_commands::get_appearance,
            settings_commands::update_settings,
            spotify_commands::connection_state,
            spotify_commands::connect_spotify,
            spotify_commands::start_spotify_sign_in,
            spotify_commands::authorize_spotify_playback,
            spotify_commands::disconnect_spotify,
            spotify_commands::sync_from_spotify,
            spotify_commands::spotify_sync_status,
            spotify_commands::resolve_spotify_route,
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
            playlist_commands::playlist_order,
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
            lastfm::finish_lastfm,
            lastfm::disconnect_lastfm,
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
                        invoke.resolver.reject(not_started(error));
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
                    Err(error) => invoke.resolver.reject(not_started(error)),
                }
            });
            true
        })
        .setup(move |app| {
            let app_data_dir = data.ok_or("This system has no folder for app data.")?;
            open_main_window(app.handle(), &app_data_dir)?;
            app.handle().plugin(
                tauri_plugin_log::Builder::default()
                    .level(log::LevelFilter::Info)
                    // One failed probe can log thousands of invalid MPEG headers.
                    // Keep decoder errors and the player's final load failure.
                    .level_for("symphonia_bundle_mp3::demuxer", log::LevelFilter::Error)
                    .max_file_size(5_000_000)
                    .timezone_strategy(tauri_plugin_log::TimezoneStrategy::UseLocal)
                    .build(),
            )?;
            log::info!(
                target: diagnostics::LOG_TARGET,
                "{}",
                diagnostics::SESSION_START_MARKER
            );
            let handle = app.handle().clone();
            let completion = startup_completion.clone();
            tauri::async_runtime::spawn(async move {
                match load_startup_files(app_data_dir).await {
                    Ok(files) => {
                        let main_handle = handle.clone();
                        let main_completion = completion.clone();
                        if let Err(error) = handle.run_on_main_thread(move || {
                            let result = finish_startup(&main_handle, files)
                                .map_err(|error| error.to_string().into());
                            main_completion.send_replace(Some(result));
                        }) {
                            completion.send_replace(Some(Err(error.to_string().into())));
                        }
                    }
                    Err(error) => {
                        completion.send_replace(Some(Err(error)));
                    }
                }
            });
            Ok(())
        })
        .build(context)
        .expect("error while running tauri application");
    #[cfg(target_os = "macos")]
    {
        // Keep Quit available if recovery is slow or startup fails before
        // install_menu. Check on the main thread to avoid replacing it.
        let handle = app.handle().clone();
        let ready = startup_ready.clone();
        tauri::async_runtime::spawn(async move {
            if matches!(
                tokio::time::timeout(std::time::Duration::from_secs(1), await_startup(ready)).await,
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
                    state.set_importer_open(false);
                }
            }
        }
        tauri::RunEvent::Resumed if ready => {
            let Some(state) = app.try_state::<AppState>() else {
                return;
            };
            let services = Arc::clone(&state.services);
            tauri::async_runtime::spawn(async move { services.computer_woke().await });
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
    use super::*;
    use crate::spotify_commands::{spotify_item_link, SpotifyOpenTarget};
    use retune_app::api::MessageCode;

    #[tokio::test]
    async fn startup_gate_waits_for_authoritative_success_and_preserves_failure() {
        let (complete, ready) = tokio::sync::watch::channel(None);
        let mut pending = Box::pin(await_startup(ready.clone()));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(1), &mut pending)
                .await
                .is_err()
        );
        complete.send_replace(Some(Ok(())));
        assert_eq!(pending.await, Ok(()));
        let folder = "library".to_owned();
        let in_use = UserMessage::from(MessageCode::FolderInUse { folder });
        complete.send_replace(Some(Err(in_use.clone())));
        let failure = await_startup(ready).await.unwrap_err();
        assert_eq!(failure, in_use);
        assert_eq!(not_started(failure).reason, in_use.reason);
        let (_, abandoned) = tokio::sync::watch::channel(None);
        assert!(await_startup(abandoned).await.is_err());
    }

    #[test]
    fn repeated_exit_requests_wait_until_the_drain_is_complete() {
        let state = AtomicU8::new(0);
        assert_eq!(exit_action(&state), ExitAction::StartDrain);
        assert_eq!(exit_action(&state), ExitAction::WaitForDrain);
        state.store(2, Ordering::Release);
        assert_eq!(exit_action(&state), ExitAction::Allow);
    }

    #[test]
    fn spotify_links_are_canonical() {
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
    }
}
