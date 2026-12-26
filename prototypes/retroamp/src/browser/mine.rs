//! The LIBRARY tab: the user's music and playlists.
use super::{
    cell, choice, inside, Action, Browser, Cell, Choice, Column, Extra, Pane, Row, ROW, SEARCH,
    SIDE_ROW,
};
use crate::{
    art,
    field::{field, Field},
    player::{minutes, Area},
    playlist::hours,
    rows::Rows,
};
use chrono::{DateTime, Datelike, Local, TimeDelta};
use gpui::{div, prelude::*, Context, Div, Entity, Task};
use retune_app::api::{PlaylistListView, Services, Sort, SortColumn, Track, TrackFilter, TrackRef};
use std::{collections::HashMap, sync::Arc};

pub const COLUMNS: &[Column] = &[
    ("#", 20., true, 0.),
    ("TITLE", 112., false, 1.),
    ("TIME", 28., true, 0.),
    ("PLAYS", 32., true, 0.),
    ("RATING", 44., false, 0.),
    ("LAST PLAYED", 54., false, 0.),
];
/// Once there is room for them.
const WIDE_COLUMNS: &[Column] = &[
    ("#", 20., true, 0.),
    ("TITLE", 112., false, 2.),
    ("ARTIST", 70., false, 1.),
    ("ALBUM", 70., false, 1.),
    ("TIME", 28., true, 0.),
    ("PLAYS", 32., true, 0.),
    ("RATING", 44., false, 0.),
    ("LAST PLAYED", 54., false, 0.),
];
const WIDE: f32 = 430.;

#[derive(Clone, Debug, PartialEq)]
pub enum View {
    All,
    Added,
    Played,
    Most,
    Rated,
    Never,
    Playlist(String),
}

const VIEWS: [(View, &str); 6] = [
    (View::All, "All music"),
    (View::Added, "Recently added"),
    (View::Played, "Recently played"),
    (View::Most, "Most played"),
    (View::Rated, "Top rated"),
    (View::Never, "Never played"),
];

impl View {
    fn filter(&self) -> TrackFilter {
        TrackFilter {
            played: match self {
                Self::Played | Self::Most => Some(true),
                Self::Never => Some(false),
                _ => None,
            },
            rated: (*self == Self::Rated).then_some(true),
            ..Default::default()
        }
    }

    fn sort(&self) -> Sort {
        let column = match self {
            Self::Added => Some(SortColumn::Added),
            Self::Played => Some(SortColumn::LastPlayed),
            Self::Most => Some(SortColumn::Plays),
            Self::Rated => Some(SortColumn::Rating),
            _ => None,
        };
        Sort {
            column,
            desc: column.is_some(),
        }
    }
}

struct Song {
    id: Option<u64>,
    uri: String,
    name: String,
    artist: String,
    album: String,
    year: Option<String>,
    secs: u64,
    enabled: bool,
    plays: u32,
    stars: u8,
    last_played: Option<u64>,
    /// What typing looks through.
    find: String,
}

impl Song {
    fn track(track: Track) -> Self {
        let year = track.release_date.as_deref().and_then(|date| date.get(..4));
        Self {
            id: Some(track.id),
            find: format!("{}\n{}\n{}", track.name, track.artist, track.album).to_lowercase(),
            year: year.map(str::to_owned),
            secs: track.duration_secs,
            enabled: track.enabled,
            plays: track.play_count,
            stars: track.rating.map_or(0, |rating| rating.stars),
            last_played: track.last_played_at,
            uri: track.uri,
            name: track.name,
            artist: track.artist,
            album: track.album,
        }
    }

    fn reference(&self) -> TrackRef {
        match self.id {
            Some(id) => TrackRef::Id(id),
            None => TrackRef::Uri(self.uri.clone()),
        }
    }
}

async fn songs(on: &Arc<Services>, view: View, sort: Sort) -> Result<Vec<Song>, String> {
    let View::Playlist(id) = view else {
        let page = on.tracks(view.filter(), sort).await?;
        return Ok(page.tracks.into_iter().map(Song::track).collect());
    };
    let list = on.sorted_playlist(id, sort).await?;
    let song = |(_, row): (usize, retune_app::api::ListRow<'_>)| {
        let known = row.id.and_then(|id| on.track(id)).map(Song::track);
        known.unwrap_or_else(|| Song {
            id: None,
            uri: row.uri.into(),
            name: row.name.into(),
            artist: row.art.into(),
            album: row.alb.into(),
            year: None,
            secs: row.duration_secs,
            enabled: row.enabled,
            plays: 0,
            stars: 0,
            last_played: None,
            find: format!("{}\n{}\n{}", row.name, row.art, row.alb).to_lowercase(),
        })
    };
    Ok(list.rows().map(song).collect())
}

