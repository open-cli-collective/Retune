//! A small GPUI player on the same services as the desktop app and the CLI.
mod art;
mod browser;
mod field;
mod lastfm;
mod player;
mod playlist;
mod rows;

use gpui::{
    point, prelude::*, px, size, App, Bounds, Pixels, TitlebarOptions, WindowBounds, WindowOptions,
};
use player::{Player, HEIGHT, SCALE, WIDTH};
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

fn main() -> ExitCode {
    // Never guess the folder: this is a prototype, and that is a real library.
    let data = std::env::args_os()
        .nth(1)
        .or_else(|| std::env::var_os("RETUNE_DATA_DIR"))
        .map(PathBuf::from);
    let Some(data) = data else {
        eprintln!("Usage: retune-mini <data folder>, or set RETUNE_DATA_DIR");
        return ExitCode::FAILURE;
    };
    let (services, messages) = match open(&data) {
        Ok(opened) => opened,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    gpui_platform::application().run(move |cx: &mut App| {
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
        let area = size(px(WIDTH * SCALE), px(HEIGHT * SCALE));
        let options = window_options("Retune Mini", Bounds::centered(None, area, cx));
        let playing = Arc::clone(&services);
        let opened = cx.open_window(options, |window, cx| {
            cx.new(|cx| Player::new(playing, messages, window, cx))
        });
        cx.spawn(async move |cx| {
            if let Err(error) = opened.await {
                eprintln!("{error}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        services.start(Background::Full);
        cx.activate(true);
    });
    ExitCode::SUCCESS
}
