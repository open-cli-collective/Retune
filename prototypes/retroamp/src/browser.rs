//! The RETUNE window: the user's own library and all of Spotify, each on a
//! tab of its own. A tab searches its own side only.
pub mod columns;
mod mine;
mod spotify;

use crate::{
    art,
    dock::{
        native::{self, Native},
        Pair,
    },
    field::FieldEvent,
    frame,
    info::About,
    label::{fit, in_a_row, labelled, lit, width_of, width_of_lit, GAP},
    language::{letters, t},
    player::{button, lettering, place, text, Area, Player, SCALE},
    resize::{self, Pull, Stretch},
    rows::{along, Rows},
    words::words,
};
use columns::{Heading, Shown};
use gpui::{
    div, prelude::*, px, rgb, size, uniform_list, ClickEvent, Context, Div, FocusHandle,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render,
    SharedString, Size, Stateful, Task, WeakEntity, Window,
};
use mine::Mine;
use retune_app::{
    api::{AppEvent, PlayOutcome, Services, TrackRef, UserMessage},
    tasks,
};
use spotify::Spotify;
use std::{future::Future, ops::Range, rc::Rc, sync::Arc, time::Duration};

pub const WIDTH: f32 = 400.;
pub const HEIGHT: f32 = 262.;
/// Everything has its place for a window of that size, which is the smallest.
/// `Extra` says where a larger one puts it.
const SIDE: Area = (7., 38., 92., 202.);
const SEARCH: Area = (140., 16., 253., 14.);
const ROW: f32 = 9.;
const SIDE_ROW: f32 = 10.;
const HEADER: f32 = 10.;
const BAR: f32 = 6.;
/// The grip in the corner, and a little distance.
const GRIP: f32 = 15.;
/// What the buttons at the bottom leave for the text next to them, at least.
const INFO: f32 = 70.;

/// How much larger than the smallest the window is, in skin pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Extra {
    width: f32,
    height: f32,
}

impl Extra {
    fn of(window: Size<Pixels>) -> Self {
        let more = |length: Pixels, least: f32| (f32::from(length) / SCALE - least).floor().max(0.);
        Self {
            width: more(window.width, WIDTH),
            height: more(window.height, HEIGHT),
        }
    }

    /// The names on the left get a little of the width, and the lists the rest.
    fn side(self) -> f32 {
        (self.width / 5.).floor().min(60.)
    }

    fn lists(self) -> f32 {
        self.width - self.side()
    }

    /// Of the height, the two lists at the top get one row in three.
    fn upper(self) -> f32 {
        (self.height / ROW / 3.).floor() * ROW
    }

    /// The `tops` side by side at the top, and the tracks below them.
    fn lists_at(self, pane: Pane, height: f32, tops: &[Pane]) -> Area {
        let left = 103. + self.side();
        let width = 290. + self.lists();
        // Of the height, without the gap to the tracks.
        let top = match tops {
            [] => 0.,
            _ => height + self.upper(),
        };
        match pane {
            Pane::Side => (SIDE.0, SIDE.1, SIDE.2 + self.side(), SIDE.3 + self.height),
            Pane::Tracks => {
                let from = if tops.is_empty() { 38. } else { 42. + top };
                (left, from, width, 240. + self.height - from)
            }
            _ => {
                let Some(at) = tops.iter().position(|&other| other == pane) else {
                    return (left, 38., 0., 0.);
                };
                // Genres have no second column, so they need a little less.
                let share = |pane: &Pane| if *pane == Pane::Genres { 6. } else { 7. };
                let shares = |tops: &[Pane]| tops.iter().map(share).sum::<f32>();
                let room = width - 3. * (tops.len() - 1) as f32;
                let end = |count: usize| (room * shares(&tops[..count]) / shares(tops)).floor();
                let gaps = 3. * at as f32;
                (left + end(at) + gaps, 38., end(at + 1) - end(at), top)
            }
        }
    }
}

pub fn least() -> Size<Pixels> {
    size(px(WIDTH * SCALE), px(HEIGHT * SCALE))
}

