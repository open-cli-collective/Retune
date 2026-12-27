use super::*;
use crate::browser::within;
use gpui::size;

/// The monitors that a test pretends to have.
pub struct MadeUp(pub Vec<Screen>);
impl gpui::Global for MadeUp {}

fn at(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
}

/// With a menu bar of 33 points.
pub fn screen(id: &str, x: f32, y: f32, width: f32, height: f32) -> Screen {
    Screen {
        display: DisplayId::new(1),
        id: id.into(),
        frame: at(x, y, width, height),
        free: at(x, y + 33., width, height - 33.),
    }
}

fn laptop() -> Screen {
    screen("laptop", 0., 0., 1728., 1117.)
}

fn desk() -> Screen {
    screen("desk", 1728., -323., 2560., 1440.)
}

const PLAYER: Size<Pixels> = Size {
    width: px(550.),
    height: px(232.),
};
const LIBRARY: Size<Pixels> = Size {
    width: px(1200.),
    height: px(812.),
};

/// Both windows, and the monitors they are on.
struct Desktop {
    keeper: Keeper,
    windows: Windows,
    screens: Vec<Screen>,
}

impl Desktop {
    fn new(player: Bounds<Pixels>, screens: Vec<Screen>) -> Self {
        let windows = Windows {
            player,
            library: None,
        };
        Self {
            keeper: Keeper::new(Places::new(), &windows, screens.clone()),
            windows,
            screens,
        }
    }

    /// What the player does then. Tells whether anything was saved.
    fn rest(&mut self) -> bool {
        match self.keeper.rest(&self.windows, self.screens.clone()) {
            Next::Stay => false,
            Next::Save => true,
            Next::Arrange(place) => {
                let player = place.player(PLAYER, &self.screens).unwrap();
                let back = place.back(&self.screens);
                self.windows.player = player;
                if self.windows.library.is_some() {
                    let library = place.library.as_ref();
                    let fit = |room| within(LIBRARY, room);
                    self.windows = both(player, library, back, &self.screens, fit).unwrap();
                }
                self.keeper.arranged(&self.windows);
                // Being moved like that is no choice of the user.
                assert_eq!(
                    self.keeper.rest(&self.windows, self.screens.clone()),
                    Next::Stay
                );
                false
            }
        }
    }

    fn drag(&mut self, x: f32, y: f32) {
        let by = point(px(x), px(y)) - self.windows.player.origin;
        self.windows.player.origin += by;
        if let Some((library, Some(_))) = &mut self.windows.library {
            library.origin += by;
        }
        assert!(self.rest(), "saved");
    }

    /// The system first moves the windows wherever it likes.
    fn connect(&mut self, screens: Vec<Screen>, x: f32, y: f32) {
        self.windows.player.origin = point(px(x), px(y));
        self.screens = screens;
        assert!(!self.rest(), "nothing to save");
    }

    fn player(&self) -> (f32, f32) {
        let at = self.windows.player.origin;
        (at.x.into(), at.y.into())
    }
}

#[test]
fn each_set_of_monitors_has_its_own_place() {
    let mut desktop = Desktop::new(at(589., 442., 550., 232.), vec![laptop()]);
    assert!(!desktop.rest(), "it only opened");
    desktop.drag(300., 100.);

    // The first time nothing moves.
    desktop.connect(vec![laptop(), desk()], 300., 100.);
    assert_eq!(desktop.player(), (300., 100.));
    // Near the top right of the monitor.
    desktop.drag(4288. - 550. - 20., -323. + 50.);

    desktop.connect(vec![laptop()], 1178., 60.);
    assert_eq!(desktop.player(), (300., 100.));
    desktop.drag(700., 500.);

    // The monitor is on the other side now, and listed first.
    let moved = screen("desk", -2560., 0., 2560., 1440.);
    desktop.connect(vec![moved, laptop()], 700., 500.);
    assert_eq!(desktop.player(), (-550. - 20., 50.));
    desktop.connect(vec![laptop()], 0., 33.);
    assert_eq!(desktop.player(), (700., 500.));

    // Another monitor is another setup.
    let office = screen("office", 1728., 0., 1920., 1080.);
    desktop.connect(vec![laptop(), office], 700., 500.);
    assert_eq!(desktop.player(), (700., 500.));
    assert_eq!(desktop.keeper.places.len(), 2);
}

