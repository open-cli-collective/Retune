//! Keeps the library window at an edge of the player, so that they move as one.
use crate::{player::SCALE, resize::Pull};
use gpui::{point, px, Bounds, Pixels, Point, Size};
use native::Native;
use serde_json::{json, Value};
use std::cell::Cell;

/// How near an edge or a corner has to be to pull the library.
const PULL: Pixels = px(12.);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    Left,
    Right,
    Above,
    Below,
}

/// Where the library is attached to the player.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dock {
    side: Side,
    /// Along that side, from the top or the left of the player.
    offset: Pixels,
}

/// How a library opens: how large, and how far the player moves to make room.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Opening {
    pub dock: Dock,
    pub library: Size<Pixels>,
    pub player: Point<Pixels>,
}

/// How far something has to move to be on the screen. If it is larger, its top
/// left is, where the title bar starts.
pub fn into_view(place: Bounds<Pixels>, screen: Bounds<Pixels>) -> Point<Pixels> {
    let last = screen.bottom_right() - place.bottom_right();
    let first = screen.origin - place.origin;
    last.min(&Point::default()).max(&first)
}

impl Dock {
    /// A side where both windows fit, if there is one. Then the one that shows the
    /// largest library, and then the one where the player moves the least. `fit`
    /// makes a library for some room.
    pub fn opening(
        player: Bounds<Pixels>,
        screen: Bounds<Pixels>,
        fit: impl Fn(Size<Pixels>) -> Size<Pixels>,
    ) -> Opening {
        let ways = Self::SIDES.map(|side| {
            let dock = Self {
                side,
                offset: px(0.),
            };
            let library = fit(dock.room(player.size, screen.size));
            let place = Bounds::new(dock.place(player, library), library);
            Opening {
                dock,
                library,
                player: into_view(player.union(&place), screen),
            }
        });
        let shown = |way: &Opening| {
            let player = player + way.player;
            let seen = way.dock.seen(player, way.library, &[screen]);
            seen * f32::from(way.library.width) * f32::from(way.library.height)
        };
        let both = |way: &Opening| {
            let place = Bounds::new(way.dock.place(player, way.library), way.library);
            let together = player.union(&place).size;
            together.width <= screen.size.width && together.height <= screen.size.height
        };
        let moved = |way: &Opening| f32::from(way.player.x.abs() + way.player.y.abs());
        let [first, others @ ..] = ways;
        others.into_iter().fold(first, |best, other| {
            if both(&other) != both(&best) {
                return if both(&other) { other } else { best };
            }
            let (more, less) = (shown(&other), shown(&best));
            // Less than one pixel is no difference.
            let same = (more - less).abs() < 1.;
            if (same && moved(&other) < moved(&best)) || (!same && more > less) {
                other
            } else {
                best
            }
        })
    }

    /// What a player leaves of a screen, on that side.
    pub fn room(self, player: Size<Pixels>, mut screen: Size<Pixels>) -> Size<Pixels> {
        match self.side {
            Side::Left | Side::Right => screen.width -= player.width,
            Side::Above | Side::Below => screen.height -= player.height,
        }
        screen
    }

    pub fn save(self) -> Value {
        let side = match self.side {
            Side::Left => "left",
            Side::Right => "right",
            Side::Above => "above",
            Side::Below => "below",
        };
        json!({ "attached": side, "offset": f32::from(self.offset) / SCALE })
    }

    pub fn read(saved: &Value) -> Option<Self> {
        let side = match saved["attached"].as_str()? {
            "left" => Side::Left,
            "right" => Side::Right,
            "above" => Side::Above,
            "below" => Side::Below,
            _ => return None,
        };
        let offset = px(saved["offset"].as_f64()? as f32 * SCALE);
        Some(Self { side, offset })
    }

    /// Never above: its title bar could end up under the menu bar.
    const SIDES: [Side; 3] = [Side::Right, Side::Left, Side::Below];

