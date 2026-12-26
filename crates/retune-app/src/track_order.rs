//! The order of tracks in every frontend: which column sorts first, how text
//! compares in the user's language, and where missing values and ties go.
use crate::{
    library_view::TrackView,
    playlist_view::{ExternalTrack, PlaylistRow},
    settings::Settings,
};
use icu_collator::{
    options::{CollatorOptions, Strength},
    Collator, CollatorBorrowed, CollatorPreferences,
};
use retune_core::{browse::Selection, model::Library};
use serde::{de::IntoDeserializer, Deserialize};
use std::{collections::HashMap, sync::OnceLock};

/// Columns keep the names used in saved settings.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SortColumn {
    Track,
    Name,
    Artist,
    Album,
    Time,
    Plays,
    Rating,
    Genre,
    Disc,
    Kind,
    Bitrate,
    LastPlayed,
    Added,
    ReleaseDate,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrackSort {
    /// Without a column, tracks follow the browser: artist, album, track.
    #[serde(default)]
    pub column: Option<SortColumn>,
    #[serde(default)]
    pub desc: bool,
    #[serde(default)]
    pub ignore_leading_the: bool,
}

impl TrackSort {
    /// The sorting the user last chose for the library.
    pub(crate) fn saved(settings: &Settings) -> Self {
        let column = settings.sort_column.as_deref().and_then(|name| {
            SortColumn::deserialize(
                IntoDeserializer::<serde::de::value::Error>::into_deserializer(name),
            )
            .ok()
        });
        Self {
            column,
            desc: settings.sort_desc,
            ignore_leading_the: settings.ignore_leading_the,
        }
        .canonical()
    }

    /// A direction means nothing without a column.
    pub(crate) fn canonical(self) -> Self {
        Self {
            desc: self.desc && self.column.is_some(),
            ..self
        }
    }

    /// The library is already stored in plain browser order.
    pub(crate) fn needed(self) -> Option<Self> {
        let sort = self.canonical();
        (sort != Self::default()).then_some(sort)
    }

    /// Playing or rating a track can move it.
    pub(crate) fn follows_activity(self) -> bool {
        matches!(
            self.column,
            Some(SortColumn::Plays | SortColumn::Rating | SortColumn::LastPlayed)
        )
    }
}

/// The first language that has rules. Case and accents are ignored, as they
/// are in the system's own lists.
fn collator_for(mut locales: impl Iterator<Item = String>) -> CollatorBorrowed<'static> {
    let mut options = CollatorOptions::default();
    options.strength = Some(Strength::Primary);
    locales
        .find_map(|name| {
            let locale = name.parse::<icu_locale_core::Locale>().ok()?;
            Collator::try_new(CollatorPreferences::from(&locale), options).ok()
        })
        .unwrap_or_else(|| {
            Collator::try_new(CollatorPreferences::default(), options)
                .expect("the default collation is built in")
        })
}

fn system_collator() -> &'static CollatorBorrowed<'static> {
    static COLLATOR: OnceLock<CollatorBorrowed<'static>> = OnceLock::new();
    COLLATOR.get_or_init(|| collator_for(sys_locale::get_locales()))
}

fn without_article(text: &str) -> &str {
    let Some((article, rest)) = text.split_at_checked(3) else {
        return text;
    };
    let name = rest.trim_start();
    if article.eq_ignore_ascii_case("the") && name.len() < rest.len() && !name.is_empty() {
        name
    } else {
        text
    }
}

/// One column's place for each row. Texts that compare equal share a place.
#[derive(Default)]
struct Ranks {
    rows: Vec<u32>,
    labels: HashMap<Box<str>, u32>,
}

