//! The preferences that matter to this player. Each click is saved at once, and
//! the lights show what is saved.
use crate::{
    art,
    frame::frame,
    label::{
        self, chooser, fit, in_a_row, labelled, switch, width, width_of, width_of_lit,
        width_of_menu,
    },
    language::{region, t, Language},
    menus::{ConnectSpotify, DisconnectSpotify},
    player::{place, text, Area, Player},
    words::words,
};
use gpui::{
    div, prelude::*, Context, Div, Entity, FocusHandle, KeyDownEvent, SharedString, Stateful, Task,
    Window,
};
use retune_app::{
    api::{AudioCacheUsage, PlaybackBackend, Services, SettingsPatch, SettingsView, UserMessage},
    tasks,
};
use std::{future::Future, sync::Arc};

pub const WIDTH: f32 = 300.;
pub const HEIGHT: f32 = ACCOUNT + 40.;
const LEFT: f32 = 78.;
/// From there to the edge.
const ROOM: f32 = WIDTH - 7. - LEFT;
const LINE: f32 = 17.;
const GB: u64 = 1024 * 1024 * 1024;

/// A button with a light, and what it saves.
struct Choice {
    name: String,
    on: bool,
    patch: SettingsPatch,
}

macro_rules! choice {
    ($name:expr, $on:expr, $field:ident: $value:expr) => {
        Choice {
            name: $name.into(),
            on: $on,
            patch: SettingsPatch {
                $field: Some($value),
                ..Default::default()
            },
        }
    };
}

struct Line {
    label: String,
    choices: Vec<Choice>,
}

fn audio(now: &SettingsView) -> Vec<Line> {
    let quality = [
        (t!("quality-normal"), 96),
        (t!("quality-high"), 160),
        (t!("quality-very-high"), 320),
    ];
    let quality = quality
        .map(|(name, rate)| choice!(name, now.streaming_bitrate == rate, streaming_bitrate: rate));
    let through = [
        ("RETROAMP".to_owned(), PlaybackBackend::Local),
        (t!("play-with-spotify"), PlaybackBackend::Connect),
    ];
    let through =
        through.map(|(name, to)| choice!(name, now.playback_backend == to, playback_backend: to));
    let played = [50, 75, 90, 100].map(|percent| {
        let name = match percent {
            100 => t!("at-the-end"),
            _ => t!("percent-played", percent = percent),
        };
        let on = now.play_threshold_percent == percent;
        choice!(name, on, play_threshold_percent: percent)
    });
    let mut sizes = vec![1, 2, 5, 10, 25];
    if !sizes.contains(&now.audio_cache_gb) {
        // Retune can choose any size.
        sizes.push(now.audio_cache_gb);
    }
    let sizes = sizes.into_iter().map(
        |gb| choice!(t!("cache-size", size = gb), now.audio_cache_gb == gb, audio_cache_gb: gb),
    );
    let (level, gapless) = (now.normalize_volume, now.gapless);
    let line = |label, choices| Line { label, choices };
    vec![
        line(t!("quality-label"), quality.into()),
        line(t!("play-with-label"), through.into()),
        line(
            t!("volume-label"),
            vec![choice!(t!("same-volume"), level, normalize_volume: !level)],
        ),
        line(
            t!("albums-label"),
            vec![choice!(t!("no-gaps"), gapless, gapless: !gapless)],
        ),
        line(t!("counts-label"), played.into()),
        line(t!("cache-label"), sizes.collect()),
    ]
}

fn library(now: &SettingsView) -> Vec<Line> {
    let (the, all, start) = (
        now.ignore_leading_the,
        now.auto_add_spotify_library,
        now.auto_connect,
    );
    let line = |label, choice| Line {
        label,
        choices: vec![choice],
    };
    vec![
        line(
            t!("sorting-label"),
            choice!(t!("ignore-the"), the, ignore_leading_the: !the),
        ),
        line(
            "Spotify".into(),
            choice!(t!("add-all-of-spotify"), all, auto_add_spotify_library: !all),
        ),
        line(
            String::new(),
            choice!(t!("connect-at-start"), start, auto_connect: !start),
        ),
    ]
}

/// Its name, how far down it is, and where each choice is.
type Placed = (String, f32, Vec<(Area, Choice)>);

