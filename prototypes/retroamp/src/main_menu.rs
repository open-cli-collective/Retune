//! The menus, where the system shows none. A button in the title bar opens them over
//! the player. They are the same as in the menu bar of a Mac.
use crate::{
    art,
    label::{self, width, LINE},
    menus::{self, Status},
    player::{button, place, text, Area, Player},
};
use gpui::{prelude::*, rgb, Action, Context, Div, MenuItem, SharedString, Stateful, Window};

/// Only macOS has a place for them.
pub const DRAWN: bool = !cfg!(target_os = "macos");
/// How much of the title bar the button takes.
pub const BUTTON: f32 = if DRAWN { 20. } else { 0. };

const LETTERS: f32 = 6.;
const LEFT: f32 = 5.;
const TOP: f32 = 15.;
/// Between the frame of the menu and its lines.
const EDGE: f32 = 2.;
/// Either side of a name. What is on has its light in the left one.
const SPACE: f32 = 9.;
const SEPARATOR: f32 = 4.;

/// A line, or none between two groups.
type Line = Option<(SharedString, Box<dyn Action>, bool)>;

/// What is in another menu is shown in place of its name.
fn lines(items: Vec<MenuItem>) -> Vec<Line> {
    let lines = items.into_iter().flat_map(|item| match item {
        MenuItem::Separator => vec![None],
        MenuItem::Submenu(menu) => lines(menu.items),
        MenuItem::Action {
            name,
            action,
            checked,
            ..
        } => vec![Some((name, action, checked))],
        _ => Vec::new(),
    });
    lines.collect()
}

fn height(lines: &[Line]) -> f32 {
    let height = |line: &Line| if line.is_some() { LINE } else { SEPARATOR };
    lines.iter().map(height).sum()
}

impl Player {
    pub fn menu_button(&self, cx: &Context<Self>) -> Stateful<Div> {
        button("menu button", (7., 3., 11., 10.))
            .child(art::icon(art::MENU, art::BRIGHT))
            .on_click(cx.listener(|this, _, _, cx| this.open_menu(Some(0), cx)))
    }

    pub fn open_menu(&mut self, menu: Option<usize>, cx: &mut Context<Self>) {
        if self.menu != menu {
            self.menu = menu;
            cx.notify();
        }
    }