    /// The side of the player with the most room, the right one if several have it.
    pub fn beside(
        player: Bounds<Pixels>,
        library: Size<Pixels>,
        screen: Option<Bounds<Pixels>>,
    ) -> Self {
        let [first, others @ ..] = Self::SIDES.map(|side| Self {
            side,
            offset: px(0.),
        });
        let Some(screen) = screen else {
            return first;
        };
        let seen = |dock: Self| dock.seen(player, library, &[screen]);
        others.into_iter().fold(first, |best, other| {
            if seen(other) > seen(best) {
                other
            } else {
                best
            }
        })
    }

    /// How much of the library a screen shows, from 0 to 1. The best one counts:
    /// a Mac shows a window that is on two of them on one only.
    fn seen(
        self,
        player: Bounds<Pixels>,
        library: Size<Pixels>,
        screens: &[Bounds<Pixels>],
    ) -> f32 {
        let area = |of: Size<Pixels>| f32::from(of.width) * f32::from(of.height);
        let place = Bounds::new(self.place(player, library), library);
        let shown = screens.iter().map(|screen| {
            // It has a negative size if they do not touch.
            let part = place.intersect(screen).size;
            area(part.max(&Size::default()))
        });
        shown.fold(0., f32::max) / area(library)
    }

    /// Another side, when the player grew and pushed the library off the screen.
    fn or_where_seen(
        self,
        player: Bounds<Pixels>,
        library: Size<Pixels>,
        screen: Option<Bounds<Pixels>>,
        screens: &[Bounds<Pixels>],
    ) -> Self {
        let other = Self::beside(player, library, screen);
        let seen = self.seen(player, library, screens);
        if seen < 0.5 && other.seen(player, library, screens) > seen {
            other
        } else {
            self
        }
    }

    /// The edge that pulls a library held there, if any does. None pulls it over
    /// the top of the screen.
    fn near(library: Bounds<Pixels>, player: Bounds<Pixels>, top: Option<Pixels>) -> Option<Self> {
        let fits = |dock: &Self| top.is_none_or(|top| dock.place(player, library.size).y >= top);
        let down = (
            library.top() - player.top(),
            library.size.height,
            player.size.height,
        );
        let across = (
            library.left() - player.left(),
            library.size.width,
            player.size.width,
        );
        [
            (Side::Right, library.left() - player.right(), down),
            (Side::Left, library.right() - player.left(), down),
            (Side::Below, library.top() - player.bottom(), across),
            (Side::Above, library.bottom() - player.top(), across),
        ]
        .into_iter()
        .filter(|(_, gap, (offset, length, edge))| {
            gap.abs() <= PULL && *offset > -*length && offset < edge
        })
        .min_by_key(|(_, gap, _)| gap.abs())
        .and_then(|(side, _, (offset, length, edge))| {
            let corners = [px(0.), edge - length]
                .into_iter()
                .filter(|corner| (offset - *corner).abs() <= PULL);
            corners
                .chain([offset])
                .map(|offset| Self { side, offset })
                .find(fits)
        })
    }

    /// The edge of the library that touches the player.
    fn edge(self) -> Pull {
        let (x, y) = match self.side {
            Side::Left => (1., 0.),
            Side::Right => (-1., 0.),
            Side::Above => (0., 1.),
            Side::Below => (0., -1.),
        };
        Pull { x, y }
    }

    /// The same side, for a library that starts there.
    fn along(self, player: Bounds<Pixels>, library: Point<Pixels>) -> Self {
        let offset = match self.side {
            Side::Left | Side::Right => library.y - player.top(),
            Side::Above | Side::Below => library.x - player.left(),
        };
        Self { offset, ..self }
    }

    /// The top left of the library. It touches the player whatever size that has now.
    pub fn place(self, player: Bounds<Pixels>, library: Size<Pixels>) -> Point<Pixels> {
        let along = |length: Pixels, edge: Pixels| self.offset.clamp(PULL - length, edge - PULL);
        let x = player.left() + along(library.width, player.size.width);
        let y = player.top() + along(library.height, player.size.height);
        match self.side {
            Side::Left => point(player.left() - library.width, y),
            Side::Right => point(player.right(), y),
            Side::Above => point(x, player.top() - library.height),
            Side::Below => point(x, player.bottom()),
        }
    }
}