/// That large, as far as there is room, and with whole rows.
pub fn within(wanted: Size<Pixels>, room: Size<Pixels>) -> Size<Pixels> {
    let whole = |wanted: Pixels, room: Pixels, least: Pixels, step: f32| {
        least + px(((wanted.min(room) - least) / px(step)).floor().max(0.) * step)
    };
    let least = least();
    size(
        whole(wanted.width, room.width, least.width, SCALE),
        whole(wanted.height, room.height, least.height, ROW * SCALE),
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tab {
    Library,
    Spotify,
}

/// A list of the window. Which ones there are depends on what is open.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pane {
    Side,
    /// Only in the library.
    Genres,
    Artists,
    Albums,
    Tracks,
}

/// What it shows, width, whether it is right-aligned, and its share of any extra width.
type Column = (Heading, f32, bool, f32);

/// The columns fill the list, each a whole number of skin pixels wide.
fn widths(columns: &[Column], width: f32) -> Vec<f32> {
    let extra = width - columns.iter().map(|column| column.1).sum::<f32>();
    let shares = columns.iter().map(|column| column.3).sum::<f32>();
    let mut shared = 0.;
    let (mut given, mut result) = (0., Vec::with_capacity(columns.len()));
    for (_, width, _, share) in columns {
        shared += share;
        let so_far = (extra * shared / shares).round();
        result.push(width + so_far - given);
        given = so_far;
    }
    result
}

#[derive(Clone)]
pub enum Cell {
    Text(SharedString),
    Stars(u8),
}

fn cell(text: impl Into<SharedString>) -> Cell {
    Cell::Text(text.into())
}

pub struct Row {
    cells: Vec<Cell>,
    color: u32,
}

/// What a button does with the selected line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Play,
    Add,
    Open,
    Save,
    /// The album in view, whatever line is selected.
    SavePage,
    Follow,
    More,
    /// Chooses what the library shows.
    Columns,
}

pub struct Choice {
    action: Action,
    label: String,
    /// For something that is on or off.
    light: Option<u32>,
}

fn choice(action: Action, label: String) -> Choice {
    Choice {
        action,
        label,
        light: None,
    }
}

pub struct Browser {
    services: Arc<Services>,
    player: WeakEntity<Player>,
    focus: FocusHandle,
    pub tab: Tab,
    mine: Mine,
    pub spotify: Spotify,
    scrolling: Option<Pane>,
    extra: Extra,
    /// How large it is when the system does not decide.
    size: Size<Pixels>,
    /// It fills the screen or a side of it.
    filled: bool,
    resizing: Option<Stretch>,
    /// This window and the player, where they can stick together.
    pub pair: Option<Rc<Pair>>,
    /// The panel for that is open.
    choosing: bool,
    /// How the lists are sorted now.
    ignore_the: bool,
    /// Shown at the bottom for a few seconds.
    message: Option<SharedString>,
    clear_message: Option<Task<()>>,
}

/// The height of a list that its rows can have. It keeps a little distance from
/// its edges.
fn inside(area: Area, pane: Pane) -> f32 {
    area.3 - header(pane) - 3.
}

fn rows(area: Area) -> Rows {
    let mut rows = Rows::new(0, ROW);
    rows.fit(inside(area, Pane::Tracks));
    rows
}