pub struct Mine {
    pub search: Entity<Field>,
    view: View,
    sort: Sort,
    playlists: Vec<PlaylistListView>,
    songs: Vec<Song>,
    /// Chosen in the lists, or all of them.
    artist: Option<String>,
    album: Option<String>,
    artists: Vec<(String, usize)>,
    albums: Vec<(String, Option<String>)>,
    /// The songs in the list, and how long they play.
    shown: Vec<usize>,
    secs: u64,
    pub active: Pane,
    extra: Extra,
    side: Rows,
    artist_rows: Rows,
    album_rows: Rows,
    track_rows: Rows,
    loaded: bool,
    reading: Option<Task<()>>,
    reading_views: Option<Task<()>>,
}

impl Mine {
    pub fn new(cx: &mut Context<Browser>) -> Self {
        let mut this = Self {
            search: cx.new(|cx| Field::new(String::new(), art::GREEN, cx)),
            view: View::All,
            sort: Sort::default(),
            playlists: vec![],
            songs: vec![],
            artist: None,
            album: None,
            artists: vec![],
            albums: vec![],
            shown: vec![],
            secs: 0,
            active: Pane::Tracks,
            extra: Extra::default(),
            side: Rows::new(0, SIDE_ROW),
            artist_rows: Rows::new(0, ROW),
            album_rows: Rows::new(0, ROW),
            track_rows: Rows::new(0, ROW),
            loaded: false,
            reading: None,
            reading_views: None,
        };
        this.fit(Extra::default());
        this
    }

    pub fn fit(&mut self, extra: Extra) {
        self.extra = extra;
        for pane in [Pane::Side, Pane::Artists, Pane::Albums, Pane::Tracks] {
            let height = inside(self.area(pane), pane);
            self.rows_mut(pane).fit(height);
        }
    }

    pub fn area(&self, pane: Pane) -> Area {
        self.extra.three(pane, 82.)
    }