#[test]
fn what_was_left_partly_off_the_screen_comes_back_there() {
    let mut desktop = Desktop::new(at(100., 100., 550., 232.), vec![laptop()]);
    let player = at(1300., 1000., 550., 232.);
    let above = Dock::beside(player, LIBRARY, Some(laptop().free));
    let library = Bounds::new(above.place(player, LIBRARY), LIBRARY);
    for library in [(library, Some(above)), (at(-300., 900., 1200., 812.), None)] {
        let left = Windows {
            player,
            library: Some(library),
        };
        desktop.windows = left;
        assert!(desktop.rest());
        desktop.connect(vec![laptop(), desk()], 1300., 1000.);
        desktop.connect(vec![laptop()], 0., 33.);
        assert_eq!(desktop.windows, left);
    }
    // With less room, all of both is seen.
    desktop.connect(vec![screen("laptop", 0., 0., 1512., 982.)], 1300., 900.);
    let free = desktop.screens[0].free;
    assert!(inside(desktop.windows.player, free));
    assert!(inside(desktop.windows.library.unwrap().0, free));
}

#[test]
fn what_the_system_moves_during_sleep_moves_back() {
    let mut desktop = Desktop::new(at(589., 442., 550., 232.), vec![laptop()]);
    desktop.drag(300., 100.);
    desktop.connect(vec![], 9., 9.);
    desktop.connect(vec![laptop()], 9., 33.);
    assert_eq!(desktop.player(), (300., 100.));

    // It started during sleep, and there is no place yet.
    let mut desktop = Desktop::new(at(1700., 1000., 550., 232.), vec![]);
    desktop.connect(vec![laptop()], 1700., 1000.);
    assert_eq!(desktop.player(), (1178., 885.));
}

#[test]
fn a_closed_library_keeps_a_place_for_each_set_of_monitors() {
    let mut desktop = Desktop::new(at(100., 100., 550., 232.), vec![laptop()]);
    let leave = |desktop: &mut Desktop, place| {
        desktop.windows.library = Some((place, None));
        assert!(desktop.rest());
        desktop.windows.library = None;
    };
    let alone = at(200., 200., 1200., 812.);
    leave(&mut desktop, alone);
    desktop.connect(vec![laptop(), desk()], 100., 100.);
    let with_desk = at(3000., -200., 1200., 812.);
    leave(&mut desktop, with_desk);

    for (screens, place) in [
        (vec![laptop()], alone),
        (vec![laptop(), desk()], with_desk),
        (vec![laptop()], alone),
    ] {
        desktop.connect(screens, 100., 100.);
        // The player alone does not take the place of the other setup along.
        let (x, y) = desktop.player();
        desktop.drag(x + 10., y);
        let (left, fit) = (desktop.keeper.library(), |room| within(LIBRARY, room));
        let opened = both(
            desktop.windows.player,
            left,
            Back::New,
            &desktop.screens,
            fit,
        );
        assert_eq!(opened.unwrap().library, Some((place, None)));
    }
}

#[test]
fn without_a_place_it_is_still_seen_when_its_monitor_goes() {
    let mut desktop = Desktop::new(at(4000., 900., 550., 232.), vec![laptop(), desk()]);
    // As if the system did not move it, or not far enough.
    desktop.connect(vec![laptop()], 1700., 1000.);
    assert_eq!(desktop.player(), (1178., 885.));
    assert!(desktop.keeper.places.is_empty());
}