fn placed(lines: Vec<Line>, top: f32, window: &Window) -> Vec<Placed> {
    let place = |(at, line): (usize, Line)| {
        let top = top + at as f32 * LINE;
        let widths = line.choices.iter();
        let widths = widths.map(|choice| width_of_lit(&choice.name, window));
        let areas = in_a_row((LEFT, top, 13.), fit(widths.collect(), ROOM));
        (
            line.label,
            top,
            areas.into_iter().zip(line.choices).collect(),
        )
    };
    lines.into_iter().enumerate().map(place).collect()
}

const AUDIO: f32 = 30.;
const CACHE: f32 = AUDIO + 6. * LINE;
const LIBRARY: f32 = CACHE + 30.;
const LANGUAGE: f32 = LIBRARY + 3. * LINE;
const ACCOUNT: f32 = LANGUAGE + LINE;

/// What the menu of languages says: the system's, and then every one there is.
fn languages() -> Vec<(String, Option<Language>)> {
    let all = Language::all().iter();
    let all = all.map(|&language| (language.name().to_owned(), Some(language)));
    std::iter::once((t!("system-language"), None))
        .chain(all)
        .collect()
}

/// The button for that menu, and the menu above it, for that many lines. They are as
/// wide as the longest name, as far as there is room.
fn menu_of(names: &[String], window: &Window) -> (Area, Area) {
    let names_there = names.iter().map(String::as_str);
    let wide = width_of_menu(names_there, window).clamp(80., ROOM);
    let high = names.len() as f32 * label::LINE + 4.;
    let button = (LEFT, LANGUAGE, wide, 13.);
    (button, (LEFT, LANGUAGE - high, wide, high))
}

pub struct Preferences {
    services: Arc<Services>,
    player: Entity<Player>,
    focus: FocusHandle,
    usage: Option<AudioCacheUsage>,
    measuring: Option<Task<()>>,
    clearing: bool,
    /// The menu of languages is open.
    choosing: bool,
    /// What went wrong with the last click.
    problem: Option<SharedString>,
}

impl Preferences {
    pub fn new(
        services: Arc<Services>,
        player: Entity<Player>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        // It knows the settings and the account.
        cx.observe(&player, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            services,
            player,
            focus,
            usage: None,
            measuring: None,
            clearing: false,
            choosing: false,
            problem: None,
        };
        this.measure(cx);
        this
    }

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

    fn save(&mut self, patch: SettingsPatch, cx: &mut Context<Self>) {
        let work = |on: Arc<Services>| async move { on.update_settings(patch).await };
        let then = |this: &mut Self, result: Result<(), UserMessage>, cx: &mut Context<Self>| {
            this.problem = result.err().map(words);
            // Another quality or size changes what the numbers mean.
            this.measure(cx);
        };
        self.ask(work, then, cx).detach();
    }

    fn measure(&mut self, cx: &mut Context<Self>) {
        if self.clearing {
            return;
        }
        let work = |on: Arc<Services>| async move { on.audio_cache_usage(None).await };
        let then = |this: &mut Self, usage: Result<_, _>, _: &mut Context<Self>| {
            this.usage = usage.ok();
        };
        self.measuring = Some(self.ask(work, then, cx));
    }

    fn clear(&mut self, only_others: bool, cx: &mut Context<Self>) {
        if self.clearing {
            return;
        }
        self.clearing = true;
        self.measuring = None;
        let work =
            move |on: Arc<Services>| async move { on.clear_audio_cache(None, only_others).await };
        let then = |this: &mut Self, usage: Result<_, UserMessage>, cx: &mut Context<Self>| {
            this.clearing = false;
            match usage {
                Ok(usage) => {
                    this.usage = Some(usage);
                    this.problem = None;
                }
                Err(error) => {
                    this.problem = Some(words(error));
                    this.measure(cx);
                }
            }
        };
        self.ask(work, then, cx).detach();
        cx.notify();
    }

    fn cache_line(&self, limit: u16) -> String {
        match &self.usage {
            _ if self.clearing => t!("cache-clearing"),
            None => String::new(),
            Some(usage) if usage.bytes == 0 => t!("cache-empty"),
            Some(usage) => t!("cache-used", used = gigabytes(usage.bytes), limit = limit),
        }
    }

    fn choose(&mut self, language: Option<Language>, cx: &mut Context<Self>) {
        self.choosing = false;
        let language = language.map(|language| language.tag().to_owned());
        let patch = SettingsPatch {
            language: Some(language),
            ..Default::default()
        };
        self.save(patch, cx);
        cx.notify();
    }

