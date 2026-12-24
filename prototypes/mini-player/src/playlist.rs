//! The panel under the player: what is playing, all music or a playlist, to
//! look through and to play from.
use crate::{
    art,
    player::{
        lettering, minutes, place, started, text, Area, Player, Slider, HEIGHT, SCALE, THUMB, WIDTH,
    },
};
use gpui::{
    div, prelude::*, px, rgb, size, uniform_list, ClickEvent, Context, Div, MouseButton,
    MouseDownEvent, ScrollStrategy, SharedString, Stateful, Task, UniformListScrollHandle, Window,
};
use retune_app::{
    services::{ListSource, Services, TrackList},
    tasks,
};
use std::{ops::Range, sync::Arc};

const PANEL_HEIGHT: f32 = 146.;
const ROW_HEIGHT: f32 = 9.;
pub const ROWS: usize = 13;
pub const LIST: Area = (9., 121., 250., ROW_HEIGHT * ROWS as f32);
pub const SCROLLBAR: Area = (262., 121., 7., ROW_HEIGHT * ROWS as f32);
pub const CHOOSE: Area = (7., 242., 140., 15.);
const NOW_PLAYING: &str = "Now playing";
const ALL_MUSIC: &str = "All music";

struct Choice {
    source: ListSource,
    name: SharedString,
    available: bool,
}

pub struct Playlist {
    pub open: bool,
    source: ListSource,
    pub name: SharedString,
    pub list: Option<Arc<TrackList>>,
    pub selected: Option<usize>,
    /// Shown instead of the tracks while picking another list.
    choices: Option<Vec<Choice>>,
    pub scroll: UniformListScrollHandle,
    /// Dropping it forgets the answer.
    loading: Option<Task<()>>,
}

impl Default for Playlist {
    fn default() -> Self {
        Self {
            open: false,
            source: ListSource::Library,
            name: ALL_MUSIC.into(),
            list: None,
            selected: None,
            choices: None,
            scroll: UniformListScrollHandle::new(),
            loading: None,
        }
    }
}

impl Playlist {
    pub fn len(&self) -> usize {
        match (&self.choices, &self.list) {
            (Some(choices), _) => choices.len(),
            (None, Some(list)) => list.len(),
            (None, None) => 0,
        }
    }

    /// The last row that can be at the top.
    fn last_top(&self) -> usize {
        self.len().saturating_sub(ROWS)
    }

    /// The row at the top, also if the window has yet to be drawn that way.
    pub fn top(&self) -> usize {
        let scroll = self.scroll.0.borrow();
        let top = match &scroll.deferred_scroll_to_item {
            Some(next) => next.item_index,
            None => {
                let above = -f32::from(scroll.base_handle.offset().y);
                (above / (ROW_HEIGHT * SCALE)).round() as usize
            }
        };
        top.min(self.last_top())
    }

    fn set_top(&self, row: usize) {
        self.scroll
            .scroll_to_item_strict(row.min(self.last_top()), ScrollStrategy::Top);
    }

    /// Moves no further than needed.
    fn show_row(&self, row: usize) {
        let top = self.top();
        self.set_top(top.clamp((row + 1).saturating_sub(ROWS), row));
    }

    pub fn scroll_to(&self, at: f32) {
        self.set_top((at * self.last_top() as f32).round() as usize);
    }
}

