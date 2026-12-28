//! The panel under the player: what is playing, all music or a playlist, to
//! look through and to play from.
use crate::{
    art,
    info::About,
    language::{self, t},
    lastfm::STRIP_HEIGHT,
    layout::Layout,
    player::{lettering, minutes, place, text, Area, Player, Slider, HEIGHT, SCALE, WIDTH},
    rows::Rows,
    words::words,
};
use gpui::{
    div, prelude::*, px, rgb, uniform_list, Bounds, ClickEvent, Context, Div, MouseButton,
    MouseDownEvent, Pixels, SharedString, Stateful, Task, Window,
};
use retune_app::{
    api::{ListSource, TrackList},
    tasks,
};
use std::{ops::Range, sync::Arc};

/// These are for the number of rows it opens with. Resizing it adds to them.
pub const PANEL_HEIGHT: f32 = 146.;
pub const ROW_HEIGHT: f32 = 9.;
pub const ROWS: usize = 13;
pub const FEWEST_ROWS: usize = 4;
pub const LIST: Area = (9., 121., 250., ROW_HEIGHT * ROWS as f32);
pub const SCROLLBAR: Area = (262., 121., 7., ROW_HEIGHT * ROWS as f32);
pub const CHOOSE: Area = (7., 242., 140., 15.);

struct Choice {
    source: ListSource,
    /// What the user called it. The others say what they are.
    name: SharedString,
    available: bool,
}

fn name_of(source: &ListSource, name: &SharedString) -> SharedString {
    match source {
        ListSource::Queue => t!("now-playing").into(),
        ListSource::Library => t!("all-music").into(),
        ListSource::Playlist(_) => name.clone(),
    }
}

pub struct Playlist {
    pub open: bool,
    source: ListSource,
    named: SharedString,
    pub list: Option<Arc<TrackList>>,
    /// Shown instead of the tracks while picking another list.
    choices: Option<Vec<Choice>>,
    pub rows: Rows,
    /// Where the mouse took hold of the lower edge, and how many rows there were.
    pub held: Option<(Pixels, usize)>,
    /// Point at what plays, once the player and the list agree on it.
    point: bool,
    /// It was open from the start, so nobody chose this list yet. Music that the
    /// other player hands over comes later.
    unchosen: bool,
    /// Dropping it forgets the answer.
    loading: Option<Task<()>>,
    choosing: Option<Task<()>>,
}

impl Playlist {
    /// As it was left, but no higher than the screen has room for.
    pub fn new(layout: &Layout, screen: Option<Bounds<Pixels>>) -> Self {
        let rows = match layout.playlist {
            true => rows_on(screen, layout.playlist_rows),
            false => layout.playlist_rows,
        };
        Self {
            open: layout.playlist,
            source: ListSource::Library,
            named: SharedString::default(),
            list: None,
            choices: None,
            rows: Rows::new(rows, ROW_HEIGHT),
            held: None,
            point: false,
            unchosen: layout.playlist,
            loading: None,
            choosing: None,
        }
    }

    pub fn name(&self) -> SharedString {
        name_of(&self.source, &self.named)
    }

    pub fn len(&self) -> usize {
        match (&self.choices, &self.list) {
            (Some(choices), _) => choices.len(),
            (None, Some(list)) => list.len(),
            (None, None) => 0,
        }
    }

    /// How much higher it is than at first.
    pub fn extra(&self) -> f32 {
        (self.rows.shown as f32 - ROWS as f32) * ROW_HEIGHT
    }

    pub fn height(&self) -> f32 {
        match self.open {
            true => PANEL_HEIGHT + self.extra(),
            false => 0.,
        }
    }

    pub fn scrollbar(&self) -> Area {
        let (left, top, width, height) = SCROLLBAR;
        (left, top, width, height + self.extra())
    }

    pub fn scroll_to(&self, at: f32) {
        self.rows.scroll_to(at, self.len());
    }
}