    /// The button that says the language, and its menu while that is open.
    fn language(
        &self,
        now: &SettingsView,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Div, Option<Div>) {
        let chosen = now.language.as_deref().and_then(Language::serving);
        let (names, languages): (Vec<_>, Vec<_>) = languages().into_iter().unzip();
        let (button, menu) = menu_of(&names, window);
        let name = languages.iter().position(|&language| language == chosen);
        let name = name.map_or(String::new(), |at| names[at].clone());
        let label = (12., LANGUAGE, LEFT - 14., 13.);
        let line = div()
            .child(text(label, 6., art::BRIGHT, t!("language-label")))
            .child(
                chooser("language", button, name).on_click(cx.listener(|this, _, _, cx| {
                    this.choosing = true;
                    cx.notify();
                })),
            );
        let open = self.choosing.then(|| {
            let lines = names.into_iter().zip(languages).enumerate();
            let lines = lines.map(|(at, (name, language))| {
                let light = match language == chosen {
                    true => art::GREEN,
                    false => art::DIM,
                };
                let area = (1., 2. + at as f32 * label::LINE, menu.2 - 2., label::LINE);
                label::line(("language", at), area, name, light)
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(language, cx)))
            });
            let lines: Vec<_> = lines.collect();
            let close = cx.listener(|this, _, _, cx| {
                this.choosing = false;
                cx.notify();
            });
            label::menu(menu, lines, close)
        });
        (line, open)
    }

    fn line(
        &self,
        at: usize,
        (label, top, choices): Placed,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(("line", at))
            .child(text((12., top, LEFT - 14., 13.), 6., art::BRIGHT, label))
            .children(choices.into_iter().enumerate().map(|(at, (area, choice))| {
                let Choice { name, on, patch } = choice;
                switch(("choice", at), area, name, on)
                    .on_click(cx.listener(move |this, _, _, cx| this.save(patch.clone(), cx)))
            }))
    }
}

fn gigabytes(bytes: u64) -> String {
    match bytes < GB / 10 {
        true => t!("less-than-a-bit"),
        false => region().number(format!("{:.1}", bytes as f64 / GB as f64)),
    }
}

impl Render for Preferences {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let player = self.player.read(cx);
        let (now, connection) = (player.settings.clone(), player.connection.clone());
        let heading =
            |top: f32, name: String| text((9., top - 13., 120., 12.), 6., art::GOLD, name);
        let lines = placed(audio(&now), AUDIO, window).into_iter().chain(placed(
            library(&now),
            LIBRARY,
            window,
        ));
        let lines = lines.enumerate();
        let lines: Vec<_> = lines.map(|(at, line)| self.line(at, line, cx)).collect();
        let others = self
            .usage
            .as_ref()
            .map_or(0, |usage| usage.other_quality_bytes);
        let some = self.usage.as_ref().is_some_and(|usage| usage.bytes > 0);
        let connected = connection.as_ref().is_some_and(|to| to.connected);
        let account = match &connection {
            None => String::new(),
            Some(to) if to.needs_reauth => t!("account-needs-permissions"),
            Some(to) if to.connected => t!("account-connected"),
            Some(_) => t!("account-not-connected"),
        };
        let reconnect = connection.as_ref().is_some_and(|to| to.needs_reauth);
        let used = self.cache_line(now.audio_cache_gb);
        let mut clear = vec![];
        if !self.clearing {
            clear.extend(some.then_some((false, t!("clear-all"))));
            clear.extend((others > 0).then_some((true, t!("clear-others"))));
        }
        let widths = clear.iter().map(|(_, name)| width_of(name, window));
        let widths = std::iter::once(width(&used, 6., window) + 2.).chain(widths);
        let mut areas = in_a_row((LEFT, CACHE - 1., 13.), fit(widths.collect(), ROOM)).into_iter();
        let used = areas.next().map(|area| text(area, 6., art::BRIGHT, used));
        let clear = clear.into_iter().zip(areas);
        let clear = clear.map(|((only_others, name), area)| {
            labelled(("clear", usize::from(only_others)), area, name)
                .on_click(cx.listener(move |this, _, _, cx| this.clear(only_others, cx)))
        });
        let clear: Vec<_> = clear.collect();
        let note = match (&self.problem, now.playback_backend) {
            (Some(problem), _) => (art::GOLD, problem.clone()),
            (None, PlaybackBackend::Connect) => (art::GREEN, t!("spotify-app-plays").into()),
            (None, _) => (art::GREEN, t!("saved-right-away").into()),
        };
        let (language, languages) = self.language(&now, window, cx);
        frame(
            t!("preferences-title"),
            (WIDTH, HEIGHT),
            &self.focus,
            window,
        )
        // Before the window hears of it, and closes.
        .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
            if this.choosing && event.keystroke.key == "escape" {
                this.choosing = false;
                cx.stop_propagation();
                cx.notify();
            }
        }))
        .child(heading(AUDIO, t!("audio-heading")))
        .children(lines)
        .children(used)
        .children(clear)
        .child(heading(LIBRARY, t!("library-heading")))
        .child(text(
            (12., ACCOUNT, LEFT - 14., 13.),
            6.,
            art::BRIGHT,
            t!("account-label"),
        ))
        .child(text((LEFT, ACCOUNT, 90., 13.), 6., art::BRIGHT, account))
        .when(connection.is_some(), |view| {
            let connect = !connected || reconnect;
            let name = match connect {
                true => t!("connect-button"),
                false => t!("disconnect-button"),
            };
            let wide = width_of(&name, window).clamp(54., ROOM - 92.);
            view.child(
                labelled("account", (LEFT + 92., ACCOUNT, wide, 13.), name).on_click(
                    move |_, window, cx| match connect {
                        true => window.dispatch_action(Box::new(ConnectSpotify), cx),
                        false => window.dispatch_action(Box::new(DisconnectSpotify), cx),
                    },
                ),
            )
        })
        .child(place((7., HEIGHT - 20., WIDTH - 14., 13.)).child(art::bevel(false, art::LCD)))
        .child(text(
            (11., HEIGHT - 20., WIDTH - 22., 13.),
            6.,
            note.0,
            note.1,
        ))
        .child(language)
        .children(languages)
    }
}