impl Ranks {
    fn new<'a>(
        collator: &CollatorBorrowed<'_>,
        texts: impl Iterator<Item = &'a str>,
        ignore_article: bool,
        labels: bool,
    ) -> Self {
        let mut ids = HashMap::new();
        let mut names = Vec::new();
        let mut rows: Vec<u32> = texts
            .map(|text| {
                *ids.entry(text).or_insert_with(|| {
                    names.push(text);
                    names.len() as u32 - 1
                })
            })
            .collect();
        // Keys share one buffer. A second key breaks ties between names that
        // differ only by their article.
        let mut bytes = Vec::with_capacity(names.iter().map(|name| 2 * name.len() + 4).sum());
        let mut write = |text: &str| {
            let start = bytes.len();
            let Ok(()) = collator.write_sort_key_to(text, &mut bytes);
            start..bytes.len()
        };
        let keys: Vec<_> = names
            .iter()
            .map(|name| {
                let short = if ignore_article {
                    without_article(name)
                } else {
                    name
                };
                let key = write(short);
                let full = if short.len() == name.len() {
                    key.clone()
                } else {
                    write(name)
                };
                (key, full)
            })
            .collect();
        let key = |id: u32| {
            let (short, full) = &keys[id as usize];
            (&bytes[short.clone()], &bytes[full.clone()])
        };
        let mut order: Vec<u32> = (0..names.len() as u32).collect();
        order.sort_unstable_by(|&a, &b| key(a).cmp(&key(b)));
        let mut ranks = vec![0; names.len()];
        for pair in order.windows(2) {
            ranks[pair[1] as usize] =
                ranks[pair[0] as usize] + u32::from(key(pair[0]) != key(pair[1]));
        }
        for row in &mut rows {
            *row = ranks[*row as usize];
        }
        let labels = if labels {
            names.iter().map(|&n| n.into()).zip(ranks).collect()
        } else {
            HashMap::new()
        };
        Self { rows, labels }
    }
}

#[derive(Clone, Copy)]
enum Text {
    Name,
    Artist,
    Album,
    Genre,
    Kind,
    ReleaseDate,
}

/// Text places for a fixed list of rows, worked out when a sort needs them.
#[derive(Default)]
pub struct TextRanks([[OnceLock<Ranks>; 2]; 6]);

/// What sorting reads from a track.
trait Rows {
    fn len(&self) -> usize;
    fn text(&self, row: usize, column: Text) -> Option<&str>;
    fn number(&self, row: usize, column: SortColumn) -> Option<u64>;
    fn place(&self, row: usize) -> (Option<u32>, Option<u32>);
}

fn number(track: &TrackView, column: SortColumn) -> Option<u64> {
    match column {
        SortColumn::Time => Some(track.duration_secs),
        SortColumn::Plays => Some(track.play_count.into()),
        SortColumn::Rating => track.rating.map(|rating| rating.stars.into()),
        SortColumn::Bitrate => track.bitrate_kbps.map(Into::into),
        SortColumn::LastPlayed => track.last_played_at,
        SortColumn::Added => track.added_at,
        _ => None,
    }
}

impl Rows for Library {
    fn len(&self) -> usize {
        self.tracks().len()
    }
    fn text(&self, row: usize, column: Text) -> Option<&str> {
        let track = &self.tracks()[row];
        match column {
            Text::Name => Some(&track.name),
            Text::Artist => Some(&track.art),
            Text::Album => Some(&track.alb),
            Text::Genre => Some(&track.cat),
            Text::Kind => track.kind.as_deref(),
            Text::ReleaseDate => track.release_date.as_deref(),
        }
    }
    fn number(&self, row: usize, column: SortColumn) -> Option<u64> {
        let track = &self.tracks()[row];
        // An inherited rating needs a lookup by album.
        let rating = (column == SortColumn::Rating)
            .then(|| self.effective_rating(track))
            .flatten();
        number(&TrackView::from_track(track, rating), column)
    }
    fn place(&self, row: usize) -> (Option<u32>, Option<u32>) {
        let track = &self.tracks()[row];
        (track.disc_no, track.track_no)
    }
}

