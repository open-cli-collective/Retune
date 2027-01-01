//! The LIBRARY tab: the user's music and playlists.
use super::{
    cell, choice,
    columns::{Heading, Shown},
    inside, Action, Browser, Cell, Choice, Column, Extra, Pane, Row, ROW, SEARCH, SIDE_ROW,
};
use crate::{
    art,
    field::{field, Field},
    info::About,
    language::{self, t},
    player::{minutes, Area},
    playlist::tracks,
    rows::Rows,
    words::words,
};
use chrono::{DateTime, Local};
use gpui::{div, prelude::*, Context, Div, Entity, Task, Window};
use retune_app::api::{
    MessageCode, PlaylistListView, Services, Sort, SortColumn, Track, TrackCursor, TrackFilter,
    TrackRef, UserMessage, UNCATEGORIZED,
};
use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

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

const VIEWS: [View; 6] = [
    View::All,
    View::Added,
    View::Played,
    View::Most,
    View::Rated,
    View::Never,
];

impl View {
    /// A playlist has a name of its own.
    fn name(&self) -> String {
        match self {
            Self::All => t!("all-music"),
            Self::Added => t!("view-added"),
            Self::Played => t!("view-played"),
            Self::Most => t!("view-most"),
            Self::Rated => t!("view-rated"),
            Self::Never => t!("view-never"),
            Self::Playlist(_) => String::new(),
        }
    }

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

#[derive(Default)]
struct Song {
    id: Option<u64>,
    uri: String,
    name: String,
    artist: String,
    album: String,
    genre: String,
    year: Option<String>,
    disc: Option<u32>,
    track: Option<u32>,
    added: Option<u64>,
    kind: String,
    kbps: Option<u32>,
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
            genre: track.genre,
            disc: track.disc,
            track: track.track,
            added: track.added_at,
            kind: track.kind.unwrap_or_default(),
            kbps: track.bitrate_kbps,
        }
    }

    fn reference(&self) -> TrackRef {
        match self.id {
            Some(id) => TrackRef::Id(id),
            None => TrackRef::Uri(self.uri.clone()),
        }
    }
}

async fn songs(
    on: &Arc<Services>,
    view: View,
    sort: Sort,
) -> Result<(Vec<Song>, Option<TrackCursor>), UserMessage> {
    let list = match view {
        View::Playlist(id) => on.playlist_list(id, sort).await?,
        _ => match on.library_list(view.filter(), sort).await {
            Ok(list) => list,
            // An oversized library can still use the scan-only projection.
            Err(e) if e.reason == MessageCode::LibraryChanged => {
                let page = on.tracks(view.filter(), sort).await?;
                return Ok((page.tracks.into_iter().map(Song::track).collect(), None));
            }
            Err(e) => return Err(e),
        },
    };
    let song = |at| {
        let known = list.library_track(at).map(Song::track);
        known.unwrap_or_else(|| {
            let row = list.get(at).expect("row in pinned list");
            Song {
                uri: row.uri.into(),
                name: row.name.into(),
                artist: row.art.into(),
                album: row.alb.into(),
                genre: UNCATEGORIZED.into(),
                secs: row.duration_secs,
                enabled: row.enabled,
                find: format!("{}\n{}\n{}", row.name, row.art, row.alb).to_lowercase(),
                ..Default::default()
            }
        })
    };
    Ok(((0..list.len()).map(song).collect(), list.cursor()))
}

pub struct Mine {
    pub search: Entity<Field>,
    view: View,
    sort: Sort,
    playlists: Vec<PlaylistListView>,
    songs: Vec<Song>,
    cursor: Option<TrackCursor>,
    pub shown: Shown,
    /// Chosen in the lists, or all of them.
    genre: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    genres: Vec<String>,
    artists: Vec<(String, usize)>,
    albums: Vec<(String, Option<String>)>,
    /// The songs in the list, and how long they play.
    found: Vec<usize>,
    secs: u64,
    pub active: Pane,
    extra: Extra,
    side: Rows,
    genre_rows: Rows,
    artist_rows: Rows,
    album_rows: Rows,
    track_rows: Rows,
    loaded: bool,
    reading: Option<Task<()>>,
    reading_views: Option<Task<()>>,
}

