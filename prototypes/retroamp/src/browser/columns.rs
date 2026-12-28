//! Which lists and columns the library shows, and the panel that chooses them.
use super::{Browser, Column, Pane, Tab, HEIGHT};
use crate::{
    art,
    player::{place, text, Area},
};
use gpui::{div, prelude::*, px, rgb, Context, Div, MouseButton, Stateful};
use serde_json::{json, Value};

/// What a column shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Heading {
    Nothing,
    Number,
    Title,
    Artist,
    Album,
    Genre,
    Year,
    Track,
    Disc,
    Time,
    Plays,
    Rating,
    LastPlayed,
    Added,
    Kind,
    Kbps,
    Artists,
    Albums,
    Tracks,
    Release,
    Type,
}

impl Heading {
    /// What the user reads, and how many letters it can have at most. The columns
    /// that can be chosen never have more than 14.
    pub fn label(self) -> &'static str {
        match self {
            Self::Nothing => "",
            Self::Number => "#",
            Self::Title => "TITLE",            // 14
            Self::Artist => "ARTIST",          // 14
            Self::Album => "ALBUM",            // 14
            Self::Genre => "GENRE",            // 14
            Self::Year => "YEAR",              // 6
            Self::Track => "TRACK",            // 7
            Self::Disc => "DISC",              // 6
            Self::Time => "TIME",              // 6
            Self::Plays => "PLAYS",            // 7
            Self::Rating => "RATING",          // 11
            Self::LastPlayed => "LAST PLAYED", // 14
            Self::Added => "ADDED",            // 14
            Self::Kind => "KIND",              // 14
            Self::Kbps => "KBPS",              // 7
            Self::Artists => "ARTISTS",        // 20
            Self::Albums => "ALBUMS",          // 20
            Self::Tracks => "TRACKS",          // 10
            Self::Release => "RELEASE",        // 20
            Self::Type => "TYPE",              // 13
        }
    }
}

/// The lists that narrow the tracks. Each does so for the ones after it.
/// The text is its name in the file, like that of the columns.
const LISTS: [(Pane, &str, Heading); 3] = [
    (Pane::Genres, "GENRE", Heading::Genre),
    (Pane::Artists, "ARTIST", Heading::Artist),
    (Pane::Albums, "ALBUM", Heading::Album),
];

/// Always there, or a line could be empty.
const TITLE: Column = (Heading::Title, 112., false, 2.);
/// The other columns of the tracks and their names in the file, from left to
/// right. The title is second.
const COLUMNS: [(&str, Column); 14] = [
    ("#", (Heading::Number, 20., true, 0.)),
    ("ARTIST", (Heading::Artist, 70., false, 1.)),
    ("ALBUM", (Heading::Album, 70., false, 1.)),
    ("GENRE", (Heading::Genre, 60., false, 1.)),
    ("YEAR", (Heading::Year, 28., true, 0.)),
    ("TRACK", (Heading::Track, 32., true, 0.)),
    ("DISC", (Heading::Disc, 28., true, 0.)),
    ("TIME", (Heading::Time, 28., true, 0.)),
    ("PLAYS", (Heading::Plays, 32., true, 0.)),
    ("RATING", (Heading::Rating, 44., false, 0.)),
    ("LAST PLAYED", (Heading::LastPlayed, 54., false, 0.)),
    ("ADDED", (Heading::Added, 54., false, 0.)),
    ("KIND", (Heading::Kind, 54., false, 0.)),
    ("KBPS", (Heading::Kbps, 32., true, 0.)),
];

/// What the user turned on.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    lists: Vec<Pane>,
    /// Where there is no room for all of them, the first ones are there.
    columns: Vec<Heading>,
}

