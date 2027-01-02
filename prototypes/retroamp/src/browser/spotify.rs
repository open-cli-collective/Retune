//! The SPOTIFY tab: connecting, searching, and the pages of artists and albums.
use super::{
    cell, choice, columns::Heading, inside, Action, Browser, Cell, Choice, Column, Extra, Pane,
    Row, Tab, HEIGHT, SIDE_ROW, WIDTH,
};
use crate::{
    art,
    field::{field, Field},
    info::About,
    label::{labelled, lit, width_of, width_of_lit},
    language::{self, t},
    player::{minutes, place, text, Area},
    playlist::tracks,
    rows::Rows,
    words::words,
};
use gpui::{prelude::*, rgb, ClipboardItem, Context, Div, Entity, Task, Window};
#[cfg(test)]
use retune_app::api::SearchResults;
use retune_app::api::{
    AlbumPageView, ArtistAlbumsPage, ConnectionState, PlaybackBackend, SearchAlbum, SearchArtist,
    Services, SettingsPatch, SpotifyChange, SpotifyHistory, SpotifyMembershipChange,
    SpotifyReleases, SpotifySearch, SpotifyTracks, SpotifyUpdate, TrackRef, UserMessage,
    SPOTIFY_APPS_PAGE, SPOTIFY_REDIRECT_URI,
};
use std::{collections::HashMap, sync::Arc, time::Duration};

const SEARCH: Area = (140., 16., 196., 14.);
const SEARCH_BUTTON: Area = (339., 16., 54., 14.);
const BACK: Area = (103., 38., 40., 12.);
/// What belongs to the artist or album in view, and not to the selected line. At
/// least that wide.
pub const PAGE_BUTTON: Area = (162., 89., 62., 14.);
pub const OPEN_SITE: Area = (72., 98., 86., 14.);
pub const COPY_ADDRESS: Area = (162., 98., 86., 14.);
pub const PASTE: Area = (266., 140., 44., 14.);
pub const CONNECT: Area = (72., 176., 86., 14.);
pub const ALLOW: Area = (110., 130., 86., 14.);
pub const LATER: Area = (204., 130., 86., 14.);
/// Covers are a few hundred kilobytes at most.
const COVER_LIMIT: usize = 8 << 20;

const ARTISTS: &[Column] = &[(Heading::Artists, 143., false, 1.)];
const ALBUMS: &[Column] = &[
    (Heading::Albums, 110., false, 1.),
    (Heading::Year, 34., true, 0.),
];
const TRACKS: &[Column] = &[
    (Heading::Tracks, 106., false, 2.),
    (Heading::Artist, 62., false, 1.),
    (Heading::Album, 86., false, 1.),
    (Heading::Time, 36., true, 0.),
];
const RELEASES: &[Column] = &[
    (Heading::Release, 164., false, 1.),
    (Heading::Type, 50., false, 0.),
    (Heading::Year, 34., true, 0.),
    (Heading::Tracks, 42., true, 0.),
];
const ALBUM: &[Column] = &[
    (Heading::Number, 20., true, 0.),
    (Heading::Title, 156., false, 1.),
    (Heading::Time, 34., true, 0.),
    (Heading::Rating, 44., false, 0.),
    (Heading::Nothing, 36., false, 0.),
];

/// What a search found so far.
struct Found {
    search: SpotifySearch,
    active: Pane,
    artists: Rows,
    albums: Rows,
    tracks: Rows,
}

struct Artist {
    id: String,
    name: String,
    picture: Option<Arc<art::Picture>>,
    releases: SpotifyReleases,
    rows: Rows,
    reading: Option<Task<()>>,
    artwork: Option<Task<()>>,
}

impl Artist {
    fn show(&mut self, offset: u32, page: ArtistAlbumsPage) {
        self.releases.finish(offset, Some(page));
        let first = (!self.releases.albums().is_empty()).then_some(0);
        self.rows.selected = self.rows.selected.or(first);
    }
}

struct Album {
    uri: String,
    name: String,
    picture: Option<Arc<art::Picture>>,
    view: Option<AlbumPageView>,
    changes: Vec<SpotifyUpdate>,
    rows: Rows,
    reading: Option<Task<()>>,
    artwork: Option<Task<()>>,
}

impl Album {
    fn new(uri: String, name: String, area: Area) -> Self {
        Self {
            uri,
            name,
            picture: None,
            view: None,
            changes: vec![],
            rows: super::rows(area),
            reading: None,
            artwork: None,
        }
    }

    // Dropping the old GPUI task retires its response handler. Cover art
    // belongs to the page and can still arrive after a membership refresh.
    fn replace_read(&mut self, reading: Task<()>) {
        self.reading = Some(reading);
    }
}

enum Page {
    Artist(Artist),
    Album(Album),
}

pub struct Spotify {
    pub search: Entity<Field>,
    pub client_id: Entity<Field>,
    /// Unknown until it has been read from disk.
    connection: Option<ConnectionState>,
    /// The browser is open, and this waits for an answer.
    waiting: bool,
    /// Someone who does not want to play yet can still look around.
    later: bool,
    pub following: Arc<[SearchArtist]>,
    extra: Extra,
    side: Rows,
    found: Option<Found>,
    /// Opened on top of the search. BACK closes the last.
    history: SpotifyHistory<Page>,
    searching: Option<Task<()>>,
    pub reading_following: Option<Task<()>>,
    editing: HashMap<String, Task<()>>,
    pending_follows: HashMap<String, (bool, Task<()>)>,
    reading_connection: Option<Task<()>>,
}

#[derive(Debug, PartialEq)]
pub enum Screen {
    Loading,
    Connect,
    Allow,
    Browse,
}

impl Spotify {
    pub fn new(client_id: String, cx: &mut Context<Browser>) -> Self {
        Self {
            search: cx.new(|cx| Field::new(String::new(), art::AMBER, cx)),
            client_id: cx.new(|cx| Field::new(client_id, art::AMBER, cx)),
            connection: None,
            waiting: false,
            later: false,
            following: Arc::new([]),
            extra: Extra::default(),
            side: Rows::new(19, SIDE_ROW),
            found: None,
            history: SpotifyHistory::default(),
            searching: None,
            reading_following: None,
            editing: HashMap::new(),
            pending_follows: HashMap::new(),
            reading_connection: None,
        }
    }

    pub fn screen(&self, backend: PlaybackBackend) -> Screen {
        match &self.connection {
            None => Screen::Loading,
            Some(to) if !to.connected => Screen::Connect,
            Some(to) if to.needs_playback_permission(backend) && !self.later => Screen::Allow,
            Some(_) => Screen::Browse,
        }
    }

    pub fn rows(&self, pane: Pane) -> Option<&Rows> {
        match (pane, self.history.pages().last(), &self.found) {
            (Pane::Side, _, _) => Some(&self.side),
            (Pane::Tracks, Some(Page::Artist(artist)), _) => Some(&artist.rows),
            (Pane::Tracks, Some(Page::Album(album)), _) => Some(&album.rows),
            (Pane::Artists, None, Some(found)) => Some(&found.artists),
            (Pane::Albums, None, Some(found)) => Some(&found.albums),
            (Pane::Tracks, None, Some(found)) => Some(&found.tracks),
            _ => None,
        }
    }

    pub fn rows_mut(&mut self, pane: Pane) -> Option<&mut Rows> {
        match (pane, self.history.pages_mut().last_mut(), &mut self.found) {
            (Pane::Side, _, _) => Some(&mut self.side),
            (Pane::Tracks, Some(Page::Artist(artist)), _) => Some(&mut artist.rows),
            (Pane::Tracks, Some(Page::Album(album)), _) => Some(&mut album.rows),
            (Pane::Artists, None, Some(found)) => Some(&mut found.artists),
            (Pane::Albums, None, Some(found)) => Some(&mut found.albums),
            (Pane::Tracks, None, Some(found)) => Some(&mut found.tracks),
            _ => None,
        }
    }

