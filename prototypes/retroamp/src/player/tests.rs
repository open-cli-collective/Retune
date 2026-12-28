//! Clicks the real controls of an unseen window, against the real services.
use super::*;
use crate::places::tests::{screen, MadeUp};
use crate::playlist::{CHOOSE, LIST, PANEL_HEIGHT, SCROLLBAR};
use crate::{language::Language, lastfm::STRIP_HEIGHT};
use gpui::{point, AnyWindowHandle, HeadlessAppContext, Modifiers, Point, WindowHandle};
use retune_app::api::{Background, LastFmState, MessageCode, SettingsPatch};
use serde_json::json;
use std::{cell::RefCell, collections::BTreeMap, path::Path, time::Instant};

pub struct Rig {
    pub cx: HeadlessAppContext,
    window: WindowHandle<Player>,
    /// The one that is clicked, typed in and drawn.
    pub at: AnyWindowHandle,
    pub services: Arc<Services>,
    _data: tempfile::TempDir,
}

/// A silent WAV file. Tags are pairs like `INAM` and the title.
pub fn silence(path: &Path, seconds: u32, tags: &[(&str, &str)]) {
    let mut info = b"INFO".to_vec();
    for (tag, text) in tags {
        info.extend(tag.as_bytes());
        info.extend((text.len() as u32 + 1).to_le_bytes());
        info.extend(text.as_bytes());
        // Ends with a zero, and has an even length.
        info.resize((info.len() + 2) & !1, 0);
    }
    let rate = 22_050u32;
    let bytes = rate * 2 * seconds;
    let mut file = b"RIFF".to_vec();
    file.extend((bytes + 36 + info.len() as u32 + 8).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    file.extend([1, 0, 1, 0]);
    file.extend(rate.to_le_bytes());
    file.extend((rate * 2).to_le_bytes());
    file.extend([2, 0, 16, 0]);
    file.extend(b"LIST");
    file.extend((info.len() as u32).to_le_bytes());
    file.extend(info);
    file.extend(b"data");
    file.extend(bytes.to_le_bytes());
    file.resize(file.len() + bytes as usize, 0);
    std::fs::write(path, file).unwrap();
}

pub fn songs(seconds: impl IntoIterator<Item = u32>) -> tempfile::TempDir {
    // Hidden folders, tempfile's default, are not imported.
    let music = tempfile::Builder::new().prefix("music").tempdir().unwrap();
    for (number, seconds) in (1..).zip(seconds) {
        silence(
            &music.path().join(format!("song {number:02}.wav")),
            seconds,
            &[],
        );
    }
    music
}

/// Tests do not run on the main thread, which the Mac platform insists on.
fn text_system() -> Arc<dyn gpui::PlatformTextSystem> {
    #[cfg(target_os = "macos")]
    return Arc::new(gpui_platform_apple::AppleTextSystem::new());
    #[cfg(not(target_os = "macos"))]
    gpui_platform::current_platform(true).text_system()
}

thread_local! {
    /// The texts that were drawn, how wide they are, and how wide their place is.
    static DRAWN: RefCell<BTreeMap<String, (f32, f32)>> = RefCell::default();
}

fn cut(drawn: BTreeMap<String, (f32, f32)>) -> BTreeMap<String, (f32, f32)> {
    let mut cut = drawn;
    // GPUI knows the width of the text better than half a skin pixel.
    cut.retain(|_, (needed, room)| *needed > *room + 0.5);
    cut
}

/// Notes how much room the text has, when it is drawn.
pub fn watch(text: SharedString, letters: f32, room: f32) -> impl IntoElement {
    let measure = move |_, window: &mut Window, _: &mut App| {
        let needed = crate::label::width(&text, letters, window);
        DRAWN.with_borrow_mut(|drawn| drawn.insert(text.to_string(), (needed, room)));
    };
    gpui::canvas(measure, |_, (), _, _| ()).absolute()
}

/// Unlike a real window, this one does not say when it was resized.
fn draw(window: &mut Window, cx: &mut gpui::App) {
    window.bounds_changed(cx);
    window.draw(cx).clear(cx);
}

fn in_use(error: &crate::Error) -> bool {
    let message = error.downcast_ref::<UserMessage>();
    let code = message.map(|message| &message.reason);
    matches!(code, Some(MessageCode::FolderInUse { .. }))
}

impl Rig {
    pub fn open() -> Self {
        Self::open_in(tempfile::tempdir().unwrap())
    }

    pub fn open_in(data: tempfile::TempDir) -> Self {
        // After a restart, work in the background can hold the last services,
        // and with them the folder, a little longer. A program that quits
        // cannot leave any behind.
        let start = Instant::now();
        let (services, messages) = loop {
            match crate::open(data.path()) {
                Err(error) if in_use(&error) && start.elapsed() < Duration::from_secs(8) => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                opened => break opened.unwrap(),
            }
        };
        let mut cx = HeadlessAppContext::with_platform(
            text_system(),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        // The services answer from threads of their own.
        cx.allow_parking();
        let (playing, folder) = (Arc::clone(&services), data.path().to_owned());
        // GPUI gives the display of the tests another name every time.
        let mut screen = screen("test", 0., 0., 1920., 1080.);
        screen.free = screen.frame;
        cx.update(|cx| cx.set_global(MadeUp(vec![screen])));
        let opened = cx.update(|cx| {
            crate::menus::install(&playing, cx);
            crate::open_player(playing, messages, folder, cx)
        });
        cx.run_until_parked();
        let window = tasks::block_on(opened).unwrap();
        services.start(Background::Full);
        tasks::block_on(services.ready());
        Self {
            cx,
            window,
            at: window.into(),
            services,
            _data: data,
        }
    }

    /// Quits, and starts again with the same data.
    pub fn restart(self) -> Self {
        tasks::block_on(self.services.shutdown());
        let Self {
            cx,
            services,
            _data: data,
            ..
        } = self;
        // Only one program can use the folder at a time.
        drop((cx, services));
        Self::open_in(data)
    }

    pub fn read<T>(&mut self, read: impl FnOnce(&Player) -> T) -> T {
        self.cx
            .update_window(self.window.into(), |root, _, cx| {
                read(root.downcast::<Player>().unwrap().read(cx))
            })
            .unwrap()
    }

    pub fn with(&mut self, act: impl FnOnce(&mut Player, &mut Window, &mut Context<Player>)) {
        self.cx
            .update_window(self.window.into(), |root, window, cx| {
                let player = root.downcast::<Player>().unwrap();
                player.update(cx, |player, cx| act(player, window, cx));
            })
            .unwrap();
    }

    pub fn menu(&mut self, action: impl gpui::Action) {
        self.cx.update(|cx| cx.dispatch_action(&action));
        self.cx.run_until_parked();
    }

    #[track_caller]
    pub fn wait_to_say(&mut self, text: &str) {
        self.wait(text, |player| player.message.as_deref() == Some(text));
    }

    #[track_caller]
    pub fn wait(&mut self, what: &str, done: impl Fn(&Player) -> bool) {
        let start = Instant::now();
        loop {
            self.cx.run_until_parked();
            if self.read(&done) {
                return;
            }
            if start.elapsed() > Duration::from_secs(8) {
                let shown = self.read(|player| (player.title(), player.state.clone()));
                panic!("{what}: {shown:?}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn mouse(&mut self, event: impl gpui::InputEvent) {
        let event = event.to_platform_input();
        self.cx
            .update_window(self.at, |_, window, cx| {
                draw(window, cx);
                window.dispatch_event(event, cx);
            })
            .unwrap();
    }

    pub fn press(&mut self, at: Point<Pixels>) {
        self.mouse(MouseDownEvent {
            button: MouseButton::Left,
            position: at,
            click_count: 1,
            ..Default::default()
        });
    }

    pub fn drag(&mut self, to: Point<Pixels>) {
        self.mouse(MouseMoveEvent {
            position: to,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        });
    }

    pub fn let_go(&mut self, at: Point<Pixels>) {
        self.mouse(MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            click_count: 1,
            ..Default::default()
        });
    }

    pub fn double_click(&mut self, at: Point<Pixels>) {
        for click_count in [1, 2] {
            self.mouse(MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                click_count,
                ..Default::default()
            });
            self.mouse(MouseUpEvent {
                button: MouseButton::Left,
                position: at,
                click_count,
                ..Default::default()
            });
        }
    }

    pub fn key(&mut self, key: &'static str) {
        let key = gpui::Keystroke::parse(key).unwrap();
        self.cx
            .update_window(self.at, |_, window, cx| {
                draw(window, cx);
                window.dispatch_keystroke(key, cx);
            })
            .unwrap();
    }

    /// Adds silent files, which also plays them, without a sound.
    pub fn add_music(&mut self, music: &Path) {
        let paths = vec![music.to_path_buf()];
        self.cx
            .update_window(self.window.into(), |root, _, cx| {
                let player = root.downcast::<Player>().unwrap();
                player.update(cx, |player, cx| player.add(paths, cx));
            })
            .unwrap();
    }

    /// In skin pixels.
    pub fn click(&mut self, x: f32, y: f32) {
        self.press(skin(x, y));
        self.let_go(skin(x, y));
    }

    pub fn redraw(&mut self) {
        self.cx
            .update_window(self.at, |_, window, cx| draw(window, cx))
            .unwrap();
    }

    /// Every text of the window, but not of its lists.
    pub fn drawn(&mut self) -> BTreeMap<String, (f32, f32)> {
        DRAWN.take();
        self.redraw();
        DRAWN.take()
    }

    /// As the preferences do.
    pub fn speak(&mut self, language: Language) {
        let patch = SettingsPatch {
            language: Some(Some(language.tag().into())),
            ..Default::default()
        };
        tasks::block_on(self.services.update_settings(patch)).unwrap();
        self.wait(language.tag(), |_| language::chosen() == Some(language));
    }

    /// Every text of the window has to fit. Saves what it looks like, if asked to.
    #[track_caller]
    pub fn picture(&mut self, name: &str) {
        let drawn = self.drawn();
        // What is made up is longer than any limit.
        if self.services.settings().language.as_deref() != Some("en-XA") {
            assert_eq!(cut(drawn), BTreeMap::new(), "cut off in {name}");
        }
        let Some(folder) = std::env::var_os("RETROAMP_PICTURES") else {
            return;
        };
        let image = self.cx.capture_screenshot(self.at).unwrap();
        image.save(Path::new(&folder).join(name)).unwrap();
    }
}

pub fn skin(x: f32, y: f32) -> Point<Pixels> {
    point(px(x * SCALE), px(y * SCALE))
}

const PREVIOUS: f32 = 27.;
pub const PLAY: f32 = 50.;
const PAUSE: f32 = 73.;
pub const STOP: f32 = 96.;
const NEXT: f32 = 119.;
pub const BUTTONS: f32 = 98.;

#[test]
fn music_from_the_other_player_goes_on_playing_or_paused() {
    let music = songs([100, 200]);
    let track = |number: u32| {
        let path = music.path().join(format!("song {number:02}.wav"));
        let uri = format!("file://{}", path.display()).replace(' ', "%20");
        json!({"id": number, "uri": uri, "name": "Song", "art": "", "alb": "",
            "durationSecs": number * 100})
    };
    // This program has to be the one that the last player started.
    let own = std::env::current_exe().unwrap();
    std::env::set_var("RETUNE_FRONTEND", own.file_stem().unwrap());
    for playing in [false, true] {
        let data = tempfile::tempdir().unwrap();
        let (quiet, _messages) = crate::open(data.path()).unwrap();
        tasks::block_on(quiet.set_transport(TransportPreference::Volume(0))).unwrap();
        tasks::block_on(quiet.shutdown());
        drop(quiet);
        let place = json!({"playing": playing, "position_ms": 120_500, "counted": false,
            "played_ms": 0, "skipped": true});
        let session = json!({"tracks": [track(1), track(2)], "order": [0, 1], "index": 1,
            "stopped": false, "place": place});
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        std::fs::write(
            data.path().join("handover.json"),
            json!({"at": now.as_secs(), "session": session}).to_string(),
        )
        .unwrap();
        // The playlist was open, before there was anything to show in it.
        let layout = r#"{"playlistOpen":true}"#;
        std::fs::write(data.path().join("retroamp.json"), layout).unwrap();
        let mut rig = Rig::open_in(data);
        rig.wait("the same place", |p| {
            p.state.queue_index == Some(1)
                && p.state.is_playing == playing
                && (120..125).contains(&p.state.elapsed)
                && p.playlist.name() == "Now playing"
                && p.playlist.len() == 2
        });
        assert_eq!(rig.services.settings().volume, 0);
    }
}

#[test]
fn the_importer_can_ask_for_the_account() {
    let mut rig = Rig::open();
    assert!(!rig.read(|player| player.lastfm.open));
    for _ in 0..2 {
        // The second time it is open already, and stays so.
        rig.services.show_lastfm_settings().unwrap();
        rig.wait("the strip", |player| player.lastfm.open);
    }
    // Without Retune next to it there is no importer, and it says so.
    rig.menu(crate::menus::OpenImporter);
    rig.wait_to_say("Not installed next to Retroamp: retune-desktop");
}

#[test]
fn it_opens_where_it_was_left() {
    let place = |rig: &mut Rig| {
        let place = rig.cx.update_window(rig.at, |_, window, _| window.bounds());
        place.unwrap().origin
    };
    let mut rig = Rig::open();
    let middle = place(&mut rig);
    // One that nobody moved opens in the middle.
    let mut rig = rig.restart();
    assert_eq!(place(&mut rig), middle);

    // Moved just before it quits.
    rig.cx
        .update_window(rig.at, |root, _, cx| {
            let player = root.downcast::<Player>().unwrap();
            player.update(cx, |player, _| {
                player.bounds.origin = point(px(1300.), px(20.))
            });
        })
        .unwrap();
    let mut rig = rig.restart();
    assert_eq!(place(&mut rig), point(px(1300.), px(20.)));
    let mut rig = rig.restart();
    assert_eq!(place(&mut rig), point(px(1300.), px(20.)));
}

#[test]
fn every_control_reaches_the_services() {
    let mut rig = Rig::open();
    rig.wait("empty", |p| p.title() == "Connect Spotify to start");

    // Quiet before anything plays.
    rig.press(skin(VOLUME.0 + THUMB / 2., 61.));
    rig.let_go(skin(VOLUME.0 + THUMB / 2., 61.));
    rig.wait("volume 0", |p| p.settings.volume == 0 && !p.sending_volume);
    assert_eq!(rig.services.settings().volume, 0, "saved");
    rig.picture("empty.png");

    let music = songs([100, 200, 300]);
    rig.add_music(music.path());
    rig.wait("added", |p| p.title() == "Added 3 tracks");
    rig.wait("playing", |p| p.state.is_playing && p.state.elapsed >= 1);
    assert_eq!(rig.read(|p| p.state.duration_secs), Some(100));

    rig.click(PAUSE, BUTTONS);
    rig.wait("paused", |p| !p.state.is_playing);
    rig.click(PLAY, BUTTONS);
    rig.wait("resumed", |p| p.state.is_playing);

    rig.click(NEXT, BUTTONS);
    rig.wait("next", |p| {
        p.state.duration_secs == Some(200) && p.state.is_playing
    });

    // Drag to the middle: nothing moves until the button is let go.
    let middle = skin(SEEK.0 + SEEK.2 / 2., 77.);
    rig.press(skin(SEEK.0 + 20., 77.));
    rig.drag(middle);
    assert!(rig.read(|p| p.title().starts_with("Seek to 1:")));
    assert!(rig.read(|p| p.state.elapsed) < 10);
    rig.let_go(middle);
    rig.wait("seek", |p| (100..110).contains(&p.state.elapsed));
    rig.wait("still playing after a seek", |p| p.state.elapsed >= 101);

    rig.click(26. + 13. * 3. + 6., 57.);
    rig.wait("four stars", |p| p.stars == 4);
    rig.picture("playing.png");

    rig.click(PREVIOUS, BUTTONS);
    rig.wait("previous", |p| p.state.elapsed < 5);

    rig.click(180., BUTTONS);
    rig.wait("shuffle", |p| p.settings.shuffle);
    rig.click(230., BUTTONS);
    rig.wait("repeat all", |p| p.settings.repeat == RepeatMode::All);
    rig.click(230., BUTTONS);
    rig.wait("repeat one", |p| p.settings.repeat == RepeatMode::One);
    let saved = rig.services.settings();
    assert!(saved.shuffle && saved.repeat == RepeatMode::One, "saved");

    rig.click(STOP, BUTTONS);
    rig.wait("stopped", |p| p.state.stopped && p.state.elapsed == 0);
    rig.picture("stopped.png");
    rig.key("right");
    rig.click(PLAY, BUTTONS);
    rig.wait("started again", |p| p.state.is_playing);

    // Files that are already here play when they are dropped again.
    rig.click(STOP, BUTTONS);
    rig.wait("stopped again", |p| p.state.stopped);
    let again = vec![music.path().join("song 03.wav")];
    rig.cx
        .update_window(rig.window.into(), |root, _, cx| {
            let player = root.downcast::<Player>().unwrap();
            player.update(cx, |player, cx| player.add(again, cx));
        })
        .unwrap();
    rig.wait("dropped again", |p| {
        p.state.is_playing && p.state.duration_secs == Some(300) && p.state.queue_length == 1
    });
    tasks::block_on(rig.services.shutdown());
}

/// The middle of a visible row.
fn row(row: usize) -> Point<Pixels> {
    skin(100., LIST.1 + 9. * row as f32 + 4.)
}

fn shown(player: &Player) -> Vec<String> {
    let list = player.playlist.list.as_ref().unwrap();
    let name = |row| list.get(row).unwrap().name.to_owned();
    (0..list.len()).map(name).collect()
}

fn top(player: &Player) -> usize {
    player.playlist.rows.top(player.playlist.len())
}

/// The highlighted row is the track that plays.
fn follows(player: &Player) -> bool {
    let list = player.playlist.list.as_ref().unwrap();
    let playing = player.playing_row(list).and_then(|row| list.get(row));
    playing.is_some_and(|row| Some(row.uri) == player.state.uri.as_deref())
}

#[test]
fn the_playlist_shows_what_plays_and_plays_what_it_shows() {
    let music = songs([100; 20]);
    // A playlist with a track in it twice.
    let folder = music.path().canonicalize().unwrap();
    let uri = |number: u8| format!("file://{}/song%20{number:02}.wav", folder.display());
    let playlists = serde_json::json!({ "playlists": [{
        "id": "mix", "name": "Mix", "owned": true, "snapshot_id": "one",
        "tracks": [uri(9), uri(3), uri(9)],
    }] });
    let data = tempfile::tempdir().unwrap();
    std::fs::write(data.path().join("playlists.json"), playlists.to_string()).unwrap();
    let mut rig = Rig::open_in(data);
    rig.add_music(music.path());
    rig.wait("playing", |p| p.state.is_playing);
    rig.click(252., 61.);
    rig.wait("opened", |p| {
        p.playlist
            .list
            .as_ref()
            .is_some_and(|list| list.len() == 20)
    });
    let height = |rig: &mut Rig| {
        let size = |_, window: &mut Window, cx: &mut gpui::App| {
            draw(window, cx);
            window.viewport_size()
        };
        rig.cx
            .update_window(rig.window.into(), size)
            .unwrap()
            .height
    };
    assert_eq!(height(&mut rig), px((HEIGHT + 146.) * SCALE));
    assert_eq!(rig.read(|p| p.playlist.name()), "Now playing");
    assert_eq!(rig.read(|p| p.playlist.rows.selected), Some(0));
    assert!(rig.read(follows));
    let order = rig.read(shown);
    assert_eq!(
        (order[0].as_str(), order[19].as_str()),
        ("song 01", "song 20")
    );

    rig.picture("playlist-opened.png");
    // One click only selects.
    rig.press(row(3));
    rig.let_go(row(3));
    assert_eq!(rig.read(|p| p.playlist.rows.selected), Some(3));
    assert_eq!(rig.read(|p| p.state.queue_index), Some(0));
    rig.double_click(row(5));
    rig.wait("row 5", |p| {
        p.state.queue_index == Some(5) && p.state.is_playing
    });
    rig.picture("playlist.png");

    let bottom = skin(SCROLLBAR.0 + 3., SCROLLBAR.1 + SCROLLBAR.3 - 1.);
    rig.press(bottom);
    rig.let_go(bottom);
    rig.picture("playlist-end.png");
    assert_eq!(rig.read(top), 7);
    rig.double_click(row(12));
    rig.wait("last row", |p| {
        p.state.queue_index == Some(19) && p.state.is_playing
    });

    for (key, selected) in [
        ("home", 0),
        ("pagedown", 13),
        ("down", 14),
        ("up", 13),
        ("end", 19),
    ] {
        rig.key(key);
        assert_eq!(
            rig.read(|p| p.playlist.rows.selected),
            Some(selected),
            "{key}"
        );
        let top = rig.read(top);
        assert!(
            (top..top + 13).contains(&selected),
            "{key} scrolls to {top}"
        );
    }
    rig.key("home");
    rig.key("enter");
    rig.wait("enter", |p| {
        p.state.queue_index == Some(0) && p.state.is_playing
    });

    // The grip makes room for whole rows, and all else keeps its place.
    let grip = |rows: f32| skin(WIDTH - 4., HEIGHT + PANEL_HEIGHT - 4. + 9. * rows);
    rig.press(grip(0.));
    rig.drag(grip(4.7));
    rig.let_go(grip(4.7));
    assert_eq!(height(&mut rig), px((HEIGHT + PANEL_HEIGHT + 45.) * SCALE));
    rig.picture("playlist-higher.png");
    rig.key("end");
    assert_eq!(rig.read(top), 2);
    rig.double_click(row(17));
    rig.wait("the last of 18 rows", |p| p.state.queue_index == Some(19));
    // Without the button the edge stays, wherever the mouse goes.
    rig.drag(grip(9.));
    assert_eq!(rig.read(|p| p.playlist.rows.shown), 18);
    rig.press(grip(5.));
    rig.drag(grip(-50.));
    rig.let_go(grip(-50.));
    rig.picture("playlist-lowest.png");
    assert_eq!(rig.read(|p| p.playlist.rows.shown), 4);
    // It opens again the way it was closed.
    rig.key("p");
    assert_eq!(height(&mut rig), px(HEIGHT * SCALE));
    rig.key("p");
    assert_eq!(height(&mut rig), px((HEIGHT + PANEL_HEIGHT - 81.) * SCALE));
    rig.press(grip(-9.));
    rig.drag(grip(0.));
    rig.let_go(grip(0.));
    rig.wait("read again", |p| p.playlist.list.is_some());
    rig.key("home");
    rig.double_click(row(0));
    rig.wait("the first row", |p| p.state.queue_index == Some(0));

    // The list turns into the order that will play.
    rig.key("s");
    rig.wait("shuffled", |p| {
        p.state.shuffle && shown(p) != order && follows(p)
    });
    let shuffled = rig.read(shown);
    assert_eq!(shuffled[0], order[0]);
    rig.double_click(row(4));
    rig.wait("row of a shuffled queue", |p| {
        p.state.name.as_ref() == Some(&shuffled[4]) && p.state.is_playing
    });
    rig.key("s");
    rig.wait("in order", |p| {
        !p.state.shuffle && shown(p) == order && follows(p)
    });

    // Stopping keeps the list, and play goes on from there.
    let stopped_at = rig.read(|p| p.state.queue_index);
    rig.click(STOP, BUTTONS);
    rig.wait("stopped", |p| p.state.stopped);
    assert_eq!(rig.read(shown), order);
    rig.click(PLAY, BUTTONS);
    rig.wait("started again", |p| p.state.is_playing);
    assert_eq!(rig.read(|p| p.state.queue_index), stopped_at);

    // Looking at the choices does not lose the list that was being read.
    rig.click(252., 61.);
    rig.click(252., 61.);
    rig.click(30., CHOOSE.1 + 7.);
    rig.wait("choices of a new list", |p| p.playlist.len() == 3);
    rig.click(30., CHOOSE.1 + 7.);
    rig.wait("the list again", |p| {
        p.playlist.list.is_some() && p.playlist.len() == 20 && follows(p)
    });

    rig.click(30., CHOOSE.1 + 7.);
    rig.wait("choices", |p| p.playlist.len() == 3);
    rig.picture("lists.png");
    rig.press(row(2));
    rig.let_go(row(2));
    rig.wait("mix", |p| {
        p.playlist.list.is_some() && p.playlist.len() == 3
    });
    assert_eq!(rig.read(shown), ["song 09", "song 03", "song 09"]);
    rig.double_click(row(2));
    rig.wait("the second of two", |p| {
        p.state.queue_index == Some(2) && p.state.queue_length == 3 && p.state.is_playing
    });

    rig.key("p");
    assert_eq!(height(&mut rig), px(HEIGHT * SCALE));
    tasks::block_on(rig.services.shutdown());
}

#[test]
fn a_start_that_fails_says_why() {
    let rig = Rig::open();
    let folder = rig._data.path();
    // It is open already.
    let error = crate::open(folder).err().unwrap();
    assert!(in_use(&error));
    let said = crate::said(error, folder);
    assert_eq!(
        said,
        format!("Another Retune is using {}", folder.display())
    );
}

#[test]
fn long_titles_scroll_around() {
    assert_eq!(scroll("short", 99), "short");
    let long = "東京 a title that is far too long to fit in the window";
    assert!(long.starts_with(&scroll(long, 0)));
    let around = long.chars().count() + 7;
    assert_eq!(scroll(long, around), scroll(long, 0));
    assert_eq!(scroll(long, 3).chars().count(), TITLE_ROOM as usize);
    // Wide letters need more room, so fewer of them are there at a time.
    let wide = "東京の夜はとても長くて窓に入りきらない題名です";
    assert_eq!(scroll(wide, 0), "東京の夜はとても長くて窓に入りきらない");
    assert_eq!(
        scroll("東京の夜はとても長くて", 5),
        "東京の夜はとても長くて"
    );
}

#[test]
fn a_seek_never_lands_on_the_end() {
    assert_eq!(seconds_at(1., Some(200)), 199);
    assert_eq!(seconds_at(0.5, Some(200)), 100);
    assert_eq!(seconds_at(1., None), 0);
    assert_eq!(along(SEEK.0, SEEK.0, SEEK.2), 0.);
    assert_eq!(along(SEEK.0 + SEEK.2, SEEK.0, SEEK.2), 1.);
}

#[test]
fn the_lastfm_light_shows_the_account_while_its_strip_is_closed() {
    const FM: f32 = 221.;
    let mut rig = Rig::open();
    let height = |rig: &mut Rig| {
        rig.cx
            .update_window(rig.window.into(), |_, window, cx| {
                draw(window, cx);
                window.viewport_size().height / px(SCALE)
            })
            .unwrap()
    };
    rig.wait("read", |p| p.lastfm.state.is_some());
    assert_eq!(height(&mut rig), HEIGHT);
    assert_eq!(rig.read(Player::lastfm_light), art::DIM);

    // The strip opens and closes by itself, and under an open playlist.
    rig.click(FM, 61.);
    assert_eq!(height(&mut rig), HEIGHT + STRIP_HEIGHT);
    rig.click(252., 61.);
    assert_eq!(height(&mut rig), HEIGHT + PANEL_HEIGHT + STRIP_HEIGHT);
    rig.picture("lastfm-and-playlist.png");
    rig.click(252., 61.);

    // This build has no keys for Last.fm, and says so.
    rig.click(230., HEIGHT + 27.);
    rig.wait("connect", |p| p.title() == "Last.fm: not available");
    rig.click(30., HEIGHT + 27.);
    rig.wait("scrobble", |p| p.title() == "Connect Last.fm first");

    let account = LastFmState {
        available: true,
        connected: false,
        username: None,
        pending: false,
        reconnect_required: false,
        problem: None,
    };
    let connected = LastFmState {
        connected: true,
        username: Some("someone".into()),
        ..account.clone()
    };
    let pending = LastFmState {
        pending: true,
        ..account.clone()
    };
    let broken = LastFmState {
        available: false,
        problem: Some(MessageCode::LastfmStorageFailed.into()),
        ..account.clone()
    };
    let expired = LastFmState {
        reconnect_required: true,
        ..account.clone()
    };
    for (state, light, line) in [
        (account, art::DIM, "Last.fm: not connected"),
        (pending, art::GOLD, "Last.fm: allow Retune in your browser"),
        (expired, art::GOLD, "Last.fm: signed out, connect again"),
        (
            broken,
            art::DIM,
            "Last.fm is off. Restart Retroamp to repair it",
        ),
        (connected, art::GREEN, "Last.fm: scrobbling as someone"),
    ] {
        rig.cx
            .update_window(rig.window.into(), |root, _, cx| {
                let player = root.downcast::<Player>().unwrap();
                player.update(cx, |player, cx| {
                    player.lastfm.state = Some(state);
                    player.message = None;
                    cx.notify();
                });
            })
            .unwrap();
        assert_eq!(rig.read(Player::lastfm_line), line);
        assert_eq!(rig.read(Player::lastfm_light), light);
    }
    rig.picture("lastfm.png");
    rig.click(30., HEIGHT + 27.);
    rig.wait("not scrobbling", |p| !p.settings.lastfm_scrobbling);
    assert!(!rig.services.settings().lastfm_scrobbling, "saved");
    assert_eq!(rig.read(Player::lastfm_light), art::FAINT);
    rig.click(30., HEIGHT + 27.);
    rig.wait("scrobbling", |p| p.lastfm_light() == art::GREEN);

    rig.key("f");
    assert_eq!(height(&mut rig), HEIGHT);
    assert_eq!(rig.read(Player::lastfm_light), art::GREEN);
    rig.picture("lastfm-closed.png");
    tasks::block_on(rig.services.shutdown());
}
