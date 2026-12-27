//! Which lists and columns the library shows, and the panel that chooses them.
use super::{Browser, Column, Pane, Tab, HEIGHT};
use crate::{
    art,
    player::{place, text, Area},
};
use gpui::{div, prelude::*, px, rgb, Context, Div, MouseButton, Stateful};
use serde_json::{json, Value};

/// The lists that narrow the tracks. Each does so for the ones after it.
const LISTS: [(Pane, &str); 3] = [
    (Pane::Genres, "GENRE"),
    (Pane::Artists, "ARTIST"),
    (Pane::Albums, "ALBUM"),
];

/// Always there, or a line could be empty.
const TITLE: Column = ("TITLE", 112., false, 2.);
/// The other columns of the tracks, from left to right. The title is second.
const COLUMNS: [Column; 14] = [
    ("#", 20., true, 0.),
    ("ARTIST", 70., false, 1.),
    ("ALBUM", 70., false, 1.),
    ("GENRE", 60., false, 1.),
    ("YEAR", 28., true, 0.),
    ("TRACK", 32., true, 0.),
    ("DISC", 28., true, 0.),
    ("TIME", 28., true, 0.),
    ("PLAYS", 32., true, 0.),
    ("RATING", 44., false, 0.),
    ("LAST PLAYED", 54., false, 0.),
    ("ADDED", 54., false, 0.),
    ("KIND", 54., false, 0.),
    ("KBPS", 32., true, 0.),
];

/// What the user turned on.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    lists: Vec<Pane>,
    /// Where there is no room for all of them, the first ones are there.
    columns: Vec<&'static str>,
}

impl Default for Shown {
    fn default() -> Self {
        Self {
            lists: vec![Pane::Artists, Pane::Albums],
            columns: vec![
                "#",
                "TIME",
                "PLAYS",
                "RATING",
                "LAST PLAYED",
                "ARTIST",
                "ALBUM",
            ],
        }
    }
}

impl Shown {
    pub fn lists(&self) -> &[Pane] {
        &self.lists
    }

    /// Whether anything shows the genre of a track.
    pub fn genres(&self) -> bool {
        self.lists.contains(&Pane::Genres) || self.columns.contains(&"GENRE")
    }

    /// Those that a list of that width has room for.
    pub fn columns(&self, width: f32) -> Vec<Column> {
        let mut room = width - TITLE.1;
        let mut fit = self.columns.clone();
        fit.retain(|name| {
            let column = COLUMNS.iter().find(|column| column.0 == *name);
            let there = column.is_some_and(|column| column.1 <= room);
            if let Some(column) = column.filter(|_| there) {
                room -= column.1;
            }
            there
        });
        let mut columns: Vec<_> = COLUMNS.into_iter().collect();
        columns.retain(|column| fit.contains(&column.0));
        let first = columns.first().is_some_and(|column| column.0 == "#");
        columns.insert(first as usize, TITLE);
        columns
    }

    pub fn switch_list(&mut self, pane: Pane) {
        let on = |other: Pane| (other == pane) != self.lists.contains(&other);
        let lists = LISTS.iter().map(|(pane, _)| *pane);
        self.lists = lists.filter(|&pane| on(pane)).collect();
    }

    /// Hides one that is seen, and shows any other, even if some have to go for it.
    pub fn switch_column(&mut self, name: &'static str, width: f32) {
        let seen = self.columns(width).iter().any(|column| column.0 == name);
        self.columns.retain(|other| *other != name);
        if !seen {
            self.columns.insert(0, name);
        }
    }

    pub fn save(&self) -> (Value, Value) {
        let lists = LISTS.iter().filter(|(pane, _)| self.lists.contains(pane));
        let lists: Vec<_> = lists.map(|(_, name)| name).collect();
        (json!(lists), json!(self.columns))
    }

    pub fn read(lists: &Value, columns: &Value) -> Self {
        let names = |saved: &Value| {
            let saved = saved.as_array()?.iter();
            Some(saved.filter_map(Value::as_str).map(str::to_owned).collect())
        };
        let mut shown = Self::default();
        if let Some(names) = names(lists) {
            let names: Vec<String> = names;
            let lists = LISTS
                .iter()
                .filter(|(_, name)| names.iter().any(|n| n == name));
            shown.lists = lists.map(|(pane, _)| *pane).collect();
        }
        if let Some(names) = names(columns) {
            shown.columns.clear();
            for name in names {
                let column = COLUMNS.iter().find(|column| column.0 == name);
                let Some(&(name, ..)) = column else { continue };
                if !shown.columns.contains(&name) {
                    shown.columns.push(name);
                }
            }
        }
        shown
    }
}

const LINE: f32 = 10.;
/// The columns are in two halves next to the lists.
const HALF: usize = COLUMNS.len() / 2;
const PANEL: (f32, f32) = (206., 34. + LINE * HALF as f32);

/// Where a line of the panel is, seen from its corner.
fn line(half: usize, row: usize) -> Area {
    let left = [6., 66., 134.][half];
    (left, 17. + LINE * row as f32, 66., LINE)
}

impl Browser {
    pub fn panel(&self) -> Area {
        let left = 103. + self.extra.side();
        // Below the names of the columns, to see what changes.
        let bottom = HEIGHT - 21. + self.extra.height;
        (left, bottom - PANEL.1, PANEL.0, PANEL.1)
    }

    fn switch_list(&mut self, pane: Pane, cx: &mut Context<Self>) {
        self.mine.shown.switch_list(pane);
        self.mine.lists_changed();
        self.filter(cx);
    }