    fn columns(&self) -> &'static [Column] {
        match self.area(Pane::Tracks).2 >= WIDE {
            true => WIDE_COLUMNS,
            false => COLUMNS,
        }
    }

    pub fn rows(&self, pane: Pane) -> &Rows {
        match pane {
            Pane::Side => &self.side,
            Pane::Artists => &self.artist_rows,
            Pane::Albums => &self.album_rows,
            Pane::Tracks => &self.track_rows,
        }
    }

    pub fn rows_mut(&mut self, pane: Pane) -> &mut Rows {
        match pane {
            Pane::Side => &mut self.side,
            Pane::Artists => &mut self.artist_rows,
            Pane::Albums => &mut self.album_rows,
            Pane::Tracks => &mut self.track_rows,
        }
    }

    pub fn len(&self, pane: Pane) -> usize {
        match pane {
            Pane::Side => VIEWS.len() + 2 + self.playlists.len(),
            Pane::Artists => self.artists.len() + 1,
            Pane::Albums => self.albums.len() + 1,
            Pane::Tracks => self.shown.len(),
        }
    }

    /// Works out the three lists again, and keeps what was selected in them.
    fn arrange(&mut self, query: &str, ignore_the: bool) {
        let track = self.track_rows.selected.and_then(|row| self.song(row));
        let track = track.map(|song| song.uri.clone());
        let query = query.trim().to_lowercase();
        let found = |song: &&Song| song.find.contains(&query);
        let sorted = |name: &str| {
            let name = name.to_lowercase();
            match name.strip_prefix("the ") {
                Some(rest) if ignore_the => rest.to_owned(),
                _ => name,
            }
        };

        let mut artists = HashMap::<&str, usize>::new();
        for song in self.songs.iter().filter(found) {
            *artists.entry(&song.artist).or_default() += 1;
        }
        if self
            .artist
            .as_deref()
            .is_some_and(|name| !artists.contains_key(name))
        {
            self.artist = None;
        }
        let mut artists: Vec<_> = artists
            .into_iter()
            .map(|(name, count)| (name.to_owned(), count))
            .collect();
        artists.sort_by_cached_key(|(name, _)| sorted(name));

        let artist = self.artist.clone();
        let by_artist = |song: &&Song| artist.as_ref().is_none_or(|name| *name == song.artist);
        let mut albums = HashMap::<&str, Option<&str>>::new();
        for song in self.songs.iter().filter(found).filter(by_artist) {
            let year = albums.entry(&song.album).or_default();
            *year = year.or(song.year.as_deref());
        }
        if self
            .album
            .as_deref()
            .is_some_and(|name| !albums.contains_key(name))
        {
            self.album = None;
        }
        let mut albums: Vec<_> = albums
            .into_iter()
            .map(|(name, year)| (name.to_owned(), year.map(str::to_owned)))
            .collect();
        // An artist's albums in the order they came out.
        match artist.is_some() {
            true => albums.sort_by_cached_key(|(name, year)| (year.clone(), name.to_lowercase())),
            false => albums.sort_by_cached_key(|(name, _)| name.to_lowercase()),
        }

        let album = &self.album;
        let shown = self.songs.iter().enumerate().filter(|(_, song)| {
            found(song) && by_artist(song) && album.as_ref().is_none_or(|name| *name == song.album)
        });
        self.shown = shown.map(|(at, _)| at).collect();
        self.secs = self.shown.iter().map(|&at| self.songs[at].secs).sum();
        let place = |all: Vec<&str>, name: &Option<String>| match name {
            Some(name) => all.iter().position(|other| other == name).map(|at| at + 1),
            None => Some(0),
        };
        self.artist_rows.selected = place(
            artists.iter().map(|(name, _)| name.as_str()).collect(),
            &self.artist,
        );
        self.album_rows.selected = place(
            albums.iter().map(|(name, _)| name.as_str()).collect(),
            &self.album,
        );
        self.artists = artists;
        self.albums = albums;
        self.track_rows.selected = track.and_then(|uri| {
            let mut shown = self.shown.iter();
            shown.position(|&at| self.songs[at].uri == uri)
        });
    }

    fn song(&self, row: usize) -> Option<&Song> {
        self.shown.get(row).map(|&at| &self.songs[at])
    }

    fn view_at(&self, row: usize) -> Option<View> {
        if let Some((view, _)) = row.checked_sub(1).and_then(|row| VIEWS.get(row)) {
            return Some(view.clone());
        }
        let playlist = self.playlists.get(row.checked_sub(VIEWS.len() + 2)?)?;
        Some(View::Playlist(playlist.id.clone()))
    }

    pub fn row(&self, pane: Pane, row: usize, playing: Option<&str>) -> Option<Row> {
        let green = |cells| Row {
            cells,
            color: art::GREEN,
        };
        Some(match pane {
            Pane::Side => {
                let (name, color) = if row == 0 {
                    ("▾ MY MUSIC".into(), art::GOLD)
                } else if let Some((_, name)) = VIEWS.get(row - 1) {
                    (format!("  {name}"), art::GREEN)
                } else if row == VIEWS.len() + 1 {
                    ("▾ PLAYLISTS".into(), art::GOLD)
                } else {
                    let list = self.playlists.get(row - VIEWS.len() - 2)?;
                    let color = match list.items_available {
                        true => art::GREEN,
                        false => art::FAINT,
                    };
                    (format!("  {}", list.name), color)
                };
                Row {
                    cells: vec![cell(name)],
                    color,
                }
            }
            Pane::Artists => match row.checked_sub(1) {
                None => {
                    let all: usize = self.artists.iter().map(|(_, count)| count).sum();
                    let name = format!("All ({})", count(self.artists.len(), "artist"));
                    green(vec![cell(name), cell(all.to_string())])
                }
                Some(row) => {
                    let (name, tracks) = self.artists.get(row)?;
                    green(vec![cell(known(name)), cell(tracks.to_string())])
                }
            },
            Pane::Albums => match row.checked_sub(1) {
                None => {
                    let name = format!("All ({})", count(self.albums.len(), "album"));
                    green(vec![cell(name), cell("")])
                }
                Some(row) => {
                    let (name, year) = self.albums.get(row)?;
                    let year = year.clone().unwrap_or_default();
                    green(vec![cell(known(name)), cell(year)])
                }
            },
            Pane::Tracks => {
                let song = self.song(row)?;
                let plays = match song.plays {
                    0 => String::new(),
                    plays => plays.to_string(),
                };
                let played = song
                    .last_played
                    .and_then(|at| DateTime::from_timestamp(at as i64, 0));
                let now = Local::now();
                let played = played.map_or(String::new(), |at| day(at.with_timezone(&Local), now));
                let cells = self.columns().iter().map(|(name, ..)| match *name {
                    "TITLE" => cell(song.name.clone()),
                    "ARTIST" => cell(song.artist.clone()),
                    "ALBUM" => cell(song.album.clone()),
                    "TIME" => cell(minutes(song.secs)),
                    "PLAYS" => cell(plays.clone()),
                    "RATING" => Cell::Stars(song.stars),
                    "LAST PLAYED" => cell(played.clone()),
                    _ => cell((row + 1).to_string()),
                });
                Row {
                    cells: cells.collect(),
                    color: match song.enabled {
                        _ if playing == Some(song.uri.as_str()) => art::WHITE,
                        true => art::GREEN,
                        false => art::FAINT,
                    },
                }
            }
        })
    }

    pub fn info(&self) -> String {
        match (self.loaded, self.shown.len()) {
            (false, _) => "Loading...".into(),
            (true, tracks) => format!("{}, {}", count(tracks, "track"), hours(self.secs)),
        }
    }
}

