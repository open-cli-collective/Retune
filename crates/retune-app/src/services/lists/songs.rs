//! A native client borrows display fields from one list, even for a playlist
//! that mixes repeated library tracks and external recordings.
mod navigation;
use super::{Services, Sort, Track, TrackFilter, TrackList, TrackRef, UserMessage};
use crate::api::MessageCode;
pub use navigation::{
    SongBrowser, SongFacet, SongFocus, SongPlayback, SongQuery, SongRead, SongReply, SongView,
};
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, OnceLock},
};

#[derive(Default)]
pub struct Song<'a> {
    pub id: Option<u64>,
    pub uri: &'a str,
    pub name: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    pub genre: &'a str,
    pub year: Option<&'a str>,
    pub disc: Option<u32>,
    pub track: Option<u32>,
    pub added: Option<u64>,
    pub kind: &'a str,
    pub kbps: Option<u32>,
    pub secs: u64,
    pub enabled: bool,
    pub plays: u32,
    pub stars: u8,
    pub last_played: Option<u64>,
}

impl Song<'_> {
    pub fn reference(&self) -> TrackRef {
        match self.id {
            Some(id) => TrackRef::Id(id),
            None => TrackRef::Uri(self.uri.to_owned()),
        }
    }
}

enum Storage {
    Pinned(Box<TrackList>),
    // The scan-only fallback for libraries too large for a browse index.
    Scan(Vec<Track>),
}

pub struct SongList {
    storage: Storage,
    search: OnceLock<SearchText>,
}

#[derive(Default)]
struct SearchText {
    text: String,
    ends: Vec<usize>,
}

impl SearchText {
    fn at(&self, i: usize) -> &str {
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        &self.text[start..self.ends[i]]
    }
}

impl Default for SongList {
    fn default() -> Self {
        Self::new(Storage::Scan(Vec::new()))
    }
}

impl Services {
    pub async fn library_songs(
        self: &Arc<Self>,
        filter: TrackFilter,
        sort: Sort,
    ) -> Result<SongList, UserMessage> {
        match self.library_list(filter.clone(), sort).await {
            Ok(list) => Ok(SongList::new(Storage::Pinned(Box::new(list)))),
            Err(error) if error.reason == MessageCode::LibraryChanged => {
                let page = self.tracks(filter, sort).await?;
                Ok(SongList::new(Storage::Scan(page.tracks)))
            }
            Err(error) => Err(error),
        }
    }

    pub async fn playlist_songs(
        self: &Arc<Self>,
        id: String,
        sort: Sort,
    ) -> Result<SongList, UserMessage> {
        let list = self.playlist_list(id, sort).await?;
        Ok(SongList::new(Storage::Pinned(Box::new(list))))
    }
}

impl SongList {
    fn new(storage: Storage) -> Self {
        Self {
            storage,
            search: OnceLock::new(),
        }
    }

    /// Optional warmup on a worker before giving a searchable list to a window.
    pub async fn prepare_search(self) -> Result<Self, UserMessage> {
        crate::tasks::spawn_blocking(move || {
            self.search_text();
            self
        })
        .await
        .map_err(|e| e.to_string().into())
    }

    /// Access identity without resolving ratings or constructing a display row.
    pub fn uri(&self, at: usize) -> Option<&str> {
        match &self.storage {
            Storage::Pinned(list) => Some(list.get(at)?.uri),
            Storage::Scan(tracks) => Some(&tracks.get(at)?.uri),
        }
    }

    pub fn reference(&self, at: usize) -> Option<TrackRef> {
        match &self.storage {
            Storage::Pinned(list) => {
                let row = list.get(at)?;
                Some(
                    row.id
                        .map_or_else(|| TrackRef::Uri(row.uri.to_owned()), TrackRef::Id),
                )
            }
            Storage::Scan(tracks) => Some(TrackRef::Id(tracks.get(at)?.id)),
        }
    }

    fn search_text(&self) -> &SearchText {
        self.search.get_or_init(|| {
            use std::fmt::Write;
            let mut keys = SearchText {
                text: String::new(),
                ends: Vec::with_capacity(self.len()),
            };
            let mut line = String::new();
            for i in 0..self.len() {
                let t = self.row(i, false).expect("row in pinned song list");
                line.clear();
                write!(line, "{}\n{}\n{}", t.name, t.artist, t.album).unwrap();
                if line.is_ascii() {
                    line.make_ascii_lowercase();
                    keys.text.push_str(&line);
                } else {
                    keys.text.push_str(&line.to_lowercase());
                }
                keys.ends.push(keys.text.len());
            }
            keys
        })
    }

    /// None requires a fresh list. An activity-only snapshot preserves
    /// storage positions, including every duplicate occurrence. No history
    /// is needed, so even a long-suspended client can catch up in one swap.
    pub fn refresh(&mut self, services: &Services) -> Option<bool> {
        let Storage::Pinned(list) = &mut self.storage else {
            return None;
        };
        let next = services.library.browse_snapshot(None);
        if next.identity() != list.snapshot.identity() {
            return None;
        }
        if next.stats == list.snapshot.stats {
            return Some(false);
        }
        if list.follows_activity {
            return None;
        }
        list.snapshot = next;
        Some(true)
    }

    pub fn len(&self) -> usize {
        match &self.storage {
            Storage::Pinned(list) => list.len(),
            Storage::Scan(tracks) => tracks.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, at: usize) -> Option<Song<'_>> {
        self.row(at, true)
    }