    fn switch_column(&mut self, name: &'static str, cx: &mut Context<Self>) {
        let width = self.area(Pane::Tracks).2;
        self.mine.shown.switch_column(name, width);
        self.filter(cx);
    }

    /// Over everything else, so a click anywhere but on it closes it.
    pub fn columns_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.choosing || self.tab != Tab::Library {
            return None;
        }
        let shown = &self.mine.shown;
        let there = shown.columns(self.area(Pane::Tracks).2);
        let there = |name| there.iter().any(|column| column.0 == name);
        let row = |id: (&'static str, usize), area: Area, name, light| -> Stateful<Div> {
            place(area)
                .id(id)
                .hover(|line| line.bg(rgb(art::SELECTED)))
                .child(place((3., LINE / 2. - 2., 4., 4.)).bg(rgb(light)))
                .child(text((11., 0., 54., LINE), 6., art::BRIGHT, name))
        };
        let lists = LISTS.into_iter().enumerate().map(|(at, (pane, name))| {
            let light = match shown.lists.contains(&pane) {
                true => art::GREEN,
                false => art::DIM,
            };
            let mut area = line(0, at);
            area.2 = 56.;
            row((name, 0), area, name, light)
                .on_click(cx.listener(move |this, _, _, cx| this.switch_list(pane, cx)))
        });
        let mut narrow = false;
        let columns = COLUMNS.into_iter().enumerate().map(|(at, (name, ..))| {
            let light = match shown.columns.contains(&name) {
                true if there(name) => art::GREEN,
                true => {
                    narrow = true;
                    art::GOLD
                }
                false => art::DIM,
            };
            row((name, 1), line(1 + at / HALF, at % HALF), name, light)
                .on_click(cx.listener(move |this, _, _, cx| this.switch_column(name, cx)))
        });
        let (lists, columns): (Vec<_>, Vec<_>) = (lists.collect(), columns.collect());
        let note = (6., PANEL.1 - 14., PANEL.0 - 12., 11.);
        let panel = place(self.panel())
            .id("columns")
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(art::bevel(true, art::PANEL))
            .child(text((9., 4., 50., 12.), 6., art::GOLD, "LISTS"))
            .child(text((69., 4., 90., 12.), 6., art::GOLD, "COLUMNS"))
            .children(lists)
            .children(columns)
            .when(narrow, |panel| {
                let why = "No room for the gold ones. Click one to see it.";
                panel.child(text((9., note.1, note.2, note.3), 6., art::GOLD, why))
            });
        Some(
            div().absolute().top(px(0.)).left(px(0.)).size_full().child(
                div()
                    .id("around the columns")
                    .size_full()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.choosing = false;
                            cx.notify();
                        }),
                    )
                    .child(panel),
            ),
        )
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// The middle of a line, in the window.
    pub fn at(browser: &Browser, list: bool, name: &str) -> (f32, f32) {
        let (left, top, ..) = browser.panel();
        let area = match list {
            true => line(0, LISTS.iter().position(|list| list.1 == name).unwrap()),
            false => {
                let at = COLUMNS.iter().position(|column| column.0 == name);
                line(1 + at.unwrap() / HALF, at.unwrap() % HALF)
            }
        };
        (left + area.0 + 20., top + area.1 + LINE / 2.)
    }

    fn names(shown: &Shown, width: f32) -> Vec<&'static str> {
        let columns = shown.columns(width);
        assert!(columns.iter().map(|column| column.1).sum::<f32>() <= width);
        columns.iter().map(|column| column.0).collect()
    }

    #[test]
    fn a_column_that_is_turned_on_is_seen_at_any_width() {
        let mut shown = Shown::default();
        let first = ["#", "TITLE", "TIME", "PLAYS", "RATING", "LAST PLAYED"];
        assert_eq!(names(&shown, 290.), first);
        let wide = [
            "#",
            "TITLE",
            "ARTIST",
            "ALBUM",
            "TIME",
            "PLAYS",
            "RATING",
            "LAST PLAYED",
        ];
        assert_eq!(names(&shown, 430.), wide);
        for (name, ..) in COLUMNS {
            // Also one that is on, but had no room.
            let seen = names(&shown, 290.).contains(&name);
            shown.switch_column(name, 290.);
            assert_eq!(names(&shown, 290.).contains(&name), !seen, "{name}");
            assert_eq!(names(&shown, 2000.).contains(&name), !seen, "{name}");
            if seen {
                shown.switch_column(name, 290.);
            }
        }
        assert_eq!(names(&shown, 2000.).len(), COLUMNS.len() + 1);
        for (name, ..) in COLUMNS {
            shown.switch_column(name, 2000.);
        }
        assert_eq!(names(&shown, 290.), ["TITLE"]);
    }

    #[test]
    fn what_is_shown_comes_back_from_the_file() {
        let mut shown = Shown::default();
        let back = |shown: &Shown| {
            let (lists, columns) = shown.save();
            Shown::read(&lists, &columns)
        };
        assert_eq!(back(&shown), shown);
        shown.switch_list(Pane::Genres);
        shown.switch_column("GENRE", 290.);
        shown.switch_column("#", 290.);
        assert_eq!(shown.lists, [Pane::Genres, Pane::Artists, Pane::Albums]);
        assert_eq!(back(&shown), shown);
        // Nothing at all is a choice as well.
        let nothing = Shown {
            lists: vec![],
            columns: vec![],
        };
        assert_eq!(back(&nothing), nothing);
        assert_eq!(Shown::read(&Value::Null, &json!(7)), Shown::default());
        let odd = Shown::read(&json!(["FOLDER", 3]), &json!(["TIME", "TITLE", "TIME"]));
        assert_eq!((odd.lists, odd.columns), (vec![], vec!["TIME"]));
    }
}
