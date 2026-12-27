//! A small GPUI player on the same services as the desktop app and the CLI.
mod art;
mod browser;
mod dock;
mod field;
#[cfg(target_os = "macos")]
mod icon;
mod lastfm;
mod layout;
mod places;
mod player;
mod playlist;
mod resize;
mod rows;

use gpui::{
    actions, point, prelude::*, px, App, Bounds, KeyBinding, Menu, MenuItem, Pixels, Task,
    TitlebarOptions, WindowBounds, WindowHandle, WindowOptions,
};
use layout::Layout;
use player::Player;
use retune_app::{
    api::{self, credentials_from, AppEvent, Background, Host, Services},
    tasks,
};
use std::{
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
};
use tokio::sync::mpsc;

/// The other player. It is there when both are in one app.
const RETUNE: &str = "retune-desktop";

actions!(retroamp, [Quit, ShowRetune, ShowRetroamp]);

type Error = Box<dyn std::error::Error + Send + Sync>;

/// What the services tell the window.
pub enum Message {
    Event(AppEvent),
    /// Only the window's thread can open a web page.
    OpenUrl(String),
}

pub fn open(data: &Path) -> Result<(Arc<Services>, mpsc::UnboundedReceiver<Message>), Error> {
    let files = api::load(data, Default::default())?;
    let (send, messages) = mpsc::unbounded_channel();
    let send = move |message| send.send(message).map_err(|error| error.to_string());
    let send_url = send.clone();
    let services = Services::open(
        files,
        Host {
            version: env!("CARGO_PKG_VERSION").into(),
            development_credentials: cfg!(any(debug_assertions, feature = "dev-token-store")),
            lastfm: credentials_from(
                option_env!("RETUNE_LASTFM_API_KEY"),
                option_env!("RETUNE_LASTFM_SHARED_SECRET"),
            ),
            events: Arc::new(move |event| send(Message::Event(event))),
            open_url: Arc::new(move |url| send_url(Message::OpenUrl(url.into()))),
        },
    )?;
    Ok((services, messages))
}

/// A window that draws its own frame and buttons.
fn window_options(title: &'static str, bounds: Bounds<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(-100.), px(-100.))),
        }),
        app_owns_titlebar_drag: true,
        is_resizable: false,
        ..Default::default()
    }
}

/// With what was open when it was closed.
fn open_player(
    services: Arc<Services>,
    messages: mpsc::UnboundedReceiver<Message>,
    folder: PathBuf,
    cx: &mut App,
) -> Task<gpui::Result<WindowHandle<Player>>> {
    let layout = Layout::read(&folder);
    let screens = places::screens(cx);
    let left = layout.places.get(&places::setup(&screens));
    let left = left.and_then(|place| {
        let screen = place.player.screen(&screens)?;
        let size = player::opening(&layout, Some(screen.free));
        let mut place = place.player(size, &screens)?;
        // GPUI counts from the display.
        place.origin -= screen.frame.origin;
        Some((place, Some(screen.display)))
    });
    let (place, display) = left.unwrap_or_else(|| {
        let display = cx.primary_display();
        let screen = display.map(|display| display.visible_bounds());
        let place = Bounds::centered(None, player::opening(&layout, screen), cx);
        let into_view = screen.map(|screen| dock::into_view(place, screen));
        (place + into_view.unwrap_or_default(), None)
    });
    let mut options = window_options("Retroamp", place);
    options.display_id = display;
    cx.open_window(options, move |window, cx| {
        cx.new(|cx| Player::new(services, messages, folder, layout, window, cx))
    })
}

fn install_menus(services: &Arc<Services>, cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &ShowRetroamp, _| {});
    let services = Arc::clone(services);
    cx.on_action(move |_: &ShowRetune, cx| {
        let services = Arc::clone(&services);
        cx.spawn(async move |cx| {
            let leaving = Arc::clone(&services);
            // The switch needs the services' own runtime.
            let left = tasks::spawn(async move { leaving.switch_to(RETUNE).await }).await;
            match left
                .map_err(|error| error.to_string())
                .and_then(|left| left)
            {
                Ok(()) => cx.update(|cx| cx.quit()),
                Err(error) => services.notify_error(error),
            }
        })
        .detach();
    });
    cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
    let mut menus = vec![Menu::new("Retroamp").items([MenuItem::action("Quit Retroamp", Quit)])];
    if api::installed_frontend(RETUNE).is_some() {
        let player = Menu::new("Player").items([
            MenuItem::action("Retune", ShowRetune),
            MenuItem::action("Retroamp", ShowRetroamp).checked(true),
        ]);
        menus.push(Menu::new("View").items([MenuItem::submenu(player)]));
    }
    cx.set_menus(menus);
}

/// Nobody is left without a player because this one cannot open.
fn open_retune_instead(error: impl std::fmt::Display, data: &Path) {
    eprintln!("{error}");
    if api::installed_frontend(RETUNE).is_some() {
        if let Err(error) = api::start_frontend(RETUNE, data) {
            eprintln!("{error}");
        }
    }
}

fn main() -> ExitCode {
    // Never guess the folder: that is a real library. Retune says which it is.
    let data = std::env::args_os()
        .nth(1)
        .or_else(|| std::env::var_os("RETUNE_DATA_DIR"))
        .map(PathBuf::from);
    let Some(data) = data else {
        eprintln!("Usage: retroamp <data folder>, or set RETUNE_DATA_DIR");
        return ExitCode::FAILURE;
    };
    let (services, messages) = match open(&data) {
        Ok(opened) => opened,
        Err(error) => {
            open_retune_instead(error, &data);
            return ExitCode::FAILURE;
        }
    };
    gpui_platform::application().run(move |cx: &mut App| {
        #[cfg(target_os = "macos")]
        icon::show();
        cx.on_window_closed(|cx, _| {
            // The other window comes and goes.
            let mut windows = cx.windows().into_iter();
            if !windows.any(|window| window.downcast::<Player>().is_some()) {
                cx.quit();
            }
        })
        .detach();
        let closing = Arc::clone(&services);
        cx.on_app_quit(move |_| {
            // GPUI allows 200 ms for the returned future. Saving can take longer.
            tasks::block_on(closing.shutdown());
            async {}
        })
        .detach();
        let opened = open_player(Arc::clone(&services), messages, data.clone(), cx);
        install_menus(&services, cx);
        let opening = Arc::clone(&services);
        cx.spawn(async move |cx| match opened.await {
            Ok(_) => {
                let remember = async move { opening.remember_frontend().await };
                if let Ok(Err(error)) = tasks::spawn(remember).await {
                    eprintln!("{error}");
                }
            }
            Err(error) => {
                open_retune_instead(error, &data);
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        services.start(Background::Full);
        cx.activate(true);
    });
    ExitCode::SUCCESS
}