pub fn count(count: usize, what: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {what}{plural}")
}

fn known(name: &str) -> String {
    let name = if name.is_empty() { "Unknown" } else { name };
    name.into()
}

fn day(at: DateTime<Local>, now: DateTime<Local>) -> String {
    let date = at.date_naive();
    let today = now.date_naive();
    if date == today {
        "Today".into()
    } else if today - date == TimeDelta::days(1) {
        "Yesterday".into()
    } else if date.year() == today.year() {
        at.format("%b %-d").to_string()
    } else {
        at.format("%b %Y").to_string()
    }
}

pub fn choices() -> Vec<Choice> {
    vec![choice(Action::Play, "PLAY"), choice(Action::Add, "+ ADD")]
}

impl Browser {
    pub fn read_views(&mut self, cx: &mut Context<Self>) {
        let work = |on: Arc<Services>| async move { on.list_playlists(&[]).await };
        let then = |this: &mut Self, result, cx: &mut Context<Self>| match result {
            Ok(playlists) => {
                this.mine.playlists = playlists;
                this.select_view();
            }
            Err(error) => this.say(error, cx),
        };
        self.mine.reading_views = Some(self.ask(work, then, cx));
    }

    fn select_view(&mut self) {
        let mine = &mut self.mine;
        let rows = 0..mine.len(Pane::Side);
        mine.side.selected = rows
            .into_iter()
            .find(|&row| mine.view_at(row).as_ref() == Some(&mine.view));
    }

    pub fn read_songs(&mut self, cx: &mut Context<Self>) {
        let (view, sort) = (self.mine.view.clone(), self.mine.sort);
        let work = move |on: Arc<Services>| async move { songs(&on, view, sort).await };
        let then = |this: &mut Self, result, cx: &mut Context<Self>| {
            this.mine.loaded = true;
            match result {
                Ok(songs) => {
                    // Rows hold places in the old songs until they are arranged.
                    let track = this.mine.track_rows.selected;
                    let uri =
                        track.and_then(|row| this.mine.song(row).map(|song| song.uri.clone()));
                    this.mine.songs = songs;
                    this.mine.shown.clear();
                    this.filter(cx);
                    this.mine.track_rows.selected = uri.and_then(|uri| {
                        let mut shown = this.mine.shown.iter();
                        shown.position(|&at| this.mine.songs[at].uri == uri)
                    });
                }
                Err(error) => this.say(error, cx),
            }
        };
        self.mine.reading = Some(self.ask(work, then, cx));
    }