/// With these the lower edge is still on the screen, also below the Last.fm strip.
pub fn rows_on(screen: Option<Bounds<Pixels>>, wanted: usize) -> usize {
    let others = HEIGHT + STRIP_HEIGHT + PANEL_HEIGHT - ROWS as f32 * ROW_HEIGHT;
    screen.map_or(wanted, |screen| {
        let rows = (f32::from(screen.size.height) / SCALE - others) / ROW_HEIGHT;
        wanted.min((rows as usize).max(FEWEST_ROWS))
    })
}

impl Player {
    pub fn toggle_playlist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.playlist.open = !self.playlist.open;
        if self.playlist.open {
            self.playlist.rows.shown = rows_on(self.screen(), self.playlist_rows);
        }
        self.fit(window, cx);
        if self.playlist.open {
            self.show_what_plays(cx);
        } else {
            self.playlist.choices = None;
            self.playlist.choosing = None;
        }
        self.save_layout();
        cx.notify();
    }

    /// Without any, all music, unless there is a playlist to go on with.
    fn show_what_plays(&mut self, cx: &mut Context<Self>) {
        self.playlist.unchosen = false;
        let playing = self.state.queue_index.is_some();
        if playing || self.playlist.source == ListSource::Queue {
            self.playlist.list = None;
            self.playlist.source = match playing {
                true => ListSource::Queue,
                false => ListSource::Library,
            };
        }
        self.reload_playlist(true, cx);
    }

    /// A row more or less for every row that the mouse moves the lower edge.
    pub fn pull_playlist(&mut self, mouse: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let Some((from, rows)) = self.playlist.held else {
            return;
        };
        let moved = ((mouse - from) / px(ROW_HEIGHT * SCALE)).round() as isize;
        let rows = rows.saturating_add_signed(moved).max(FEWEST_ROWS);
        if rows != self.playlist.rows.shown {
            self.playlist.rows.shown = rows;
            self.fit(window, cx);
            cx.notify();
        }
    }

    /// Reads what is playing again if its tracks or their order changed.
    pub fn follow_queue(&mut self, cx: &mut Context<Self>) {
        if self.playlist.unchosen && self.state.queue_index.is_some() {
            return self.show_what_plays(cx);
        }
        let playlist = &self.playlist;
        let shown = playlist
            .list
            .as_ref()
            .and_then(|list| list.queue_revision());
        let changed = playlist.point || shown != Some(self.state.queue_revision);
        if playlist.source == ListSource::Queue && changed {
            self.reload_playlist(false, cx);
        }
    }

    /// Points at what plays, after another window started a new list.
    pub fn show_playing(&mut self, cx: &mut Context<Self>) {
        if self.playlist.source == ListSource::Queue && self.playlist.choices.is_none() {
            self.reload_playlist(true, cx);
        }
    }

    /// Reads the list again. Keeps the place in it, unless it was just opened.
    pub fn reload_playlist(&mut self, opened: bool, cx: &mut Context<Self>) {
        if !self.playlist.open {
            return;
        }
        self.playlist.point |= opened;
        let services = Arc::clone(&self.services);
        let source = self.playlist.source.clone();
        let work = tasks::spawn(async move { services.track_list(source).await });
        self.playlist.loading = Some(cx.spawn(async move |this, cx| {
            let result = work
                .await
                .unwrap_or_else(|error| Err(error.to_string().into()));
            let _ = this.update(cx, |this, cx| {
                match result {
                    // The rows belong to the choices now. Closing those reads
                    // the list again.
                    Ok(_) if this.playlist.choices.is_some() => {}
                    Ok(list) => this.show_list(list),
                    Err(error) => this.say(words(error), cx),
                }
                cx.notify();
            });
        }));
    }

    fn show_list(&mut self, list: TrackList) {
        let current = self.playing_row(&list);
        let agree = list
            .queue_revision()
            .is_none_or(|revision| revision == self.state.queue_revision);
        let playlist = &mut self.playlist;
        let point = playlist.point;
        playlist.point &= !agree;
        if point {
            playlist.rows.selected = current;
        } else if let (Some(old), Some(at)) = (&playlist.list, playlist.rows.selected) {
            // A row stays selected when others were added above it.
            let uri = old.get(at).map(|row| row.uri);
            if list.get(at).map(|row| row.uri) != uri {
                playlist.rows.selected = uri.and_then(|uri| list.position(uri));
            }
        }
        playlist.list = Some(Arc::new(list));
        if point {
            let top = current.unwrap_or(0).saturating_sub(playlist.rows.shown / 2);
            playlist.rows.set_top(top, playlist.len());
        }
    }

    /// A track can be in the queue more than once, so there its place decides.
    pub fn playing_row(&self, list: &TrackList) -> Option<usize> {
        match list.queue_revision() {
            Some(_) => self.state.queue_index,
            None => list.position(self.state.uri.as_deref()?),
        }
    }

    pub fn play_row(&mut self, row: usize, cx: &mut Context<Self>) {
        self.playlist.unchosen = false;
        if let Some(list) = self.playlist.list.clone() {
            self.start(
                move |on| async move { on.play_list(&list, Some(row)).await },
                cx,
            );
        }
    }

    pub fn playlist_choice(&self) -> Option<About> {
        let playlist = &self.playlist;
        if !playlist.open || playlist.choices.is_some() {
            return None;
        }
        let track = playlist.list.as_ref()?.get(playlist.rows.selected?)?;
        Some(About {
            id: track.id,
            uri: track.uri.into(),
            name: track.name.into(),
            artist: track.art.into(),
            album: track.alb.into(),
            secs: track.duration_secs,
        })
    }

    fn choose_list(&mut self, cx: &mut Context<Self>) {
        self.playlist.unchosen = false;
        if self.playlist.choices.take().is_some() {
            self.reload_playlist(true, cx);
            return cx.notify();
        }
        let services = Arc::clone(&self.services);
        let work = tasks::spawn(async move { services.list_playlists(&[]).await });
        self.playlist.choosing = Some(cx.spawn(async move |this, cx| {
            let result = work
                .await
                .unwrap_or_else(|error| Err(error.to_string().into()));
            let _ = this.update(cx, |this, cx| {
                let lists = result.unwrap_or_else(|error| {
                    this.say(words(error), cx);
                    Vec::new()
                });
                let own = [ListSource::Queue, ListSource::Library];
                let own = own.map(|source| Choice {
                    source,
                    name: SharedString::default(),
                    available: true,
                });
                let mut choices = Vec::from(own);
                choices.extend(lists.into_iter().map(|list| Choice {
                    source: ListSource::Playlist(list.id),
                    name: list.name.into(),
                    available: list.items_available,
                }));
                this.playlist.choices = Some(choices);
                this.playlist.rows.set_top(0, this.playlist.len());
                cx.notify();
            });
        }));
    }

    fn click_row(&mut self, row: usize, clicks: usize, cx: &mut Context<Self>) {
        let Some(choices) = &self.playlist.choices else {
            self.playlist.rows.selected = Some(row);
            // The first click selects, so only the second one plays.
            if clicks == 2 {
                self.play_row(row, cx);
            }
            return cx.notify();
        };
        let Some(choice) = choices.get(row).filter(|choice| choice.available) else {
            return self.say(t!("playlist-not-shared"), cx);
        };
        self.playlist.source = choice.source.clone();
        self.playlist.named = choice.name.clone();
        self.playlist.choices = None;
        self.playlist.list = None;
        self.playlist.rows.selected = None;
        self.reload_playlist(true, cx);
        cx.notify();
    }

    /// Whether the key was for the list.
    pub fn playlist_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let playlist = &mut self.playlist;
        if !playlist.open || playlist.choices.is_some() || playlist.len() == 0 {
            return false;
        }
        let len = playlist.len();
        if let ("enter", Some(row)) = (key, playlist.rows.selected) {
            self.play_row(row, cx);
            return true;
        }
        let Some(row) = playlist.rows.key(key, len) else {
            return false;
        };
        playlist.rows.selected = Some(row);
        playlist.rows.show(row, len);
        cx.notify();
        true
    }

    fn rows(&self, shown: Range<usize>, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let click = |row: usize| {
            cx.listener(move |this: &mut Self, event: &ClickEvent, _, cx| {
                this.click_row(row, event.click_count(), cx)
            })
        };
        if let Some(choices) = &self.playlist.choices {
            let rows = shown.filter_map(|row| choices.get(row).map(|choice| (row, choice)));
            return rows
                .map(|(row, choice)| {
                    let color = match (&choice.source, choice.available) {
                        (source, _) if *source == self.playlist.source => 0xffffff,
                        (_, true) => art::GREEN,
                        (_, false) => art::FAINT,
                    };
                    line(row, color, name_of(&choice.source, &choice.name), None)
                        .on_click(click(row))
                })
                .collect();
        }
        let Some(list) = &self.playlist.list else {
            return Vec::new();
        };
        let often = language::often();
        shown
            .filter_map(|row| list.get(row).map(|track| (row, track)))
            .map(|(row, track)| {
                let playing = match list.queue_revision() {
                    Some(_) => self.state.queue_index == Some(row),
                    None => self.state.uri.as_deref() == Some(track.uri),
                };
                let color = match track.enabled {
                    _ if playing => 0xffffff,
                    true => art::GREEN,
                    false => art::FAINT,
                };
                let artist = match track.art {
                    "" => String::new(),
                    artist => format!("{} - ", often.name(artist)),
                };
                let label = format!("{}. {artist}{}", row + 1, track.name);
                line(row, color, label, Some(minutes(track.duration_secs)))
                    .when(self.playlist.rows.selected == Some(row), |line| {
                        line.bg(rgb(art::SELECTED))
                    })
                    .on_click(click(row))
            })
            .collect()
    }

    pub fn playlist_panel(&self, cx: &mut Context<Self>) -> Div {
        let playlist = &self.playlist;
        let extra = playlist.extra();
        let (left, top, width, height) = LIST;
        let area = (left, top, width, height + extra);
        let choose = (CHOOSE.0, CHOOSE.1 + extra, CHOOSE.2, CHOOSE.3);
        let totals = match (&playlist.choices, &playlist.list) {
            (Some(_), _) => t!("choose-a-list"),
            (None, Some(list)) => tracks(list.len(), list.duration_secs()),
            (None, None) => t!("loading"),
        };
        let list = uniform_list(
            "rows",
            playlist.len(),
            cx.processor(|this, shown, _, cx| this.rows(shown, cx)),
        )
        .track_scroll(&playlist.rows.scroll)
        .size_full();
        div()
            .child(
                place((0., HEIGHT, WIDTH, playlist.height())).child(art::bevel(true, art::PANEL)),
            )
            .child(
                place((left - 2., top - 1., width + 3., area.3 + 2.))
                    .child(art::bevel(false, art::LCD)),
            )
            .child(lettering(area, 6., art::GREEN).child(list))
            .child(
                playlist
                    .rows
                    .bar(playlist.scrollbar(), playlist.len())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            this.drag_to(Slider::List, event.position, cx)
                        }),
                    ),
            )
            .child(
                crate::player::button("lists", choose)
                    .child(place((5., 5., 7., 5.)).child(art::icon(art::DOWN, art::BRIGHT)))
                    .child(text(
                        (16., 0., CHOOSE.2 - 19., CHOOSE.3),
                        6.,
                        art::BRIGHT,
                        playlist.name(),
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.choose_list(cx))),
            )
            .child(text((153., choose.1, 110., 15.), 6., art::GREEN, totals))
    }
}

fn line(
    row: usize,
    color: u32,
    label: impl Into<SharedString>,
    time: Option<String>,
) -> Stateful<Div> {
    div()
        .id(row)
        .flex()
        .w(px(LIST.2 * SCALE))
        .h(px(ROW_HEIGHT * SCALE))
        .px(px(2. * SCALE))
        .line_height(px(ROW_HEIGHT * SCALE))
        .text_color(rgb(color))
        .child(div().flex_1().truncate().child(label.into()))
        .children(time.map(|time| div().flex_none().pl_2().child(time)))
}

/// How many, and how long they play.
pub fn tracks(count: usize, seconds: u64) -> String {
    t!("tracks-and-length", count = count, length = hours(seconds))
}

pub fn hours(seconds: u64) -> String {
    match seconds / 3600 {
        0 => minutes(seconds),
        hours => {
            let minutes = format!("{:02}", seconds / 60 % 60);
            t!("hours-and-minutes", hours = hours, minutes = minutes)
        }
    }
}