impl Browser {
    pub fn new(
        services: Arc<Services>,
        player: WeakEntity<Player>,
        player_window: Option<Native>,
        (tab, shown): (Tab, Shown),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mine = Mine::new(shown, cx);
        let spotify = Spotify::new(services.settings().spotify_client_id, cx);
        cx.subscribe(&mine.search, |this, _, event, cx| {
            if matches!(event, FieldEvent::Changed) {
                this.filter(cx);
            }
        })
        .detach();
        cx.subscribe(&spotify.search, |this, _, event, cx| {
            if matches!(event, FieldEvent::Return) {
                this.search(cx);
            }
        })
        .detach();
        cx.subscribe(&spotify.client_id, |_, _, _, cx| cx.notify())
            .detach();
        if let Some(player) = player.upgrade() {
            // It shows which track plays.
            cx.observe(&player, |_, _, cx| cx.notify()).detach();
        }
        let pair = player_window
            .zip(Native::of(window))
            .map(|(player, library)| Rc::new(Pair::new(player, library)));
        // The system moves it onto the screen when the windows come back from the Dock.
        cx.observe_window_bounds(window, |this, window, cx| {
            this.fit(window.viewport_size());
            if frame::restored(&mut this.filled, window) {
                let before = this.size;
                // Not during the call that tells the size, which would miss the new one.
                cx.spawn_in(window, async move |this, cx| {
                    let _ = this.update_in(cx, |_, window, _| window.resize(before));
                })
                .detach();
            } else if !this.filled {
                this.size = window.bounds().size;
            }
            // Which edges can be held depends on where the player is.
            cx.notify();
            if let Some(pair) = this.pair.clone() {
                let player = this.player.clone();
                cx.spawn(async move |_, cx| {
                    pair.settle();
                    let _ = player.update(cx, |player, cx| player.moved(cx));
                })
                .detach();
            }
        })
        .detach();
        let mut this = Self {
            ignore_the: services.settings().ignore_leading_the,
            services,
            player,
            focus,
            tab,
            mine,
            spotify,
            scrolling: None,
            extra: Extra::default(),
            size: window.bounds().size,
            filled: frame::fills(window),
            resizing: None,
            pair,
            choosing: false,
            message: None,
            clear_message: None,
        };
        this.fit(window.viewport_size());
        this.read_views(cx);
        this.read_songs(cx);
        this.read_connection(cx);
        this
    }

    fn fit(&mut self, window: Size<Pixels>) {
        let extra = Extra::of(window);
        if extra != self.extra {
            self.extra = extra;
            self.mine.fit(extra);
            self.spotify.fit(extra);
        }
    }

    /// Without the player's help the window cannot be moved, so those edges stay.
    fn edges(&self, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let fixed = match &self.pair {
            Some(pair) => pair.touching().into_iter().collect(),
            None => vec![Pull { x: -1., y: 0. }, Pull { x: 0., y: -1. }],
        };
        let browser = cx.weak_entity();
        let area = (WIDTH + self.extra.width, HEIGHT + self.extra.height);
        resize::edges(area, &fixed, move |pull, event, window, cx| {
            let _ = browser.update(cx, |this, cx| {
                let (from, mouse) = match &this.pair {
                    Some(pair) => (pair.library(), native::mouse()),
                    None => (window.bounds(), event.position),
                };
                this.resizing = Some(Stretch { from, mouse, pull });
                cx.notify();
            });
        })
    }

    /// A row at a time, but any width.
    fn resize_to(&mut self, mouse: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(resizing) = self.resizing else {
            return;
        };
        let to = |mouse| resizing.to(mouse, least(), size(px(SCALE), px(ROW * SCALE)));
        match self.pair.clone() {
            // It can move under the mouse, so only the screen tells how far that went.
            Some(pair) => {
                let to = to(native::mouse());
                if to != pair.library() {
                    cx.spawn(async move |_, _| pair.stretch(to)).detach();
                }
            }
            None if frame::fills(window) => {}
            None => window.resize(to(mouse).size),
        }
    }

    fn follow_edge(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (browser, held) = (cx.weak_entity(), cx.weak_entity());
        resize::follow(
            move |mouse, window, cx| {
                let _ = browser.update(cx, |this, cx| this.resize_to(mouse, window, cx));
            },
            move |window, cx| {
                let _ = held.update(cx, |this, cx| {
                    let Some(resizing) = this.resizing.take() else {
                        return;
                    };
                    // After the last step of the mouse, which waits its turn. The
                    // window knows its size before it is drawn that large.
                    cx.spawn_in(window, async move |this, cx| {
                        let _ = this.update_in(cx, |this, window, cx| {
                            let size = window.bounds().size;
                            // A click on the grip chooses nothing.
                            if size == resizing.from.size {
                                return;
                            }
                            let _ = this
                                .player
                                .update(cx, |player, _| player.library_resized(size));
                        });
                    })
                    .detach();
                    cx.notify();
                });
            },
        )
    }