    pub fn menu_panel(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let open = self.menu?;
        let menus: Vec<_> = menus::drawn(self.connection.as_ref())
            .into_iter()
            .map(|menu| (menu.name, lines(menu.items)))
            .collect();
        let widest = |names: &mut dyn Iterator<Item = &SharedString>| {
            let widths = names.map(|name| width(name, LETTERS, window).ceil());
            widths.fold(0., f32::max) + 2. * SPACE
        };
        let names = widest(&mut menus.iter().map(|(name, _)| name));
        // It keeps its size while the mouse goes over the names.
        let all = menus.iter().flat_map(|(_, lines)| lines.iter().flatten());
        let items = widest(&mut all.map(|(name, ..)| name));
        let tallest = menus.iter().map(|(_, lines)| height(lines));
        let tallest = tallest.fold(menus.len() as f32 * LINE, f32::max);
        let area = (LEFT, TOP, names + items + 3. * EDGE, tallest + 2. * EDGE);

        let line = |area: Area, name: SharedString, color| {
            let room = (SPACE, 0., area.2 - SPACE, LINE);
            place(area).child(text(room, LETTERS, color, name))
        };
        let mut drawn = Vec::new();
        for (at, (name, _)) in menus.iter().enumerate() {
            let area = (EDGE, EDGE + at as f32 * LINE, names, LINE);
            drawn.push(
                line(area, name.clone(), art::BRIGHT)
                    .id(("menu", at))
                    .when(at == open, |line| line.bg(rgb(art::SELECTED)))
                    .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                        if *over && this.menu.is_some() {
                            this.open_menu(Some(at), cx);
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_menu(Some(at), cx)))
                    .into_any_element(),
            );
        }
        let left = names + 2. * EDGE;
        drawn.push(
            place((names + EDGE, EDGE, 1., tallest))
                .bg(rgb(art::DARK))
                .into_any_element(),
        );
        let mut top = EDGE;
        let chosen = menus.into_iter().nth(open).map(|(_, lines)| lines);
        for (at, item) in chosen.into_iter().flatten().enumerate() {
            let Some((name, action, on)) = item else {
                let across = (left + 3., top + 1., items - 6., 1.);
                drawn.push(place(across).bg(rgb(art::LIGHT)).into_any_element());
                top += SEPARATOR;
                continue;
            };
            let area = (left, top, items, LINE);
            top += LINE;
            // Nothing handles this one.
            if action.partial_eq(&Status) {
                drawn.push(line(area, name, art::LIGHT).into_any_element());
                continue;
            }
            drawn.push(
                line(area, name, art::BRIGHT)
                    .id(("item", at))
                    .when(on, |line| {
                        line.child(place((3., LINE / 2. - 2., 4., 4.)).bg(rgb(art::GREEN)))
                    })
                    .hover(|line| line.bg(rgb(art::SELECTED)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_menu(None, cx);
                        window.dispatch_action(action.boxed_clone(), cx);
                    }))
                    .into_any_element(),
            );
        }
        let close = cx.listener(|this, _, _, cx| this.open_menu(None, cx));
        Some(label::menu(area, drawn, close))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{language::Language, player::tests::Rig};

    /// Where that item is, in skin pixels, once its menu is open.
    fn item(rig: &mut Rig, menu: usize, wanted: &str) -> (f32, f32) {
        let mut place = None;
        rig.with(|player, window, _| {
            let menus = menus::drawn(player.connection.as_ref());
            let names = menus.iter().map(|menu| width(&menu.name, LETTERS, window));
            let names = names.fold(0., |most, name: f32| name.ceil().max(most)) + 2. * SPACE;
            let mut top = TOP + EDGE;
            for line in lines(menus.into_iter().nth(menu).unwrap().items) {
                match &line {
                    Some((name, ..)) if name == wanted => {
                        place = Some((LEFT + names + 2. * EDGE + 20., top + LINE / 2.))
                    }
                    _ => top += height(&[line]),
                }
                if place.is_some() {
                    break;
                }
            }
        });
        place.expect(wanted)
    }

    #[test]
    fn an_item_does_what_it_says_and_closes_the_menu() {
        let mut rig = Rig::open();
        rig.speak(Language::English);
        rig.with(|player, _, cx| player.open_menu(Some(0), cx));
        let (x, y) = item(&mut rig, 0, "Preferences…");
        rig.click(x, y);
        rig.wait("preferences", |player| player.preferences.window.is_some());
        assert_eq!(rig.read(|player| player.menu), None);
    }

    #[test]
    fn a_click_elsewhere_and_escape_close_it() {
        let mut rig = Rig::open();
        rig.with(|player, _, cx| player.open_menu(Some(1), cx));
        rig.click(270., 112.);
        assert_eq!(rig.read(|player| player.menu), None);
        rig.with(|player, _, cx| player.open_menu(Some(1), cx));
        // Keys of the player wait until it is closed.
        rig.key("p");
        assert!(!rig.read(|player| player.playlist.open));
        rig.key("escape");
        assert_eq!(rig.read(|player| player.menu), None);
    }

    #[test]
    fn every_menu_fits_in_every_language() {
        let mut rig = Rig::open();
        for &language in Language::all() {
            rig.speak(language);
            let mut count = 0;
            rig.with(|_, window, _| {
                // As when Retune is installed as well, which has the most.
                let menus = menus::menus(None, true);
                count = menus.len();
                let widths = |names: Vec<SharedString>| {
                    let widths = names.iter().map(|name| width(name, LETTERS, window).ceil());
                    widths.fold(0., f32::max) + 2. * SPACE
                };
                let names = widths(menus.iter().map(|menu| menu.name.clone()).collect());
                for menu in menus {
                    let lines = lines(menu.items);
                    let bottom = TOP + 2. * EDGE + height(&lines);
                    assert!(bottom <= crate::player::HEIGHT, "{}: {bottom}", menu.name);
                    let items = widths(lines.into_iter().flatten().map(|line| line.0).collect());
                    let right = LEFT + names + items + 3. * EDGE;
                    assert!(right <= crate::player::WIDTH, "{}: {right}", menu.name);
                }
            });
            for menu in 0..menus::drawn(None).len() {
                rig.with(|player, _, cx| player.open_menu(Some(menu), cx));
                rig.picture(&format!("menu-{}-{menu}.png", language.tag()));
            }
            assert!(count > 0);
        }
    }
}