#[test]
fn it_stays_in_its_corner_whatever_the_resolution() {
    let mut desktop = Desktop::new(at(0., 33., 550., 232.), vec![laptop()]);
    desktop.drag(1728. - 550. - 10., 1117. - 232. - 90.);
    let smaller = screen("laptop", 0., 0., 1512., 982.);
    desktop.connect(vec![smaller], 900., 700.);
    assert_eq!(desktop.player(), (1512. - 560., 982. - 322.));
    // The Dock takes some room, which moves nothing.
    desktop.screens[0].free.size.height -= px(80.);
    assert!(!desktop.rest());
    assert_eq!(desktop.player(), (1512. - 560., 982. - 322.));
}

#[test]
fn the_library_comes_along_on_its_side_or_by_itself() {
    let mut desktop = Desktop::new(at(100., 100., 550., 232.), vec![laptop(), desk()]);
    // Attached to the right of the player, which is at the edge of the laptop:
    // the library is on the monitor next to it.
    let player = at(1178., 200., 550., 232.);
    let right = Dock::beside(player, LIBRARY, None);
    let library = Bounds::new(right.place(player, LIBRARY), LIBRARY);
    let across = Windows {
        player,
        library: Some((library, Some(right))),
    };
    desktop.windows = across;
    assert!(desktop.rest());
    // On the laptop alone there is only room for less of it.
    desktop.connect(vec![laptop()], 1178., 200.);
    let (library, dock) = desktop.windows.library.unwrap();
    assert_eq!(dock, Some(right));
    assert_eq!(library.origin, desktop.windows.player.top_right());
    assert_eq!(desktop.player(), (0., 200.));
    assert!(library.size.width < LIBRARY.width && library.right() <= px(1728.));
    desktop.connect(vec![laptop(), desk()], 0., 200.);
    assert_eq!(desktop.windows, across);

    // Away from the player it has a place of its own.
    let apart = at(3000., -200., 1200., 812.);
    desktop.windows.library = Some((apart, None));
    assert!(desktop.rest());
    desktop.connect(vec![laptop()], 1178., 200.);
    let (alone, _) = desktop.windows.library.unwrap();
    assert!(inside(alone, laptop().free), "{alone:?}");
    desktop.connect(vec![laptop(), desk()], 0., 200.);
    assert_eq!(desktop.windows.library, Some((apart, None)));

    // Closed, it keeps that place.
    desktop.windows.library = None;
    desktop.drag(50., 60.);
    let fit = |room| within(LIBRARY, room);
    let left = desktop.keeper.library();
    let opened = both(
        desktop.windows.player,
        left,
        Back::New,
        &desktop.screens,
        fit,
    );
    assert_eq!(opened.unwrap().library, Some((apart, None)));
}

#[test]
fn a_library_that_opens_does_not_move_the_player_to_its_old_side() {
    let player = at(1178., 100., 550., 232.);
    let right = Dock::beside(at(0., 100., 550., 232.), LIBRARY, None);
    let least = |room| within(crate::browser::least(), room);
    let open = |back| {
        let left = Library {
            size: LIBRARY,
            at: At::Edge(right),
        };
        both(player, Some(&left), back, &[laptop()], least).unwrap()
    };
    // There is room on the other side.
    assert_eq!(open(Back::New).player, player);
    assert_ne!(open(Back::Seen).player, player);
    assert_eq!(open(Back::Seen).library.unwrap().1, Some(right));
}

#[test]
fn places_come_back_from_the_file() {
    let mut desktop = Desktop::new(at(100., 100., 550., 232.), vec![laptop(), desk()]);
    let player = at(1000.5, 700., 550., 232.);
    let dock = Dock::beside(player, LIBRARY, None);
    for library in [
        None,
        Some((at(0., 40., 1200., 812.), Some(dock))),
        Some((at(3000., -200., 1200., 812.), None)),
    ] {
        desktop.windows = Windows { player, library };
        assert!(desktop.rest());
        let places = &desktop.keeper.places;
        assert_eq!(&read(&save(places)), places);
    }
    for text in ["7", "[1]", r#"{"laptop":{"player":{"screen":"laptop"}}}"#] {
        let saved = serde_json::from_str(text).unwrap();
        assert!(read(&saved).is_empty(), "{text}");
    }
}
