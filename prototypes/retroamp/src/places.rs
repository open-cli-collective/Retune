//! Where the user left the windows, for each set of monitors.
use crate::{
    dock::{into_view, native, Dock},
    player::SCALE,
};
use gpui::{point, px, size, App, Bounds, DisplayId, Pixels, Point, Size};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// One monitor. All of them share one space where the platform tells it.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub display: DisplayId,
    /// The same after a restart.
    pub id: String,
    pub frame: Bounds<Pixels>,
    /// What the menu bar and the Dock leave.
    pub free: Bounds<Pixels>,
}

/// Where both windows are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Windows {
    pub player: Bounds<Pixels>,
    /// Also the edge that the user attached it to.
    pub library: Option<(Bounds<Pixels>, Option<Dock>)>,
}

/// Counted from the nearest corner of a monitor, so that it stays in that corner
/// when the monitor changes its resolution.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    screen: String,
    right: bool,
    bottom: bool,
    away: Point<Pixels>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Library {
    size: Size<Pixels>,
    at: At,
}

#[derive(Clone, Debug, PartialEq)]
enum At {
    /// To the player.
    Edge(Dock),
    Apart(Spot),
}

/// How a window comes back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Back {
    /// As it was left, even if that was partly off the screen.
    Same,
    /// The monitors have other sizes now, so where all of it is seen.
    Seen,
    /// The user opens the library, which should not move the player far.
    New,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// `sizes` when it was left.
    sizes: String,
    pub player: Spot,
    /// Unknown until it was open once.
    pub library: Option<Library>,
}

/// By `setup`.
pub type Places = BTreeMap<String, Place>;

pub fn screens(cx: &App) -> Vec<Screen> {
    #[cfg(test)]
    if let Some(tests::MadeUp(screens)) = cx.try_global() {
        return screens.clone();
    }
    let native = native::screens();
    let screen = |display: std::rc::Rc<dyn gpui::PlatformDisplay>| {
        let number = u64::from(display.id());
        let (frame, free) = match native.is_empty() {
            true => (display.bounds(), display.visible_bounds()),
            false => {
                let same = native.iter().find(|screen| screen.number == number)?;
                (same.frame, same.free)
            }
        };
        Some(Screen {
            display: display.id(),
            id: display.uuid().ok()?.to_string(),
            frame,
            free,
        })
    };
    cx.displays().into_iter().filter_map(screen).collect()
}

/// Names a set of monitors, however they are arranged.
pub fn setup(screens: &[Screen]) -> String {
    let mut ids: Vec<_> = screens.iter().map(|screen| screen.id.as_str()).collect();
    ids.sort_unstable();
    ids.join("+")
}

fn sizes(screens: &[Screen]) -> String {
    let size = |screen: &Screen| {
        let size = screen.frame.size;
        let (width, height) = (f32::from(size.width), f32::from(size.height));
        format!("{} {width}x{height}", screen.id)
    };
    let mut sizes: Vec<_> = screens.iter().map(size).collect();
    sizes.sort_unstable();
    sizes.join("+")
}

/// The one that shows the most of a window.
pub fn screen_of(window: Bounds<Pixels>, screens: &[Screen]) -> Option<&Screen> {
    let shown = |screen: &Screen| {
        let part = window.intersect(&screen.frame).size.max(&Size::default());
        f32::from(part.width) * f32::from(part.height)
    };
    let (first, others) = screens.split_first()?;
    let better = |best, other| match shown(other) > shown(best) {
        true => other,
        false => best,
    };
    Some(others.iter().fold(first, better))
}

fn inside(window: Bounds<Pixels>, screen: Bounds<Pixels>) -> bool {
    into_view(window, screen) == Point::default()
}

impl Spot {
    fn of(window: Bounds<Pixels>, screens: &[Screen]) -> Option<Self> {
        let screen = screen_of(window, screens)?;
        let (at, middle) = (window.center(), screen.frame.center());
        let (right, bottom) = (at.x > middle.x, at.y > middle.y);
        let first = window.origin - screen.frame.origin;
        let last = screen.frame.bottom_right() - window.bottom_right();
        let away = point(
            if right { last.x } else { first.x },
            if bottom { last.y } else { first.y },
        );
        Some(Self {
            screen: screen.id.clone(),
            right,
            bottom,
            away,
        })
    }