    /// The player calls this, so nothing here may ask it anything.
    pub fn receive(&mut self, event: &AppEvent, cx: &mut Context<Self>) {
        match event {
            AppEvent::LibraryChanged => self.read_songs(cx),
            AppEvent::PlaylistsChanged => {
                self.read_views(cx);
                self.read_songs(cx);
            }
            AppEvent::ConnectionChanged(connection) => {
                self.connection_changed(connection.clone(), cx)
            }
            AppEvent::PlaybackAuthorizationRequired(_) => self.ask_to_allow(),
            AppEvent::SettingsChanged(_) => {
                let ignore_the = self.services.settings().ignore_leading_the;
                if self.ignore_the == ignore_the {
                    return;
                }
                self.ignore_the = ignore_the;
                self.read_songs(cx);
            }
            _ => return,
        }
        cx.notify();
    }

    pub fn about(&self) -> Option<About> {
        match self.tab {
            Tab::Library => self.mine.about(),
            Tab::Spotify => self.spotify.about(),
        }
    }

    pub fn shown(&self) -> &Shown {
        &self.mine.shown
    }

    pub fn show(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.choosing = false;
        self.look_at_spotify(cx);
        cx.notify();
    }

    fn say(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.message = Some(message.into());
        self.clear_message = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = this.update(cx, |this, cx| {
                this.message = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Runs off the window's thread. Dropping the task forgets the answer.
    fn ask<T, F>(
        &self,
        work: impl FnOnce(Arc<Services>) -> F,
        then: impl FnOnce(&mut Self, Result<T, UserMessage>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Task<()>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, UserMessage>> + Send + 'static,
    {
        let work = tasks::spawn(work(Arc::clone(&self.services)));
        cx.spawn(async move |this, cx| {
            let result = work
                .await
                .unwrap_or_else(|error| Err(error.to_string().into()));
            let _ = this.update(cx, |this, cx| {
                then(this, result, cx);
                cx.notify();
            });
        })
    }

    /// Plays what `tracks` finds, from that place in it.
    fn play<F>(
        &self,
        tracks: impl FnOnce(Arc<Services>) -> F + Send + 'static,
        start: Option<usize>,
        cx: &mut Context<Self>,
    ) where
        F: Future<Output = Result<Vec<TrackRef>, UserMessage>> + Send,
    {
        let work = move |on: Arc<Services>| async move {
            on.play_tracks_from(tracks(Arc::clone(&on)), start).await
        };
        let then = |this: &mut Self, result, cx: &mut Context<Self>| match result {
            Ok(PlayOutcome::Connect) => {
                this.show(Tab::Spotify, cx);
                this.say(t!("says-connect-to-play"), cx);
            }
            // The player hears of a missing permission by itself.
            Ok(_) => {
                let _ = this.player.update(cx, |player, cx| player.show_playing(cx));
            }
            Err(error) => this.say(words(error), cx),
        };
        self.ask(work, then, cx).detach();
    }

    fn add<F>(
        &self,
        tracks: impl FnOnce(Arc<Services>) -> F + Send + 'static,
        cx: &mut Context<Self>,
    ) where
        F: Future<Output = Result<Vec<TrackRef>, UserMessage>> + Send,
    {
        let work = move |on: Arc<Services>| async move {
            let tracks = tracks(Arc::clone(&on)).await?;
            on.add_to_queue(&tracks).await?;
            Ok(tracks.len())
        };
        let then = |this: &mut Self, result: Result<usize, UserMessage>, cx: &mut Context<Self>| {
            let message = match result {
                Ok(count) => t!("says-added-to-queue", count = count).into(),
                Err(error) => words(error),
            };
            this.say(message, cx);
        };
        self.ask(work, then, cx).detach();
    }

    fn playing(&self, cx: &Context<Self>) -> Option<String> {
        self.player.upgrade()?.read(cx).state.uri.clone()
    }

    fn rows(&self, pane: Pane) -> Option<&Rows> {
        match self.tab {
            Tab::Library => Some(self.mine.rows(pane)),
            Tab::Spotify => self.spotify.rows(pane),
        }
    }

    fn rows_mut(&mut self, pane: Pane) -> Option<&mut Rows> {
        match self.tab {
            Tab::Library => Some(self.mine.rows_mut(pane)),
            Tab::Spotify => self.spotify.rows_mut(pane),
        }
    }

    fn len(&self, pane: Pane) -> usize {
        match self.tab {
            Tab::Library => self.mine.len(pane),
            Tab::Spotify => self.spotify.len(pane),
        }
    }

    pub fn area(&self, pane: Pane) -> Area {
        match self.tab {
            Tab::Library => self.mine.area(pane),
            Tab::Spotify => self.spotify.area(pane),
        }
    }

    fn row(&self, pane: Pane, row: usize, playing: Option<&str>) -> Option<Row> {
        match self.tab {
            Tab::Library => self.mine.row(pane, row, playing),
            Tab::Spotify => self.spotify.row(pane, row, playing),
        }
    }

    fn select(&mut self, pane: Pane, row: usize, cx: &mut Context<Self>) {
        let len = self.len(pane);
        if let Some(rows) = self.rows_mut(pane) {
            rows.selected = Some(row);
            rows.show(row, len);
        }
        match self.tab {
            Tab::Library => self.selected_mine(pane, row, cx),
            Tab::Spotify => self.spotify.set_active(pane),
        }
        cx.notify();
    }

    fn click_row(
        &mut self,
        pane: Pane,
        row: usize,
        clicks: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The arrow keys belong to the list now, and no longer to a field.
        self.focus.focus(window, cx);
        if pane == Pane::Side {
            return match self.tab {
                Tab::Library => self.choose_view(row, cx),
                Tab::Spotify => self.choose_side(row, cx),
            };
        }
        if clicks == 1 {
            self.select(pane, row, cx);
        } else if clicks == 2 {
            // Never anything but the first button.
            if let Some(first) = self.choices().first() {
                self.act(first.action, cx);
            }
        }
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        if self.choosing && event.keystroke.key == "escape" {
            self.choosing = false;
            return cx.notify();
        }
        let pane = match self.tab {
            Tab::Library => self.mine.active,
            Tab::Spotify => self.spotify.active(),
        };
        let len = self.len(pane);
        let next = self
            .rows(pane)
            .and_then(|rows| rows.key(&event.keystroke.key, len));
        if let Some(row) = next {
            self.select(pane, row, cx);
            cx.stop_propagation();
        }
    }

    /// What can be done with the selected line, and what there is to know.
    fn choices(&self) -> Vec<Choice> {
        match self.tab {
            Tab::Library => mine::choices(),
            Tab::Spotify => self.spotify.choices(),
        }
    }

    pub fn act(&mut self, action: Action, cx: &mut Context<Self>) {
        match self.tab {
            Tab::Library => self.act_mine(action, cx),
            Tab::Spotify => self.act_spotify(action, cx),
        }
    }

    /// Where each button of the bottom row is.
    pub fn buttons(&self, window: &Window) -> Vec<(Action, Area)> {
        let left = 103. + self.extra.side();
        let top = 242. + self.extra.height;
        let choices = self.choices();
        let widths = choices.iter().map(|choice| match choice.light {
            Some(_) => width_of_lit(&choice.label, window),
            None => width_of(&choice.label, window),
        });
        let room = WIDTH + self.extra.width - left - GRIP - INFO;
        let areas = in_a_row((left, top, 14.), fit(widths.collect(), room));
        let actions = choices.iter().map(|choice| choice.action);
        actions.zip(areas).collect()
    }

    fn bottom(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let buttons = self.buttons(window);
        let left = buttons
            .last()
            .map_or(103., |(_, area)| area.0 + area.2 + GAP);
        let room = WIDTH + self.extra.width - left - GRIP;
        let (info, color) = match self.tab {
            Tab::Library => (self.mine.info(), art::GREEN),
            Tab::Spotify => (self.spotify.info(), art::AMBER),
        };
        let info = match &self.message {
            Some(message) => message.clone(),
            None => info.into(),
        };
        let choices = self.choices().into_iter().zip(buttons);
        div()
            .children(choices.map(|(choice, (action, area))| {
                let id = ("action", action as usize);
                let drawn = match choice.light {
                    Some(light) => lit(id, area, choice.label, light),
                    None => labelled(id, area, choice.label),
                };
                drawn.on_click(cx.listener(move |this, _, _, cx| this.act(action, cx)))
            }))
            .child(text(
                (left + 3., 242. + self.extra.height, room, 14.),
                6.,
                color,
                info,
            ))
    }

    fn drag_to(&mut self, pane: Pane, y: f32, cx: &mut Context<Self>) {
        let (_, top, _, height) = bar(self.area(pane), pane);
        let len = self.len(pane);
        if let Some(rows) = self.rows(pane) {
            rows.scroll_to(along(y / SCALE, top, height), len);
        }
        self.scrolling = Some(pane);
        cx.notify();
    }

    fn lines(
        &self,
        pane: Pane,
        columns: &[Column],
        shown: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let Some(rows) = self.rows(pane) else {
            return Vec::new();
        };
        let height = rows.height;
        let selected = rows.selected;
        let playing = self.playing(cx);
        // The bar covers the end of the last column.
        let bar = match rows.last_top(self.len(pane)) {
            0 => 0.,
            _ => BAR,
        };
        let widths = widths(columns, self.area(pane).2);
        shown
            .filter_map(|at| self.row(pane, at, playing.as_deref()).map(|row| (at, row)))
            .map(|(at, row)| {
                let selected = selected == Some(at);
                let color = if selected { art::WHITE } else { row.color };
                let mut left = 0.;
                let last = columns.len() - 1;
                let cells = columns.iter().zip(&widths).zip(row.cells).enumerate();
                let cells = cells.map(|(at, (((_, _, right, _), width), cell))| {
                    let end = if at == last { bar } else { 0. };
                    let area = (left + 2., 0., width - 5. - end, height);
                    left += width;
                    let place = lettering(area, 6., color).when(*right, |cell| cell.text_right());
                    match cell {
                        Cell::Text(text) => place.text_ellipsis().child(text),
                        Cell::Stars(stars) => place.flex().children((0..5).map(|star| {
                            let color = if star < stars { art::GOLD } else { art::DIM };
                            div().text_color(rgb(color)).child("★")
                        })),
                    }
                });
                div()
                    .id(at)
                    .relative()
                    .w_full()
                    .h(px(height * SCALE))
                    .when(selected, |line| line.bg(rgb(art::SELECTED)))
                    .children(cells.collect::<Vec<_>>())
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.click_row(pane, at, event.click_count(), window, cx)
                    }))
            })
            .collect()
    }

    /// A list, and the names of its columns if it has any.
    fn table(
        &self,
        pane: Pane,
        columns: impl Into<Rc<[Column]>>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let columns: Rc<[Column]> = columns.into();
        let of_lines = Rc::clone(&columns);
        let area = self.area(pane);
        let (left, top, width, height) = area;
        let header = header(pane);
        let len = self.len(pane);
        let table = div().id(("table", pane as usize));
        let Some(rows) = self.rows(pane) else {
            return table;
        };
        let list = uniform_list(
            "list",
            len,
            cx.processor(move |this, shown, _, cx| this.lines(pane, &of_lines, shown, cx)),
        )
        .track_scroll(&rows.scroll)
        .size_full();
        let mut at = left;
        let widths = widths(&columns, width);
        let names = columns.iter().zip(widths).filter(|_| header > 0.);
        let names = names.map(|(column, width)| {
            let (heading, _, right, _) = *column;
            let area = (at, top, width, header);
            at += width;
            let label = (3., 0., width - 6., header);
            let label = text(label, 5.5, art::BRIGHT, heading.label())
                .when(right, |label| label.text_right());
            place(area)
                .id(heading as usize)
                .child(art::bevel(true, art::PANEL))
                .child(label)
                .when(self.tab == Tab::Library && pane == Pane::Tracks, |head| {
                    head.on_click(cx.listener(move |this, _, _, cx| this.sort_by(heading, cx)))
                })
        });
        table
            .children(names.collect::<Vec<_>>())
            .child(
                place((left, top + header, width, height - header))
                    .child(art::bevel(false, art::LCD)),
            )
            .child(
                place((
                    left + 1.,
                    top + header + 2.,
                    width - 2.,
                    rows.shown as f32 * rows.height,
                ))
                .child(list),
            )
            .when(rows.last_top(len) > 0, |table| {
                table.child(rows.bar(bar(area, pane), len).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.drag_to(pane, f32::from(event.position.y), cx)
                    }),
                ))
            })
    }

    fn tab(&self, tab: Tab, cx: &mut Context<Self>) -> Div {
        let on = self.tab == tab;
        let (left, name, light, dim) = match tab {
            Tab::Library => (7., t!("library-tab"), art::GREEN, art::DIM),
            Tab::Spotify => (71., "SPOTIFY".into(), art::AMBER, art::AMBER_DIM),
        };
        let (top, height) = if on { (17., 17.) } else { (19., 13.) };
        div()
            .child(
                place((left, top, 62., height))
                    .id(("tab", tab as usize))
                    .child(art::bevel(true, art::PANEL))
                    .on_click(cx.listener(move |this, _, _, cx| this.show(tab, cx))),
            )
            .when(on, |tab| {
                tab.child(place((left + 1., 32., 60., 3.)).bg(rgb(art::PANEL)))
            })
            .child(place((left + 6., 23., 4., 4.)).bg(rgb(if on { light } else { dim })))
            .child(text(
                (left + 14., 17., 46., 16.),
                6.5,
                if on { art::WHITE } else { art::BRIGHT },
                name,
            ))
    }
}