/// Both windows, where the platform can move them. Moving one calls GPUI back,
/// so call these from a task and not while GPUI updates something.
pub struct Pair {
    player: Native,
    library: Native,
    dock: Cell<Option<Dock>>,
    /// Where the user put it. It returns there when there is room again.
    chosen: Cell<Option<Dock>>,
    /// Where the mouse holds the library while it is dragged.
    grip: Cell<Option<Point<Pixels>>>,
}

impl Pair {
    pub fn new(player: Native, library: Native) -> Self {
        Self {
            player,
            library,
            dock: Cell::default(),
            chosen: Cell::default(),
            grip: Cell::default(),
        }
    }

    /// Puts both there, attached or apart.
    pub fn arrange(&self, player: Bounds<Pixels>, library: Bounds<Pixels>, dock: Option<Dock>) {
        // Or it would move along with the player.
        self.set(None);
        self.player.set_frame(player);
        self.library.set_frame(library);
        self.chosen.set(dock);
        self.set(dock);
        self.join();
    }

    /// The edge that the user attached it to.
    pub fn chosen(&self) -> Option<Dock> {
        self.chosen.get()
    }

    /// The system moves the library along with the player only while attached.
    fn set(&self, dock: Option<Dock>) {
        let before = self.dock.replace(dock);
        match (before, dock) {
            (None, Some(_)) => self.player.hold(&self.library),
            (Some(_), None) => self.player.let_go(&self.library),
            _ => {}
        }
    }

    /// Closes the gap, or the overlap, after the player changed its height.
    pub fn fit(&self) {
        if let Some(chosen) = self.chosen.get() {
            let screens = native::screens().into_iter().map(|screen| screen.free);
            let screens: Vec<_> = screens.collect();
            self.dock.set(Some(chosen.or_where_seen(
                self.player.frame(),
                self.library.frame().size,
                self.player.screen(),
                &screens,
            )));
            self.join();
        }
    }

    /// Puts the library back at its edge, unless the mouse is moving a window.
    pub fn settle(&self) {
        if native::mouse_is_down() {
            return;
        }
        self.join();
    }

    fn join(&self) {
        if let Some(dock) = self.dock.get() {
            let library = self.library.frame();
            let place = dock.place(self.player.frame(), library.size);
            if place != library.origin {
                self.library.move_to(place);
            }
        }
    }

    pub fn grab(&self) {
        let held = native::mouse() - self.library.frame().origin;
        self.grip.set(Some(held));
    }

    pub fn drag(&self) {
        let Some(grip) = self.grip.get() else {
            return;
        };
        let mouse = native::mouse();
        let mut library = self.library.frame();
        library.origin = mouse - grip;
        let top = native::top_of_screen(mouse);
        if let Some(top) = top {
            // Under the menu bar nobody could take hold of it again.
            library.origin.y = library.origin.y.max(top);
        }
        let dock = Dock::near(library, self.player.frame(), top);
        self.chosen.set(dock);
        self.set(dock);
        match dock {
            Some(_) => self.join(),
            None => self.library.move_to(library.origin),
        }
    }

    /// The edge that stays when the library is resized.
    pub fn touching(&self) -> Option<Pull> {
        self.dock.get().map(Dock::edge)
    }

    pub fn library(&self) -> Bounds<Pixels> {
        self.library.frame()
    }

    /// Resizes the library. While attached it still touches the player.
    pub fn stretch(&self, mut to: Bounds<Pixels>) {
        let top = native::top_of_screen(native::mouse());
        let now = self.library();
        if to.top() < now.top() && top.is_some_and(|top| to.top() < top) {
            // Under the menu bar. It can still get wider.
            to.origin.y = now.top();
            to.size.height = now.size.height;
        }
        if let Some(dock) = self.dock.get() {
            let player = self.player.frame();
            let dock = dock.along(player, to.origin);
            self.chosen.set(Some(dock));
            self.dock.set(Some(dock));
            to.origin = dock.place(player, to.size);
        }
        self.library.set_frame(to);
    }