impl Rows for [PlaylistRow<'_>] {
    fn len(&self) -> usize {
        <[_]>::len(self)
    }
    fn text(&self, row: usize, column: Text) -> Option<&str> {
        match &self[row] {
            PlaylistRow::Full(track) => match column {
                Text::Name => Some(track.name),
                Text::Artist => Some(track.art),
                Text::Album => Some(track.alb),
                Text::Genre => Some(track.cat),
                Text::Kind => track.kind,
                Text::ReleaseDate => track.release_date,
            },
            PlaylistRow::External(track) => {
                let ExternalTrack(_, name, art, alb, _, _, _, released) = &**track;
                match column {
                    Text::Name => Some(name),
                    Text::Artist => Some(art),
                    Text::Album => Some(alb),
                    Text::Genre => Some(""),
                    Text::Kind => None,
                    Text::ReleaseDate => *released,
                }
            }
            PlaylistRow::Catalog(_) => None,
        }
    }
    fn number(&self, row: usize, column: SortColumn) -> Option<u64> {
        match &self[row] {
            PlaylistRow::Full(track) => match column {
                SortColumn::Time => Some(track.duration_secs),
                SortColumn::Plays => Some(track.play_count.into()),
                SortColumn::Rating => track.rating.map(|rating| rating.stars.into()),
                SortColumn::Bitrate => track.bitrate_kbps.map(Into::into),
                SortColumn::LastPlayed => track.last_played_at,
                SortColumn::Added => track.added_at,
                _ => None,
            },
            PlaylistRow::External(track) => match column {
                SortColumn::Time => Some(track.4),
                SortColumn::Plays => Some(0),
                _ => None,
            },
            PlaylistRow::Catalog(_) => None,
        }
    }
    fn place(&self, row: usize) -> (Option<u32>, Option<u32>) {
        match &self[row] {
            PlaylistRow::Full(track) => (track.disc_no, track.track_no),
            PlaylistRow::External(track) => (track.5, track.6),
            PlaylistRow::Catalog(_) => (None, None),
        }
    }
}

impl TextRanks {
    fn get<R: Rows + ?Sized>(&self, rows: &R, column: Text, ignore_article: bool) -> &Ranks {
        let ignore = ignore_article && matches!(column, Text::Name | Text::Artist | Text::Album);
        self.0[column as usize][usize::from(ignore)].get_or_init(|| {
            Ranks::new(
                system_collator(),
                (0..rows.len()).map(|row| rows.text(row, column).unwrap_or_default()),
                ignore,
                matches!(column, Text::Artist | Text::Album),
            )
        })
    }

    /// Work out the common columns before anyone clicks one.
    pub fn prepare(&self, library: &Library, ignore_leading_the: bool) {
        for column in [Text::Artist, Text::Album, Text::Genre, Text::Name] {
            self.get(library, column, ignore_leading_the);
        }
    }

    /// Put artist or album names in the order their tracks use.
    pub(crate) fn order_labels(&self, library: &Library, artists: bool, labels: &mut [String]) {
        let column = if artists { Text::Artist } else { Text::Album };
        let ranks = &self.get(library, column, true).labels;
        labels.sort_by_key(|label| ranks.get(label.as_str()));
    }

    /// Indexes into `rows`, in display order. Ties keep their given order.
    pub(crate) fn order_library(
        &self,
        library: &Library,
        rows: impl ExactSizeIterator<Item = usize>,
        sort: TrackSort,
        selection: &Selection,
    ) -> Vec<u32> {
        self.order(library, rows, sort, selection)
    }

