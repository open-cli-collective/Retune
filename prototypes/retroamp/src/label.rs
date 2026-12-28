//! Buttons with a name, and how much room names need. Another language can say
//! the same with more letters, so nothing here counts them.
use crate::{
    art,
    player::{button, place, text, Area, FONT, SCALE},
};
use gpui::{
    div, font, prelude::*, px, rgb, App, Div, ElementId, MouseButton, MouseDownEvent, SharedString,
    Stateful, TextRun, Window,
};

/// The letters on buttons.
const LETTERS: f32 = 6.;
/// Between two buttons.
pub const GAP: f32 = 3.;
/// Left and right of the name on a button.
const EDGE: f32 = 6.;
/// Where the name starts after the arrow of a menu.
const AFTER_ARROW: f32 = 16.;
/// Where the name starts after a light.
const AFTER_LIGHT: f32 = 11.;
const AFTER_NAME: f32 = 4.;

/// How wide a text is, in skin pixels. GPUI remembers it for as long as the text
/// is on the screen, so this only looks it up.
pub fn width(name: &str, letters: f32, window: &Window) -> f32 {
    let run = TextRun {
        len: name.len(),
        font: font(FONT),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let letters = px(letters * SCALE);
    let line = window
        .text_system()
        .layout_line(name, letters, &[run], None);
    // GPUI gives a text whole pixels of the screen.
    f32::from(line.width.ceil()) / SCALE
}

/// What a button with this name needs.
pub fn width_of(name: &str, window: &Window) -> f32 {
    width(name, LETTERS, window) + 2. * EDGE
}

/// The same, with a light in front of the name.
pub fn width_of_lit(name: &str, window: &Window) -> f32 {
    width(name, LETTERS, window) + AFTER_LIGHT + AFTER_NAME
}

/// Makes them fit next to each other. Only the widest get narrower, because a
/// short name says little without its end.
pub fn fit(mut widths: Vec<f32>, room: f32) -> Vec<f32> {
    let mut room = room - GAP * widths.len().saturating_sub(1) as f32;
    let mut sorted = widths.clone();
    sorted.sort_by(f32::total_cmp);
    for (at, width) in sorted.iter().enumerate() {
        let share = (room / (widths.len() - at) as f32).max(0.);
        if *width > share {
            widths
                .iter_mut()
                .for_each(|width| *width = width.min(share));
            break;
        }
        room -= width;
    }
    widths
}

/// Next to each other, from that place on.
pub fn in_a_row((mut left, top, height): (f32, f32, f32), widths: Vec<f32>) -> Vec<Area> {
    let place = |width| {
        let area = (left, top, width, height);
        left += width + GAP;
        area
    };
    widths.into_iter().map(place).collect()
}

/// A button with its name in the middle.
pub fn labelled(
    id: impl Into<ElementId>,
    area: Area,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let (_, _, width, height) = area;
    button(id, area)
        .child(text((1., 0., width - 2., height), LETTERS, art::BRIGHT, label).text_center())
}

/// A button with a light, for something that is on or off.
pub fn switch(
    id: impl Into<ElementId>,
    area: Area,
    label: impl Into<SharedString>,
    on: bool,
) -> Stateful<Div> {
    lit(id, area, label, if on { art::GREEN } else { art::DIM })
}

pub fn lit(
    id: impl Into<ElementId>,
    area: Area,
    label: impl Into<SharedString>,
    light: u32,
) -> Stateful<Div> {
    let (_, _, width, height) = area;
    let name = (AFTER_LIGHT, 0., width - AFTER_LIGHT - 1., height);
    button(id, area)
        .child(place((4., height / 2. - 2., 4., 4.)).bg(rgb(light)))
        .child(text(name, LETTERS, art::BRIGHT, label))
}

/// A button that says what is chosen, and opens what there is to choose from.
pub fn chooser(
    id: impl Into<ElementId>,
    area: Area,
    chosen: impl Into<SharedString>,
) -> Stateful<Div> {
    let (_, _, width, height) = area;
    let arrow = (5., ((height - 5.) / 2.).floor(), 7., 5.);
    let name = (AFTER_ARROW, 0., width - AFTER_ARROW - 3., height);
    button(id, area)
        .child(place(arrow).child(art::icon(art::DOWN, art::BRIGHT)))
        .child(text(name, LETTERS, art::BRIGHT, chosen))
}

/// What such a button needs, or a line with a light, for the longest of the names.
pub fn width_of_menu<'a>(names: impl Iterator<Item = &'a str>, window: &Window) -> f32 {
    let widths = names.map(|name| width(name, LETTERS, window));
    widths.fold(0., f32::max) + AFTER_ARROW + 2. * AFTER_NAME
}

/// How high a line of a menu is.
pub const LINE: f32 = 10.;

/// A line of a menu, with a light for what is on.
pub fn line(
    id: impl Into<ElementId>,
    area: Area,
    name: impl Into<SharedString>,
    light: u32,
) -> Stateful<Div> {
    let room = area.2 - AFTER_LIGHT - 1.;
    place(area)
        .id(id)
        .hover(|line| line.bg(rgb(art::SELECTED)))
        .child(place((3., LINE / 2. - 2., 4., 4.)).bg(rgb(light)))
        .child(text(
            (AFTER_LIGHT, 0., room, LINE),
            LETTERS,
            art::BRIGHT,
            name,
        ))
}

/// A menu over everything else, so a click anywhere but on it closes it.
pub fn menu(
    area: Area,
    lines: impl IntoIterator<Item = impl IntoElement>,
    close: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let menu = place(area)
        .id("menu")
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(art::bevel(true, art::PANEL))
        .children(lines);
    let around = div()
        .id("around the menu")
        .size_full()
        .occlude()
        .on_mouse_down(MouseButton::Left, close)
        .child(menu);
    div().absolute().inset_0().child(around)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_widest_give_way() {
        let widths = vec![20., 90., 30., 70.];
        assert_eq!(fit(widths.clone(), 300.), widths);
        assert_eq!(fit(widths, 159.), [20., 50., 30., 50.]);
        assert_eq!(fit(vec![20., 20.], 0.), [0., 0.]);
        assert!(fit(vec![], 10.).is_empty());
    }

    #[test]
    fn what_fits_stays_within_its_room() {
        let areas = in_a_row((10., 5., 14.), fit(vec![80., 20., 80.], 126.));
        let wanted = [(10., 50.), (63., 20.), (86., 50.)];
        let wanted = wanted.map(|(left, width)| (left, 5., width, 14.));
        assert_eq!(areas, wanted);
    }
}