    pub fn release(&self) {
        self.grip.set(None);
    }
}

/// A display as the platform knows it.
pub struct Screen {
    pub number: u64,
    pub frame: Bounds<Pixels>,
    /// What the menu bar and the Dock leave.
    pub free: Bounds<Pixels>,
}

/// GPUI cannot move a window, and tells its place only within one display.
/// Here all displays share one space, with y going down as in GPUI.
#[cfg(target_os = "macos")]
pub mod native {
    use super::Screen;
    use gpui::{point, px, size, Bounds, Pixels, Point, Window};
    use objc2::{msg_send, rc::Retained, MainThreadMarker};
    use objc2_app_kit::{NSEvent, NSScreen, NSView, NSWindow, NSWindowOrderingMode};
    use objc2_foundation::{ns_string, NSPoint, NSRect, NSSize};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    #[derive(Clone)]
    pub struct Native(Retained<NSWindow>);

    impl Native {
        /// Nothing for the unseen windows of the tests.
        pub fn of(window: &Window) -> Option<Self> {
            let handle = HasWindowHandle::window_handle(window).ok()?;
            let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
                return None;
            };
            // SAFETY: GPUI gives the view of a window that is open, on the main thread.
            let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
            view.window().map(Self)
        }

        pub fn frame(&self) -> Bounds<Pixels> {
            bounds(self.0.frame())
        }

        pub fn move_to(&self, to: Point<Pixels>) {
            let to = NSPoint::new(to.x.into(), -f64::from(to.y));
            self.0.setFrameTopLeftPoint(to);
        }

        pub fn set_frame(&self, to: Bounds<Pixels>) {
            let area = NSSize::new(to.size.width.into(), to.size.height.into());
            let at = NSPoint::new(to.left().into(), -f64::from(to.bottom()));
            self.0.setFrame_display(NSRect::new(at, area), true);
        }

        /// The part of its display that the menu bar and the Dock leave free.
        pub fn screen(&self) -> Option<Bounds<Pixels>> {
            self.0.screen().map(|screen| bounds(screen.visibleFrame()))
        }

        /// The window server moves both together, without lag.
        pub fn hold(&self, other: &Self) {
            // SAFETY: Both are open windows of this app, and neither holds the other yet.
            unsafe {
                self.0
                    .addChildWindow_ordered(&other.0, NSWindowOrderingMode::Above)
            };
        }

        pub fn let_go(&self, other: &Self) {
            self.0.removeChildWindow(&other.0);
        }
    }

    pub fn mouse() -> Point<Pixels> {
        let at = NSEvent::mouseLocation();
        point(px(at.x as f32), px(-at.y as f32))
    }

    pub fn mouse_is_down() -> bool {
        NSEvent::pressedMouseButtons() != 0
    }

    pub fn screens() -> Vec<Screen> {
        let screens = MainThreadMarker::new().map(NSScreen::screens);
        let screen = |screen: Retained<NSScreen>| {
            let about = screen.deviceDescription();
            let number = about.objectForKey(ns_string!("NSScreenNumber"))?;
            // SAFETY: AppKit documents it as a number with an unsigned integer.
            let number: u32 = unsafe { msg_send![&*number, unsignedIntValue] };
            Some(Screen {
                number: number.into(),
                frame: bounds(screen.frame()),
                free: bounds(screen.visibleFrame()),
            })
        };
        screens.into_iter().flatten().filter_map(screen).collect()
    }

    /// Below the menu bar of the display that has this point.
    pub fn top_of_screen(at: Point<Pixels>) -> Option<Pixels> {
        NSScreen::screens(MainThreadMarker::new()?)
            .into_iter()
            .find(|screen| bounds(screen.frame()).contains(&at))
            .map(|screen| bounds(screen.visibleFrame()).top())
    }

    fn bounds(rect: NSRect) -> Bounds<Pixels> {
        let (at, area) = (rect.origin, rect.size);
        Bounds::new(
            point(px(at.x as f32), px(-(at.y + area.height) as f32)),
            size(px(area.width as f32), px(area.height as f32)),
        )
    }
}