    fn order<R: Rows + ?Sized>(
        &self,
        source: &R,
        rows: impl ExactSizeIterator<Item = usize>,
        sort: TrackSort,
        selection: &Selection,
    ) -> Vec<u32> {
        use SortColumn as Column;
        let ignore = sort.ignore_leading_the || sort.column.is_none();
        let ranks = |column| &self.get(source, column, ignore).rows;
        let (artists, albums, genres) =
            (ranks(Text::Artist), ranks(Text::Album), ranks(Text::Genre));
        let text = match sort.column {
            Some(Column::Name) => Some(Text::Name),
            Some(Column::Artist) => Some(Text::Artist),
            Some(Column::Album) => Some(Text::Album),
            Some(Column::Genre) => Some(Text::Genre),
            Some(Column::Kind) => Some(Text::Kind),
            Some(Column::ReleaseDate) => Some(Text::ReleaseDate),
            _ => None,
        };
        let texts = text.map(|column| (column, ranks(column)));
        // Without a column, the values picked last in the browser lead.
        let (field, picked) = if !selection.alb().is_empty() {
            (Text::Album, selection.alb())
        } else if !selection.art().is_empty() {
            (Text::Artist, selection.art())
        } else {
            (Text::Genre, selection.cat())
        };
        let mut groups = HashMap::new();
        for (at, value) in picked.iter().enumerate() {
            groups.entry(value.as_str()).or_insert(at as u64 + 1);
        }
        // Missing values come last in both directions.
        let wide = |value: Option<u64>| match value {
            None => u64::MAX,
            Some(value) if sort.desc => u64::MAX - 1 - value.min(u64::MAX - 1),
            Some(value) => value.min(u64::MAX - 1),
        };
        let narrow = |value: u32| if sort.desc { !value } else { value };
        let pair = |a: u32, b: u32| u64::from(a) << 32 | u64::from(b);
        let mut keys: Vec<([u64; 4], u32)> = rows
            .enumerate()
            .map(|(at, row)| {
                let (disc, track) = source.place(row);
                let disc = narrow(disc.unwrap_or(1));
                let track = track.map_or(u32::MAX, |track| {
                    let track = track.min(u32::MAX - 1);
                    if sort.desc {
                        u32::MAX - 1 - track
                    } else {
                        track
                    }
                });
                let names = pair(narrow(artists[row]), narrow(albums[row]));
                let key = match sort.column {
                    None => {
                        let group = source.text(row, field).and_then(|text| groups.get(text));
                        [group.copied().unwrap_or(0), names, pair(disc, track), 0]
                    }
                    Some(column) => {
                        let first = match texts {
                            _ if matches!(column, Column::Disc | Column::Track) => 0,
                            Some((text, ranks)) => {
                                wide(source.text(row, text).map(|_| ranks[row].into()))
                            }
                            None => wide(source.number(row, column)),
                        };
                        [first, pair(disc, track), names, narrow(genres[row]).into()]
                    }
                };
                (key, at as u32)
            })
            .collect();
        keys.sort_unstable();
        keys.into_iter().map(|(_, at)| at).collect()
    }
}