    pub fn screen<'a>(&self, screens: &'a [Screen]) -> Option<&'a Screen> {
        screens.iter().find(|screen| screen.id == self.screen)
    }

    fn place(&self, size: Size<Pixels>, back: Back, screens: &[Screen]) -> Option<Bounds<Pixels>> {
        let screen = self.screen(screens)?;
        let first = screen.frame.origin + self.away;
        let last = screen.frame.bottom_right() - self.away - size.into();
        let at = point(
            if self.right { last.x } else { first.x },
            if self.bottom { last.y } else { first.y },
        );
        let place = Bounds::new(at, size);
        Some(match back {
            Back::Same => place,
            _ => place + into_view(place, screen.free),
        })
    }

    fn save(&self) -> Value {
        json!({
            "screen": self.screen,
            "right": self.right,
            "bottom": self.bottom,
            "x": f32::from(self.away.x) / SCALE,
            "y": f32::from(self.away.y) / SCALE,
        })
    }

    fn read(saved: &Value) -> Option<Self> {
        let length = |name: &str| Some(px(saved[name].as_f64()? as f32 * SCALE));
        Some(Self {
            screen: saved["screen"].as_str()?.into(),
            right: saved["right"].as_bool()?,
            bottom: saved["bottom"].as_bool()?,
            away: point(length("x")?, length("y")?),
        })
    }
}

impl Place {
    fn of(windows: &Windows, screens: &[Screen]) -> Option<Self> {
        let library = windows.library.and_then(|(place, dock)| {
            let at = match dock {
                Some(dock) => At::Edge(dock),
                None => At::Apart(Spot::of(place, screens)?),
            };
            let size = place.size;
            Some(Library { size, at })
        });
        Some(Self {
            sizes: sizes(screens),
            player: Spot::of(windows.player, screens)?,
            library,
        })
    }

    pub fn back(&self, screens: &[Screen]) -> Back {
        match self.sizes == sizes(screens) {
            true => Back::Same,
            false => Back::Seen,
        }
    }

    pub fn player(&self, size: Size<Pixels>, screens: &[Screen]) -> Option<Bounds<Pixels>> {
        self.player.place(size, self.back(screens), screens)
    }

    fn save(&self) -> Value {
        let library = self.library.as_ref().map(|library| {
            let mut saved = match &library.at {
                At::Edge(dock) => dock.save(),
                At::Apart(spot) => spot.save(),
            };
            saved["width"] = (f32::from(library.size.width) / SCALE).into();
            saved["height"] = (f32::from(library.size.height) / SCALE).into();
            saved
        });
        json!({ "monitors": self.sizes, "player": self.player.save(), "library": library })
    }

    fn read(saved: &Value) -> Option<Self> {
        let library = |saved: &Value| {
            let attached = Dock::read(saved).map(At::Edge);
            let length = |name: &str| Some(px(saved[name].as_f64()? as f32 * SCALE));
            Some(Library {
                size: size(length("width")?, length("height")?),
                at: attached.or_else(|| Spot::read(saved).map(At::Apart))?,
            })
        };
        Some(Self {
            sizes: saved["monitors"].as_str()?.into(),
            player: Spot::read(&saved["player"])?,
            library: library(&saved["library"]),
        })
    }
}