    fn row(&self, at: usize, include_rating: bool) -> Option<Song<'_>> {
        fn year(date: &str) -> Option<&str> {
            date.get(..4)
        }
        let list = match &self.storage {
            Storage::Pinned(list) => list,
            Storage::Scan(tracks) => {
                let t = tracks.get(at)?;
                return Some(Song {
                    id: Some(t.id),
                    uri: &t.uri,
                    name: &t.name,
                    artist: &t.artist,
                    album: &t.album,
                    genre: &t.genre,
                    year: t.release_date.as_deref().and_then(year),
                    disc: t.disc,
                    track: t.track,
                    added: t.added_at,
                    kind: t.kind.as_deref().unwrap_or_default(),
                    kbps: t.bitrate_kbps,
                    secs: t.duration_secs,
                    enabled: t.enabled,
                    plays: t.play_count,
                    stars: t.rating.map_or(0, |r| r.stars),
                    last_played: t.last_played_at,
                });
            }
        };
        if let Some(t) = list.library_view(at, include_rating) {
            return Some(Song {
                id: Some(t.id),
                uri: t.uri,
                name: t.name,
                artist: t.art.unwrap_or_default(),
                album: t.alb.unwrap_or_default(),
                genre: t.cat.unwrap_or_default(),
                year: t.release_date.and_then(year),
                disc: t.disc_no,
                track: t.track_no,
                added: t.added_at,
                kind: t.kind.unwrap_or_default(),
                kbps: t.bitrate_kbps,
                secs: t.duration_secs,
                enabled: t.enabled,
                plays: t.play_count,
                stars: t.rating.map_or(0, |r| r.stars),
                last_played: t.last_played_at,
            });
        }
        let t = list.get(at)?;
        Some(Song {
            uri: t.uri,
            name: t.name,
            artist: t.art,
            album: t.alb,
            genre: retune_core::UNCATEGORIZED,
            secs: t.duration_secs,
            enabled: t.enabled,
            ..Song::default()
        })
    }
}

#[derive(Default)]
pub struct SongSelection {
    pub genre: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
}

/// Positions are in the original list's display order, including duplicates.
#[derive(Default)]
pub struct SongGroups {
    pub genres: Vec<String>,
    pub named_genres: usize,
    pub artist_tracks: usize,
    pub artists: Vec<(String, usize)>,
    pub albums: Vec<(String, Option<String>)>,
    pub rows: Vec<usize>,
    pub secs: u64,
}

impl SongList {
    /// Narrow from genre to artist to album, repairing selections that have
    /// disappeared. Evaluate the text predicate only once per candidate.
    pub fn groups(
        &self,
        selection: &mut SongSelection,
        query: &str,
        search_genre: bool,
        ignore_the: bool,
    ) -> SongGroups {
        let song = |i| self.row(i, false).expect("row in pinned song list");
        let query = query.trim().to_lowercase();
        let keys = (!query.is_empty()).then(|| self.search_text());
        let mut genres = BTreeSet::new();
        let mut rows = Vec::new();
        for i in 0..self.len() {
            let t = song(i);
            if let Some(keys) = keys {
                if !keys.at(i).contains(&query)
                    && !(search_genre
                        && t.genre != retune_core::UNCATEGORIZED
                        && t.genre.to_lowercase().contains(&query))
                {
                    continue;
                }
            }
            genres.insert(t.genre);
            rows.push(i);
        }
        if let Some(genre) = &selection.genre {
            if genres.contains(genre.as_str()) {
                rows.retain(|&i| song(i).genre == genre);
            } else {
                selection.genre = None;
            }
        }
        let named_genres = genres.len() - usize::from(genres.contains(retune_core::UNCATEGORIZED));
        let artist_tracks = rows.len();
        let mut genres: Vec<_> = genres.into_iter().map(str::to_owned).collect();
        genres.sort_by_cached_key(|name| (name != retune_core::UNCATEGORIZED, name.to_lowercase()));
        let mut artists = HashMap::<&str, usize>::new();
        for &i in &rows {
            *artists.entry(song(i).artist).or_default() += 1;
        }
        if let Some(artist) = &selection.artist {
            if artists.contains_key(artist.as_str()) {
                rows.retain(|&i| song(i).artist == artist);
            } else {
                selection.artist = None;
            }
        }
        let mut artists: Vec<_> = artists
            .into_iter()
            .map(|(n, c)| (n.to_owned(), c))
            .collect();
        artists.sort_by_cached_key(|(name, _)| {
            let lower = name.to_lowercase();
            let key = match lower.strip_prefix("the ") {
                Some(rest) if ignore_the => rest.to_owned(),
                _ => lower,
            };
            (key, name.clone())
        });
        let mut albums = HashMap::<&str, Option<&str>>::new();
        for &i in &rows {
            let t = song(i);
            let year = albums.entry(t.album).or_default();
            *year = year.or(t.year);
        }
        if let Some(album) = &selection.album {
            if albums.contains_key(album.as_str()) {
                rows.retain(|&i| song(i).album == album);
            } else {
                selection.album = None;
            }
        }
        let mut albums: Vec<_> = albums
            .into_iter()
            .map(|(n, y)| (n.to_owned(), y.map(str::to_owned)))
            .collect();
        albums.sort_by_cached_key(|(name, year)| {
            (
                if selection.artist.is_some() {
                    year.clone()
                } else {
                    None
                },
                name.to_lowercase(),
                name.clone(),
            )
        });
        let secs = rows.iter().map(|&i| song(i).secs).sum();
        SongGroups {
            named_genres,
            artist_tracks,
            genres,
            artists,
            albums,
            rows,
            secs,
        }
    }
}