    pub fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.mine.search.read(cx).text().to_owned();
        let ignore_the = self.services.settings().ignore_leading_the;
        self.mine.arrange(&query, ignore_the);
        cx.notify();
    }

    pub fn choose_view(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(view) = self.mine.view_at(row) else {
            return;
        };
        let shared = |list: &PlaylistListView| list.items_available;
        let list = row.checked_sub(VIEWS.len() + 2);
        if list.is_some_and(|row| !self.mine.playlists.get(row).is_some_and(shared)) {
            return self.say("Spotify does not share this playlist's tracks", cx);
        }
        let mine = &mut self.mine;
        mine.sort = view.sort();
        mine.view = view;
        (mine.artist, mine.album) = (None, None);
        mine.loaded = false;
        // Nothing of the last view may play as if it were this one.
        mine.shown.clear();
        mine.songs.clear();
        mine.arrange("", false);
        mine.active = Pane::Tracks;
        mine.track_rows.selected = None;
        for pane in [Pane::Artists, Pane::Albums, Pane::Tracks] {
            mine.rows(pane).set_top(0, mine.len(pane));
        }
        self.select_view();
        self.read_songs(cx);
        cx.notify();
    }

    pub fn selected_mine(&mut self, pane: Pane, row: usize, cx: &mut Context<Self>) {
        let mine = &mut self.mine;
        mine.active = pane;
        let at = row.checked_sub(1);
        match pane {
            Pane::Side | Pane::Tracks => return,
            Pane::Artists => {
                let artist = at.and_then(|row| mine.artists.get(row));
                mine.artist = artist.map(|(name, _)| name.clone());
                mine.album = None;
                mine.album_rows.set_top(0, 0);
            }
            Pane::Albums => {
                let album = at.and_then(|row| mine.albums.get(row));
                mine.album = album.map(|(name, _)| name.clone());
            }
        }
        mine.track_rows.selected = None;
        mine.track_rows.set_top(0, 0);
        self.filter(cx);
    }

    /// A second click on the same column turns its order around.
    pub fn sort_by(&mut self, column: &str, cx: &mut Context<Self>) {
        let column = match column {
            "TITLE" => Some(SortColumn::Name),
            "ARTIST" => Some(SortColumn::Artist),
            "ALBUM" => Some(SortColumn::Album),
            "TIME" => Some(SortColumn::Time),
            "PLAYS" => Some(SortColumn::Plays),
            "RATING" => Some(SortColumn::Rating),
            "LAST PLAYED" => Some(SortColumn::LastPlayed),
            _ => None,
        };
        let sort = &mut self.mine.sort;
        // Most played first is what someone looks for, but names start at A.
        use SortColumn::{Album, Artist, Name};
        let first = !matches!(column, None | Some(Name | Artist | Album));
        sort.desc = match sort.column == column {
            true => !sort.desc && column.is_some(),
            false => first,
        };
        sort.column = column;
        self.read_songs(cx);
    }

    pub fn act_mine(&mut self, action: Action, cx: &mut Context<Self>) {
        let mine = &self.mine;
        let chosen = match mine.active {
            Pane::Tracks => mine.track_rows.selected,
            _ => None,
        };
        let all = || {
            let songs = mine.shown.iter().map(|&at| mine.songs[at].reference());
            songs.collect::<Vec<_>>()
        };
        if mine.shown.is_empty() {
            return;
        }
        match action {
            Action::Play => {
                let tracks = all();
                self.play(move |_| async { Ok(tracks) }, chosen, cx);
            }
            Action::Add => {
                let tracks = match chosen.and_then(|row| mine.song(row)) {
                    Some(song) => vec![song.reference()],
                    None => all(),
                };
                self.add(move |_| async { Ok(tracks) }, cx);
            }
            _ => {}
        }
    }

    pub fn mine_tab(&self, cx: &mut Context<Self>) -> Div {
        const SIDE_COLUMNS: &[Column] = &[("", 92., false, 1.)];
        const ARTISTS: &[Column] = &[("ARTIST", 103., false, 1.), ("TRACKS", 40., true, 0.)];
        const ALBUMS: &[Column] = &[("ALBUM", 110., false, 1.), ("YEAR", 34., true, 0.)];
        let (left, top, width, height) = SEARCH;
        let search = (left, top, width + self.extra.width, height);
        div()
            .child(field(search, &self.mine.search))
            .child(self.table(Pane::Side, SIDE_COLUMNS, cx))
            .child(self.table(Pane::Artists, ARTISTS, cx))
            .child(self.table(Pane::Albums, ALBUMS, cx))
            .child(self.table(Pane::Tracks, self.mine.columns(), cx))
            .child(self.bottom(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn days_are_named_as_people_would() {
        let at = |month, day, hour| {
            let time = Local.with_ymd_and_hms(2026, month, day, hour, 0, 0);
            time.unwrap()
        };
        let now = at(3, 2, 1);
        assert_eq!(day(at(3, 2, 0), now), "Today");
        assert_eq!(day(at(3, 1, 23), now), "Yesterday");
        assert_eq!(day(at(1, 9, 12), now), "Jan 9");
        let before = now - TimeDelta::days(200);
        assert_eq!(day(before, now), before.format("%b %Y").to_string());
    }
}