    pub fn len(&self, pane: Pane) -> usize {
        let following = self.following.len().max(usize::from(self.needs_follow()));
        match (pane, self.history.pages().last(), &self.found) {
            (Pane::Side, _, _) => self.history.recent().len() + 2 + following,
            (Pane::Tracks, Some(Page::Artist(artist)), _) => artist.releases.albums().len(),
            (Pane::Tracks, Some(Page::Album(album)), _) => {
                album.view.as_ref().map_or(0, |view| view.tracks.len())
            }
            (Pane::Artists, None, Some(found)) => found.search.results().artists.items.len(),
            (Pane::Albums, None, Some(found)) => found.search.results().albums.items.len(),
            (Pane::Tracks, None, Some(found)) => found.search.results().tracks.items.len(),
            _ => 0,
        }
    }

    pub fn area(&self, pane: Pane) -> Area {
        match (pane, self.history.pages().is_empty()) {
            (Pane::Tracks, false) => self.page_area(),
            _ => self.found_area(pane),
        }
    }

    fn found_area(&self, pane: Pane) -> Area {
        self.extra
            .lists_at(pane, 72., &[Pane::Artists, Pane::Albums])
    }

    /// The list of an artist or an album.
    fn page_area(&self) -> Area {
        let extra = self.extra;
        (
            103. + extra.side(),
            111.,
            290. + extra.lists(),
            129. + extra.height,
        )
    }

    /// Also what is behind the page in view.
    pub fn fit(&mut self, extra: Extra) {
        self.extra = extra;
        let height = |pane| inside(self.found_area(pane), pane);
        let [side, artists, albums, tracks] =
            [Pane::Side, Pane::Artists, Pane::Albums, Pane::Tracks].map(height);
        let page = inside(self.page_area(), Pane::Tracks);
        self.side.fit(side);
        if let Some(found) = &mut self.found {
            found.artists.fit(artists);
            found.albums.fit(albums);
            found.tracks.fit(tracks);
        }
        for opened in self.history.pages_mut() {
            match opened {
                Page::Artist(artist) => artist.rows.fit(page),
                Page::Album(album) => album.rows.fit(page),
            }
        }
    }

    pub fn active(&self) -> Pane {
        match (&self.found, self.history.pages().is_empty()) {
            (Some(found), true) => found.active,
            _ => Pane::Tracks,
        }
    }

    /// The bottom row is about one line, so only one list has a selection.
    pub fn set_active(&mut self, active: Pane) {
        if let (Some(found), true) = (&mut self.found, self.history.pages().is_empty()) {
            found.active = active;
            for (pane, rows) in [
                (Pane::Artists, &mut found.artists),
                (Pane::Albums, &mut found.albums),
                (Pane::Tracks, &mut found.tracks),
            ] {
                if pane != active {
                    rows.selected = None;
                }
            }
        }
    }

    fn selected(&self) -> Option<usize> {
        self.rows(self.active())?.selected
    }

    /// An account that was connected before Retune asked for this.
    fn needs_follow(&self) -> bool {
        let missing = self.connection.iter().flat_map(|to| &to.missing_scopes);
        missing
            .into_iter()
            .any(|scope| scope.starts_with("user-follow-"))
    }

    fn follows(&self, id: &str) -> bool {
        self.following.iter().any(|artist| artist.id == id)
    }

    /// The artist that FOLLOW is about.
    fn artist(&self) -> Option<(String, String)> {
        if let Some(Page::Artist(artist)) = self.history.pages().last() {
            return Some((artist.id.clone(), artist.name.clone()));
        }
        let found = self
            .found
            .as_ref()
            .filter(|_| self.history.pages().is_empty())?;
        let row = found.artists.selected?;
        let artist = found.search.results().artists.items.get(row)?;
        Some((artist.id.clone(), artist.name.clone()))
    }

    /// The album that the selected line is.
    fn album(&self) -> Option<&SearchAlbum> {
        let row = self.selected()?;
        match (self.history.pages().last(), &self.found) {
            (Some(Page::Artist(artist)), _) => artist.releases.albums().get(row),
            (None, Some(found)) if found.active == Pane::Albums => {
                found.search.results().albums.items.get(row)
            }
            _ => None,
        }
    }

    /// The selected track. Where it is in the library is for that to say.
    pub fn about(&self) -> Option<About> {
        let row = self.selected()?;
        match (self.history.pages().last(), &self.found) {
            (Some(Page::Album(album)), _) => {
                let view = album.view.as_ref()?;
                let track = view.tracks.get(row)?;
                Some(About {
                    id: track.track_id,
                    uri: track.uri.clone(),
                    name: track.name.clone(),
                    artist: view.artist.clone(),
                    album: view.name.clone(),
                    secs: track.duration_secs,
                })
            }
            (None, Some(found)) if found.active == Pane::Tracks => {
                let track = found.search.results().tracks.items.get(row)?;
                Some(About {
                    id: None,
                    uri: track.uri.clone(),
                    name: track.name.clone(),
                    artist: track.artist.clone(),
                    album: track.alb.clone(),
                    secs: track.duration_secs,
                })
            }
            _ => None,
        }
    }

    fn follow_choice(&self, id: &str) -> Choice {
        let following = self
            .pending_follows
            .get(id)
            .map_or_else(|| self.follows(id), |(following, _)| *following);
        let (label, light) = match following {
            true => (t!("following-switch"), art::AMBER),
            false => (t!("follow-switch"), art::AMBER_DIM),
        };
        Choice {
            action: Action::Follow,
            label,
            light: Some(light),
        }
    }

    /// The offset of what MORE reads.
    fn next(&self) -> Option<u32> {
        match (self.history.pages().last(), &self.found) {
            (Some(Page::Artist(artist)), _) => {
                if artist.releases.loading() {
                    None
                } else {
                    artist.releases.next_offset()
                }
            }
            (None, Some(found)) => match found.active {
                Pane::Artists => found.search.results().artists.next_offset,
                Pane::Albums => found.search.results().albums.next_offset,
                _ => found.search.results().tracks.next_offset,
            },
            _ => None,
        }
    }

    pub fn choices(&self) -> Vec<Choice> {
        let mut choices = vec![];
        let row = self.selected();
        if let Some(album) = self.album() {
            choices.push(choice(Action::Open, t!("open-button")));
            choices.push(choice(Action::Play, t!("play-button")));
            choices.push(choice(Action::Add, t!("add-button")));
            // Taking it out again is on its page, which knows exactly.
            if !album.in_library && !self.editing.contains_key(&album.uri) {
                choices.push(choice(Action::Save, t!("save-album-button")));
            }
        } else if let (Some(Page::Album(album)), Some(row)) = (self.history.pages().last(), row) {
            choices.push(choice(Action::Play, t!("play-button")));
            choices.push(choice(Action::Add, t!("add-button")));
            let track = album
                .view
                .as_ref()
                .filter(|view| {
                    view.tracks
                        .get(row)
                        .is_some_and(|track| !self.editing.contains_key(&track.uri))
                })
                .and_then(|view| SpotifyTracks::Album(&view.tracks).save_target(row));
            choices.extend(track.map(|save| {
                let label = match save {
                    false => t!("remove-track-button"),
                    true => t!("save-track-button"),
                };
                choice(Action::Save, label)
            }));
        } else if let (true, Some(found), Some(row)) =
            (self.history.pages().is_empty(), &self.found, row)
        {
            if found.active == Pane::Artists {
                choices.push(choice(Action::Open, t!("open-artist-button")));
                let artist = found.search.results().artists.items.get(row);
                choices.extend(artist.map(|artist| self.follow_choice(&artist.id)));
            } else if let Some(track) = found.search.results().tracks.items.get(row) {
                choices.push(choice(Action::Play, t!("play-button")));
                choices.push(choice(Action::Add, t!("add-button")));
                if !self.editing.contains_key(&track.uri)
                    && SpotifyTracks::Search(&found.search.results().tracks.items)
                        .save_target(row)
                        .is_some()
                {
                    choices.push(choice(Action::Save, t!("save-track-button")));
                }
                if track.album_uri.is_some() {
                    choices.push(choice(Action::Open, t!("open-album-button")));
                }
            }
        }
        if self.next().is_some() {
            choices.push(choice(Action::More, t!("more-button")));
        }
        choices
    }

