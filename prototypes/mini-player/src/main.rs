//! A small GPUI player on the same services as the desktop app and the CLI.
mod art;
mod player;
mod playlist;

use gpui::{
    point, prelude::*, px, size, App, Bounds, TitlebarOptions, WindowBounds, WindowOptions,
};
use player::{Player, HEIGHT, SCALE, WIDTH};
use retune_app::{
    lastfm::connection::credentials_from,
    services::{AppEvent, Background, Host, Services},
    startup, tasks,
};
use std::{
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
};
use tokio::sync::mpsc;

type Error = Box<dyn std::error::Error + Send + Sync>;

pub fn open(data: &Path) -> Result<(Arc<Services>, mpsc::UnboundedReceiver<AppEvent>), Error> {
    let files = startup::load(data, Default::default)?;
    let (send, events) = mpsc::unbounded_channel();
    let services = Services::open(
        data,
        files,
        Host {
            version: env!("CARGO_PKG_VERSION").into(),
            development_credentials: cfg!(any(debug_assertions, feature = "dev-token-store")),
            lastfm: credentials_from(
                option_env!("RETUNE_LASTFM_API_KEY"),
                option_env!("RETUNE_LASTFM_SHARED_SECRET"),
            ),
            events: Arc::new(move |event| send.send(event).map_err(|error| error.to_string())),
            open_url: Arc::new(|_| Err("Connect accounts in Retune first.".into())),
        },
    )?;
    Ok((services, events))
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
    let (services, events) = match open(&data) {
        Ok(opened) => opened,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    gpui_platform::application().run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let closing = Arc::clone(&services);
        cx.on_app_quit(move |_| {
            // GPUI allows 200 ms for the returned future. Saving can take longer.
            tasks::block_on(closing.shutdown());
            async {}
        })
        .detach();
        let area = size(px(WIDTH * SCALE), px(HEIGHT * SCALE));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, area, cx))),
            titlebar: Some(TitlebarOptions {
                title: Some("Retune Mini".into()),
                appears_transparent: true,
                // The window draws its own buttons.
                traffic_light_position: Some(point(px(-100.), px(-100.))),
            }),
            app_owns_titlebar_drag: true,
            is_resizable: false,
            ..Default::default()
        };
        let playing = Arc::clone(&services);
        let opened = cx.open_window(options, |window, cx| {
            cx.new(|cx| Player::new(playing, events, window, cx))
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