impl Player {
    pub fn show_preferences(&mut self, cx: &mut Context<Self>) {
        let (services, player) = (Arc::clone(&self.services), cx.entity());
        self.open_side(
            |this| &mut this.preferences,
            (t!("preferences-title").into(), WIDTH, HEIGHT),
            move |window, cx| Preferences::new(services, player, window, cx),
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{menus::ShowPreferences, player::tests::Rig};

    /// All of them, from the settings that are saved now.
    fn choices(rig: &mut Rig) -> Vec<(Area, Choice)> {
        let now = rig.services.settings();
        let mut lines = vec![];
        rig.with(|_, window, _| {
            lines = placed(audio(&now), AUDIO, window);
            lines.extend(placed(library(&now), LIBRARY, window));
        });
        lines.into_iter().flat_map(|line| line.2).collect()
    }

    #[test]
    fn the_cache_and_its_buttons_fit_in_one_line() {
        let mut rig = Rig::open();
        for &language in Language::all() {
            if language == Language::Pseudo {
                continue;
            }
            rig.speak(language);
            rig.with(|_, window, _| {
                let used = region().number("12.3".into());
                let used = t!("cache-used", used = used, limit = 25);
                let widths = vec![
                    width(&used, 6., window) + 2.,
                    width_of(&t!("clear-all"), window),
                    width_of(&t!("clear-others"), window),
                ];
                assert_eq!(fit(widths.clone(), ROOM), widths, "{language:?}");
            });
        }
    }

    #[test]
    fn the_menu_has_room_for_many_languages_and_long_names() {
        let mut rig = Rig::open();
        rig.with(|_, window, _| {
            let few = languages().into_iter().map(|(name, _)| name);
            let few = menu_of(&few.collect::<Vec<_>>(), window);
            let mut many = vec!["PORTUGUÊS (BRASIL)".to_owned(); 16];
            let long = menu_of(&many, window);
            assert!(long.0 .2 > few.0 .2, "as wide as the names");
            many.push("A LANGUAGE WITH A NAME THAT NO WINDOW HAS EVER HAD ROOM FOR".into());
            for (button, menu) in [few, long, menu_of(&many, window)] {
                assert!(button.0 + button.2 <= WIDTH - 7.);
                // Below the title bar, and right above its button.
                assert!(menu.1 >= 16., "{menu:?}");
                assert_eq!((menu.0, menu.2), (button.0, button.2));
                assert_eq!(menu.1 + menu.3, button.1);
            }
        });
    }

    #[test]
    fn the_menu_changes_the_language_and_closes() {
        let mut rig = Rig::open();
        rig.menu(ShowPreferences);
        rig.wait("the window", |player| player.preferences.window.is_some());
        let window = rig.read(|player| player.preferences.window).unwrap();
        rig.at = window.into();
        let open = |rig: &mut Rig| {
            rig.cx.run_until_parked();
            let choosing = |this: &Preferences, _: &gpui::App| this.choosing;
            let choosing = rig.cx.update(|cx| window.read_with(cx, choosing));
            choosing.unwrap()
        };
        for (at, (_, language)) in languages().into_iter().enumerate().rev() {
            rig.click(LEFT + 20., LANGUAGE + 6.);
            assert!(open(&mut rig));
            if language == Some(Language::English) {
                rig.picture("preferences-languages.png");
            }
            let mut menu = Area::default();
            rig.with(|_, window, _| {
                let names = languages().into_iter().map(|(name, _)| name);
                menu = menu_of(&names.collect::<Vec<_>>(), window).1;
            });
            rig.click(menu.0 + 20., menu.1 + 2. + (at as f32 + 0.5) * label::LINE);
            assert!(!open(&mut rig));
            let tag = language.map(Language::tag);
            rig.wait("the language", |player| {
                player.settings.language.as_deref() == tag
            });
        }
        // Escape and a click next to it close only the menu.
        rig.click(LEFT + 20., LANGUAGE + 6.);
        rig.key("escape");
        assert!(!open(&mut rig));
        rig.click(LEFT + 20., LANGUAGE + 6.);
        rig.click(WIDTH - 20., HEIGHT - 40.);
        assert!(!open(&mut rig));
        assert_eq!(rig.services.settings().language, None);
    }

    #[test]
    fn every_choice_fits_in_the_window() {
        let mut rig = Rig::open();
        let size = SettingsPatch {
            audio_cache_gb: Some(500),
            ..Default::default()
        };
        tasks::block_on(rig.services.update_settings(size)).unwrap();
        for ((left, _, width, _), choice) in choices(&mut rig) {
            assert!(left + width <= WIDTH - 7., "{}", choice.name);
        }
    }

    #[test]
    fn every_click_is_saved() {
        let mut rig = Rig::open();
        rig.menu(ShowPreferences);
        rig.wait("the window", |player| player.preferences.window.is_some());
        let window = rig.read(|player| player.preferences.window).unwrap();
        rig.at = window.into();
        rig.wait("the settings", |player| player.connection.is_some());
        rig.picture("preferences.png");
        // Quality, player, volume, gaps, plays, cache, sorting and Spotify.
        for name in [
            "NORMAL",
            "SPOTIFY APP",
            "RETROAMP",
            "SAME FOR ALL TRACKS",
            "NO GAPS BETWEEN TRACKS",
            "75%",
            "10 GB",
            "IGNORE A LEADING \"THE\"",
            "ADD MY ENTIRE SPOTIFY LIBRARY",
            "CONNECT WHEN RETROAMP STARTS",
        ] {
            let find = |rig: &mut Rig| {
                let mut choices = choices(rig).into_iter();
                choices.find(|(_, choice)| choice.name == name).unwrap()
            };
            let ((left, top, width, height), before) = find(&mut rig);
            rig.click(left + width / 2., top + height / 2.);
            for _ in 0..800 {
                rig.cx.run_until_parked();
                if find(&mut rig).1.on != before.on {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_ne!(find(&mut rig).1.on, before.on, "{name}");
        }
        let now = rig.services.settings();
        assert_eq!((now.streaming_bitrate, now.audio_cache_gb), (96, 10));
        assert_eq!(now.play_threshold_percent, 75);
        assert!(now.normalize_volume && now.ignore_leading_the);
        assert!(!now.gapless && !now.auto_add_spotify_library && !now.auto_connect);
        // The lights follow, because the player hears of it.
        rig.wait("the lights", |player| !player.settings.auto_connect);
        rig.picture("preferences-changed.png");

        // The same window again, and a new one after it was closed.
        rig.menu(ShowPreferences);
        assert_eq!(rig.read(|player| player.preferences.window), Some(window));
        rig.key("escape");
        rig.cx.run_until_parked();
        let open = rig.cx.update(|cx| cx.windows().len());
        assert_eq!(open, 1);
        // A system does this by itself.
        rig.with(|_, window, _| window.activate_window());
        rig.menu(ShowPreferences);
        rig.wait("a new window", |player| {
            player.preferences.window.is_some_and(|now| now != window)
        });
    }
}