    pub fn info(&self) -> String {
        if self.waiting {
            return t!("says-waiting-for-browser");
        }
        if self.searching.is_some() {
            return t!("says-searching");
        }
        match (self.history.pages().last(), &self.found) {
            (Some(Page::Artist(artist)), _) => {
                match (artist.releases.total(), artist.releases.next_offset()) {
                    (None, _) => t!("loading"),
                    (Some(total), Some(_)) => {
                        t!(
                            "some-releases",
                            shown = artist.releases.albums().len(),
                            count = total
                        )
                    }
                    _ => String::new(),
                }
            }
            (Some(Page::Album(album)), _) if album.view.is_none() => t!("loading"),
            (None, Some(found)) => {
                let results = found.search.results();
                match found.active {
                    Pane::Artists => {
                        let (shown, all) = (results.artists.items.len(), results.artists.total);
                        t!("some-artists", shown = shown, count = all)
                    }
                    Pane::Albums => {
                        let (shown, all) = (results.albums.items.len(), results.albums.total);
                        t!("some-albums", shown = shown, count = all)
                    }
                    _ => {
                        let (shown, all) = (results.tracks.items.len(), results.tracks.total);
                        t!("some-tracks", shown = shown, count = all)
                    }
                }
            }
            _ => String::new(),
        }
    }

    pub fn row(&self, pane: Pane, row: usize, playing: Option<&str>) -> Option<Row> {
        let often = language::often();
        let mine = |mine| if mine { art::GREEN } else { art::AMBER };
        let album = |album: &SearchAlbum| {
            let kind = album.album_type.as_deref().unwrap_or_default();
            let year = album.year.clone().unwrap_or_default();
            (
                cell(album.name.clone()),
                cell(often.release(kind)),
                cell(year),
            )
        };
        let (cells, color) = match (pane, self.history.pages().last(), &self.found) {
            (Pane::Side, _, _) => {
                let after = row.checked_sub(self.history.recent().len() + 1);
                let (name, color) = match (row, after) {
                    (0, _) => (format!("▾ {}", t!("searches")), art::BRIGHT),
                    (_, Some(0)) => (format!("▾ {}", t!("following")), art::BRIGHT),
                    (_, Some(_)) if self.needs_follow() => {
                        (format!("  {}", t!("connect-again")), art::GOLD)
                    }
                    (_, Some(row)) => {
                        let artist = self.following.get(row - 1)?;
                        (format!("  {}", artist.name), art::AMBER)
                    }
                    (row, None) => (
                        format!("  {}", self.history.recent().get(row - 1)?),
                        art::AMBER,
                    ),
                };
                (vec![cell(name)], color)
            }
            (_, Some(Page::Artist(artist)), _) => {
                let release = artist.releases.albums().get(row)?;
                let (name, kind, year) = album(release);
                let tracks = cell(release.track_count.to_string());
                (vec![name, kind, year, tracks], mine(release.in_library))
            }
            (_, Some(Page::Album(album)), _) => {
                let track = album.view.as_ref()?.tracks.get(row)?;
                let number = track.track_no.map_or(row + 1, |number| number as usize);
                let known = track.track_id.is_some();
                let stars = track.rating.as_ref().map_or(0, |rating| rating.stars);
                let cells = vec![
                    cell(number.to_string()),
                    cell(track.name.clone()),
                    cell(minutes(track.duration_secs)),
                    // Only what is in the library can be rated.
                    match known {
                        true => Cell::Stars(stars),
                        false => cell(""),
                    },
                    match known {
                        true => cell(often.saved.clone()),
                        false => cell(""),
                    },
                ];
                let color = match playing == Some(track.uri.as_str()) {
                    true => art::WHITE,
                    false => mine(known),
                };
                (cells, color)
            }
            (Pane::Artists, None, Some(found)) => {
                let artist = found.search.results().artists.items.get(row)?;
                (vec![cell(artist.name.clone())], art::AMBER)
            }
            (Pane::Albums, None, Some(found)) => {
                let release = found.search.results().albums.items.get(row)?;
                let (name, _, year) = album(release);
                (vec![name, year], mine(release.in_library))
            }
            (Pane::Tracks, None, Some(found)) => {
                let track = found.search.results().tracks.items.get(row)?;
                let cells = vec![
                    cell(track.name.clone()),
                    cell(track.artist.clone()),
                    cell(track.alb.clone()),
                    cell(minutes(track.duration_secs)),
                ];
                let color = match playing == Some(track.uri.as_str()) {
                    true => art::WHITE,
                    false => mine(track.in_library),
                };
                (cells, color)
            }
            _ => return None,
        };
        Some(Row { cells, color })
    }

    /// Highlights what is in view, if the side list has it.
    fn select_side(&mut self) {
        let artist = self.history.pages().iter().find_map(|page| match page {
            Page::Artist(artist) => Some(&artist.id),
            Page::Album(_) => None,
        });
        let followed = artist.and_then(|id| self.following.iter().position(|to| to.id == *id));
        let query = self.found.as_ref().map(|found| found.search.query());
        self.side.selected = match (followed, query) {
            (Some(row), _) => Some(self.history.recent().len() + 2 + row),
            (None, Some(query)) => {
                let row = self
                    .history
                    .recent()
                    .iter()
                    .position(|other| other == query);
                row.map(|row| row + 1)
            }
            _ => None,
        };
    }

    fn artist_page(&mut self, id: &str) -> Option<&mut Artist> {
        self.history
            .pages_mut()
            .iter_mut()
            .find_map(|page| match page {
                Page::Artist(artist) if artist.id == id => Some(artist),
                _ => None,
            })
    }

    fn album_page(&mut self, uri: &str) -> Option<&mut Album> {
        self.history
            .pages_mut()
            .iter_mut()
            .find_map(|page| match page {
                Page::Album(album) if album.uri == uri => Some(album),
                _ => None,
            })
    }

    fn mark_album(&mut self, uri: &str, saved: bool) {
        if let Some(found) = &mut self.found {
            found.search.mark_album(uri, saved);
        }
        for page in self.history.pages_mut() {
            if let Page::Artist(artist) = page {
                artist.releases.mark_album(uri, saved);
            } else if let Page::Album(album) = page {
                if let Some(view) = album.view.as_mut().filter(|view| view.uri == uri) {
                    view.saved_album = saved;
                }
            }
        }
    }

    fn mark_track(&mut self, uri: &str, saved: bool) {
        if let Some(found) = &mut self.found {
            found.search.mark_track(uri, saved);
        }
        for page in self.history.pages_mut() {
            if let Page::Album(Album {
                view: Some(view), ..
            }) = page
            {
                for track in &mut view.tracks {
                    if track.uri == uri {
                        track.saved_individually = saved;
                    }
                }
            }
        }
    }
}

async fn cover(url: String) -> Result<Option<art::Picture>, UserMessage> {
    let load = async {
        let client = reqwest::Client::builder().timeout(Duration::from_secs(20));
        let mut answer = client.build()?.get(url).send().await?.error_for_status()?;
        let mut bytes = Vec::new();
        while let Some(part) = answer.chunk().await? {
            bytes.extend_from_slice(&part);
            if bytes.len() > COVER_LIMIT {
                return Ok(None);
            }
        }
        Ok::<_, reqwest::Error>(Some(bytes))
    };
    let Some(bytes) = load.await.map_err(|error| error.to_string())? else {
        return Ok(None);
    };
    retune_app::tasks::spawn_blocking(move || art::Picture::read(&bytes))
        .await
        .map_err(|error| error.to_string().into())
}

