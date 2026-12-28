//! The menu bar. An item is enabled while something handles its action.
use crate::player::Player;
#[cfg(not(target_os = "macos"))]
use gpui::PromptLevel;
use gpui::{actions, App, Context, KeyBinding, Menu, MenuItem, OsAction, Window};
use retune_app::{
    api::{self, ConnectionState, Services},
    tasks,
};
use std::sync::Arc;

/// The other player. It is there when both are in one app.
pub const RETUNE: &str = "retune-desktop";

actions!(
    retroamp,
    [
        About,
        ShowPreferences,
        Hide,
        HideOthers,
        ShowAll,
        Quit,
        GetInfo,
        SyncSpotify,
        OpenImporter,
        AddMusic,
        ExportLibrary,
        RestoreLibrary,
        MergeLibrary,
        Cut,
        Copy,
        Paste,
        SelectAll,
        ShowRetune,
        ShowRetroamp,
        PlayPause,
        Previous,
        Next,
        ConnectSpotify,
        DisconnectSpotify,
        /// Nothing handles this one, so it is only something to read.
        Status,
        Minimize,
        CloseWindow,
    ]
);

/// With the main modifier key of the system.
macro_rules! keys {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $key)
        } else {
            concat!("ctrl-", $key)
        }
    };
}

pub fn install(services: &Arc<Services>, cx: &mut App) {
    cx.on_action(|_: &About, cx| about(cx));
    cx.on_action(|_: &ShowPreferences, cx| {
        on_player(cx, |this, _, cx| this.show_preferences(cx));
    });
    cx.on_action(|_: &GetInfo, cx| get_info(cx));
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &SyncSpotify, cx| on_player(cx, |this, _, cx| this.sync_spotify(cx)));
    cx.on_action(|_: &OpenImporter, cx| on_player(cx, |this, _, cx| this.open_importer(cx)));
    cx.on_action(|_: &AddMusic, cx| on_player(cx, |this, _, cx| this.choose_files(cx)));
    cx.on_action(|_: &ExportLibrary, cx| on_player(cx, |this, _, cx| this.export_library(cx)));
    cx.on_action(|_: &RestoreLibrary, cx| {
        on_player(cx, |this, w, cx| this.import_library(true, w, cx))
    });
    cx.on_action(|_: &MergeLibrary, cx| {
        on_player(cx, |this, w, cx| this.import_library(false, w, cx))
    });
    cx.on_action(|_: &PlayPause, cx| on_player(cx, |this, _, cx| this.play_or_pause(cx)));
    cx.on_action(|_: &Previous, cx| on_player(cx, |this, _, cx| this.step(-1, cx)));
    cx.on_action(|_: &Next, cx| on_player(cx, |this, _, cx| this.step(1, cx)));
    cx.on_action(|_: &ConnectSpotify, cx| on_player(cx, |this, _, cx| this.connect_spotify(cx)));
    cx.on_action(|_: &DisconnectSpotify, cx| {
        on_player(cx, |this, _, cx| this.disconnect_spotify(cx))
    });
    cx.on_action(|_: &Minimize, cx| on_front(cx, |window| window.minimize_window()));
    cx.on_action(|_: &CloseWindow, cx| on_front(cx, |window| window.remove_window()));
    cx.on_action(|_: &ShowRetroamp, _| {});
    let services = Arc::clone(services);
    cx.on_action(move |_: &ShowRetune, cx| show_retune(Arc::clone(&services), cx));
    cx.bind_keys([
        KeyBinding::new(keys!(","), ShowPreferences, None),
        KeyBinding::new(keys!("i"), GetInfo, None),
        KeyBinding::new(keys!("h"), Hide, None),
        KeyBinding::new(keys!("alt-h"), HideOthers, None),
        KeyBinding::new(keys!("q"), Quit, None),
        KeyBinding::new(keys!("o"), AddMusic, None),
        KeyBinding::new(keys!("x"), Cut, None),
        KeyBinding::new(keys!("c"), Copy, None),
        KeyBinding::new(keys!("v"), Paste, None),
        KeyBinding::new(keys!("a"), SelectAll, None),
        KeyBinding::new(keys!("m"), Minimize, None),
        KeyBinding::new(keys!("w"), CloseWindow, None),
    ]);
    show(None, cx);
}

/// Menus have no other way to change.
pub fn show(connection: Option<&ConnectionState>, cx: &App) {
    cx.set_menus(menus(connection, api::installed_frontend(RETUNE).is_some()));
}

