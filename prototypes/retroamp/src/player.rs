//! The window: what it shows, and what each control asks the services to do.
use crate::{
    art,
    browser::{self, columns::Shown, Browser, Tab},
    dock::{
        into_view,
        native::{self, Native},
        Dock, Pair,
    },
    frame::{self, Side},
    info::Info,
    label::{letters_in, lit, room_of, switch},
    language::{self, t},
    lastfm::{Lastfm, STRIP_HEIGHT},
    layout::Layout,
    main_menu::{self, BUTTON},
    menus,
    places::{self, Back, Keeper, Next, Windows},
    playlist::{rows_on, Playlist},
    preferences::Preferences,
    resize::{self, Pull},
    rows::along,
    words::words,
    Message,
};
use gpui::{
    div, point, prelude::*, px, rgb, size, App, Bounds, Context, Div, ElementId, ExternalPaths,
    FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PathPromptOptions, Pixels, PlatformDisplay, Point, Render, SharedString, Size, Stateful, Task,
    Window, WindowHandle,
};
use retune_app::{
    api::{
        AppEvent, ConnectionState, ListSource, MediaKeys, PlayOutcome, PlayerStateEvent,
        RepeatMode, Services, SettingsView, TrackRef, TransportPreference, UserMessage,
    },
    tasks,
};
use std::{future::Future, path::PathBuf, rc::Rc, sync::Arc, time::Duration};
use tokio::sync::mpsc;

/// The window is laid out in skin pixels, each drawn as a block this large.
pub const SCALE: f32 = 2.;
pub const WIDTH: f32 = 275.;
pub const HEIGHT: f32 = 116.;

/// How long nothing moves until the windows and monitors are at rest.
const REST: Duration = Duration::from_secs(1);

/// Left edge, top, width and height, in skin pixels.
pub type Area = (f32, f32, f32, f32);
pub const SEEK: Area = (16., 72., 243., 10.);
pub const VOLUME: Area = (110., 56., 62., 11.);
pub const THUMB: f32 = 14.;
/// Letters of both are equally wide, so tests on Linux find what does not fit on a
/// Mac. GPUI does not know names like `monospace` there.
pub const FONT: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else {
    "DejaVu Sans Mono"
};
/// How much of the title fits, in letters of the usual width.
const TITLE_ROOM: f32 = 33.;

#[derive(Clone, Copy, PartialEq)]
pub enum Slider {
    Seek,
    Volume,
    List,
}

pub struct Player {
    pub services: Arc<Services>,
    media_keys: Option<MediaKeys>,
    focus: FocusHandle,
    pub playlist: Playlist,
    pub lastfm: Lastfm,
    /// The window that ML opens.
    pub library: Option<WindowHandle<Browser>>,
    opening: Option<Task<()>>,
    /// What it was like when it was last open.
    tab: Option<Tab>,
    /// The lists and columns of the library.
    shown: Shown,
    library_size: Size<Pixels>,
    /// How high the user made the playlist. A smaller screen shows fewer rows.
    pub playlist_rows: usize,
    /// Where the layout is saved.
    folder: PathBuf,
    /// Where this window is, to open the other next to it.
    bounds: Bounds<Pixels>,
    /// It fills the screen or a side of it.
    filled: bool,
    display: Option<Rc<dyn PlatformDisplay>>,
    /// To move the other window along, where the platform can.
    native: Option<Native>,
    keeper: Keeper,
    resting: Option<Task<()>>,
    /// Unknown until they have been read.
    pub connection: Option<ConnectionState>,
    has_music: Option<bool>,
    /// Someone asked for a sync, and waits for it.
    pub syncing: bool,
    pub preferences: Side<Preferences>,
    pub info: Side<Info>,
    /// A question about a backup is open.
    pub asking: bool,
    pub state: PlayerStateEvent,
    pub settings: SettingsView,
    pub stars: u8,
    /// In kilobits per second.
    quality: Option<u32>,
    /// Shown instead of the title for a few seconds.
    pub message: Option<SharedString>,
    show_remaining: bool,
    /// Which of the menus is open, where Retroamp draws them.
    pub menu: Option<usize>,
    /// The slider being dragged, and where it is, from 0 to 1.
    drag: Option<(Slider, f32)>,
    /// The newest volume that has not been sent yet.
    next_volume: Option<u8>,
    sending_volume: bool,
    scrolled: usize,
    scrolling: Option<Task<()>>,
    clear_message: Option<Task<()>>,
    looking: Option<Task<()>>,
}

fn height(playlist: &Playlist, lastfm: bool) -> f32 {
    HEIGHT + playlist.height() + if lastfm { STRIP_HEIGHT } else { 0. }
}

/// Without anything open below it.
pub fn smallest() -> Size<Pixels> {
    size(px(WIDTH * SCALE), px(HEIGHT * SCALE))
}

/// How large the player opens, with what was open below it.
pub fn opening(layout: &Layout, screen: Option<Bounds<Pixels>>) -> Size<Pixels> {
    let height = height(&Playlist::new(layout, screen), layout.lastfm);
    size(px(WIDTH * SCALE), px(height * SCALE))
}