/// Elsewhere the windows stay separate.
#[cfg(not(target_os = "macos"))]
pub mod native {
    use gpui::{Bounds, Pixels, Point, Window};

    #[derive(Clone)]
    pub enum Native {}

    impl Native {
        pub fn of(_: &Window) -> Option<Self> {
            None
        }

        pub fn frame(&self) -> Bounds<Pixels> {
            match *self {}
        }

        pub fn move_to(&self, _: Point<Pixels>) {
            match *self {}
        }

        pub fn set_frame(&self, _: Bounds<Pixels>) {
            match *self {}
        }

        pub fn screen(&self) -> Option<Bounds<Pixels>> {
            match *self {}
        }

        pub fn hold(&self, _: &Self) {
            match *self {}
        }

        pub fn let_go(&self, _: &Self) {
            match *self {}
        }
    }

    pub fn mouse() -> Point<Pixels> {
        Point::default()
    }

    pub fn mouse_is_down() -> bool {
        false
    }

    pub fn screens() -> Vec<super::Screen> {
        Vec::new()
    }

    pub fn top_of_screen(_: Point<Pixels>) -> Option<Pixels> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    fn at(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    /// On a display to the left of the main one.
    fn player(height: f32) -> Bounds<Pixels> {
        at(-1000., 300., 550., height)
    }

    /// Where a library held there ends up.
    fn dropped(x: f32, y: f32) -> Option<(f32, f32)> {
        let library = at(x, y, 800., 524.);
        let to = Dock::near(library, player(232.), None)?.place(player(232.), library.size);
        Some((to.x.into(), to.y.into()))
    }

    #[test]
    fn edges_and_corners_pull_a_library_that_is_near() {
        // Right, left, below and above, with the corners in line.
        assert_eq!(dropped(-440., 309.), Some((-450., 300.)));
        assert_eq!(dropped(-1808., 295.), Some((-1800., 300.)));
        assert_eq!(dropped(-995., 525.), Some((-1000., 532.)));
        assert_eq!(dropped(-1009., -230.), Some((-1000., -224.)));
        // The far corners.
        assert_eq!(dropped(-455., 15.), Some((-450., 8.)));
        assert_eq!(dropped(-1245., 540.), Some((-1250., 532.)));
        // Anywhere else along the edge.
        assert_eq!(dropped(-455., 400.), Some((-450., 400.)));
    }

    #[test]
    fn a_library_further_away_is_left_alone() {
        assert_eq!(dropped(-437., 300.), None);
        assert_eq!(dropped(-463., 300.), None);
        // In line with an edge, but past its end.
        assert_eq!(dropped(-450., 540.), None);
        assert_eq!(dropped(-450., -230.), None);
    }

    #[test]
    fn nothing_pulls_it_under_the_menu_bar() {
        // The library is held against the menu bar.
        let near = |x, top| Dock::near(at(x, top, 800., 524.), player(232.), Some(px(top)));
        // Above the player it needs 6 more than there is.
        assert_eq!(near(-995., -218.), None);
        assert!(near(-995., -224.).is_some());
        // Beside it, the edge still pulls, but not the lower corner.
        let beside = near(-445., 14.).unwrap();
        let place = beside.place(player(232.), size(px(800.), px(524.)));
        assert_eq!(place, point(px(-450.), px(14.)));
    }

    #[test]
    fn it_still_touches_when_the_player_changes_height() {
        let library = size(px(800.), px(524.));
        let near = |x, y| {
            Dock::near(
                Bounds::new(point(px(x), px(y)), library),
                player(600.),
                None,
            )
        };
        // Below, it follows the bottom.
        let below = near(-1000., 900.).unwrap();
        assert_eq!(below.place(player(232.), library).y, px(532.));
        assert_eq!(below.place(player(600.), library).y, px(900.));
        // Beside the open playlist, it moves up only as far as it must, and back.
        let beside = near(-450., 700.).unwrap();
        assert_eq!(beside.place(player(232.), library).y, px(520.));
        assert_eq!(beside.place(player(600.), library).y, px(700.));
        // At the top, it stays.
        let top = near(-450., 300.).unwrap();
        assert_eq!(top.place(player(232.), library).y, px(300.));
    }

    #[test]
    fn it_opens_where_there_is_room() {
        let opened = |player: Bounds<Pixels>, screen| {
            let library = size(px(800.), px(524.));
            Dock::beside(player, library, screen).place(player, library)
        };
        let screen = Some(at(0., 0., 1700., 1000.));
        let (left, right) = (at(100., 50., 550., 232.), at(1000., 50., 550., 232.));
        assert_eq!(opened(left, screen), left.top_right());
        assert_eq!(opened(right, screen), point(px(200.), px(50.)));
        let middle = at(600., 50., 550., 232.);
        assert_eq!(opened(middle, screen), middle.bottom_left());
        assert_eq!(opened(middle, None), middle.top_right());
    }

    #[test]
    fn the_player_makes_room_for_a_library_that_opens() {
        let screen = at(0., 33., 1728., 1020.);
        let least = size(px(800.), px(524.));
        let opening_on = |screen, player: Bounds<Pixels>, width, height| {
            let wanted = size(px(width), px(height));
            let opening = Dock::opening(player, screen, |room| wanted.min(&room).max(&least));
            let place = opening.dock.place(player + opening.player, opening.library);
            let library = Bounds::new(place, opening.library);
            // All of both is there to be used, whatever the size.
            for window in [library, player + opening.player] {
                assert_eq!(into_view(window, screen), Point::default(), "{window:?}");
            }
            let moved = (opening.player.x.into(), opening.player.y.into());
            (opening.dock.side, moved, library.size)
        };
        let opening = |player, width, height| opening_on(screen, player, width, height);
        // In a corner nothing has to move.
        let corner = at(20., 50., 550., 232.);
        assert_eq!(opening(corner, 800., 524.), (Side::Right, (0., 0.), least));
        // In the middle it moves the least it can.
        let middle = at(589., 427., 550., 232.);
        assert_eq!(
            opening(middle, 800., 524.),
            (Side::Below, (0., -130.), least)
        );
        let large = size(px(1120.), px(812.));
        assert_eq!(
            opening(middle, 1120., 812.),
            (Side::Right, (-531., -186.), large)
        );
        // One as large as the screen leaves room for the player.
        let largest = size(px(1728.), px(788.));
        assert_eq!(
            opening(middle, 1728., 1020.),
            (Side::Below, (-589., -394.), largest)
        );
        // Beside the player a narrow screen would show all of the library, but
        // not all of the player. A lower library leaves room for both.
        let narrow = at(0., 0., 1280., 900.);
        let lower = size(px(800.), px(668.));
        assert_eq!(
            opening_on(narrow, at(365., 334., 550., 232.), 800., 884.),
            (Side::Below, (0., -334.), lower)
        );
    }

    #[test]
    fn it_changes_sides_when_the_player_pushes_it_off_the_screen() {
        let library = size(px(800.), px(524.));
        let screen = at(0., 33., 1728., 1020.);
        let below = Dock {
            side: Side::Below,
            offset: px(0.),
        };
        let fit = |dock: Dock, height, screens: &[Bounds<Pixels>]| {
            dock.or_where_seen(at(589., 427., 550., height), library, Some(screen), screens)
                .side
        };
        assert_eq!(fit(below, 232., &[screen]), Side::Below);
        assert_eq!(fit(below, 600., &[screen]), Side::Right);
        // Another display shows it there.
        let lower = at(0., 1117., 1728., 1117.);
        assert_eq!(fit(below, 600., &[screen, lower]), Side::Below);
        // Two displays that show less than half each do not add up.
        let low = at(0., 1300., 1728., 1117.);
        assert_eq!(fit(below, 600., &[screen, low]), Side::Right);
    }
}