impl Mine {
    pub fn new(shown: Shown, cx: &mut Context<Browser>) -> Self {
        let mut this = Self {
            search: cx.new(|cx| Field::new(String::new(), art::GREEN, cx)),
            view: View::All,
            sort: Sort::default(),
            playlists: vec![],
            songs: vec![],
            cursor: None,
            shown,
            genre: None,
            artist: None,
            album: None,
            genres: vec![],
            artists: vec![],
            albums: vec![],
            found: vec![],
            secs: 0,
            active: Pane::Tracks,
            extra: Extra::default(),
            side: Rows::new(0, SIDE_ROW),
            genre_rows: Rows::new(0, ROW),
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
        let lists = self.shown.lists().to_vec();
        for pane in lists.into_iter().chain([Pane::Side, Pane::Tracks]) {
            let height = inside(self.area(pane), pane);
            self.rows_mut(pane).fit(height);
        }
    }

    /// One that was closed narrows nothing.
    pub fn lists_changed(&mut self) {
        let on = |pane| self.shown.lists().contains(&pane);
        let [genres, artists, albums] = [Pane::Genres, Pane::Artists, Pane::Albums].map(on);
        self.genre.take_if(|_| !genres);
        self.artist.take_if(|_| !artists);
        self.album.take_if(|_| !albums);
        if self.active != Pane::Tracks && !on(self.active) {
            self.active = Pane::Tracks;
        }
        self.fit(self.extra);
    }

    pub fn area(&self, pane: Pane) -> Area {
        self.extra.lists_at(pane, 82., self.shown.lists())
    }

    fn columns(&self) -> Vec<Column> {
        self.shown.columns(self.area(Pane::Tracks).2)
    }

    pub fn rows(&self, pane: Pane) -> &Rows {
        match pane {
            Pane::Side => &self.side,
            Pane::Genres => &self.genre_rows,
            Pane::Artists => &self.artist_rows,
            Pane::Albums => &self.album_rows,
            Pane::Tracks => &self.track_rows,
        }
    }

    pub fn rows_mut(&mut self, pane: Pane) -> &mut Rows {
        match pane {
            Pane::Side => &mut self.side,
            Pane::Genres => &mut self.genre_rows,
            Pane::Artists => &mut self.artist_rows,
            Pane::Albums => &mut self.album_rows,
            Pane::Tracks => &mut self.track_rows,
        }
    }

    pub fn len(&self, pane: Pane) -> usize {
        match pane {
            Pane::Side => VIEWS.len() + 2 + self.playlists.len(),
            Pane::Genres => self.genres.len() + 1,
            Pane::Artists => self.artists.len() + 1,
            Pane::Albums => self.albums.len() + 1,
            Pane::Tracks => self.found.len(),
        }
    }

    /// Works out the lists again, and keeps what was selected in them.
    fn arrange(&mut self, query: &str, ignore_the: bool) {
        let track = self.track_rows.selected.and_then(|row| self.song(row));
        let track = track.map(|song| song.uri.clone());
        let query = query.trim().to_lowercase();
        // Finding a genre would be a riddle while nothing shows it.
        let by_genre = self.shown.genres() && !query.is_empty();
        let found = |song: &&Song| {
            let genre = Some(&song.genre).filter(|genre| by_genre && *genre != UNCATEGORIZED);
            song.find.contains(&query)
                || genre.is_some_and(|genre| genre.to_lowercase().contains(&query))
        };
        let sorted = |name: &str| {
            let name = name.to_lowercase();
            match name.strip_prefix("the ") {
                Some(rest) if ignore_the => rest.to_owned(),
                _ => name,
            }
        };

        let all = self.songs.iter().filter(found);
        let genres: BTreeSet<_> = all.map(|song| song.genre.as_str()).collect();
        self.genre.take_if(|name| !genres.contains(name.as_str()));
        let mut genres: Vec<_> = genres.into_iter().map(str::to_owned).collect();
        // Those without one come first, as in Retune.
        genres.sort_by_cached_key(|name| (name != UNCATEGORIZED, name.to_lowercase()));
        let genre = &self.genre;
        let found =
            |song: &&Song| found(song) && genre.as_ref().is_none_or(|name| *name == song.genre);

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
        self.found = shown.map(|(at, _)| at).collect();
        self.secs = self.found.iter().map(|&at| self.songs[at].secs).sum();
        let place = |all: Vec<&str>, name: &Option<String>| match name {
            Some(name) => all.iter().position(|other| other == name).map(|at| at + 1),
            None => Some(0),
        };
        self.genre_rows.selected = place(genres.iter().map(String::as_str).collect(), &self.genre);
        self.artist_rows.selected = place(
            artists.iter().map(|(name, _)| name.as_str()).collect(),
            &self.artist,
        );
        self.album_rows.selected = place(
            albums.iter().map(|(name, _)| name.as_str()).collect(),
            &self.album,
        );
        self.genres = genres;
        self.artists = artists;
        self.albums = albums;
        self.track_rows.selected = track.and_then(|uri| {
            let mut found = self.found.iter();
            found.position(|&at| self.songs[at].uri == uri)
        });
    }

    #[cfg(test)]
    pub(super) fn test_rating(&self, id: u64) -> Option<u8> {
        self.songs
            .iter()
            .find(|song| song.id == Some(id))
            .map(|song| song.stars)
    }

    /// That a song was heard, which would take days.
    #[cfg(test)]
    pub fn pretend(&mut self, song: usize, plays: u32, stars: u8, last_played: u64) {
        let song = &mut self.songs[song];
        (song.plays, song.stars) = (plays, stars);
        song.last_played = Some(last_played);
    }

    fn song(&self, row: usize) -> Option<&Song> {
        self.found.get(row).map(|&at| &self.songs[at])
    }

    pub fn about(&self) -> Option<About> {
        let song = self.song(self.track_rows.selected?)?;
        Some(About {
            id: song.id,
            uri: song.uri.clone(),
            name: song.name.clone(),
            artist: song.artist.clone(),
            album: song.album.clone(),
            secs: song.secs,
        })
    }

    fn view_at(&self, row: usize) -> Option<View> {
        if let Some(view) = row.checked_sub(1).and_then(|row| VIEWS.get(row)) {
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
        let often = language::often();
        Some(match pane {
            Pane::Side => {
                let (name, color) = if row == 0 {
                    (format!("▾ {}", t!("my-music")), art::GOLD)
                } else if let Some(view) = VIEWS.get(row - 1) {
                    (format!("  {}", view.name()), art::GREEN)
                } else if row == VIEWS.len() + 1 {
                    (format!("▾ {}", t!("playlists")), art::GOLD)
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
            Pane::Genres => {
                let name = match row.checked_sub(1) {
                    None => {
                        let named = self.genres.iter().filter(|name| *name != UNCATEGORIZED);
                        t!("all-genres", count = named.count()).into()
                    }
                    Some(row) => match self.genres.get(row)?.as_str() {
                        UNCATEGORIZED => often.no_genre.clone(),
                        name => name.to_owned().into(),
                    },
                };
                green(vec![cell(name)])
            }
            Pane::Artists => match row.checked_sub(1) {
                None => {
                    let all: usize = self.artists.iter().map(|(_, count)| count).sum();
                    let name = t!("all-artists", count = self.artists.len());
                    green(vec![cell(name), cell(all.to_string())])
                }
                Some(row) => {
                    let (name, tracks) = self.artists.get(row)?;
                    green(vec![
                        cell(often.name_or_unknown(name)),
                        cell(tracks.to_string()),
                    ])
                }
            },
            Pane::Albums => match row.checked_sub(1) {
                None => {
                    let name = t!("all-albums", count = self.albums.len());
                    green(vec![cell(name), cell("")])
                }
                Some(row) => {
                    let (name, year) = self.albums.get(row)?;
                    let year = year.clone().unwrap_or_default();
                    green(vec![cell(often.name_or_unknown(name)), cell(year)])
                }
            },
            Pane::Tracks => {
                let song = self.song(row)?;
                let plays = match song.plays {
                    0 => String::new(),
                    plays => plays.to_string(),
                };
                let now = Local::now();
                let date = |at: Option<u64>| {
                    let at = at.and_then(|at| DateTime::from_timestamp(at as i64, 0));
                    let day = at.map(|at| often.day(at.with_timezone(&Local), now));
                    day.unwrap_or_default()
                };
                let number = |number: Option<u32>| number.map_or(String::new(), |n| n.to_string());
                let genre = match song.genre.as_str() {
                    UNCATEGORIZED => "",
                    name => name,
                };
                let columns = self.columns();
                let cells = columns.iter().map(|(heading, ..)| match heading {
                    Heading::Title => cell(song.name.clone()),
                    Heading::Artist => cell(often.name(&song.artist)),
                    Heading::Album => cell(often.name(&song.album)),
                    Heading::Genre => cell(genre.to_owned()),
                    Heading::Year => cell(song.year.clone().unwrap_or_default()),
                    Heading::Track => cell(number(song.track)),
                    Heading::Disc => cell(number(song.disc)),
                    Heading::Added => cell(date(song.added)),
                    Heading::Kind => cell(often.kind(&song.kind)),
                    Heading::Kbps => cell(number(song.kbps)),
                    Heading::Time => cell(minutes(song.secs)),
                    Heading::Plays => cell(plays.clone()),
                    Heading::Rating => Cell::Stars(song.stars),
                    Heading::LastPlayed => cell(date(song.last_played)),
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
        match (self.loaded, self.found.len()) {
            (false, _) => t!("loading"),
            (true, count) => tracks(count, self.secs),
        }
    }
}

pub fn choices() -> Vec<Choice> {
    vec![
        choice(Action::Play, t!("play-button")),
        choice(Action::Add, t!("add-button")),
        choice(Action::Columns, t!("columns-button")),
    ]
}

impl Browser {
    pub fn read_views(&mut self, cx: &mut Context<Self>) {
        let work = |on: Arc<Services>| async move { on.list_playlists(&[]).await };
        let then = |this: &mut Self, result, cx: &mut Context<Self>| match result {
            Ok(playlists) => {
                this.mine.playlists = playlists;
                this.select_view();
            }
            Err(error) => this.say(words(error), cx),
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

    pub(super) fn library_changed(&mut self, cx: &mut Context<Self>) {
        let Some(updates) = self
            .mine
            .cursor
            .as_mut()
            .and_then(|cursor| self.services.track_updates(cursor))
        else {
            self.read_songs(cx);
            return;
        };
        if updates.is_empty() {
            return;
        }
        // Every occurrence in a playlist shares the same activity.
        for song in &mut self.mine.songs {
            if let Some(update) = song.id.and_then(|id| updates.get(&id)) {
                song.enabled = update.enabled;
                song.plays = update.play_count;
                song.last_played = update.last_played_at;
                song.stars = update.rating.map_or(0, |rating| rating.stars);
            }
        }
        cx.notify();
    }

    pub fn read_songs(&mut self, cx: &mut Context<Self>) {
        self.mine.cursor = None;
        let (view, sort) = (self.mine.view.clone(), self.mine.sort);
        let work = move |on: Arc<Services>| async move { songs(&on, view, sort).await };
        let then = |this: &mut Self, result, cx: &mut Context<Self>| {
            this.mine.loaded = true;
            match result {
                Ok((songs, cursor)) => {
                    this.mine.cursor = cursor;
                    // Rows hold places in the old songs until they are arranged.
                    let track = this.mine.track_rows.selected;
                    let uri =
                        track.and_then(|row| this.mine.song(row).map(|song| song.uri.clone()));
                    this.mine.songs = songs;
                    this.mine.found.clear();
                    this.filter(cx);
                    this.mine.track_rows.selected = uri.and_then(|uri| {
                        let mut found = this.mine.found.iter();
                        found.position(|&at| this.mine.songs[at].uri == uri)
                    });
                }
                Err(error) => this.say(words(error), cx),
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
            return self.say(t!("playlist-not-shared"), cx);
        }
        let mine = &mut self.mine;
        mine.sort = view.sort();
        mine.view = view;
        (mine.genre, mine.artist, mine.album) = (None, None, None);
        mine.loaded = false;
        // Nothing of the last view may play as if it were this one.
        mine.found.clear();
        mine.songs.clear();
        mine.arrange("", false);
        mine.active = Pane::Tracks;
        mine.track_rows.selected = None;
        for pane in [Pane::Genres, Pane::Artists, Pane::Albums, Pane::Tracks] {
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
            Pane::Genres => {
                mine.genre = at.and_then(|row| mine.genres.get(row).cloned());
                (mine.artist, mine.album) = (None, None);
                mine.artist_rows.set_top(0, 0);
                mine.album_rows.set_top(0, 0);
            }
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
    pub fn sort_by(&mut self, heading: Heading, cx: &mut Context<Self>) {
        let column = match heading {
            Heading::Title => Some(SortColumn::Name),
            Heading::Artist => Some(SortColumn::Artist),
            Heading::Album => Some(SortColumn::Album),
            Heading::Genre => Some(SortColumn::Genre),
            Heading::Year => Some(SortColumn::ReleaseDate),
            Heading::Track => Some(SortColumn::Track),
            Heading::Disc => Some(SortColumn::Disc),
            Heading::Added => Some(SortColumn::Added),
            Heading::Kind => Some(SortColumn::Kind),
            Heading::Kbps => Some(SortColumn::Bitrate),
            Heading::Time => Some(SortColumn::Time),
            Heading::Plays => Some(SortColumn::Plays),
            Heading::Rating => Some(SortColumn::Rating),
            Heading::LastPlayed => Some(SortColumn::LastPlayed),
            _ => None,
        };
        let sort = &mut self.mine.sort;
        // Most played first is what someone looks for, but names start at A.
        use SortColumn::{Album, Artist, Disc, Genre, Kind, Name, Track};
        let up = matches!(
            column,
            None | Some(Name | Artist | Album | Genre | Kind | Track | Disc)
        );
        let first = !up;
        sort.desc = match sort.column == column {
            true => !sort.desc && column.is_some(),
            false => first,
        };
        sort.column = column;
        self.read_songs(cx);
    }

    pub fn act_mine(&mut self, action: Action, cx: &mut Context<Self>) {
        if action == Action::Columns {
            self.choosing = true;
            return cx.notify();
        }
        let mine = &self.mine;
        let chosen = match mine.active {
            Pane::Tracks => mine.track_rows.selected,
            _ => None,
        };
        let all = || {
            let songs = mine.found.iter().map(|&at| mine.songs[at].reference());
            songs.collect::<Vec<_>>()
        };
        if mine.found.is_empty() {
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

    pub fn mine_tab(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        const SIDE_COLUMNS: &[Column] = &[(Heading::Nothing, 92., false, 1.)];
        const GENRES: &[Column] = &[(Heading::Genre, 84., false, 1.)];
        const ARTISTS: &[Column] = &[
            (Heading::Artist, 103., false, 1.),
            (Heading::Tracks, 40., true, 0.),
        ];
        const ALBUMS: &[Column] = &[
            (Heading::Album, 110., false, 1.),
            (Heading::Year, 34., true, 0.),
        ];
        let (left, top, width, height) = SEARCH;
        let search = (left, top, width + self.extra.width, height);
        let lists = self.mine.shown.lists().iter().map(|&pane| {
            let columns = match pane {
                Pane::Genres => GENRES,
                Pane::Artists => ARTISTS,
                _ => ALBUMS,
            };
            self.table(pane, columns, cx)
        });
        let lists: Vec<_> = lists.collect();
        div()
            .child(field(search, &self.mine.search))
            .child(self.table(Pane::Side, SIDE_COLUMNS, cx))
            .children(lists)
            .child(self.table(Pane::Tracks, self.mine.columns(), cx))
            .child(self.bottom(window, cx))
    }
}