pub fn save(places: &Places) -> Value {
    let places = places.iter();
    places
        .map(|(setup, place)| (setup.clone(), place.save()))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

pub fn read(saved: &Value) -> Places {
    let places = saved.as_object().into_iter().flatten();
    places
        .filter_map(|(setup, place)| Some((setup.clone(), Place::read(place)?)))
        .collect()
}

/// Both windows, with the library where it was left. Where it would not be seen,
/// both move to keep it on that side of the player, or it opens like the first
/// time. `fit` makes a library for some room.
pub fn both(
    player: Bounds<Pixels>,
    library: Option<&Library>,
    back: Back,
    screens: &[Screen],
    fit: impl Fn(Size<Pixels>) -> Size<Pixels>,
) -> Option<Windows> {
    let screen = screen_of(player, screens)?.free;
    let left = library.map(|library| {
        // It can have been made smaller meanwhile, with other monitors.
        let same = back == Back::Same && fit(library.size) == library.size;
        (&library.at, same.then_some(library.size))
    });
    match left {
        Some((At::Apart(spot), size)) => {
            if let Some(other) = spot.screen(screens) {
                let back = size.map_or(Back::Seen, |_| Back::Same);
                let size = size.unwrap_or_else(|| fit(other.free.size));
                let library = spot.place(size, back, screens)?;
                return Some(Windows {
                    player,
                    library: Some((library, None)),
                });
            }
        }
        Some((&At::Edge(dock), size)) => {
            let place = |size| Bounds::new(dock.place(player, size), size);
            // It can be on the monitor next to the player's.
            let whole = screens.iter().filter_map(|other| {
                let library = place(fit(other.free.size));
                inside(library, other.free).then_some(library)
            });
            let area = |of: &Bounds<Pixels>| f32::from(of.size.width) * f32::from(of.size.height);
            let whole = whole.max_by(|one, other| area(one).total_cmp(&area(other)));
            if let Some(library) = size.map(place).or(whole) {
                return Some(Windows {
                    player,
                    library: Some((library, Some(dock))),
                });
            }
            let library = place(fit(dock.room(player.size, screen.size)));
            let together = player.union(&library);
            let by = into_view(together, screen);
            if back != Back::New && inside(together + by, screen) {
                return Some(Windows {
                    player: player + by,
                    library: Some((library + by, Some(dock))),
                });
            }
        }
        None => {}
    }
    let opening = Dock::opening(player, screen, fit);
    let player = player + opening.player;
    let library = Bounds::new(opening.dock.place(player, opening.library), opening.library);
    Some(Windows {
        player,
        library: Some((library, Some(opening.dock))),
    })
}

/// What to do once the windows and the monitors are at rest.
#[derive(Debug, PartialEq)]
pub enum Next {
    Stay,
    /// The user moved something.
    Save,
    /// Other monitors are connected.
    Arrange(Place),
}

/// Tells what the user moved from what the system moved: that comes with other
/// monitors.
pub struct Keeper {
    pub places: Places,
    screens: Vec<Screen>,
    last: Option<Place>,
    /// How the windows open.
    pub back: Back,
}

impl Keeper {
    pub fn new(places: Places, windows: &Windows, screens: Vec<Screen>) -> Self {
        let mut this = Self {
            places,
            screens,
            last: None,
            back: Back::Seen,
        };
        this.last = this.places.get(&setup(&this.screens)).cloned();
        if let Some(left) = &this.last {
            this.back = left.back(&this.screens);
        }
        this.last = this.look(windows);
        this
    }

    /// Where the library was left with these monitors.
    pub fn library(&self) -> Option<&Library> {
        self.last.as_ref()?.library.as_ref()
    }

    /// While it is closed, the library stays where it was.
    fn look(&self, windows: &Windows) -> Option<Place> {
        let mut place = Place::of(windows, &self.screens)?;
        if windows.library.is_none() {
            place.library = self.library().cloned();
        }
        Some(place)
    }

    pub fn rest(&mut self, windows: &Windows, screens: Vec<Screen>) -> Next {
        let known = |screen: &Screen| {
            let mut known = self.screens.iter();
            // The Dock comes and goes, which moves nothing.
            known.any(|old| old.id == screen.id && old.frame == screen.frame)
        };
        if screens.len() == self.screens.len() && screens.iter().all(known) {
            self.screens = screens;
            let place = self.look(windows);
            if place == self.last {
                return Next::Stay;
            }
            self.last = place.clone();
            let Some(place) = place else {
                return Next::Stay;
            };
            self.places.insert(setup(&self.screens), place);
            return Next::Save;
        }
        let there = |old: &Screen| {
            let mut now = screens.iter();
            now.any(|now| now.id == old.id && now.frame.size == old.frame.size)
        };
        // While the display sleeps there is none, so nothing was opened to be seen.
        let all_there = !self.screens.is_empty() && self.screens.iter().all(there);
        self.screens = screens;
        self.last = self.look(windows);
        let saved = self.places.get(&setup(&self.screens)).cloned();
        let place = match (saved, self.last.clone()) {
            (Some(saved), now) => Place {
                sizes: saved.sizes,
                library: saved.library.or(now.and_then(|now| now.library)),
                player: saved.player,
            },
            // Nobody chose a place with these monitors yet. A new one moves
            // nothing, but one that is gone can leave a window out of sight.
            (None, Some(now)) if !all_there => Place {
                // The system left them there, so it has to be seen.
                sizes: String::new(),
                ..now
            },
            _ => return Next::Stay,
        };
        self.last = Some(place.clone());
        Next::Arrange(place)
    }

    /// After the windows were moved, but not by the user.
    pub fn arranged(&mut self, windows: &Windows) {
        self.last = self.look(windows);
    }
}

#[cfg(test)]
pub mod tests;
