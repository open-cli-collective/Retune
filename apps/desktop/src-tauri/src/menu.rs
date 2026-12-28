//! What the menu of the main window and that of the importer have in common, in
//! the language that is shown.
use tauri::{
    menu::{MenuBuilder, MenuItem, Submenu, SubmenuBuilder},
    AppHandle, Wry,
};

pub(crate) fn app(
    app: &AppHandle,
    preferences: Option<&MenuItem<Wry>>,
) -> tauri::Result<Submenu<Wry>> {
    let mut menu = SubmenuBuilder::new(app, "Retune");
    if let Some(preferences) = preferences {
        menu = menu.item(preferences).separator();
    }
    menu.hide_with_text(text!("menu-hide"))
        .hide_others_with_text(text!("menu-hide-others"))
        .show_all_with_text(text!("menu-show-all"))
        .separator()
        .quit_with_text(text!("menu-quit"))
        .build()
}

pub(crate) fn edit(app: &AppHandle) -> tauri::Result<Submenu<Wry>> {
    SubmenuBuilder::new(app, text!("menu-edit"))
        .undo_with_text(text!("menu-undo"))
        .redo_with_text(text!("menu-redo"))
        .separator()
        .cut_with_text(text!("menu-cut"))
        .copy_with_text(text!("menu-copy"))
        .paste_with_text(text!("menu-paste"))
        .select_all_with_text(text!("menu-select-all"))
        .build()
}

pub(crate) fn window(app: &AppHandle) -> tauri::Result<Submenu<Wry>> {
    SubmenuBuilder::new(app, text!("menu-window"))
        .minimize_with_text(text!("menu-minimize"))
        .maximize_with_text(text!("menu-maximize"))
        .separator()
        .close_window_with_text(text!("menu-close-window"))
        .build()
}

/// For the program that is only the importer. Without one, a Mac shows a menu in
/// English. Other systems would show it in the window, which needs none.
pub(crate) fn install_importer_menu(handle: &AppHandle) -> tauri::Result<()> {
    if cfg!(target_os = "macos") {
        let menu = MenuBuilder::new(handle)
            .items(&[&app(handle, None)?, &edit(handle)?, &window(handle)?])
            .build()?;
        handle.set_menu(menu)?;
    }
    Ok(())
}