/// Positions of playlist rows in display order.
pub(crate) fn playlist_order(rows: &[PlaylistRow<'_>], sort: TrackSort) -> Vec<u32> {
    // A playlist's own order is its library order.
    if sort.column.is_none() {
        return (0..rows.len() as u32).collect();
    }
    TextRanks::default().order(rows, 0..rows.len(), sort, &Selection::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use retune_core::model::NewTrack;

    fn library(tracks: impl IntoIterator<Item = NewTrack>) -> Library {
        let mut library = Library::new();
        for (i, track) in tracks.into_iter().enumerate() {
            library.add(NewTrack {
                uri: format!("file:///{i}"),
                ..track
            });
        }
        library
    }

    fn sort(column: SortColumn, desc: bool) -> TrackSort {
        TrackSort {
            column: Some(column),
            desc,
            ignore_leading_the: true,
        }
    }

    fn order(library: &Library, sort: TrackSort, selection: &Selection) -> Vec<u32> {
        let rows = 0..library.tracks().len();
        TextRanks::default().order_library(library, rows, sort, selection)
    }

    fn sorted(library: &Library, column: SortColumn, desc: bool) -> Vec<u32> {
        order(library, sort(column, desc), &Selection::default())
    }

    #[test]
    fn ties_follow_disc_track_artist_album_and_genre() {
        let base = || NewTrack {
            name: "Song".into(),
            disc_no: Some(1),
            track_no: Some(1),
            art: "A".into(),
            alb: "A".into(),
            cat: "A".into(),
            ..Default::default()
        };
        let mut tracks = vec![base(); 6];
        tracks[1].cat = "B".into();
        tracks[2].alb = "B".into();
        tracks[3].art = "B".into();
        tracks[4].track_no = Some(2);
        tracks[5].disc_no = Some(2);
        tracks.reverse();
        let library = library(tracks);
        assert_eq!(
            sorted(&library, SortColumn::Name, false),
            [5, 4, 3, 2, 1, 0]
        );
        assert_eq!(sorted(&library, SortColumn::Name, true), [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn missing_values_stay_last_and_a_missing_disc_is_the_first() {
        let place = |disc_no, track_no, release_date: Option<&str>| NewTrack {
            name: "Same".into(),
            disc_no,
            track_no,
            release_date: release_date.map(Into::into),
            ..Default::default()
        };
        let discs = library([
            place(None, None, None),
            place(Some(1), Some(1), None),
            place(None, Some(1), None),
            place(None, Some(2), None),
            place(Some(2), Some(1), None),
        ]);
        for column in [SortColumn::Name, SortColumn::Track, SortColumn::Disc] {
            assert_eq!(sorted(&discs, column, false), [1, 2, 3, 0, 4]);
            assert_eq!(sorted(&discs, column, true), [4, 3, 1, 2, 0]);
        }
        let dates = library([
            place(None, Some(1), None),
            place(None, Some(2), Some("2024-01-01")),
            place(None, Some(1), Some("2024-01-01")),
            place(None, Some(1), Some("2020")),
        ]);
        assert_eq!(sorted(&dates, SortColumn::ReleaseDate, false), [3, 2, 1, 0]);
        assert_eq!(sorted(&dates, SortColumn::ReleaseDate, true), [1, 2, 3, 0]);
    }

    #[test]
    fn a_leading_article_counts_only_when_asked() {
        let names = [
            "The Beatles",
            "ABBA",
            "Thelonious Monk",
            "the Cure",
            "Queen",
        ];
        let library = library(names.map(|name| NewTrack {
            name: name.into(),
            art: name.into(),
            alb: name.into(),
            ..Default::default()
        }));
        for column in [SortColumn::Name, SortColumn::Artist, SortColumn::Album] {
            assert_eq!(sorted(&library, column, false), [1, 0, 3, 4, 2]);
            assert_eq!(sorted(&library, column, true), [2, 4, 3, 0, 1]);
            let plain = TrackSort {
                ignore_leading_the: false,
                ..sort(column, false)
            };
            assert_eq!(
                order(&library, plain, &Selection::default()),
                [1, 4, 0, 3, 2]
            );
        }
        let browser = TrackSort {
            column: None,
            ..sort(SortColumn::Name, false)
        };
        let mut picked = Selection::default();
        assert_eq!(order(&library, browser, &picked), [1, 0, 3, 4, 2]);
        picked.select_art(vec!["Queen".into(), "The Beatles".into()]);
        let rows = [0, 4].into_iter();
        let order = TextRanks::default().order_library(&library, rows, browser, &picked);
        assert_eq!(order, [1, 0]);
        let mut labels = names.map(String::from);
        TextRanks::default().order_labels(&library, true, &mut labels);
        assert_eq!(labels.map(|name| name.len()), [4, 11, 8, 5, 15]);
        assert_eq!(without_article("The"), "The");
        assert_eq!(without_article("the \u{a0}Who"), "Who");
        assert_eq!(without_article("Breathe the Air"), "Breathe the Air");
    }

    #[test]
    fn names_follow_the_rules_of_the_language() {
        let names = ["Zoe", "björk", "Bjork", "Beyoncé", "BEYONCE", "Кино"];
        let ranks = |languages: &[&str]| {
            let collator = collator_for(languages.iter().map(|name| name.to_string()));
            Ranks::new(&collator, names.into_iter(), false, false).rows
        };
        assert_eq!(ranks(&["en-US"]), [2, 1, 1, 0, 0, 3]);
        // Swedish has a letter ö, and Russian lists its own letters first.
        assert_eq!(ranks(&["sv-SE"]), [3, 2, 1, 0, 0, 4]);
        assert_eq!(ranks(&["ru-RU"]), [3, 2, 2, 1, 1, 0]);
        // Skip what is not a language.
        assert_eq!(ranks(&["C.UTF-8", "sv-SE"]), ranks(&["sv-SE"]));
    }

    #[test]
    fn saved_settings_name_a_column() {
        let mut settings = Settings {
            sort_column: Some("lastPlayed".into()),
            sort_desc: true,
            ..Default::default()
        };
        let saved = TrackSort::saved(&settings);
        assert_eq!(
            (saved.column, saved.desc),
            (Some(SortColumn::LastPlayed), true)
        );
        settings.sort_column = None;
        assert_eq!(TrackSort::saved(&settings).needed(), None);
    }
}
