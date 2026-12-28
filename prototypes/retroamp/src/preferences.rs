//! The preferences that matter to this player. Each click is saved at once, and
//! the lights show what is saved.
use crate::{
    art,
    frame::{frame, named, width_of},
    menus::{ConnectSpotify, DisconnectSpotify},
    player::{place, text, words, Area, Player},
};
use gpui::{
    div, prelude::*, rgb, Context, Div, Entity, FocusHandle, SharedString, Stateful, Task, Window,
};
use retune_app::{
    api::{AudioCacheUsage, PlaybackBackend, Services, SettingsPatch, SettingsView, UserMessage},
    tasks,
};
use std::{future::Future, sync::Arc};

pub const TITLE: &str = "PREFERENCES";
pub const WIDTH: f32 = 300.;
pub const HEIGHT: f32 = ACCOUNT + 40.;
const LEFT: f32 = 78.;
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
    label: &'static str,
    choices: Vec<Choice>,
}

fn audio(now: &SettingsView) -> Vec<Line> {
    let quality = [("NORMAL", 96), ("HIGH", 160), ("VERY HIGH", 320)];
    let quality = quality
        .map(|(name, rate)| choice!(name, now.streaming_bitrate == rate, streaming_bitrate: rate));
    let through = [
        ("RETROAMP", PlaybackBackend::Local),
        ("SPOTIFY APP", PlaybackBackend::Connect),
    ];
    let through =
        through.map(|(name, to)| choice!(name, now.playback_backend == to, playback_backend: to));
    let played = [50, 75, 90, 100].map(|percent| {
        let name = match percent {
            100 => "AT THE END".into(),
            _ => format!("{percent}%"),
        };
        let on = now.play_threshold_percent == percent;
        choice!(name, on, play_threshold_percent: percent)
    });
    let mut sizes = vec![1, 2, 5, 10, 25];
    if !sizes.contains(&now.audio_cache_gb) {
        // Retune can choose any size.
        sizes.push(now.audio_cache_gb);
    }
    let sizes = sizes
        .into_iter()
        .map(|gb| choice!(format!("{gb} GB"), now.audio_cache_gb == gb, audio_cache_gb: gb));
    let (level, gapless) = (now.normalize_volume, now.gapless);
    let line = |label, choices| Line { label, choices };
    vec![
        line("Quality", quality.into()),
        line("Play with", through.into()),
        line(
            "Volume",
            vec![choice!("SAME FOR ALL TRACKS", level, normalize_volume: !level)],
        ),
        line(
            "Albums",
            vec![choice!("NO GAPS BETWEEN TRACKS", gapless, gapless: !gapless)],
        ),
        line("Counts as played", played.into()),
        line("Audio cache", sizes.collect()),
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
            "Sorting",
            choice!("IGNORE A LEADING \"THE\"", the, ignore_leading_the: !the),
        ),
        line(
            "Spotify",
            choice!("ADD MY ENTIRE SPOTIFY LIBRARY", all, auto_add_spotify_library: !all),
        ),
        line(
            "",
            choice!("CONNECT WHEN RETROAMP STARTS", start, auto_connect: !start),
        ),
    ]
}

/// Its name, how far down it is, and where each choice is.
type Placed = (&'static str, f32, Vec<(Area, Choice)>);

fn placed(lines: Vec<Line>, mut top: f32) -> Vec<Placed> {
    let place = |line: Line| {
        let mut left = LEFT;
        let choices = line.choices.into_iter().map(|choice| {
            let area = (left, top, width_of(&choice.name) + 6., 13.);
            left += area.2 + 3.;
            (area, choice)
        });
        let placed = (line.label, top, choices.collect());
        top += LINE;
        placed
    };
    lines.into_iter().map(place).collect()
}

const AUDIO: f32 = 30.;
const CACHE: f32 = AUDIO + 6. * LINE;
const LIBRARY: f32 = CACHE + 30.;
const ACCOUNT: f32 = LIBRARY + 3. * LINE;

pub struct Preferences {
    services: Arc<Services>,
    player: Entity<Player>,
    focus: FocusHandle,
    usage: Option<AudioCacheUsage>,
    measuring: Option<Task<()>>,
    clearing: bool,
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
            _ if self.clearing => "Clearing...".into(),
            None => String::new(),
            Some(usage) if usage.bytes == 0 => "Empty".into(),
            Some(usage) => format!("{} of {limit} GB used", gigabytes(usage.bytes)),
        }
    }

    fn line(&self, (label, top, choices): Placed, cx: &mut Context<Self>) -> Div {
        div()
            .child(text((12., top, LEFT - 14., 13.), 6., art::BRIGHT, label))
            .children(choices.into_iter().enumerate().map(|(at, (area, choice))| {
                let Choice { name, on, patch } = choice;
                lit((label, at), area, name, on)
                    .on_click(cx.listener(move |this, _, _, cx| this.save(patch.clone(), cx)))
            }))
    }
}