impl Player {
    pub fn toggle_playlist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.playlist.open = !self.playlist.open;
        let panel = if self.playlist.open { PANEL_HEIGHT } else { 0. };
        window.resize(size(px(WIDTH * SCALE), px((HEIGHT + panel) * SCALE)));
        if self.playlist.open {
            let playing = self.state.queue_index.is_some();
            if playing || self.playlist.source == ListSource::Queue {
                self.playlist.list = None;
                (self.playlist.source, self.playlist.name) = match playing {
                    true => (ListSource::Queue, NOW_PLAYING.into()),
                    false => (ListSource::Library, ALL_MUSIC.into()),
                };
            }
            self.reload_playlist(true, cx);
        } else {
            self.playlist.choices = None;
        }
        cx.notify();
    }

    /// Reads what is playing again if its tracks or their order changed.
    pub fn follow_queue(&mut self, cx: &mut Context<Self>) {
        let playlist = &self.playlist;
        let shown = playlist
            .list
            .as_ref()
            .and_then(|list| list.queue_revision());
        if playlist.source == ListSource::Queue && shown != Some(self.state.queue_revision) {
            self.reload_playlist(false, cx);
        }
    }

    /// Reads the list again. Keeps the place in it, unless it was just opened.
    pub fn reload_playlist(&mut self, opened: bool, cx: &mut Context<Self>) {
        if !self.playlist.open {
            return;
        }
        let services = Arc::clone(&self.services);
        let source = self.playlist.source.clone();
        let work = tasks::spawn(async move { services.track_list(source).await });
        self.playlist.loading = Some(cx.spawn(async move |this, cx| {
            let result = work.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(list) => this.show_list(list, opened),
                    Err(error) => this.say(error, cx),
                }
                cx.notify();
            });
        }));
    }

    fn show_list(&mut self, list: TrackList, opened: bool) {
        let current = self.playing_row(&list);
        let playlist = &mut self.playlist;
        if opened {
            playlist.selected = current;
        } else if let (Some(old), Some(at)) = (&playlist.list, playlist.selected) {
            // A row stays selected when others were added above it.
            let uri = old.get(at).map(|row| row.uri);
            if list.get(at).map(|row| row.uri) != uri {
                playlist.selected = uri.and_then(|uri| list.position(uri));
            }
        }
        playlist.list = Some(Arc::new(list));
        if opened {
            playlist.set_top(current.unwrap_or(0).saturating_sub(ROWS / 2));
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
        if let Some(list) = self.playlist.list.clone() {
            let play = move |on: Arc<Services>| async move {
                started(on.play_list(&list, Some(row)).await?)
            };
            self.run(play, cx);
        }
    }

    fn choose_list(&mut self, cx: &mut Context<Self>) {
        if self.playlist.choices.take().is_some() {
            return cx.notify();
        }
        let services = Arc::clone(&self.services);
        let work = tasks::spawn(async move { services.list_playlists(&[]).await });
        self.playlist.loading = Some(cx.spawn(async move |this, cx| {
            let result = work.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |this, cx| {
                let lists = result.unwrap_or_else(|error| {
                    this.say(error, cx);
                    Vec::new()
                });
                let own = [
                    (ListSource::Queue, NOW_PLAYING),
                    (ListSource::Library, ALL_MUSIC),
                ];
                let own = own.map(|(source, name)| Choice {
                    source,
                    name: name.into(),
                    available: true,
                });
                let mut choices = Vec::from(own);
                choices.extend(lists.into_iter().map(|list| Choice {
                    source: ListSource::Playlist(list.id),
                    name: list.name.into(),
                    available: list.items_available,
                }));
                this.playlist.choices = Some(choices);
                this.playlist.set_top(0);
                cx.notify();
            });
        }));
    }

    fn click_row(&mut self, row: usize, clicks: usize, cx: &mut Context<Self>) {
        let Some(choices) = &self.playlist.choices else {
            self.playlist.selected = Some(row);
            // The first click selects, so only the second one plays.
            if clicks == 2 {
                self.play_row(row, cx);
            }
            return cx.notify();
        };
        let Some(choice) = choices.get(row).filter(|choice| choice.available) else {
            return self.say("Spotify does not share this playlist's tracks", cx);
        };
        self.playlist.source = choice.source.clone();
        self.playlist.name = choice.name.clone();
        self.playlist.choices = None;
        self.playlist.list = None;
        self.playlist.selected = None;
        self.reload_playlist(true, cx);
        cx.notify();
    }

    /// Whether the key was for the list.
    pub fn playlist_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let playlist = &mut self.playlist;
        if !playlist.open || playlist.choices.is_some() || playlist.len() == 0 {
            return false;
        }
        let last = playlist.len() - 1;
        let row = match (key, playlist.selected) {
            ("enter", Some(row)) => {
                self.play_row(row, cx);
                return true;
            }
            ("home", _) => 0,
            ("end", _) => last,
            ("up" | "down" | "pageup" | "pagedown", None) => 0,
            ("up", Some(row)) => row.saturating_sub(1),
            ("down", Some(row)) => (row + 1).min(last),
            ("pageup", Some(row)) => row.saturating_sub(ROWS),
            ("pagedown", Some(row)) => (row + ROWS).min(last),
            _ => return false,
        };
        playlist.selected = Some(row);
        playlist.show_row(row);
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
                    line(row, color, choice.name.clone(), None).on_click(click(row))
                })
                .collect();
        }
        let Some(list) = &self.playlist.list else {
            return Vec::new();
        };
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
                    artist => format!("{artist} - "),
                };
                let label = format!("{}. {artist}{}", row + 1, track.name);
                line(row, color, label, Some(minutes(track.duration_secs)))
                    .when(self.playlist.selected == Some(row), |line| {
                        line.bg(rgb(art::SELECTED))
                    })
                    .on_click(click(row))
            })
            .collect()
    }

    pub fn playlist_panel(&self, cx: &mut Context<Self>) -> Div {
        let playlist = &self.playlist;
        let (left, top, width, height) = LIST;
        let last_top = playlist.last_top();
        let at = playlist.top() as f32 / last_top.max(1) as f32;
        let totals = match (&playlist.choices, &playlist.list) {
            (Some(_), _) => "Choose a list".to_owned(),
            (None, Some(list)) => {
                let tracks = if list.len() == 1 { "track" } else { "tracks" };
                format!("{} {tracks}, {}", list.len(), hours(list.duration_secs()))
            }
            (None, None) => "Loading...".to_owned(),
        };
        let list = uniform_list(
            "rows",
            playlist.len(),
            cx.processor(|this, shown, _, cx| this.rows(shown, cx)),
        )
        .track_scroll(&playlist.scroll)
        .size_full();
        div()
            .child(place((0., HEIGHT, WIDTH, PANEL_HEIGHT)).child(art::bevel(true, art::PANEL)))
            .child(
                place((left - 2., top - 1., width + 3., height + 2.))
                    .child(art::bevel(false, art::LCD)),
            )
            .child(lettering(LIST, 6., art::GREEN).child(list))
            .child(
                place(SCROLLBAR)
                    .child(place((2., 0., 3., height)).child(art::bevel(false, art::DARK)))
                    .when(last_top > 0, |bar| {
                        bar.child(
                            place((0., at * (height - THUMB), SCROLLBAR.2, THUMB))
                                .child(art::bevel(true, art::LIGHT)),
                        )
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            this.drag_to(Slider::List, event.position, cx)
                        }),
                    ),
            )
            .child(
                crate::player::button("lists", CHOOSE)
                    .child(place((5., 5., 7., 5.)).child(art::icon(art::DOWN, art::BRIGHT)))
                    .child(text(
                        (16., 0., CHOOSE.2 - 19., CHOOSE.3),
                        6.,
                        art::BRIGHT,
                        playlist.name.clone(),
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.choose_list(cx))),
            )
            .child(text((153., 242., 115., 15.), 6., art::GREEN, totals))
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

fn hours(seconds: u64) -> String {
    match seconds / 3600 {
        0 => minutes(seconds),
        hours => format!("{hours}h {:02}m", seconds / 60 % 60),
    }
}
