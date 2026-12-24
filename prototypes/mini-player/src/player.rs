//! The window: what it shows, and what each control asks the services to do.
use crate::art;
use gpui::{
    div, prelude::*, px, rgb, Context, Div, ExternalPaths, FocusHandle, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, Pixels, Render, SharedString,
    Stateful, Task, Window,
};
use retune_app::{
    library_view::{rating_view, SelectionDto},
    playback::{
        PlayOutcome, PlayRequest, PlayerStateEvent, QueueRequest, RepeatMode, TransportPreference,
    },
    services::{AppEvent, Services},
    settings::Settings,
    tasks, BrowseRequest,
};
use retune_core::model::{SourceId, TrackId};
use std::{future::Future, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::mpsc;

/// The window is laid out in skin pixels, each drawn as a block this large.
pub const SCALE: f32 = 2.;
pub const WIDTH: f32 = 275.;
pub const HEIGHT: f32 = 116.;

/// Left edge, top, width and height, in skin pixels.
type Area = (f32, f32, f32, f32);
pub const SEEK: Area = (16., 72., 243., 10.);
pub const VOLUME: Area = (110., 56., 155., 11.);
const THUMB: f32 = 14.;
/// How much of the title fits.
const TITLE_CHARS: usize = 33;

#[derive(Clone, Copy, PartialEq)]
enum Slider {
    Seek,
    Volume,
}

pub struct Player {
    services: Arc<Services>,
    focus: FocusHandle,
    pub state: PlayerStateEvent,
    pub settings: Settings,
    pub stars: u8,
    quality: SharedString,
    /// Shown instead of the title for a few seconds.
    pub message: Option<SharedString>,
    show_remaining: bool,
    /// The slider being dragged, and where it is, from 0 to 1.
    drag: Option<(Slider, f32)>,
    /// The newest volume that has not been sent yet.
    next_volume: Option<u8>,
    sending_volume: bool,
    scrolled: usize,
    scrolling: Option<Task<()>>,
    clear_message: Option<Task<()>>,
}

impl Player {
    pub fn new(
        services: Arc<Services>,
        mut events: mpsc::UnboundedReceiver<AppEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.spawn(async move |this, cx| {
            while let Some(event) = events.recv().await {
                if this.update(cx, |this, cx| this.receive(event, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        Self {
            settings: services.settings.snapshot(),
            services,
            focus,
            state: PlayerStateEvent::default(),
            stars: 0,
            quality: SharedString::default(),
            message: None,
            show_remaining: false,
            drag: None,
            next_volume: None,
            sending_volume: false,
            scrolled: 0,
            scrolling: None,
            clear_message: None,
        }
    }

    fn receive(&mut self, event: AppEvent, cx: &mut Context<Self>) {
        match event {
            AppEvent::Player(state) => {
                let new_track = state.uri != self.state.uri;
                self.state = state;
                if new_track {
                    self.scrolled = 0;
                    self.read_track();
                }
                self.update_scrolling(cx);
            }
            AppEvent::LibraryChanged => self.read_track(),
            AppEvent::SettingsChanged(_) => self.settings = self.services.settings.snapshot(),
            AppEvent::OperationError(text) | AppEvent::Notice(text) => self.say(text, cx),
            AppEvent::PlaybackAuthorizationRequired(_) => {
                self.say("Allow playback in Retune first", cx)
            }
            AppEvent::LocalImportStarted => self.say("Adding music...", cx),
            // Failures were already reported, and must stay readable.
            AppEvent::LocalImportComplete(summary) if summary.failure_count == 0 => {
                self.say(format!("Added {} tracks", summary.imported), cx)
            }
            _ => return,
        }
        cx.notify();
    }

    fn read_track(&mut self) {
        let library = self.services.library.read_snapshot();
        let track = self.state.track_id.and_then(|id| library.get(TrackId(id)));
        self.stars = track
            .and_then(|track| library.effective_rating(track))
            .map_or(0, |rating| rating_view(rating).stars);
        self.quality = track
            .and_then(|track| track.bitrate_kbps)
            .map_or_else(SharedString::default, |rate| format!("{rate} kbps").into());
    }

    fn say(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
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
        let moves = self.title().chars().count() > TITLE_CHARS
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
    fn run<F>(&self, work: impl FnOnce(Arc<Services>) -> F, cx: &mut Context<Self>)
    where
        F: Future<Output = Result<(), String>> + Send + 'static,
    {
        let work = tasks::spawn(work(Arc::clone(&self.services)));
        cx.spawn(async move |this, cx| {
            let result = work.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => {
                    this.read_track();
                    cx.notify();
                }
                Err(error) => this.say(error, cx),
            });
        })
        .detach();
    }

    fn play(&mut self, cx: &mut Context<Self>) {
        match (self.state.uri.is_some(), self.state.is_playing) {
            (false, _) => self.run(play_library, cx),
            (true, false) => self.run(|on| async move { on.set_playing(true).await }, cx),
            (true, true) => self.run(|on| async move { on.seek(0).await }, cx),
        }
    }

    fn pause(&mut self, cx: &mut Context<Self>) {
        if self.state.uri.is_some() {
            self.run(|on| async move { on.toggle_playback().await }, cx);
        }
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if self.state.uri.is_some() {
            let stop = |on: Arc<Services>| async move {
                on.set_playing(false).await?;
                on.seek(0).await
            };
            self.run(stop, cx);
        }
    }

    fn step(&mut self, direction: i8, cx: &mut Context<Self>) {
        if self.state.uri.is_some() {
            self.run(move |on| async move { on.step(direction).await }, cx);
        }
    }

    fn seek(&mut self, seconds: u64, cx: &mut Context<Self>) {
        if self.state.uri.is_some() {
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
                let _ = this.update(cx, |this, cx| this.say(error, cx));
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

    fn rate(&mut self, stars: u8, cx: &mut Context<Self>) {
        if let Some(id) = self.state.track_id {
            self.run(
                move |on| async move { on.click_track_star(id, stars).await },
                cx,
            );
        }
    }

    fn add(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        // The import reports its own progress, result and problems.
        let services = Arc::clone(&self.services);
        tasks::spawn(async move { services.import_local_files(paths).await });
        cx.notify();
    }

    fn choose_files(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some("Add".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await {
                let _ = this.update(cx, |this, cx| this.add(paths, cx));
            }
        })
        .detach();
    }

    fn drag_to(&mut self, slider: Slider, x: Pixels, cx: &mut Context<Self>) {
        let at = position(slider, f32::from(x) / SCALE);
        self.drag = Some((slider, at));
        if slider == Slider::Volume {
            self.set_volume((at * 100.).round() as u8, cx);
        }
        cx.notify();
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        if let Some((Slider::Seek, at)) = self.drag.take() {
            self.seek(seconds_at(at, self.state.duration_secs), cx);
        }
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        match event.keystroke.key.as_str() {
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
            return format!("Seek to {} / {}", minutes(to), minutes(all));
        }
        if self.drag.is_some() {
            return format!("Volume: {}%", self.settings.volume);
        }
        if let Some(message) = &self.message {
            return message.to_string();
        }
        let Some(name) = &self.state.name else {
            return "Press play, or drop music here".into();
        };
        let artist = self.state.art.as_deref().filter(|art| !art.is_empty());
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
                        this.drag_to(slider, event.position.x, cx);
                    }
                }),
            )
    }
}

/// Plays all music, in the library's own order.
async fn play_library(services: Arc<Services>) -> Result<(), String> {
    let queue = {
        let snapshot = services.library.browse_snapshot(None);
        if snapshot.library().tracks().is_empty() {
            return Err("Drop some music here first".into());
        }
        let everything = BrowseRequest {
            source: SourceId::Music,
            query: None,
            known_revision: None,
            known_stats: None,
            sort: Default::default(),
        };
        services
            .application
            .library_queue(&snapshot, everything, SelectionDto::default())?
    };
    let request = PlayRequest {
        queue: QueueRequest::Library(queue),
        start: None,
    };
    match services.play(request, None).await? {
        PlayOutcome::Started => Ok(()),
        _ => Err("Connect Spotify in Retune first".into()),
    }
}

/// Where a click lands on a slider. The middle of the thumb follows the mouse.
fn position(slider: Slider, x: f32) -> f32 {
    let (left, _, width, _) = match slider {
        Slider::Seek => SEEK,
        Slider::Volume => VOLUME,
    };
    ((x - left - THUMB / 2.) / (width - THUMB)).clamp(0., 1.)
}

/// Stays off the very end, which would start the next track.
fn seconds_at(at: f32, duration: Option<u64>) -> u64 {
    let duration = duration.unwrap_or(0);
    ((at * duration as f32) as u64).min(duration.saturating_sub(1))
}

fn minutes(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// The part of a long text to show after scrolling that many characters.
fn scroll(text: &str, scrolled: usize) -> String {
    let count = text.chars().count();
    if count <= TITLE_CHARS {
        return text.into();
    }
    let looped = text.chars().chain("  ***  ".chars());
    let start = scrolled % (count + 7);
    looped.cycle().skip(start).take(TITLE_CHARS).collect()
}

fn place((x, y, w, h): Area) -> Div {
    div()
        .absolute()
        .left(px(x * SCALE))
        .top(px(y * SCALE))
        .w(px(w * SCALE))
        .h(px(h * SCALE))
}

fn text(area: Area, size: f32, color: u32, text: impl Into<SharedString>) -> Div {
    place(area)
        .overflow_hidden()
        .whitespace_nowrap()
        .font_family(if cfg!(target_os = "macos") {
            "Menlo"
        } else {
            "monospace"
        })
        .text_size(px(size * SCALE))
        .line_height(px(area.3 * SCALE))
        .text_color(rgb(color))
        .child(text.into())
}

fn button(id: &'static str, area: Area) -> Stateful<Div> {
    place(area)
        .id(id)
        .child(art::bevel(true, art::PANEL))
        .active(|pressed| pressed.opacity(0.6))
}

/// A button with a light, for something that is on or off.
fn switch(id: &'static str, area: Area, label: &'static str, on: bool) -> Stateful<Div> {
    let (_, _, width, height) = area;
    let light = if on { art::GREEN } else { art::DIM };
    button(id, area)
        .child(place((4., height / 2. - 2., 4., 4.)).bg(rgb(light)))
        .child(text((11., 0., width - 12., height), 6., 0xd5d8e8, label))
}

impl Render for Player {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
            (Some(_), _) if self.state.elapsed > 0 => art::PAUSE,
            _ => art::STOP,
        };
        let place_name = match self.state.uri.as_deref() {
            Some(uri) if uri.starts_with("file:") => "LOCAL",
            Some(_) => "SPOTIFY",
            None => "",
        };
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
            RepeatMode::Off | RepeatMode::All => "REPEAT",
            RepeatMode::One => "REP 1",
        };
        let volume = f32::from(self.settings.volume) / 100.;

        div()
            .id("player")
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let held = event.pressed_button == Some(MouseButton::Left);
                match this.drag {
                    Some((slider, _)) if held => this.drag_to(slider, event.position.x, cx),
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
            .child(art::bevel(true, art::PANEL))
            .child(
                place((0., 0., WIDTH, 15.))
                    .child(place((7., 5., 98., 6.)).child(art::stripes()))
                    .child(text((108., 1., 58., 13.), 7., 0xe8eaf5, "RETUNE MINI"))
                    .child(place((157., 5., 81., 6.)).child(art::stripes()))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
            )
            .child(
                button("minimize", (243., 3., 11., 10.))
                    .child(art::icon(art::MINIMIZE, 0xd5d8e8))
                    .on_click(|_, window, _| window.minimize_window()),
            )
            .child(
                button("close", (257., 3., 11., 10.))
                    .child(art::icon(art::CLOSE, 0xd5d8e8))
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
            .child(text(
                (112., 38., 60., 12.),
                6.5,
                art::GREEN,
                self.quality.clone(),
            ))
            .child(text((176., 38., 40., 12.), 6.5, art::GREEN, place_name))
            .child(text(
                (222., 38., 44., 12.),
                6.5,
                art::GREEN,
                format!("VOL {}", self.settings.volume),
            ))
            .child(self.slider(Slider::Volume, VOLUME, volume, cx))
            .child(self.slider(Slider::Seek, SEEK, seek.min(1.), cx))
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
                        .child(art::icon(icon, 0xd5d8e8))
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
                    "SHUFFLE",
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
    }
}

#[cfg(test)]
mod tests;