fn header(pane: Pane) -> f32 {
    match pane {
        Pane::Side => 0.,
        _ => HEADER,
    }
}

/// Where the scroll bar of a list is.
fn bar((left, top, width, height): Area, pane: Pane) -> Area {
    let header = header(pane);
    (
        left + width - BAR - 1.,
        top + header + 1.,
        BAR,
        height - header - 2.,
    )
}

/// Drags the window by its title bar.
fn follow_mouse(pair: Rc<Pair>) -> impl IntoElement {
    let dragged = Rc::clone(&pair);
    resize::follow(
        move |_, _, cx| {
            let pair = Rc::clone(&dragged);
            cx.spawn(async move |_| pair.drag()).detach();
        },
        move |_, _| pair.release(),
    )
}

impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (width, height) = (WIDTH + self.extra.width, HEIGHT + self.extra.height);
        // The name stays in the middle.
        let half = (self.extra.width / 2.).floor();
        let stripes = 161. + self.extra.width - half;
        div()
            .id("browser")
            .when(!cfg!(target_os = "macos"), art::behind)
            .font(letters())
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                match (this.scrolling, event.pressed_button) {
                    (Some(pane), Some(MouseButton::Left)) => {
                        this.drag_to(pane, f32::from(event.position.y), cx)
                    }
                    _ => this.scrolling = None,
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| this.scrolling = None),
            )
            .child(place((0., 0., width, height)).child(art::bevel(true, art::PANEL)))
            .child(
                // Not behind the button, which would move the window too.
                place((0., 0., width - 20., 15.))
                    .child(place((7., 5., 172. + half, 6.)).child(art::stripes()))
                    .child(text((183. + half, 1., 34., 13.), 7., 0xe8eaf5, "RETUNE"))
                    .child(place((215. + half, 5., stripes, 6.)).child(art::stripes()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseDownEvent, window, _| match &this.pair {
                            Some(pair) => pair.grab(),
                            None => window.start_window_move(),
                        }),
                    ),
            )
            .children(self.pair.clone().map(follow_mouse))
            .child(
                button("close", (width - 18., 3., 11., 10.))
                    .child(art::icon(art::CLOSE, art::BRIGHT))
                    .on_click(|_, window, _| window.remove_window()),
            )
            .child(place((7., 32., width - 14., 1.)).bg(rgb(art::LIGHT)))
            .child(self.tab(Tab::Library, cx))
            .child(self.tab(Tab::Spotify, cx))
            .child(match self.tab {
                Tab::Library => self.mine_tab(window, cx),
                Tab::Spotify => self.spotify_tab(window, cx),
            })
            .children(self.edges(cx))
            .children(self.columns_panel(cx))
            .children(self.resizing.is_some().then(|| self.follow_edge(cx)))
    }
}

#[cfg(test)]
mod tests;
