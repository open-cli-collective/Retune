//! Clicks the real controls of an unseen window, against the real services.
use super::*;
use gpui::{point, size, HeadlessAppContext, Modifiers, Point, WindowHandle};
use retune_app::services::Background;
use std::{path::Path, time::Instant};

struct Rig {
    cx: HeadlessAppContext,
    window: WindowHandle<Player>,
    services: Arc<Services>,
    _data: tempfile::TempDir,
}

/// A silent, untagged WAV file.
fn silence(path: &Path, seconds: u32) {
    let rate = 22_050u32;
    let bytes = rate * 2 * seconds;
    let mut file = b"RIFF".to_vec();
    file.extend((bytes + 36).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    file.extend([1, 0, 1, 0]);
    file.extend(rate.to_le_bytes());
    file.extend((rate * 2).to_le_bytes());
    file.extend([2, 0, 16, 0]);
    file.extend(b"data");
    file.extend(bytes.to_le_bytes());
    file.resize(file.len() + bytes as usize, 0);
    std::fs::write(path, file).unwrap();
}

/// Tests do not run on the main thread, which the Mac platform insists on.
fn text_system() -> Arc<dyn gpui::PlatformTextSystem> {
    #[cfg(target_os = "macos")]
    return Arc::new(gpui_platform_apple::AppleTextSystem::new());
    #[cfg(not(target_os = "macos"))]
    gpui_platform::current_platform(true).text_system()
}

impl Rig {
    fn open() -> Self {
        let data = tempfile::tempdir().unwrap();
        let (services, events) = crate::open(data.path()).unwrap();
        let mut cx = HeadlessAppContext::with_platform(
            text_system(),
            Arc::new(()),
            gpui_platform::current_headless_renderer,
        );
        // The services answer from threads of their own.
        cx.allow_parking();
        let playing = Arc::clone(&services);
        let window = cx
            .open_window(size(px(WIDTH * SCALE), px(HEIGHT * SCALE)), |window, cx| {
                cx.new(|cx| Player::new(playing, events, window, cx))
            })
            .unwrap();
        services.start(Background::Full);
        tasks::block_on(services.ready());
        Self {
            cx,
            window,
            services,
            _data: data,
        }
    }

    fn read<T>(&mut self, read: impl FnOnce(&Player) -> T) -> T {
        self.cx
            .update_window(self.window.into(), |root, _, cx| {
                read(root.downcast::<Player>().unwrap().read(cx))
            })
            .unwrap()
    }

    #[track_caller]
    fn wait(&mut self, what: &str, done: impl Fn(&Player) -> bool) {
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

    fn mouse(&mut self, event: impl gpui::InputEvent) {
        let event = event.to_platform_input();
        self.cx
            .update_window(self.window.into(), |_, window, cx| {
                window.draw(cx).clear(cx);
                window.dispatch_event(event, cx);
            })
            .unwrap();
    }

    fn press(&mut self, at: Point<Pixels>) {
        self.mouse(MouseDownEvent {
            button: MouseButton::Left,
            position: at,
            click_count: 1,
            ..Default::default()
        });
    }

    fn drag(&mut self, to: Point<Pixels>) {
        self.mouse(MouseMoveEvent {
            position: to,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        });
    }

    fn let_go(&mut self, at: Point<Pixels>) {
        self.mouse(MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            click_count: 1,
            ..Default::default()
        });
    }

    /// In skin pixels.
    fn click(&mut self, x: f32, y: f32) {
        self.press(skin(x, y));
        self.let_go(skin(x, y));
    }

    /// Saves what the window looks like, if asked to.
    fn picture(&mut self, name: &str) {
        let Some(folder) = std::env::var_os("RETUNE_MINI_PICTURES") else {
            return;
        };
        self.cx
            .update_window(self.window.into(), |_, window, cx| {
                window.draw(cx).clear(cx)
            })
            .unwrap();
        let image = self.cx.capture_screenshot(self.window.into()).unwrap();
        image.save(Path::new(&folder).join(name)).unwrap();
    }
}

fn skin(x: f32, y: f32) -> Point<Pixels> {
    point(px(x * SCALE), px(y * SCALE))
}

const PREVIOUS: f32 = 27.;
const PLAY: f32 = 50.;
const PAUSE: f32 = 73.;
const STOP: f32 = 96.;
const NEXT: f32 = 119.;
const BUTTONS: f32 = 98.;

#[test]
fn every_control_reaches_the_services() {
    let mut rig = Rig::open();
    // Hidden folders, tempfile's default, are not imported.
    let music = tempfile::Builder::new().prefix("music").tempdir().unwrap();
    for (name, seconds) in [("a.wav", 100), ("b.wav", 200), ("c.wav", 300)] {
        silence(&music.path().join(name), seconds);
    }
    rig.click(PLAY, BUTTONS);
    rig.wait("nothing to play", |p| p.title().contains("Drop some music"));

    // Quiet before anything plays.
    rig.press(skin(VOLUME.0 + THUMB / 2., 61.));
    rig.let_go(skin(VOLUME.0 + THUMB / 2., 61.));
    rig.wait("volume 0", |p| p.settings.volume == 0 && !p.sending_volume);
    assert_eq!(rig.services.settings.snapshot().volume, 0, "saved");
    rig.picture("empty.png");

    let paths = vec![music.path().to_path_buf()];
    rig.cx
        .update_window(rig.window.into(), |root, _, cx| {
            let player = root.downcast::<Player>().unwrap();
            player.update(cx, |player, cx| player.add(paths, cx));
        })
        .unwrap();
    rig.wait("added", |p| p.title() == "Added 3 tracks");

    rig.click(PLAY, BUTTONS);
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
    let saved = rig.services.settings.snapshot();
    assert!(saved.shuffle && saved.repeat == RepeatMode::One, "saved");

    rig.click(STOP, BUTTONS);
    rig.wait("stopped", |p| !p.state.is_playing && p.state.elapsed == 0);
    rig.picture("stopped.png");
    tasks::block_on(rig.services.shutdown());
}

#[test]
fn long_titles_scroll_around() {
    assert_eq!(scroll("short", 99), "short");
    let long = "東京 a title that is far too long to fit in the window";
    assert!(long.starts_with(&scroll(long, 0)));
    let around = long.chars().count() + 7;
    assert_eq!(scroll(long, around), scroll(long, 0));
    assert_eq!(scroll(long, 3).chars().count(), TITLE_CHARS);
}

#[test]
fn a_seek_never_lands_on_the_end() {
    assert_eq!(seconds_at(1., Some(200)), 199);
    assert_eq!(seconds_at(0.5, Some(200)), 100);
    assert_eq!(seconds_at(1., None), 0);
    assert_eq!(position(Slider::Seek, SEEK.0), 0.);
    assert_eq!(position(Slider::Seek, SEEK.0 + SEEK.2), 1.);
}