impl Default for Shown {
    fn default() -> Self {
        Self {
            lists: vec![Pane::Artists, Pane::Albums],
            columns: vec![
                Heading::Number,
                Heading::Time,
                Heading::Plays,
                Heading::Rating,
                Heading::LastPlayed,
                Heading::Artist,
                Heading::Album,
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
        self.lists.contains(&Pane::Genres) || self.columns.contains(&Heading::Genre)
    }

    /// Those that a list of that width has room for.
    pub fn columns(&self, width: f32) -> Vec<Column> {
        let mut room = width - TITLE.1;
        let mut fit = self.columns.clone();
        fit.retain(|heading| {
            let column = COLUMNS.iter().find(|(_, column)| column.0 == *heading);
            let there = column.is_some_and(|(_, column)| column.1 <= room);
            if let Some((_, column)) = column.filter(|_| there) {
                room -= column.1;
            }
            there
        });
        let mut columns: Vec<_> = COLUMNS.into_iter().map(|(_, column)| column).collect();
        columns.retain(|column| fit.contains(&column.0));
        let first = columns
            .first()
            .is_some_and(|column| column.0 == Heading::Number);
        columns.insert(first as usize, TITLE);
        columns
    }

    pub fn switch_list(&mut self, pane: Pane) {
        let on = |other: Pane| (other == pane) != self.lists.contains(&other);
        let lists = LISTS.iter().map(|(pane, ..)| *pane);
        self.lists = lists.filter(|&pane| on(pane)).collect();
    }

    /// Hides one that is seen, and shows any other, even if some have to go for it.
    pub fn switch_column(&mut self, heading: Heading, width: f32) {
        let seen = self.columns(width).iter().any(|column| column.0 == heading);
        self.columns.retain(|other| *other != heading);
        if !seen {
            self.columns.insert(0, heading);
        }
    }

    pub fn save(&self) -> (Value, Value) {
        let lists = LISTS.iter().filter(|(pane, ..)| self.lists.contains(pane));
        let lists: Vec<_> = lists.map(|(_, name, _)| name).collect();
        let columns = self.columns.iter().filter_map(|heading| {
            let column = COLUMNS.iter().find(|(_, column)| column.0 == *heading);
            column.map(|(name, _)| name)
        });
        (json!(lists), json!(columns.collect::<Vec<_>>()))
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
                .filter(|(_, name, _)| names.iter().any(|n| n == name));
            shown.lists = lists.map(|(pane, ..)| *pane).collect();
        }
        if let Some(names) = names(columns) {
            shown.columns.clear();
            for name in names {
                let column = COLUMNS.iter().find(|(other, _)| *other == name);
                let Some(&(_, (heading, ..))) = column else {
                    continue;
                };
                if !shown.columns.contains(&heading) {
                    shown.columns.push(heading);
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

    fn switch_column(&mut self, heading: Heading, cx: &mut Context<Self>) {
        let width = self.area(Pane::Tracks).2;
        self.mine.shown.switch_column(heading, width);
        self.filter(cx);
    }

    /// Over everything else, so a click anywhere but on it closes it.
    pub fn columns_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.choosing || self.tab != Tab::Library {
            return None;
        }
        let shown = &self.mine.shown;
        let there = shown.columns(self.area(Pane::Tracks).2);
        let there = |heading| there.iter().any(|column| column.0 == heading);
        let row =
            |id: (&'static str, usize), area: Area, heading: Heading, light| -> Stateful<Div> {
                place(area)
                    .id(id)
                    .hover(|line| line.bg(rgb(art::SELECTED)))
                    .child(place((3., LINE / 2. - 2., 4., 4.)).bg(rgb(light)))
                    .child(text((11., 0., 54., LINE), 6., art::BRIGHT, heading.label()))
            };
        let lists = LISTS
            .into_iter()
            .enumerate()
            .map(|(at, (pane, _, heading))| {
                let light = match shown.lists.contains(&pane) {
                    true => art::GREEN,
                    false => art::DIM,
                };
                let mut area = line(0, at);
                area.2 = 56.;
                row(("list", at), area, heading, light)
                    .on_click(cx.listener(move |this, _, _, cx| this.switch_list(pane, cx)))
            });
        let mut narrow = false;
        let columns = COLUMNS.into_iter().enumerate().map(|(at, (_, column))| {
            let heading = column.0;
            let light = match shown.columns.contains(&heading) {
                true if there(heading) => art::GREEN,
                true => {
                    narrow = true;
                    art::GOLD
                }
                false => art::DIM,
            };
            row(
                ("column", at),
                line(1 + at / HALF, at % HALF),
                heading,
                light,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.switch_column(heading, cx)))
        });
        let (lists, columns): (Vec<_>, Vec<_>) = (lists.collect(), columns.collect());
        let note = (6., PANEL.1 - 14., PANEL.0 - 12., 11.);
        let panel = place(self.panel())
            .id("columns")
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(art::bevel(true, art::PANEL))
            // At most 13, 24 and 53 letters.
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
                let at = COLUMNS.iter().position(|(column, _)| *column == name);
                line(1 + at.unwrap() / HALF, at.unwrap() % HALF)
            }
        };
        (left + area.0 + 20., top + area.1 + LINE / 2.)
    }

    fn names(shown: &Shown, width: f32) -> Vec<Heading> {
        let columns = shown.columns(width);
        assert!(columns.iter().map(|column| column.1).sum::<f32>() <= width);
        columns.iter().map(|column| column.0).collect()
    }

    #[test]
    fn a_column_that_is_turned_on_is_seen_at_any_width() {
        use Heading::*;
        let mut shown = Shown::default();
        let first = [Number, Title, Time, Plays, Rating, LastPlayed];
        assert_eq!(names(&shown, 290.), first);
        let wide = [
            Number, Title, Artist, Album, Time, Plays, Rating, LastPlayed,
        ];
        assert_eq!(names(&shown, 430.), wide);
        for (name, (heading, ..)) in COLUMNS {
            // Also one that is on, but had no room.
            let seen = names(&shown, 290.).contains(&heading);
            shown.switch_column(heading, 290.);
            assert_eq!(names(&shown, 290.).contains(&heading), !seen, "{name}");
            assert_eq!(names(&shown, 2000.).contains(&heading), !seen, "{name}");
            if seen {
                shown.switch_column(heading, 290.);
            }
        }
        assert_eq!(names(&shown, 2000.).len(), COLUMNS.len() + 1);
        for (_, (heading, ..)) in COLUMNS {
            shown.switch_column(heading, 2000.);
        }
        assert_eq!(names(&shown, 290.), [Title]);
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
        shown.switch_column(Heading::Genre, 290.);
        shown.switch_column(Heading::Number, 290.);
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
        assert_eq!((odd.lists, odd.columns), (vec![], vec![Heading::Time]));
    }
}