async fn album_tracks(on: Arc<Services>, uri: String) -> Result<Vec<TrackRef>, UserMessage> {
    let album = on.spotify_album(&uri).await?;
    let tracks = album.tracks.into_iter().map(|track| track.uri);
    Ok(tracks.map(TrackRef::Uri).collect())
}

impl Browser {
    pub fn screen(&self) -> Screen {
        self.spotify
            .screen(self.services.settings().playback_backend)
    }

    pub fn read_connection(&mut self, cx: &mut Context<Self>) {
        let work = |on: Arc<Services>| async move { on.connection().await };
        let then = |this: &mut Self, result, cx: &mut Context<Self>| match result {
            Ok(connection) => this.connection_changed(connection, cx),
            Err(error) => this.say(words(error), cx),
        };
        self.spotify.reading_connection = Some(self.ask(work, then, cx));
    }

    pub fn connection_changed(&mut self, connection: ConnectionState, cx: &mut Context<Self>) {
        let spotify = &mut self.spotify;
        // An older answer must not replace this.
        spotify.reading_connection = None;
        if spotify
            .connection
            .as_ref()
            .is_some_and(|old| old.session_revision > connection.session_revision)
        {
            return;
        }
        let replaced = spotify
            .connection
            .as_ref()
            .is_some_and(|old| old.session_revision != connection.session_revision);
        let connected = connection.connected;
        spotify.connection = Some(connection);
        spotify.waiting = false;
        spotify.reading_following = None;
        if !connected || replaced {
            // Another account has other results.
            spotify.following = Arc::new([]);
            spotify.found = None;
            spotify.history.disconnect();
            spotify.editing.clear();
            spotify.pending_follows.clear();
            spotify.side.selected = None;
            spotify.search.update(cx, |field, cx| field.set("", cx));
            spotify.searching = None;
        }
        if connected {
            self.look_at_spotify(cx);
        }
        cx.notify();
    }

    /// Someone pressed play, so this cannot wait any longer.
    pub fn ask_to_allow(&mut self) {
        self.spotify.later = false;
    }

    /// Asking Spotify counts against the quota, so not before the tab is seen.
    pub fn look_at_spotify(&mut self, cx: &mut Context<Self>) {
        let connected = self.spotify.connection.as_ref();
        let connected = connected.is_some_and(|to| to.connected);
        if self.tab == Tab::Spotify && connected && self.spotify.reading_following.is_none() {
            self.read_following(cx);
        }
    }

    fn read_following(&mut self, cx: &mut Context<Self>) {
        if self.spotify.needs_follow() {
            return;
        }
        let work = |on: Arc<Services>| async move { on.followed_artists().await };
        let then = |this: &mut Self, result, cx: &mut Context<Self>| match result {
            Ok(following) => {
                this.spotify.following = following;
                this.spotify.select_side();
            }
            Err(error) => {
                // The next look at the tab tries again.
                this.spotify.reading_following = None;
                this.say(words(error), cx);
            }
        };
        self.spotify.reading_following = Some(self.ask(work, then, cx));
    }

    pub fn connect(&mut self, cx: &mut Context<Self>) {
        let client_id = self.spotify.client_id.read(cx).text().trim().to_owned();
        if client_id.is_empty() {
            return self.say(t!("says-paste-id-first"), cx);
        }
        let known = self.services.settings().spotify_client_id == client_id;
        let work = move |on: Arc<Services>| async move {
            if !known {
                let patch = SettingsPatch {
                    spotify_client_id: Some(client_id),
                    ..Default::default()
                };
                on.update_settings(patch).await?;
            }
            on.connect_spotify().await
        };
        self.wait_for_browser(work, cx);
    }

    fn allow(&mut self, cx: &mut Context<Self>) {
        let work = |on: Arc<Services>| async move { on.authorize_spotify_playback().await };
        self.wait_for_browser(work, cx);
    }

    fn wait_for_browser<F>(&mut self, work: impl FnOnce(Arc<Services>) -> F, cx: &mut Context<Self>)
    where
        F: std::future::Future<Output = Result<(), UserMessage>> + Send + 'static,
    {
        self.spotify.waiting = true;
        let then = |this: &mut Self, result: Result<(), UserMessage>, cx: &mut Context<Self>| {
            this.spotify.waiting = false;
            if let Err(error) = result {
                this.say(words(error), cx);
            }
            this.read_connection(cx);
        };
        self.ask(work, then, cx).detach();
        cx.notify();
    }