impl Player {
    pub fn new(
        services: Arc<Services>,
        mut messages: mpsc::UnboundedReceiver<Message>,
        folder: PathBuf,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.spawn(async move |this, cx| {
            while let Some(message) = messages.recv().await {
                let received = this.update(cx, |this, cx| match message {
                    Message::Event(event) => this.receive(event, cx),
                    Message::OpenUrl(url) => cx.open_url(&url),
                });
                if received.is_err() {
                    return;
                }
            }
        })
        .detach();
        cx.observe_window_activation(window, Self::finish_lastfm)
            .detach();
        cx.observe_window_bounds(window, |this, window, cx| {
            let before = std::mem::replace(&mut this.bounds, window.bounds());
            this.display = window.display(cx);
            let resized = before.size != this.bounds.size;
            this.with_pair(if resized { Pair::fit } else { Pair::settle }, cx);
            this.moved(cx);
            if frame::restored(&mut this.filled, window) {
                // Not during the call that tells the size, which would miss the new one.
                cx.spawn_in(window, async move |this, cx| {
                    let _ = this.update_in(cx, |this, window, cx| this.fit(window, cx));
                })
                .detach();
            }
        })
        .detach();
        let this = cx.weak_entity();
        cx.observe_displays(move |_, cx| {
            let _ = this.update(cx, |this, cx| this.moved(cx));
        })
        .detach();
        cx.on_app_quit(|this, cx| {
            // What moved just before that did not come to rest yet.
            if this.keeper.rest(&this.windows(cx), places::screens(cx)) == Next::Save {
                this.save_layout();
            }
            async {}
        })
        .detach();
        let native = Native::of(window);
        let windows = Windows {
            player: native.as_ref().map_or(window.bounds(), Native::frame),
            library: None,
        };
        let keeper = Keeper::new(layout.places.clone(), &windows, places::screens(cx));
        let display = window.display(cx);
        let screen = display.as_ref().map(|display| display.visible_bounds());
        let mut this = Self {
            settings: services.settings(),
            services,
            media_keys: None,
            focus,
            playlist: Playlist::new(&layout, screen),
            lastfm: Lastfm::new(layout.lastfm),
            library: None,
            opening: None,
            tab: layout.tab,
            shown: layout.shown.clone(),
            library_size: layout.library_size,
            playlist_rows: layout.playlist_rows,
            folder,
            bounds: window.bounds(),
            filled: frame::fills(window),
            display,
            native,
            keeper,
            resting: None,
            connection: None,
            has_music: None,
            syncing: false,
            asking: false,
            preferences: Side::default(),
            info: Side::default(),
            state: PlayerStateEvent::default(),
            stars: 0,
            quality: None,
            message: None,
            show_remaining: false,
            menu: None,
            drag: None,
            next_volume: None,
            sending_volume: false,
            scrolled: 0,
            scrolling: None,
            clear_message: None,
            looking: None,
        };
        this.look_for_music(cx);
        this.reload_playlist(true, cx);
        if layout.library {
            // It needs a finished player. The keys stay with that one.
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |this, cx| this.open_library(false, cx));
            })
            .detach();
        }
        this
    }

    /// Not part of `new`, because tests must not take the keys of the computer.
    pub fn use_media_keys(&mut self) {
        // Only Windows needs a window for this, and Retroamp is not made for it.
        let keys = MediaKeys::new(&self.services, None);
        keys.update(&self.state);
        self.media_keys = Some(keys);
    }

    fn receive(&mut self, event: AppEvent, cx: &mut Context<Self>) {
        if let Some(library) = self.library {
            let _ = library.update(cx, |library, _, cx| library.receive(&event, cx));
        }
        match event {
            AppEvent::Player(state) => {
                if let Some(keys) = &self.media_keys {
                    keys.update(&state);
                }
                let new_track = state.uri != self.state.uri;
                self.state = state;
                if new_track {
                    self.scrolled = 0;
                    self.read_track(cx);
                }
                self.follow_queue(cx);
                self.update_scrolling(cx);
            }
            AppEvent::LibraryChanged => {
                self.read_track(cx);
                self.reload_playlist(false, cx);
                self.look_for_music(cx);
            }
            AppEvent::ConnectionChanged(_) => self.look_for_music(cx),
            AppEvent::PlaylistsChanged => self.reload_playlist(false, cx),
            AppEvent::SettingsChanged(_) => {
                self.settings = self.services.settings();
                if language::choose(self.settings.language.as_deref()) {
                    self.speak(cx);
                }
            }
            AppEvent::OperationError(message) | AppEvent::Notice(message) => {
                self.say(words(message), cx)
            }
            AppEvent::LastfmChanged => self.read_lastfm(cx),
            AppEvent::LastfmSettingsWanted => {
                // From the importer, which is a program of its own.
                cx.activate(true);
                menus::on_player(cx, |this, window, cx| {
                    window.activate_window();
                    if !this.lastfm.open {
                        this.toggle_lastfm(window, cx);
                    }
                });
            }
            AppEvent::PlaybackAuthorizationRequired(_) => {
                self.say(t!("says-allow-playing"), cx);
                self.show_library(Some(Tab::Spotify), cx);
            }
            // Only of a sync that someone waits for.
            AppEvent::SyncProgress(Some(message)) if self.syncing => self.say(words(message), cx),
            AppEvent::LocalImportStarted => self.say(t!("says-adding"), cx),
            // Failures were already reported, and must stay readable.
            AppEvent::LocalImportComplete(summary)
                if summary.failure_count == 0 && !summary.added.is_empty() =>
            {
                self.say(t!("says-added", count = summary.added.len()), cx)
            }
            _ => return,
        }
        cx.notify();
    }

    /// Everything is worded when it is drawn, but the system keeps the menus and
    /// the names of windows.
    fn speak(&mut self, cx: &mut Context<Self>) {
        menus::show(self.connection.as_ref(), cx);
        self.read_track(cx);
        if let Some(window) = self.preferences.window {
            let title = t!("preferences-title");
            let _ = window.update(cx, |_, window, _| window.set_window_title(&title));
        }
        if let Some(window) = self.info.window {
            let title = t!("info-title");
            let _ = window.update(cx, |_, window, _| window.set_window_title(&title));
        }
        cx.refresh_windows();
    }

    /// Decides what the empty player suggests.
    fn look_for_music(&mut self, cx: &mut Context<Self>) {
        self.has_music = Some(self.services.has_music());
        let services = Arc::clone(&self.services);
        let look = tasks::spawn(async move { services.connection().await });
        self.looking = Some(cx.spawn(async move |this, cx| {
            if let Ok(Ok(connection)) = look.await {
                let _ = this.update(cx, |this, cx| {
                    if this.connection.as_ref() != Some(&connection) {
                        menus::show(Some(&connection), cx);
                        this.connection = Some(connection);
                    }
                    cx.notify();
                });
            }
        }));
    }

    /// Nothing scrolls while nothing plays, so these have to fit.
    fn suggestion(&self) -> String {
        let connected = self.connection.as_ref().map(|to| to.connected);
        match (self.has_music, connected) {
            (None, _) | (_, None) => String::new(),
            (Some(true), _) => t!("suggest-playing"),
            (Some(false), Some(true)) => t!("suggest-finding"),
            (Some(false), Some(false)) => t!("suggest-connecting"),
        }
    }

    fn toggle_library(&mut self, cx: &mut Context<Self>) {
        match self.library {
            Some(library) => {
                let _ = library.update(cx, |_, window, _| window.remove_window());
            }
            None => self.show_library(None, cx),
        }
    }

    /// On that tab, or the last one.
    pub fn show_library(&mut self, tab: Option<Tab>, cx: &mut Context<Self>) {
        if let Some(library) = self.library {
            let _ = library.update(cx, |library, window, cx| {
                if let Some(tab) = tab {
                    library.show(tab, cx);
                }
                window.activate_window();
            });
            return;
        }
        self.tab = tab.or(self.tab);
        self.open_library(true, cx);
    }

    fn open_library(&mut self, focus: bool, cx: &mut Context<Self>) {
        if self.library.is_some() || self.opening.is_some() {
            return;
        }
        // Spotify comes first for someone who has no music yet.
        let first = match self.has_music {
            Some(false) => Tab::Spotify,
            _ => Tab::Library,
        };
        let tab = *self.tab.get_or_insert(first);
        let wanted = self.library_size;
        let screens = places::screens(cx);
        let arranged = self.native.as_ref().and_then(|native| {
            let player = native.frame();
            // One that opens by itself was there with the player.
            let left = self.keeper.library();
            let back = if focus { Back::New } else { self.keeper.back };
            let fit = |room| browser::within(wanted, room);
            let windows = places::both(player, left, back, &screens, fit)?;
            let from = places::screen_of(player, &screens)?.frame.origin;
            Some((windows.player, windows.library?, from))
        });
        let place = match arranged {
            // GPUI counts from the player's display.
            Some((_, (library, _), from)) => library - from,
            // The player cannot move.
            None => {
                let screen = self.screen();
                let library = screen.map_or(wanted, |screen| browser::within(wanted, screen.size));
                let dock = Dock::beside(self.bounds, library, screen);
                Bounds::new(dock.place(self.bounds, library), library)
            }
        };
        let mut options = crate::window_options("Retune", place);
        options.display_id = self.display_id();
        options.window_min_size = options.window_min_size.map(|_| browser::least());
        // Where it is dragged by us, the system must not drag it as well.
        options.is_movable = self.native.is_none();
        options.focus = focus;
        let (services, player) = (Arc::clone(&self.services), cx.weak_entity());
        let shown = self.shown.clone();
        let (native, moving) = (self.native.clone(), self.native.clone());
        let opened = cx.open_window(options, move |window, cx| {
            cx.new(|cx| Browser::new(services, player, native, (tab, shown), window, cx))
        });
        self.opening = Some(cx.spawn(async move |this, cx| {
            let opened = opened.await;
            let pair = opened.as_ref().ok().and_then(|library| {
                let pair = library.read_with(cx, |library, _| library.pair.clone());
                pair.ok().flatten()
            });
            if let (Some(pair), Some(player), Some(to)) = (pair, moving, arranged) {
                let (place, (library, dock), _) = to;
                let place = Bounds::new(place.origin, player.frame().size);
                pair.arrange(place, library, dock);
            }
            let _ = this.update(cx, |this, cx| {
                this.opening = None;
                match opened {
                    Ok(library) => {
                        this.library = Some(library);
                        this.watch_library(library, cx);
                        if !focus {
                            let windows = this.windows(cx);
                            this.keeper.arranged(&windows);
                        }
                        // Another one may have been asked for meanwhile.
                        if let Some(tab) = this.tab.filter(|&wanted| wanted != tab) {
                            let _ = library.update(cx, |library, _, cx| library.show(tab, cx));
                        }
                        this.save_layout();
                    }
                    Err(error) => this.say(error.to_string(), cx),
                }
                cx.notify();
            });
        }));
    }

    fn watch_library(&mut self, library: WindowHandle<Browser>, cx: &mut Context<Self>) {
        if let Ok(library) = library.entity(cx) {
            cx.observe(&library, |this, library, cx| {
                let library = library.read(cx);
                let tab = Some(library.tab);
                if this.tab != tab || this.shown != *library.shown() {
                    this.tab = tab;
                    this.shown = library.shown().clone();
                    this.save_layout();
                }
            })
            .detach();
            cx.observe_release(&library, |this, library, cx| {
                this.library = None;
                this.tab = Some(library.tab);
                // Not when quitting: the player is gone by then.
                this.save_layout();
                cx.notify();
            })
            .detach();
        }
    }

    fn pair(&self, cx: &App) -> Option<Rc<Pair>> {
        let library = self.library?.entity(cx).ok()?;
        library.read(cx).pair.clone()
    }

    fn with_pair(&self, act: fn(&Pair), cx: &mut Context<Self>) {
        if let Some(pair) = self.pair(cx) {
            cx.spawn(async move |_, _| act(&pair)).detach();
        }
    }

    pub fn windows(&self, cx: &App) -> Windows {
        let pair = self.pair(cx);
        Windows {
            player: self.native.as_ref().map_or(self.bounds, Native::frame),
            library: pair.map(|pair| (pair.library(), pair.chosen())),
        }
    }

    /// A window, or a monitor. Waits until everything is at rest: monitors come
    /// and go for a moment when a Mac wakes up.
    pub fn moved(&mut self, cx: &mut Context<Self>) {
        self.resting = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REST).await;
                if !native::mouse_is_down() {
                    break;
                }
            }
            let Ok(Some((to, pair, player))) = this.update(cx, Self::rest) else {
                return;
            };
            // Moving a window calls back, so not during an update.
            match (pair, to.library) {
                (Some(pair), Some((library, dock))) => pair.arrange(to.player, library, dock),
                _ => player.set_frame(to.player),
            }
            let _ = this.update(cx, |this, cx| {
                let windows = this.windows(cx);
                this.keeper.arranged(&windows);
            });
        }));
    }

    /// Where to move the windows, if they have to.
    fn rest(&mut self, cx: &mut Context<Self>) -> Option<(Windows, Option<Rc<Pair>>, Native)> {
        let screens = places::screens(cx);
        let place = match self.keeper.rest(&self.windows(cx), screens.clone()) {
            Next::Stay => return None,
            Next::Save => {
                self.save_layout();
                return None;
            }
            Next::Arrange(place) => place,
        };
        let native = self.native.clone()?;
        if self.playlist.open {
            let screen = place.player.screen(&screens).map(|screen| screen.free);
            self.playlist.rows.shown = rows_on(screen, self.playlist_rows);
            cx.notify();
        }
        let size = size(px(WIDTH * SCALE), px(self.height() * SCALE));
        let player = place.player(size, &screens)?;
        let back = place.back(&screens);
        let pair = self.pair(cx);
        let wanted = self.library_size;
        let to = match pair {
            Some(_) => places::both(player, place.library.as_ref(), back, &screens, |room| {
                browser::within(wanted, room)
            })?,
            None => Windows {
                player,
                library: None,
            },
        };
        Some((to, pair, native))
    }

    pub fn library_resized(&mut self, size: Size<Pixels>) {
        self.library_size = size;
        self.save_layout();
    }

    pub fn save_layout(&self) {
        let layout = Layout {
            playlist: self.playlist.open,
            playlist_rows: self.playlist_rows,
            lastfm: self.lastfm.open,
            library: self.library.is_some() || self.opening.is_some(),
            tab: self.tab,
            shown: self.shown.clone(),
            library_size: self.library_size,
            places: self.keeper.places.clone(),
        };
        // Not worth a message: the windows are fine until the next start.
        if let Err(error) = layout.save(&self.folder) {
            eprintln!("{error}");
        }
    }

    pub fn height(&self) -> f32 {
        height(&self.playlist, self.lastfm.open)
    }

    pub fn display_id(&self) -> Option<gpui::DisplayId> {
        self.display.as_ref().map(|display| display.id())
    }

    /// The free part of the display that the player is on now.
    pub fn screen(&self) -> Option<Bounds<Pixels>> {
        let display = self.display.as_ref();
        display.map(|display| display.visible_bounds())
    }

    /// Makes room for the parts that are open.
    pub fn fit(&self, window: &mut Window, cx: &mut App) {
        // There is room already, and once it is restored this comes again.
        if frame::fills(window) {
            return;
        }
        let height = px(self.height() * SCALE);
        window.resize(size(px(WIDTH * SCALE), height));
        let Some(player) = self.native.clone() else {
            return;
        };
        if self.playlist.held.is_some() || height <= self.bounds.size.height {
            return;
        }
        // What just opened would be of no use below the screen.
        cx.spawn(async move |_| {
            if let Some(screen) = player.screen() {
                let place = player.frame();
                let up = into_view(place, screen).y.min(px(0.));
                player.move_to(place.origin + point(px(0.), up));
            }
        })
        .detach();
    }

    /// The lower edge of the window, which makes the playlist higher.
    fn edges(&self, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let fixed = [(-1., 0.), (1., 0.), (0., -1.)].map(|(x, y)| Pull { x, y });
        let player = cx.weak_entity();
        resize::edges((WIDTH, self.height()), &fixed, move |_, event, _, cx| {
            let _ = player.update(cx, |this, cx| {
                this.playlist.held = Some((event.position.y, this.playlist.rows.shown));
                cx.notify();
            });
        })
    }

    fn follow_edge(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (player, held) = (cx.weak_entity(), cx.weak_entity());
        resize::follow(
            move |mouse, window, cx| {
                let _ = player.update(cx, |this, cx| this.pull_playlist(mouse.y, window, cx));
            },
            move |_, cx| {
                let _ = held.update(cx, |this, cx| {
                    let Some((_, before)) = this.playlist.held.take() else {
                        return;
                    };
                    // A click on the grip chooses nothing.
                    let rows = this.playlist.rows.shown;
                    if rows != before {
                        this.playlist_rows = rows;
                        this.save_layout();
                    }
                    cx.notify();
                });
            },
        )
    }

    /// Also for Get Info. A new rating sends no event.
    fn read_track(&mut self, cx: &mut Context<Self>) {
        if let Some(info) = self.info.window {
            let _ = info.update(cx, |info, _, cx| info.read(cx));
        }
        let track = self.state.track_id.and_then(|id| self.services.track(id));
        let track = track.as_ref();
        self.stars = track
            .and_then(|track| track.rating)
            .map_or(0, |rating| rating.stars);
        self.quality = track.and_then(|track| track.bitrate_kbps);
    }

    pub fn say(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.message = Some(text.into());
        self.scrolled = 0;
        self.update_scrolling(cx);
        self.clear_message = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = this.update(cx, |this, cx| {
                this.message = None;
                this.scrolled = 0;
                this.update_scrolling(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The timer only exists while something moves.
    fn update_scrolling(&mut self, cx: &mut Context<Self>) {
        let moves = letters_in(&self.title()) > TITLE_ROOM
            && (self.state.is_playing || self.message.is_some());
        if !moves {
            self.scrolling = None;
        } else if self.scrolling.is_none() {
            self.scrolling = Some(cx.spawn(async move |this, cx| loop {
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
                let moved = this.update(cx, |this, cx| {
                    this.scrolled += 1;
                    cx.notify();
                });
                if moved.is_err() {
                    return;
                }
            }));
        }
    }

    /// Runs off the window's thread and shows what went wrong.
    pub fn run<F>(&self, work: impl FnOnce(Arc<Services>) -> F, cx: &mut Context<Self>)
    where
        F: Future<Output = Result<(), UserMessage>> + Send + 'static,
    {
        let done = |this: &mut Self, (), cx: &mut Context<Self>| {
            this.read_track(cx);
            cx.notify();
        };
        self.ask(work, done, cx);
    }

    /// The same, with something to do afterwards.
    pub fn ask<T, F>(
        &self,
        work: impl FnOnce(Arc<Services>) -> F,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) where
        T: Send + 'static,
        F: Future<Output = Result<T, UserMessage>> + Send + 'static,
    {
        let work = tasks::spawn(work(Arc::clone(&self.services)));
        cx.spawn(async move |this, cx| {
            let result = work
                .await
                .unwrap_or_else(|error| Err(error.to_string().into()));
            let _ = this.update(cx, |this, cx| match result {
                Ok(answer) => then(this, answer, cx),
                Err(error) => this.say(words(error), cx),
            });
        })
        .detach();
    }

    /// Starts something, or shows what it needs first.
    pub fn start<F>(&self, work: impl FnOnce(Arc<Services>) -> F, cx: &mut Context<Self>)
    where
        F: Future<Output = Result<PlayOutcome, UserMessage>> + Send + 'static,
    {
        self.ask(work, Self::started, cx);
    }

    fn started(&mut self, outcome: PlayOutcome, cx: &mut Context<Self>) {
        // An event tells about a missing permission.
        if outcome == PlayOutcome::Connect {
            self.say(t!("suggest-connecting"), cx);
            self.show_library(Some(Tab::Spotify), cx);
        }
    }

    fn play_library(&mut self, cx: &mut Context<Self>) {
        let done = |this: &mut Self, outcome, cx: &mut Context<Self>| match outcome {
            Some(outcome) => this.started(outcome, cx),
            None => this.say(t!("suggest-finding"), cx),
        };
        self.ask(play_library, done, cx);
    }

    pub fn play(&mut self, cx: &mut Context<Self>) {
        match (self.state.uri.is_some(), self.state.is_playing) {
            // The chosen list if it is in view, or all music.
            (false, _) => match (self.playlist.open, self.playlist.rows.selected) {
                (true, Some(row)) => self.play_row(row, cx),
                _ => self.play_library(cx),
            },
            (true, false) => self.run(|on| async move { on.set_playing(true).await }, cx),
            (true, true) => self.run(|on| async move { on.seek(0).await }, cx),
        }
    }

    pub fn pause(&mut self, cx: &mut Context<Self>) {
        if self.state.uri.is_some() {
            self.run(|on| async move { on.toggle_playback().await }, cx);
        }
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if self.state.uri.is_some() {
            self.run(|on| async move { on.stop().await }, cx);
        }
    }

    pub fn step(&mut self, direction: i8, cx: &mut Context<Self>) {
        if self.state.uri.is_some() {
            self.run(move |on| async move { on.step(direction).await }, cx);
        }
    }

    fn seek(&mut self, seconds: u64, cx: &mut Context<Self>) {
        if self.state.uri.is_some() && !self.state.stopped {
            self.state.elapsed = seconds;
            self.run(move |on| async move { on.seek(seconds).await }, cx);
        }
    }

    fn skip(&mut self, seconds: i64, cx: &mut Context<Self>) {
        let end = self.state.duration_secs.unwrap_or(0).saturating_sub(1);
        self.seek(
            self.state.elapsed.saturating_add_signed(seconds).min(end),
            cx,
        );
    }

    fn prefer(&mut self, preference: TransportPreference, cx: &mut Context<Self>) {
        self.run(
            move |on| async move { on.set_transport(preference).await },
            cx,
        );
    }

    fn toggle_shuffle(&mut self, cx: &mut Context<Self>) {
        self.prefer(TransportPreference::Shuffle(!self.settings.shuffle), cx);
    }

    fn cycle_repeat(&mut self, cx: &mut Context<Self>) {
        let next = match self.settings.repeat {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        };
        self.prefer(TransportPreference::Repeat(next), cx);
    }

    /// Every volume is saved, so only one is sent at a time, always the newest.
    fn set_volume(&mut self, volume: u8, cx: &mut Context<Self>) {
        self.settings.volume = volume;
        self.next_volume = Some(volume);
        cx.notify();
        if self.sending_volume {
            return;
        }
        self.sending_volume = true;
        cx.spawn(async move |this, cx| loop {
            let next = this.update(cx, |this, _| {
                let next = this.next_volume.take();
                this.sending_volume = next.is_some();
                next.map(|volume| (Arc::clone(&this.services), volume))
            });
            let Ok(Some((services, volume))) = next else {
                return;
            };
            let sent = tasks::spawn(async move {
                services
                    .set_transport(TransportPreference::Volume(volume))
                    .await
            });
            if let Ok(Err(error)) = sent.await {
                let _ = this.update(cx, |this, cx| this.say(words(error), cx));
            }
        })
        .detach();
    }

    fn change_volume(&mut self, change: i8, cx: &mut Context<Self>) {
        self.set_volume(
            self.settings.volume.saturating_add_signed(change).min(100),
            cx,
        );
    }

    pub fn rate(&mut self, stars: u8, cx: &mut Context<Self>) {
        if let Some(id) = self.state.track_id {
            self.run(
                move |on| async move { on.click_track_star(id, stars).await },
                cx,
            );
        }
    }

    /// Plays them too, also those that were here before.
    fn add(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let add = |on: Arc<Services>| async move {
            let tracks = on.import_local_files(paths).await?.tracks;
            let tracks: Vec<_> = tracks.into_iter().map(TrackRef::Id).collect();
            match tracks.is_empty() {
                true => Ok(PlayOutcome::Started),
                false => on.play_tracks(&tracks, None).await,
            }
        };
        self.start(add, cx);
    }

    /// Also folders, where the system can ask for both at once.
    pub fn choose_files(&mut self, cx: &mut Context<Self>) {
        self.choose(true, cx.can_select_mixed_files_and_dirs(), cx);
    }

    pub fn choose_folders(&mut self, cx: &mut Context<Self>) {
        self.choose(false, true, cx);
    }

    fn choose(&mut self, files: bool, directories: bool, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files,
            directories,
            multiple: true,
            prompt: Some(t!("add-files-button").into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = chosen.await;
            let _ = this.update(cx, |this, cx| match chosen {
                Ok(Ok(Some(paths))) => this.add(paths, cx),
                Ok(Err(error)) => this.say(error.to_string(), cx),
                _ => {}
            });
        })
        .detach();
    }

    pub fn drag_to(&mut self, slider: Slider, to: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y) = (f32::from(to.x) / SCALE, f32::from(to.y) / SCALE);
        let (_, top, _, height) = self.playlist.scrollbar();
        let at = match slider {
            Slider::Seek => along(x, SEEK.0, SEEK.2),
            Slider::Volume => along(x, VOLUME.0, VOLUME.2),
            Slider::List => along(y, top, height),
        };
        self.drag = Some((slider, at));
        match slider {
            Slider::Seek => {}
            Slider::Volume => self.set_volume((at * 100.).round() as u8, cx),
            Slider::List => self.playlist.scroll_to(at),
        }
        cx.notify();
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        if let Some((Slider::Seek, at)) = self.drag.take() {
            self.seek(seconds_at(at, self.state.duration_secs), cx);
        }
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let key = event.keystroke.key.as_str();
        if self.menu.is_some() {
            if key == "escape" {
                self.open_menu(None, cx);
            }
            return;
        }
        if self.playlist_key(key, cx) {
            return;
        }
        match key {
            "p" => self.toggle_playlist(window, cx),
            "m" => self.toggle_library(cx),
            "f" => self.toggle_lastfm(window, cx),
            "=" | "+" => self.change_volume(2, cx),
            "-" => self.change_volume(-2, cx),
            "z" => self.step(-1, cx),
            "x" => self.play(cx),
            "c" | "space" => self.pause(cx),
            "v" => self.stop(cx),
            "b" => self.step(1, cx),
            "l" => self.choose_files(cx),
            "s" => self.toggle_shuffle(cx),
            "r" => self.cycle_repeat(cx),
            "left" => self.skip(-5, cx),
            "right" => self.skip(5, cx),
            "up" => self.change_volume(2, cx),
            "down" => self.change_volume(-2, cx),
            _ => {}
        }
    }

    pub fn title(&self) -> String {
        if let Some((Slider::Seek, at)) = self.drag {
            let to = seconds_at(at, self.state.duration_secs);
            let all = self.state.duration_secs.unwrap_or(0);
            return t!("seek-to", time = minutes(to), length = minutes(all));
        }
        if let Some((Slider::Volume, _)) = self.drag {
            return t!("volume-percent", percent = self.settings.volume);
        }
        if let Some(message) = &self.message {
            return message.to_string();
        }
        let Some(name) = &self.state.name else {
            return self.suggestion();
        };
        let artist = self.state.art.as_deref().filter(|art| !art.is_empty());
        let artist = artist.map(|artist| language::often().name(artist));
        let by = artist.map_or(String::new(), |artist| format!("{artist} - "));
        let number = self.state.queue_index.map_or(0, |index| index + 1);
        let length = minutes(self.state.duration_secs.unwrap_or(0));
        format!("{number}. {by}{name} ({length})")
    }

    fn slider(&self, slider: Slider, area: Area, at: f32, cx: &mut Context<Self>) -> Div {
        let (_, _, width, height) = area;
        place(area)
            .child(place((0., height / 2. - 2., width, 4.)).child(art::bevel(false, art::DARK)))
            .child(
                place((at * (width - THUMB), 0., THUMB, height))
                    .child(art::bevel(true, art::LIGHT)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    if slider == Slider::Volume || this.state.uri.is_some() {
                        this.drag_to(slider, event.position, cx);
                    }
                }),
            )
    }
}