fn gigabytes(bytes: u64) -> String {
    match bytes < GB / 10 {
        true => "less than 0.1".into(),
        false => format!("{:.1}", bytes as f64 / GB as f64),
    }
}

fn lit(id: (&'static str, usize), area: Area, name: String, on: bool) -> Stateful<Div> {
    let light = if on { art::GREEN } else { art::DIM };
    named(id, area, "")
        .child(place((4., area.3 / 2. - 2., 4., 4.)).bg(rgb(light)))
        .child(text((11., 0., area.2 - 12., area.3), 6., art::BRIGHT, name))
}

impl Render for Preferences {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let player = self.player.read(cx);
        let (now, connection) = (player.settings.clone(), player.connection.clone());
        let heading = |top: f32, name| text((9., top - 13., 120., 12.), 6., art::GOLD, name);
        let lines = placed(audio(&now), AUDIO)
            .into_iter()
            .chain(placed(library(&now), LIBRARY));
        let lines: Vec<_> = lines.map(|line| self.line(line, cx)).collect();
        let others = self
            .usage
            .as_ref()
            .map_or(0, |usage| usage.other_quality_bytes);
        let some = self.usage.as_ref().is_some_and(|usage| usage.bytes > 0);
        let connected = connection.as_ref().is_some_and(|to| to.connected);
        let account = match &connection {
            None => "",
            Some(to) if to.needs_reauth => "New permissions needed",
            Some(to) if to.connected => "Connected",
            Some(_) => "Not connected",
        };
        let reconnect = connection.as_ref().is_some_and(|to| to.needs_reauth);
        let clear = (LEFT + 74., CACHE - 1., 43., 13.);
        let note = match (&self.problem, now.playback_backend) {
            (Some(problem), _) => (art::GOLD, problem.clone()),
            (None, PlaybackBackend::Connect) => {
                let why = "The Spotify app plays, so quality, gaps and cache do not apply.";
                (art::GREEN, why.into())
            }
            (None, _) => (art::GREEN, "Every change is saved right away.".into()),
        };
        frame(TITLE, (WIDTH, HEIGHT), &self.focus)
            .child(heading(AUDIO, "AUDIO"))
            .children(lines)
            .child(text(
                (LEFT, CACHE - 1., 72., 13.),
                6.,
                art::BRIGHT,
                self.cache_line(now.audio_cache_gb),
            ))
            .when(some && !self.clearing, |view| {
                view.child(
                    named(("clear", 0), clear, "CLEAR ALL")
                        .on_click(cx.listener(|this, _, _, cx| this.clear(false, cx))),
                )
            })
            .when(others > 0 && !self.clearing, |view| {
                let area = (clear.0 + 46., clear.1, 90., 13.);
                view.child(
                    named(("clear", 1), area, "CLEAR OTHER QUALITIES")
                        .on_click(cx.listener(|this, _, _, cx| this.clear(true, cx))),
                )
            })
            .child(heading(LIBRARY, "LIBRARY"))
            .child(text(
                (12., ACCOUNT, LEFT - 14., 13.),
                6.,
                art::BRIGHT,
                "Account",
            ))
            .child(text((LEFT, ACCOUNT, 90., 13.), 6., art::BRIGHT, account))
            .when(connection.is_some(), |view| {
                let area = (LEFT + 92., ACCOUNT, 54., 13.);
                let (name, area) = match connected && !reconnect {
                    true => ("DISCONNECT", area),
                    false => ("CONNECT", area),
                };
                let connect = name == "CONNECT";
                view.child(
                    named(("account", 0), area, name).on_click(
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
    }
}

impl Player {
    pub fn show_preferences(&mut self, cx: &mut Context<Self>) {
        let (services, player) = (Arc::clone(&self.services), cx.entity());
        self.open_side(
            |this| &mut this.preferences,
            (TITLE, WIDTH, HEIGHT),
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
    fn choices(rig: &Rig) -> Vec<(Area, Choice)> {
        let now = rig.services.settings();
        let lines = placed(audio(&now), AUDIO)
            .into_iter()
            .chain(placed(library(&now), LIBRARY));
        lines.flat_map(|(_, _, choices)| choices).collect()
    }

    #[test]
    fn every_choice_fits_in_the_window() {
        let rig = Rig::open();
        let size = SettingsPatch {
            audio_cache_gb: Some(500),
            ..Default::default()
        };
        tasks::block_on(rig.services.update_settings(size)).unwrap();
        for ((left, _, width, _), choice) in choices(&rig) {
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
            let find = |rig: &Rig| {
                let mut choices = choices(rig).into_iter();
                choices.find(|(_, choice)| choice.name == name).unwrap()
            };
            let ((left, top, width, height), before) = find(&rig);
            rig.click(left + width / 2., top + height / 2.);
            for _ in 0..800 {
                rig.cx.run_until_parked();
                if find(&rig).1.on != before.on {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_ne!(find(&rig).1.on, before.on, "{name}");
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