fn menus(connection: Option<&ConnectionState>, with_retune: bool) -> Vec<Menu> {
    let mut file = vec![
        MenuItem::action("Get Info", GetInfo),
        MenuItem::separator(),
        MenuItem::action("Sync from Spotify", SyncSpotify),
    ];
    if with_retune {
        // It is a window of that program.
        file.push(MenuItem::action("Last.fm Importer…", OpenImporter));
    }
    file.extend([
        MenuItem::separator(),
        MenuItem::action("Add Local Files or Folders…", AddMusic),
        MenuItem::separator(),
        MenuItem::action("Export Library…", ExportLibrary),
        MenuItem::action("Restore Library…", RestoreLibrary),
        MenuItem::action("Merge Library…", MergeLibrary),
    ]);
    let mut menus = vec![
        Menu::new("Retroamp").items([
            MenuItem::action("About Retroamp", About),
            MenuItem::separator(),
            MenuItem::action("Preferences…", ShowPreferences),
            MenuItem::separator(),
            MenuItem::action("Hide Retroamp", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Retroamp", Quit),
        ]),
        Menu::new("File").items(file),
        Menu::new("Edit").items([
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
        ]),
    ];
    if with_retune {
        let player = Menu::new("Player").items([
            MenuItem::action("Retune", ShowRetune),
            MenuItem::action("Retroamp", ShowRetroamp).checked(true),
        ]);
        menus.push(Menu::new("View").items([MenuItem::submenu(player)]));
    }
    menus.push(Menu::new("Controls").items([
        MenuItem::action("Play/Pause", PlayPause),
        MenuItem::action("Previous", Previous),
        MenuItem::action("Next", Next),
    ]));
    menus.push(Menu::new("Account").items(account(connection)));
    menus.push(Menu::new("Window").items([
        MenuItem::action("Minimize", Minimize),
        MenuItem::action("Close", CloseWindow),
    ]));
    menus
}

/// Only what can be done now.
fn account(connection: Option<&ConnectionState>) -> Vec<MenuItem> {
    let connect = || MenuItem::action("Connect to Spotify…", ConnectSpotify);
    let disconnect = || MenuItem::action("Disconnect from Spotify", DisconnectSpotify);
    let (mut items, status) = match connection {
        None => return vec![MenuItem::action("Looking for the account…", Status)],
        Some(to) if to.needs_reauth => (
            vec![connect(), disconnect()],
            "Connected, new permissions needed",
        ),
        Some(to) if to.connected => (vec![disconnect()], "Connected"),
        Some(_) => (vec![connect()], "Not connected"),
    };
    items.extend([MenuItem::separator(), MenuItem::action(status, Status)]);
    items
}

/// A menu works on the player whatever window is in front. Actions arrive
/// while that window is in use, so this waits until it is free.
pub fn on_player(
    cx: &mut App,
    act: impl FnOnce(&mut Player, &mut Window, &mut Context<Player>) + 'static,
) {
    cx.defer(move |cx| {
        let mut windows = cx.windows().into_iter();
        if let Some(player) = windows.find_map(|window| window.downcast::<Player>()) {
            let _ = player.update(cx, act);
        }
    });
}

fn get_info(cx: &mut App) {
    let front = cx.active_window();
    on_player(cx, move |this, _, cx| {
        let library = this.library.map(|library| library.into());
        this.show_info(front.is_some() && front == library, cx);
    });
}

fn on_front(cx: &mut App, act: fn(&mut Window)) {
    cx.defer(move |cx| {
        if let Some(window) = cx.active_window() {
            let _ = window.update(cx, |_, window, _| act(window));
        }
    });
}

fn show_retune(services: Arc<Services>, cx: &mut App) {
    cx.spawn(async move |cx| {
        let leaving = Arc::clone(&services);
        // The switch needs the services' own runtime.
        let left = tasks::spawn(async move { leaving.switch_to(RETUNE).await }).await;
        match left
            .map_err(|error| error.to_string().into())
            .and_then(|left| left)
        {
            Ok(()) => cx.update(|cx| cx.quit()),
            Err(error) => services.notify_error(error),
        }
    })
    .detach();
}

/// The one that every Mac app has, with the version of the app around this.
#[cfg(target_os = "macos")]
fn about(_: &mut App) {
    use objc2::{runtime::AnyObject, MainThreadMarker};
    use objc2_app_kit::{NSAboutPanelOptionApplicationName, NSApplication};
    use objc2_foundation::{NSDictionary, NSString};
    let Some(thread) = MainThreadMarker::new() else {
        return;
    };
    let name = NSString::from_str("Retroamp");
    // SAFETY: This option is a string, as AppKit expects.
    unsafe {
        let options = NSDictionary::<NSString, AnyObject>::from_slices(
            &[NSAboutPanelOptionApplicationName],
            &[&*name],
        );
        NSApplication::sharedApplication(thread).orderFrontStandardAboutPanelWithOptions(&options);
    }
}

#[cfg(not(target_os = "macos"))]
fn about(cx: &mut App) {
    on_player(cx, |_, window, cx| {
        let about = "Retroamp, a small player for Retune";
        drop(window.prompt(PromptLevel::Info, about, None, &["OK"], cx));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(items: &[MenuItem]) -> Vec<&str> {
        let names = items.iter().filter_map(|item| match item {
            MenuItem::Action { name, .. } => Some(name.as_ref()),
            _ => None,
        });
        names.collect()
    }

    #[test]
    fn the_account_menu_has_what_can_be_done_now() {
        let mut to = ConnectionState::default();
        let shown = |to: Option<&ConnectionState>| names(&account(to)).join(", ");
        assert_eq!(shown(None), "Looking for the account…");
        assert_eq!(shown(Some(&to)), "Connect to Spotify…, Not connected");
        to.connected = true;
        assert_eq!(shown(Some(&to)), "Disconnect from Spotify, Connected");
        to.needs_reauth = true;
        assert_eq!(
            shown(Some(&to)),
            "Connect to Spotify…, Disconnect from Spotify, Connected, new permissions needed"
        );
    }

    #[test]
    fn the_other_player_is_offered_only_if_it_is_there() {
        let shown = |with| menus(None, with).iter().any(|menu| menu.name == "View");
        assert!(shown(true));
        assert!(!shown(false));
        // The importer comes with it.
        let importer = |with| {
            let menus = menus(None, with);
            let file = menus.iter().find(|menu| menu.name == "File").unwrap();
            names(&file.items).contains(&"Last.fm Importer…")
        };
        assert!(importer(true));
        assert!(!importer(false));
    }
}