/// Nothing without any music.
async fn play_library(services: Arc<Services>) -> Result<Option<PlayOutcome>, UserMessage> {
    let music = services.track_list(ListSource::Library).await?;
    if !music.is_empty() {
        return services.play_list(&music, None).await.map(Some);
    }
    let connected = services.connection().await?.connected;
    Ok((!connected).then_some(PlayOutcome::Connect))
}

/// Stays off the very end, which would start the next track.
fn seconds_at(at: f32, duration: Option<u64>) -> u64 {
    let duration = duration.unwrap_or(0);
    ((at * duration as f32) as u64).min(duration.saturating_sub(1))
}

pub fn minutes(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// The part of a long text to show after scrolling that many characters.
fn scroll(text: &str, scrolled: usize) -> String {
    if letters_in(text) <= TITLE_ROOM {
        return text.into();
    }
    let count = text.chars().count();
    let looped = text.chars().chain("  ***  ".chars());
    let start = scrolled % (count + 7);
    let mut room = TITLE_ROOM;
    let fits = |letter: &char| {
        room -= room_of(*letter);
        room >= 0.
    };
    looped.cycle().skip(start).take_while(fits).collect()
}

pub fn place((x, y, w, h): Area) -> Div {
    div()
        .absolute()
        .left(px(x * SCALE))
        .top(px(y * SCALE))
        .w(px(w * SCALE))
        .h(px(h * SCALE))
}

/// Ends with an ellipsis if it is too long for its place.
pub fn text(area: Area, size: f32, color: u32, text: impl Into<SharedString>) -> Div {
    let text = text.into();
    let place = lettering(area, size, color).text_ellipsis();
    #[cfg(test)]
    let place = place.child(tests::watch(text.clone(), size, area.2));
    place.child(text)
}

/// Where text goes, and what it looks like.
pub fn lettering(area: Area, size: f32, color: u32) -> Div {
    place(area)
        .overflow_hidden()
        .whitespace_nowrap()
        .text_size(px(size * SCALE))
        .line_height(px(area.3 * SCALE))
        .text_color(rgb(color))
}

pub fn button(id: impl Into<ElementId>, area: Area) -> Stateful<Div> {
    place(area)
        .id(id)
        .child(art::bevel(true, art::PANEL))
        .active(|pressed| pressed.opacity(0.6))
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let duration = self.state.duration_secs.unwrap_or(0);
        let seek = match self.drag {
            Some((Slider::Seek, at)) => at,
            _ => self.state.elapsed as f32 / duration.max(1) as f32,
        };
        let clock = match (&self.state.uri, self.show_remaining) {
            (None, _) => String::new(),
            (_, false) => minutes(self.state.elapsed),
            (_, true) => format!("-{}", minutes(duration.saturating_sub(self.state.elapsed))),
        };
        let status = match (&self.state.uri, self.state.is_playing) {
            (_, true) => art::PLAY,
            (Some(_), _) if !self.state.stopped => art::PAUSE,
            _ => art::STOP,
        };
        let place_name = match self.state.uri.as_deref() {
            Some(uri) if uri.starts_with("file:") => t!("playing-local"),
            Some(_) => "SPOTIFY".into(),
            None => String::new(),
        };
        let quality = self.quality.map(|rate| t!("bitrate", rate = rate));
        let quality = quality.unwrap_or_default();
        let stars = (1..=5u8).map(|star| {
            let color = if star <= self.stars {
                art::GOLD
            } else {
                art::DIM
            };
            place((26. + 13. * f32::from(star - 1), 52., 12., 10.))
                .id(("star", usize::from(star)))
                .child(art::icon(art::STAR, color))
                .on_click(cx.listener(move |this, _, _, cx| this.rate(star, cx)))
        });
        let repeat = match self.settings.repeat {
            RepeatMode::Off | RepeatMode::All => t!("repeat-switch"),
            RepeatMode::One => t!("repeat-one-switch"),
        };
        let volume = f32::from(self.settings.volume) / 100.;
        let stripes = if main_menu::DRAWN { 2. } else { 7. };

        div()
            .id("player")
            .when(!cfg!(target_os = "macos"), art::behind)
            .font(language::letters())
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let held = event.pressed_button == Some(MouseButton::Left);
                match this.drag {
                    Some((slider, _)) if held => this.drag_to(slider, event.position, cx),
                    Some(_) => this.release(cx),
                    None => {}
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.release(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.release(cx)),
            )
            .on_drop(cx.listener(|this, files: &ExternalPaths, _, cx| {
                this.add(files.paths().to_vec(), cx)
            }))
            .child(place((0., 0., WIDTH, HEIGHT)).child(art::bevel(true, art::PANEL)))
            .child(
                // Not behind the buttons, which would move the window too.
                place((BUTTON, 0., 241. - BUTTON, 15.))
                    .child(place((stripes, 5., 111. - BUTTON - stripes, 6.)).child(art::stripes()))
                    .child(text(
                        (114. - BUTTON, 1., 37., 13.),
                        7.,
                        0xe8eaf5,
                        "RETROAMP",
                    ))
                    .child(place((151. - BUTTON, 5., 87., 6.)).child(art::stripes()))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
            )
            .children(main_menu::DRAWN.then(|| self.menu_button(cx)))
            .child(
                button("minimize", (243., 3., 11., 10.))
                    .child(art::icon(art::MINIMIZE, art::BRIGHT))
                    .on_click(|_, window, _| window.minimize_window()),
            )
            .child(
                button("close", (257., 3., 11., 10.))
                    .child(art::icon(art::CLOSE, art::BRIGHT))
                    .on_click(|_, window, _| window.remove_window()),
            )
            .child(place((9., 19., 95., 47.)).child(art::bevel(false, art::LCD)))
            .child(place((13., 29., 10., 10.)).child(art::icon(status, art::GREEN)))
            .child(
                place((26., 27., 72., 13.))
                    .id("clock")
                    .child(art::clock(clock))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_remaining = !this.show_remaining;
                        cx.notify();
                    })),
            )
            .children(stars)
            .child(place((109., 19., 157., 15.)).child(art::bevel(false, art::LCD)))
            .child(text(
                (112., 20., 151., 13.),
                7.5,
                art::GREEN,
                scroll(&self.title(), self.scrolled),
            ))
            .child(text((112., 38., 60., 12.), 6.5, art::GREEN, quality))
            .child(text((176., 38., 40., 12.), 6.5, art::GREEN, place_name))
            .child(text(
                (222., 38., 44., 12.),
                6.5,
                art::GREEN,
                t!("volume-short", percent = self.settings.volume),
            ))
            .child(self.slider(Slider::Volume, VOLUME, volume, cx))
            .child(self.slider(Slider::Seek, SEEK, seek.min(1.), cx))
            .child(
                switch(
                    "library",
                    (176., 55., 28., 13.),
                    "ML",
                    self.library.is_some(),
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_library(cx))),
            )
            .child(
                lit("lastfm", (207., 55., 28., 13.), "FM", self.lastfm_light())
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_lastfm(window, cx))),
            )
            .child(
                switch("playlist", (238., 55., 28., 13.), "PL", self.playlist.open)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_playlist(window, cx))),
            )
            .children(
                [
                    ("previous", art::PREVIOUS),
                    ("play", art::PLAY),
                    ("pause", art::PAUSE),
                    ("stop", art::STOP),
                    ("next", art::NEXT),
                    ("add", art::ADD),
                ]
                .into_iter()
                .enumerate()
                .map(|(index, (id, icon))| {
                    let gap = if id == "add" { 6. } else { 0. };
                    button(id, (16. + 23. * index as f32 + gap, 89., 22., 18.))
                        .child(art::icon(icon, art::BRIGHT))
                        .on_click(cx.listener(move |this, _, _, cx| match id {
                            "previous" => this.step(-1, cx),
                            "play" => this.play(cx),
                            "pause" => this.pause(cx),
                            "stop" => this.stop(cx),
                            "next" => this.step(1, cx),
                            _ => this.choose_files(cx),
                        }))
                }),
            )
            .child(
                switch(
                    "shuffle",
                    (168., 90., 45., 16.),
                    t!("shuffle-switch"),
                    self.settings.shuffle,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_shuffle(cx))),
            )
            .child(
                switch(
                    "repeat",
                    (215., 90., 44., 16.),
                    repeat,
                    self.settings.repeat != RepeatMode::Off,
                )
                .on_click(cx.listener(|this, _, _, cx| this.cycle_repeat(cx))),
            )
            .when(self.playlist.open, |player| {
                player.child(self.playlist_panel(cx))
            })
            .when(self.lastfm.open, |player| {
                player.child(self.lastfm_strip(window, cx))
            })
            .when(self.playlist.open, |player| player.children(self.edges(cx)))
            .when(self.playlist.held.is_some(), |player| {
                player.child(self.follow_edge(cx))
            })
            .children(self.menu_panel(window, cx))
    }
}

#[cfg(test)]
pub mod tests;