    pub fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.spotify.search.read(cx).text().trim().to_owned();
        if query.is_empty() {
            return self.say(t!("says-type-first"), cx);
        }
        let Some(request) = self.spotify.history.begin(&query) else {
            return;
        };
        let work = move |on: Arc<Services>| async move { on.search_spotify(&query, 0).await };
        let then = move |this: &mut Self, result, cx: &mut Context<Self>| {
            this.spotify.searching = None;
            match this.spotify.history.finish(request, result) {
                Some(Ok(search)) => this.display_search(search),
                Some(Err(error)) => this.say(words(error), cx),
                None => {}
            }
        };
        self.spotify.searching = Some(self.ask(work, then, cx));
        cx.notify();
    }

    #[cfg(test)]
    pub fn show_results(&mut self, query: String, results: SearchResults) {
        let request = self.spotify.history.begin(&query).unwrap();
        let search = self
            .spotify
            .history
            .finish(request, Ok(results))
            .unwrap()
            .unwrap();
        self.display_search(search);
    }

    fn display_search(&mut self, search: SpotifySearch) {
        let spotify = &mut self.spotify;
        let results = search.results();
        let rows = |pane| super::rows(spotify.area(pane));
        let mut found = Found {
            active: match (&results.artists.items[..], &results.tracks.items[..]) {
                ([_, ..], _) => Pane::Artists,
                (_, [_, ..]) => Pane::Tracks,
                _ => Pane::Albums,
            },
            search,
            artists: rows(Pane::Artists),
            albums: rows(Pane::Albums),
            tracks: rows(Pane::Tracks),
        };
        if !found.search.results().artists.items.is_empty() {
            found.artists.selected = Some(0);
        }
        spotify.found = Some(found);
        spotify.select_side();
    }

    fn more(&mut self, cx: &mut Context<Self>) {
        let Some(offset) = self.spotify.next() else {
            return;
        };
        if let Some(Page::Artist(artist)) = self.spotify.history.pages().last() {
            let id = artist.id.clone();
            return self.read_albums(id, cx);
        }
        // A second click before the answer would read the same part again.
        if self.spotify.searching.is_some() {
            return;
        }
        let Some(found) = &self.spotify.found else {
            return;
        };
        let Some(request) = found.search.page(offset) else {
            return;
        };
        let work = move |on: Arc<Services>| async move {
            on.search_spotify(request.query(), request.offset())
                .await
                .map(|page| (request, page))
        };
        let then = move |this: &mut Self, result, cx: &mut Context<Self>| {
            this.spotify.searching = None;
            match (result, &mut this.spotify.found) {
                (Ok((request, page)), Some(found)) => found.search.receive(request, page),
                (Err(error), _) => this.say(words(error), cx),
                _ => {}
            }
        };
        self.spotify.searching = Some(self.ask(work, then, cx));
        cx.notify();
    }

    pub fn choose_side(&mut self, row: usize, cx: &mut Context<Self>) {
        let searches = self.spotify.history.recent().len();
        if (1..=searches).contains(&row) {
            let query = self.spotify.history.recent()[row - 1].clone();
            let search = self.spotify.search.clone();
            search.update(cx, |search, cx| search.set(&query, cx));
            if row == 1 {
                self.spotify.history.home();
                self.spotify.searching = None;
                self.spotify.select_side();
                return cx.notify();
            }
            self.search(cx);
        } else if row > searches + 1 {
            if self.spotify.needs_follow() {
                return self.connect(cx);
            }
            let artist = self.spotify.following.get(row - searches - 2).cloned();
            if let Some(artist) = artist {
                self.spotify.history.home();
                self.spotify.searching = None;
                self.open_artist(artist, cx);
            }
        }
    }

    fn open_artist(&mut self, artist: SearchArtist, cx: &mut Context<Self>) {
        let SearchArtist {
            id,
            name,
            image_url,
            ..
        } = artist;
        let mut page = Artist {
            id: id.clone(),
            name,
            picture: None,
            releases: SpotifyReleases::default(),
            rows: super::rows(self.spotify.page_area()),
            reading: None,
            artwork: None,
        };
        if let Some(url) = image_url {
            let (work, id) = (move |_| cover(url), id.clone());
            let then = move |this: &mut Self,
                             result: Result<Option<_>, UserMessage>,
                             _: &mut Context<Self>| {
                // A page without its picture is still worth reading.
                if let (Ok(Some(picture)), Some(page)) = (result, this.spotify.artist_page(&id)) {
                    page.picture = Some(Arc::new(picture));
                }
            };
            page.artwork = Some(self.ask(work, then, cx));
        }
        self.spotify.searching = None;
        self.spotify.history.open(Page::Artist(page));
        self.spotify.select_side();
        self.read_albums(id, cx);
        cx.notify();
    }

    fn read_albums(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(offset) = self
            .spotify
            .artist_page(&id)
            .and_then(|page| page.releases.begin())
        else {
            return;
        };
        let (asked, to) = (id.clone(), id.clone());
        let work =
            move |on: Arc<Services>| async move { on.spotify_artist_albums(&asked, offset).await };
        let then = move |this: &mut Self, result, cx: &mut Context<Self>| {
            let Some(page) = this.spotify.artist_page(&to) else {
                return;
            };
            match result {
                Ok(albums) => page.show(offset, albums),
                Err(error) => {
                    page.releases.finish(offset, None);
                    this.say(words(error), cx);
                }
            }
        };
        let reading = self.ask(work, then, cx);
        if let Some(page) = self.spotify.artist_page(&id) {
            page.reading = Some(reading);
        }
        cx.notify();
    }

    fn open_album(
        &mut self,
        uri: String,
        name: String,
        image: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let mut page = Album::new(uri.clone(), name, self.spotify.page_area());
        if let Some(url) = image {
            let (work, uri) = (move |_| cover(url), uri.clone());
            let then = move |this: &mut Self,
                             result: Result<Option<_>, UserMessage>,
                             _: &mut Context<Self>| {
                if let (Ok(Some(picture)), Some(page)) = (result, this.spotify.album_page(&uri)) {
                    page.picture = Some(Arc::new(picture));
                }
            };
            page.artwork = Some(self.ask(work, then, cx));
        }
        self.spotify.searching = None;
        self.spotify.history.open(Page::Album(page));
        self.read_album(uri, cx);
        cx.notify();
    }

    fn read_album(&mut self, uri: String, cx: &mut Context<Self>) {
        let (asked, to) = (uri.clone(), uri.clone());
        let work = move |on: Arc<Services>| async move { on.spotify_album(&asked).await };
        let then = move |this: &mut Self, result, cx: &mut Context<Self>| match result {
            Ok(mut view) => {
                let Some(album) = this.spotify.album_page(&to) else {
                    return;
                };
                album.reading = None;
                let changed = std::mem::take(&mut album.changes);
                if changed
                    .iter()
                    .any(|update| update.apply_to_album(&mut view))
                {
                    this.read_album(to, cx);
                } else {
                    this.show_album(&to, view);
                }
            }
            Err(error) => {
                if let Some(album) = this.spotify.album_page(&to) {
                    album.reading = None;
                    album.changes.clear();
                }
                this.say(words(error), cx)
            }
        };
        let reading = self.ask(work, then, cx);
        if let Some(page) = self.spotify.album_page(&uri) {
            page.replace_read(reading);
        }
    }

    /// Spotify answers nobody in a test, and says so whenever it likes.
    #[cfg(test)]
    pub fn forget_what_was_asked(&mut self) {
        self.spotify.reading_following = None;
        self.spotify.reading_connection = None;
        for page in self.spotify.history.pages_mut() {
            match page {
                Page::Artist(artist) => {
                    artist.reading = None;
                    artist.artwork = None;
                }
                Page::Album(album) => {
                    album.reading = None;
                    album.artwork = None;
                }
            }
        }
    }

    #[cfg(test)]
    pub fn show_artist(&mut self, id: &str, albums: ArtistAlbumsPage, picture: art::Picture) {
        let page = self.spotify.artist_page(id).unwrap();
        let offset = page.releases.next_offset().unwrap();
        page.releases.begin();
        page.show(offset, albums);
        page.picture = Some(Arc::new(picture));
    }

    pub fn show_album(&mut self, uri: &str, view: AlbumPageView) {
        if let Some(page) = self.spotify.album_page(uri) {
            let first = (!view.tracks.is_empty()).then_some(0);
            page.rows.selected = page.rows.selected.or(first);
            page.view = Some(view);
        }
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.spotify.searching = None;
        self.spotify.history.back();
        if self.spotify.history.pages().is_empty() {
            if let Some(found) = &self.spotify.found {
                let query = found.search.query();
                self.spotify
                    .search
                    .update(cx, |field, cx| field.set(query, cx));
            }
        }
        self.spotify.select_side();
        cx.notify();
    }

    pub fn act_spotify(&mut self, action: Action, cx: &mut Context<Self>) {
        let row = self.spotify.selected();
        match (action, self.spotify.album().cloned()) {
            (Action::More, _) => return self.more(cx),
            (Action::Follow, _) => return self.follow(cx),
            (Action::SavePage, _) => return self.save_page(cx),
            (Action::Open, Some(album)) => {
                return self.open_album(album.uri, album.name, album.image_url, cx)
            }
            (Action::Play, Some(album)) => {
                return self.play(move |on| album_tracks(on, album.uri), None, cx)
            }
            (Action::Add, Some(album)) => {
                return self.add(move |on| album_tracks(on, album.uri), cx)
            }
            (Action::Save, Some(album)) => {
                return self.save_album(album.uri, album.name, album.artist, true, cx)
            }
            _ => {}
        }
        // What is left is about an artist or a track.
        let Some(row) = row else {
            return;
        };
        let tracks = match (self.spotify.history.pages().last(), &self.spotify.found) {
            (Some(Page::Album(album)), _) => {
                let Some(view) = &album.view else {
                    return;
                };
                SpotifyTracks::Album(&view.tracks)
            }
            (None, Some(found)) if found.active == Pane::Artists => {
                if let (Action::Open, Some(artist)) =
                    (action, found.search.results().artists.items.get(row))
                {
                    self.open_artist(artist.clone(), cx);
                }
                return;
            }
            (None, Some(found)) if found.active == Pane::Tracks => {
                let rows = &found.search.results().tracks.items;
                if let (Action::Open, Some(track)) = (action, rows.get(row)) {
                    if let Some(uri) = &track.album_uri {
                        self.open_album(
                            uri.clone(),
                            track.alb.clone(),
                            track.image_url.clone(),
                            cx,
                        );
                    }
                    return;
                }
                SpotifyTracks::Search(rows)
            }
            _ => return,
        };
        let Some(uri) = tracks.uri(row) else {
            return;
        };
        match action {
            Action::Play => {
                if let Some((queue, start)) = tracks.play(row) {
                    self.play(move |_| async { Ok(queue) }, Some(start), cx);
                }
            }
            Action::Add => {
                let uri = uri.to_owned();
                self.add(move |_| async { Ok(vec![TrackRef::Uri(uri)]) }, cx);
            }
            Action::Save => {
                if let Some(save) = tracks.save_target(row) {
                    self.save_track(uri.to_owned(), save, cx);
                }
            }
            _ => {}
        }
    }

    fn save_track(&mut self, uri: String, save: bool, cx: &mut Context<Self>) {
        let edit = if save {
            SpotifyMembershipChange::SaveTrack(uri)
        } else {
            SpotifyMembershipChange::RemoveTrack(uri)
        };
        self.change_membership(edit, cx);
    }

    fn save_album(
        &mut self,
        uri: String,
        name: String,
        artist: String,
        save: bool,
        cx: &mut Context<Self>,
    ) {
        let edit = if save {
            SpotifyMembershipChange::SaveAlbum { uri, name, artist }
        } else {
            SpotifyMembershipChange::RemoveAlbum(uri)
        };
        self.change_membership(edit, cx);
    }

    fn change_membership(&mut self, edit: SpotifyMembershipChange, cx: &mut Context<Self>) {
        if self.spotify.editing.contains_key(edit.uri()) {
            return;
        }
        let key = edit.uri().to_owned();
        let then = Self::membership_reply(key.clone(), edit.is_album(), edit.saved());
        let work = move |on: Arc<Services>| async move {
            on.change_spotify_membership(edit).await.map(drop)
        };
        let task = self.ask(work, then, cx);
        self.spotify.editing.insert(key, task);
        cx.notify();
    }

    fn membership_reply(
        uri: String,
        album: bool,
        save: bool,
    ) -> impl FnOnce(&mut Self, Result<(), UserMessage>, &mut Context<Self>) {
        move |this: &mut Self, result: Result<(), UserMessage>, cx: &mut Context<Self>| {
            this.spotify.editing.remove(&uri);
            if let Err(error) = result {
                return this.say(words(error), cx);
            }
            if album {
                this.spotify.mark_album(&uri, save);
            } else {
                this.spotify.mark_track(&uri, save);
            }

            let how = match (album, save) {
                (true, true) => t!("says-album-saved"),
                (true, false) => t!("says-album-removed"),
                (false, true) => t!("says-track-saved"),
                (false, false) => t!("says-track-removed"),
            };
            this.say(how, cx);
        }
    }

    pub(super) fn spotify_changed(&mut self, change: &SpotifyChange, cx: &mut Context<Self>) {
        if !self
            .spotify
            .connection
            .as_ref()
            .is_some_and(|c| c.connected && c.session_revision == change.session_revision)
        {
            return;
        }
        match &change.update {
            SpotifyUpdate::Artist { .. } => {
                self.spotify.reading_following = None;
                self.look_at_spotify(cx);
                return;
            }
            SpotifyUpdate::Album { uri, saved } => self.spotify.mark_album(uri, *saved),
            SpotifyUpdate::Track { uri, saved, .. } => self.spotify.mark_track(uri, *saved),
        }
        let mut reload = vec![];
        for page in self.spotify.history.pages_mut() {
            if let Page::Album(album) = page {
                if album.reading.is_some() {
                    album.changes.push(change.update.clone());
                } else if let Some(view) = album.view.as_mut() {
                    if change.update.apply_to_album(view) {
                        reload.push(album.uri.clone());
                    }
                }
            }
        }
        for uri in reload {
            self.read_album(uri, cx);
        }
    }

    /// The album in view, whatever line is selected.
    fn save_page(&mut self, cx: &mut Context<Self>) {
        if let Some(Page::Album(Album {
            view: Some(view), ..
        })) = self.spotify.history.pages().last()
        {
            let (uri, name) = (view.uri.clone(), view.name.clone());
            self.save_album(uri, name, view.artist.clone(), !view.saved_album, cx);
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some((id, name)) = self.spotify.artist() else {
            return;
        };
        if self.spotify.needs_follow() {
            return self.say(t!("says-connect-to-follow"), cx);
        }
        if self.spotify.pending_follows.contains_key(&id) {
            return;
        }
        let key = id.clone();
        let target = id.clone();
        let follow = !self.spotify.follows(&id);
        let work = move |on: Arc<Services>| async move { on.follow_artist(&id, follow).await };
        let then = move |this: &mut Self, result, cx: &mut Context<Self>| {
            this.spotify.pending_follows.remove(&target);
            match result {
                Ok(()) => {
                    let how = match follow {
                        true => t!("says-following", name = name),
                        false => t!("says-not-following", name = name),
                    };
                    this.say(how, cx);
                }
                Err(error) => this.say(words(error), cx),
            }
        };
        let task = self.ask(work, then, cx);
        self.spotify.pending_follows.insert(key, (follow, task));
        cx.notify();
    }

    pub fn spotify_tab(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        match self.screen() {
            Screen::Loading => panel(self.extra),
            Screen::Connect => self.connect_panel(cx),
            Screen::Allow => self.allow_panel(cx),
            Screen::Browse => self.browse(window, cx),
        }
    }

    fn footer(&self, info: String) -> Div {
        let info = match &self.message {
            Some(message) => message.clone(),
            None if self.spotify.waiting => t!("says-waiting-for-browser").into(),
            None => info.into(),
        };
        let extra = self.extra;
        let area = (10., 242. + extra.height, 375. + extra.width, 14.);
        text(area, 6., art::AMBER, info)
    }

    fn connect_panel(&self, cx: &mut Context<Self>) -> Div {
        let step = |y, line: String| text((62., y, 326., 10.), 6.5, art::AMBER, line);
        let steps = middle(self.extra)
            .child(text((7., 52., 386., 14.), 9., art::AMBER, t!("connect-heading")).text_center())
            .child(step(76., t!("connect-step-1")))
            .child(step(
                86.,
                t!("connect-step-1-details", address = SPOTIFY_REDIRECT_URI),
            ))
            .child(
                labelled("open site", OPEN_SITE, t!("open-site-button"))
                    .on_click(cx.listener(|_, _, _, cx| cx.open_url(SPOTIFY_APPS_PAGE))),
            )
            .child(
                labelled("copy address", COPY_ADDRESS, t!("copy-address-button")).on_click(
                    cx.listener(|this, _, _, cx| {
                        let address = ClipboardItem::new_string(SPOTIFY_REDIRECT_URI.into());
                        cx.write_to_clipboard(address);
                        this.say(t!("says-address-copied"), cx);
                    }),
                ),
            )
            .child(step(128., t!("connect-step-2")))
            .child(field((72., 140., 190., 14.), &self.spotify.client_id))
            .child(
                labelled("paste", PASTE, t!("paste-button")).on_click(cx.listener(
                    |this, _, _, cx| {
                        let to = this.spotify.client_id.clone();
                        let pasted = cx.read_from_clipboard().and_then(|item| item.text());
                        if let Some(pasted) = pasted {
                            to.update(cx, |to, cx| to.set(pasted.trim(), cx));
                        }
                    },
                )),
            )
            .child(step(164., t!("connect-step-3")))
            .child(
                labelled("connect", CONNECT, t!("connect-button"))
                    .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
            );
        panel(self.extra)
            .child(steps)
            .child(self.footer(t!("connect-note")))
    }

    fn allow_panel(&self, cx: &mut Context<Self>) -> Div {
        let line = |y, line: String| text((7., y, 386., 10.), 6.5, art::AMBER, line).text_center();
        let question = middle(self.extra)
            .child(text((7., 72., 386., 14.), 9., art::AMBER, t!("allow-heading")).text_center())
            .child(line(96., t!("allow-why")))
            .child(line(108., t!("allow-how")))
            .child(
                labelled("allow", ALLOW, t!("allow-button"))
                    .on_click(cx.listener(|this, _, _, cx| this.allow(cx))),
            )
            .child(
                labelled("later", LATER, t!("later-button")).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.spotify.later = true;
                        cx.notify();
                    },
                )),
            );
        panel(self.extra)
            .child(question)
            .child(self.footer(t!("account-connected")))
    }

    fn browse(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        const SIDE_COLUMNS: &[Column] = &[(Heading::Nothing, 92., false, 1.)];
        let spotify = &self.spotify;
        let extra = self.extra;
        let wider = |(left, top, width, height): Area| (left, top, width + extra.width, height);
        let (side, lists) = (extra.side(), extra.lists());
        let moved = |(left, top, width, height): Area| (left + side, top, width, height);
        let button = (
            SEARCH_BUTTON.0 + extra.width,
            SEARCH_BUTTON.1,
            SEARCH_BUTTON.2,
            SEARCH_BUTTON.3,
        );
        let tab = gpui::div()
            .child(field(wider(SEARCH), &spotify.search))
            .child(
                labelled("search", button, t!("search-button"))
                    .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
            )
            .child(self.table(Pane::Side, SIDE_COLUMNS, cx))
            .child(self.bottom(window, cx));
        match (spotify.history.pages().last(), &spotify.found) {
            (None, None) => tab
                .child(
                    place(moved((103., 38., 290. + lists, 202. + extra.height)))
                        .child(art::bevel(false, art::LCD)),
                )
                .child(
                    text(
                        moved((103., 130. + (extra.height / 2.).floor(), 290. + lists, 14.)),
                        6.5,
                        art::AMBER,
                        t!("search-hint"),
                    )
                    .text_center(),
                ),
            (None, Some(_)) => tab
                .child(self.table(Pane::Artists, ARTISTS, cx))
                .child(self.table(Pane::Albums, ALBUMS, cx))
                .child(self.table(Pane::Tracks, TRACKS, cx)),
            (Some(page), _) => {
                let (columns, name, about, picture) = match page {
                    Page::Artist(artist) => {
                        let about = match (artist.releases.total(), artist.releases.next_offset()) {
                            (None, _) => String::new(),
                            (Some(total), None) => {
                                t!(
                                    "releases-and-mine",
                                    count = total,
                                    mine = artist.releases.saved()
                                )
                            }
                            (Some(total), _) => t!("releases", count = total),
                        };
                        (RELEASES, &artist.name, about, &artist.picture)
                    }
                    Page::Album(album) => {
                        let about = album.view.as_ref().map_or(String::new(), |view| {
                            let tracks = tracks(view.tracks.len(), view.total_duration_secs);
                            let year = view.year.as_ref();
                            let year = year.map_or(String::new(), |year| format!("{year}, "));
                            format!("{}, {year}{tracks}", view.artist)
                        });
                        (ALBUM, &album.name, about, &album.picture)
                    }
                };
                tab.child(
                    labelled("back", moved(BACK), t!("back-button"))
                        .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                )
                .child(text(
                    moved((148., 38., 244. + lists, 12.)),
                    6.,
                    art::AMBER,
                    self.path(),
                ))
                .child(place(moved((104., 55., 50., 50.))).child(art::bevel(false, art::DARK)))
                .children(picture.as_ref().map(|picture| {
                    place(moved((105., 56., 48., 48.))).child(art::picture(Arc::clone(picture)))
                }))
                .child(
                    text(
                        moved((162., 56., 230. + lists, 16.)),
                        11.,
                        art::AMBER,
                        name.clone(),
                    )
                    .text_ellipsis(),
                )
                .child(
                    text(
                        moved((162., 74., 230. + lists, 10.)),
                        6.5,
                        art::AMBER,
                        about,
                    )
                    .text_ellipsis(),
                )
                .children(self.page_button(window, cx))
                .child(self.table(Pane::Tracks, columns, cx))
            }
        }
    }

    fn page_button(&self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (left, top, width, height) = PAGE_BUTTON;
        let area = |needed: f32| (left + self.extra.side(), top, needed.max(width), height);
        let (action, drawn) = match self.spotify.history.pages().last()? {
            Page::Artist(artist) => {
                let Choice { label, light, .. } = self.spotify.follow_choice(&artist.id);
                let light = light.unwrap_or(art::AMBER_DIM);
                (
                    Action::Follow,
                    lit("page", area(width_of_lit(&label, window)), label, light),
                )
            }
            Page::Album(album) => {
                if self.spotify.editing.contains_key(&album.uri) {
                    return None;
                }
                let label = match album.view.as_ref()?.saved_album {
                    true => t!("remove-album-button"),
                    false => t!("save-album-button"),
                };
                (
                    Action::SavePage,
                    labelled("page", area(width_of(&label, window)), label),
                )
            }
        };
        Some(drawn.on_click(cx.listener(move |this, _, _, cx| this.act_spotify(action, cx))))
    }

    pub fn path(&self) -> String {
        let query = self.spotify.found.iter().map(|found| found.search.query());
        let pages = self.spotify.history.pages().iter().map(|page| match page {
            Page::Artist(artist) => artist.name.as_str(),
            Page::Album(album) => album.name.as_str(),
        });
        query.chain(pages).collect::<Vec<_>>().join(" ▸ ")
    }
}

/// What says one thing stays together, in the middle of a larger window.
fn middle(extra: Extra) -> Div {
    let half = |length: f32| (length / 2.).floor();
    place((half(extra.width), half(extra.height), WIDTH, HEIGHT))
}

fn panel(extra: Extra) -> Div {
    gpui::div().child(
        place((7., 38., 386. + extra.width, 202. + extra.height))
            .bg(rgb(art::LCD))
            .child(art::bevel(false, art::LCD)),
    )
}

#[cfg(test)]
impl Spotify {
    pub fn apply_test_page(&mut self, offset: u32, page: SearchResults) -> &SearchResults {
        let found = self.found.as_mut().unwrap();
        let request = found.search.page(offset).unwrap();
        found.search.receive(request, page);
        found.search.results()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// A server that answers once.
    fn serve(status: &'static str, body: Vec<u8>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut to, _) = listener.accept().unwrap();
            let _ = to.read(&mut [0; 4096]);
            let length = body.len();
            let head = format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\n\r\n");
            let _ = to.write_all(head.as_bytes());
            let _ = to.write_all(&body);
        });
        format!("http://{address}/cover")
    }

    #[test]
    fn covers_are_read_and_anything_else_is_not() {
        let read = |url| retune_app::tasks::block_on(cover(url));
        assert!(read(serve("200 OK", art::tests::cover()))
            .unwrap()
            .is_some());
        assert!(read(serve("200 OK", b"no picture".to_vec()))
            .unwrap()
            .is_none());
        assert!(read(serve("200 OK", vec![0; COVER_LIMIT + 1]))
            .unwrap()
            .is_none());
        assert!(read(serve("404 Not Found", vec![])).is_err());
    }

    #[test]
    fn returning_to_search_reuses_rows_and_retires_pending_queries() {
        use crate::{browser::tests::ML, player::tests::Rig};
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../crates/retune-app/src/spotify_browse/search-pages.json"
        ))
        .unwrap();
        let mut rig = Rig::open();
        rig.wait("empty", |p| p.title() == "Connect Spotify to start");
        rig.click(ML.0, ML.1);
        let window = rig.open_library();
        rig.see(window, |browser, cx| {
            browser.forget_what_was_asked();
            for name in ["first", "second", "first"] {
                browser.show_results(
                    name.into(),
                    serde_json::from_value(fixture["head"].clone()).unwrap(),
                );
            }
            assert_eq!(browser.spotify.history.recent(), &["first", "second"]);
            browser.spotify.rows_mut(Pane::Artists).unwrap().selected = Some(1);
            let pending = browser.spotify.history.begin("third").unwrap();
            browser.open_album("spotify:album:test".into(), "Detail".into(), None, cx);
            assert_eq!(browser.path(), "first ▸ Detail");
            assert!(browser
                .spotify
                .history
                .finish(pending, Err("late".to_string().into()))
                .is_none());
            browser
                .spotify
                .search
                .update(cx, |field, cx| field.set("elsewhere", cx));
            browser.search(cx);
            assert!(browser.spotify.history.searching());
            browser.back(cx);
            assert_eq!(browser.spotify.search.read(cx).text(), "first");
            assert_eq!(browser.path(), "first");
            assert!(!browser.spotify.history.searching());
            browser.open_album("spotify:album:test".into(), "Detail".into(), None, cx);
            browser
                .spotify
                .search
                .update(cx, |field, cx| field.set("elsewhere", cx));
            browser.search(cx);
            browser.choose_side(1, cx);
            assert!(!browser.spotify.history.searching());
            assert!(browser.spotify.searching.is_none());
            assert_eq!(browser.path(), "first");
            assert_eq!(browser.spotify.search.read(cx).text(), "first");
            assert_eq!(
                browser.spotify.rows(Pane::Artists).unwrap().selected,
                Some(1)
            );
        });
    }

    #[test]
    fn membership_buttons_wait_for_one_reply_and_disconnect_retires_it() {
        use crate::{
            browser::tests::{live, ML},
            player::tests::Rig,
        };
        let mut rig = Rig::open();
        rig.wait("empty", |p| p.title() == "Connect Spotify to start");
        rig.click(ML.0, ML.1);
        let window = rig.open_library();
        let uri = live(false).uri;
        let track = live(false).tracks[0].uri.clone();
        let show = |browser: &mut Browser| {
            let page = Album::new(uri.clone(), String::new(), browser.spotify.page_area());
            browser.spotify.history.open(Page::Album(page));
            browser.show_album(&uri, live(false));
        };
        let pending = |browser: &mut Browser, cx: &mut Context<Browser>, key: &str, album| {
            let (send, receive) = tokio::sync::oneshot::channel();
            let then = Browser::membership_reply(key.to_owned(), album, true);
            let task = cx.spawn(async move |this, cx| {
                let result = receive.await.unwrap();
                this.update(cx, |browser, cx| then(browser, result, cx))
                    .unwrap();
            });
            browser.spotify.editing.insert(key.to_owned(), task);
            send
        };
        let (first, late) = rig.see(window, |browser, cx| {
            browser.forget_what_was_asked();
            show(browser);
            let first = pending(browser, cx, &track, false);
            let late = pending(browser, cx, &uri, true);
            browser.save_page(cx);
            browser.save_track(track.clone(), true, cx);
            assert_eq!(browser.spotify.editing.len(), 2);
            (first, late)
        });
        rig.cx.run_until_parked();
        first.send(Ok(())).unwrap();
        rig.cx.run_until_parked();
        rig.see(window, |browser, cx| {
            assert!(!browser.spotify.editing.contains_key(&track));
            assert!(browser.spotify.editing.contains_key(&uri));
            assert!(
                browser
                    .spotify
                    .album_page(&uri)
                    .unwrap()
                    .view
                    .as_ref()
                    .unwrap()
                    .tracks[0]
                    .saved_individually
            );
            let state = |connected| ConnectionState {
                session_revision: 7,
                connected,
                needs_reauth: false,
                playback_authorized: false,
                missing_scopes: vec![],
            };
            browser.connection_changed(state(false), cx);
            assert!(browser.spotify.editing.is_empty());
            browser.connection_changed(state(true), cx);
            show(browser);
        });
        let _ = late.send(Ok(()));
        rig.cx.run_until_parked();
        rig.see(window, |browser, _| {
            let view = browser
                .spotify
                .album_page(&uri)
                .unwrap()
                .view
                .as_ref()
                .unwrap();
            assert!(!view.saved_album && !view.tracks[0].saved_individually);
        });
    }

    #[test]
    fn reactive_track_patch_needs_no_album_read_and_cannot_cross_accounts() {
        use crate::{
            browser::tests::{live, ML},
            player::tests::Rig,
        };
        let mut rig = Rig::open();
        rig.wait("empty", |p| p.title() == "Connect Spotify to start");
        rig.click(ML.0, ML.1);
        let window = rig.open_library();
        rig.see(window, |browser, cx| {
            browser.forget_what_was_asked();
            let state = |revision| ConnectionState {
                session_revision: revision,
                connected: true,
                ..Default::default()
            };
            browser.connection_changed(state(7), cx);
            let uri = live(true).uri;
            let page = Album::new(uri.clone(), String::new(), browser.spotify.page_area());
            browser.spotify.history.open(Page::Album(page));
            browser.show_album(&uri, live(true));
            let change = |revision| SpotifyChange {
                session_revision: revision,
                update: SpotifyUpdate::Track {
                    uri: "spotify:track:Roads".into(),
                    saved: false,
                    track_id: Some(7),
                    removed_id: None,
                    enabled: false,
                },
            };
            browser.spotify_changed(&change(6), cx);
            assert!(
                browser
                    .spotify
                    .album_page(&uri)
                    .unwrap()
                    .view
                    .as_ref()
                    .unwrap()
                    .tracks[3]
                    .saved_individually
            );
            browser.spotify_changed(&change(7), cx);
            let page = browser.spotify.album_page(&uri).unwrap();
            assert!(page.reading.is_none());
            let row = &page.view.as_ref().unwrap().tracks[3];
            assert!(!row.saved_individually && !row.enabled);
            assert_eq!(row.track_id, Some(7));
            browser.connection_changed(state(8), cx);
            assert!(browser.spotify.history.pages().is_empty());
        });
    }

    #[test]
    fn refreshing_album_retires_old_reply_but_keeps_pending_artwork() {
        use crate::{
            browser::tests::{live, ML},
            player::tests::Rig,
        };
        use tokio::sync::oneshot;
        let mut rig = Rig::open();
        rig.wait("empty", |p| p.title() == "Connect Spotify to start");
        rig.click(ML.0, ML.1);
        let window = rig.open_library();
        let uri = live(false).uri;
        let (old, first) = oneshot::channel::<AlbumPageView>();
        let (new, second) = oneshot::channel::<AlbumPageView>();
        let (art, picture) = oneshot::channel::<art::Picture>();
        rig.see(window, |browser, cx| {
            browser.forget_what_was_asked();
            let mut page = Album::new(uri.clone(), String::new(), browser.spotify.page_area());
            let target = uri.clone();
            page.artwork = Some(cx.spawn(async move |this, cx| {
                let picture = picture.await.unwrap();
                this.update(cx, |browser, _| {
                    browser.spotify.album_page(&target).unwrap().picture = Some(Arc::new(picture));
                })
                .unwrap();
            }));
            browser.spotify.history.open(Page::Album(page));
        });
        for response in [first, second] {
            rig.see(window, |browser, cx| {
                let target = uri.clone();
                let task = cx.spawn(async move |this, cx| {
                    let view = response.await.unwrap();
                    this.update(cx, |browser, _| browser.show_album(&target, view))
                        .unwrap();
                });
                browser.spotify.album_page(&uri).unwrap().replace_read(task);
            });
            rig.cx.run_until_parked();
        }
        new.send(live(true)).unwrap();
        rig.cx.run_until_parked();
        let _ = old.send(live(false));
        assert!(art
            .send(art::Picture::read(&art::tests::cover()).unwrap())
            .is_ok());
        rig.cx.run_until_parked();
        rig.see(window, |browser, _| {
            let album = browser.spotify.album_page(&uri).unwrap();
            assert!(album.view.as_ref().unwrap().saved_album);
            assert!(album.picture.is_some());
        });
    }
}
