//! Per-client source, ordering, selection and refresh coordination.
use super::{
    Services, Song, SongGroups, SongList, SongSelection, Sort, Storage, TrackFilter, UserMessage,
};
use crate::playlist_view::PlaylistListView;
use crate::{
    playback::{PlayOutcome, PlayRequest},
    track_order::SortColumn,
};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Default)]
pub enum SongView {
    #[default]
    All,
    Added,
    Played,
    Most,
    Rated,
    Never,
    Playlist(String),
}

impl SongView {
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
pub struct SongBrowser {
    view: SongView,
    sort: Sort,
    selection: SongSelection,
    songs: SongList,
    groups: SongGroups,
    pending: Option<Arc<()>>,
}

pub struct SongRead {
    ticket: Arc<()>,
    view: SongView,
    sort: Sort,
}

/// The list and the read that produced it travel together.
pub struct SongReply {
    ticket: Arc<()>,
    result: Result<SongList, UserMessage>,
}

impl SongRead {
    /// Run off the window thread. Keep the ticket with its reply.
    pub async fn load(self, on: &Arc<Services>) -> SongReply {
        let result = self.open(on).await;
        SongReply {
            ticket: self.ticket,
            result,
        }
    }

    async fn open(&self, on: &Arc<Services>) -> Result<SongList, UserMessage> {
        let songs = match &self.view {
            SongView::Playlist(id) => on.playlist_songs(id.clone(), self.sort).await,
            view => on.library_songs(view.filter(), self.sort).await,
        }?;
        songs.prepare_search().await
    }
}

pub enum SongFacet {
    Genre,
    Artist,
    Album,
}

#[derive(Default)]
pub struct SongQuery<'a> {
    pub text: &'a str,
    pub search_genre: bool,
    pub ignore_leading_the: bool,
}

/// Zero-based within each group. None means all, or no focused track.
#[derive(Default, Debug, PartialEq)]
pub struct SongFocus {
    pub genre: Option<usize>,
    pub artist: Option<usize>,
    pub album: Option<usize>,
    pub track: Option<usize>,
}

/// An owned click intent. It can outlive the window or a subsequent filter.
pub struct SongPlayback(Playback);

enum Playback {
    Native(PlayRequest),
    Explicit(Vec<super::TrackRef>, Option<usize>),
}

impl SongPlayback {
    pub async fn play(self, on: &Arc<Services>) -> Result<PlayOutcome, UserMessage> {
        match self.0 {
            Playback::Native(request) => on.play(request, None).await,
            Playback::Explicit(tracks, start) => {
                on.play_tracks_from(async { Ok(tracks) }, start).await
            }
        }
    }
}

impl SongBrowser {
    /// Match by stable ID even when a refresh has reordered the sidebar.
    pub fn playlist_position(&self, playlists: &[PlaylistListView]) -> Option<usize> {
        let SongView::Playlist(id) = &self.view else {
            return None;
        };
        playlists.iter().position(|list| list.id == *id)
    }

    /// An unavailable playlist leaves the current view and focus intact.
    pub fn choose_playlist(&mut self, playlist: &PlaylistListView) -> bool {
        if !playlist.items_available {
            return false;
        }
        self.navigate(SongView::Playlist(playlist.id.clone()));
        true
    }

    pub fn playback(&self, start: Option<usize>) -> SongPlayback {
        if let Storage::Pinned(list) = &self.songs.storage {
            if let Some(queue) = list.playback_queue(Some(&self.groups.rows)) {
                return SongPlayback(Playback::Native(PlayRequest { queue, start }));
            }
        }
        SongPlayback(Playback::Explicit(self.references(), start))
    }

    pub fn reference(&self, row: usize) -> Option<super::TrackRef> {
        self.songs.reference(*self.groups.rows.get(row)?)
    }

    pub fn view(&self) -> &SongView {
        &self.view
    }
    pub fn groups(&self) -> &SongGroups {
        &self.groups
    }
    pub fn song(&self, row: usize) -> Option<Song<'_>> {
        self.songs.get(*self.groups.rows.get(row)?)
    }

    pub fn references(&self) -> Vec<super::TrackRef> {
        self.groups
            .rows
            .iter()
            .map(|&i| self.songs.reference(i).expect("displayed row"))
            .collect()
    }

    pub fn navigate(&mut self, view: SongView) {
        *self = Self {
            sort: view.sort(),
            view,
            ..Default::default()
        };
    }

    pub fn sort_by(&mut self, column: Option<SortColumn>) {
        use SortColumn::{Album, Artist, Disc, Genre, Kind, Name, Track};
        let desc = if column == self.sort.column {
            column.is_some() && !self.sort.desc
        } else {
            !matches!(
                column,
                None | Some(Name | Artist | Album | Genre | Kind | Track | Disc)
            )
        };
        self.sort = Sort { column, desc };
        self.pending = None;
    }

    pub fn begin_read(&mut self) -> SongRead {
        let ticket = Arc::new(());
        self.pending = Some(Arc::clone(&ticket));
        SongRead {
            ticket,
            view: self.view.clone(),
            sort: self.sort,
        }
    }

    pub fn refresh(&mut self, services: &Services) -> Option<bool> {
        if self.pending.is_some() {
            return None;
        }
        self.songs.refresh(services)
    }

    /// When a playlist is sorted, keep the selected occurrence of a repeated
    /// song. If it moved during a membership change, fall back to the URI.
    pub fn finish(
        &mut self,
        reply: SongReply,
        query: SongQuery<'_>,
        track: Option<usize>,
    ) -> Result<Option<SongFocus>, UserMessage> {
        if !self
            .pending
            .as_ref()
            .is_some_and(|p| Arc::ptr_eq(p, &reply.ticket))
        {
            return Ok(None);
        }
        let songs = reply.result?;
        self.pending = None;
        let selected = track
            .and_then(|i| self.groups.rows.get(i))
            .and_then(|&i| self.songs.anchor(i));
        self.songs = songs;
        self.rebuild(query);
        let row = selected.and_then(|(uri, source)| {
            let mut first = None;
            for (row, &i) in self.groups.rows.iter().enumerate() {
                let Some((name, position)) = self.songs.identity(i) else {
                    continue;
                };
                if name == uri {
                    if source == position {
                        return Some(row);
                    }
                    first.get_or_insert(row);
                }
            }
            first
        });
        Ok(Some(self.focus(row)))
    }

    pub fn select(&mut self, facet: SongFacet, at: Option<usize>) {
        let s = &mut self.selection;
        match facet {
            SongFacet::Genre => {
                s.genre = at.and_then(|i| self.groups.genres.get(i).cloned());
                s.artist = None;
                s.album = None;
            }
            SongFacet::Artist => {
                s.artist = at
                    .and_then(|i| self.groups.artists.get(i))
                    .map(|v| v.0.clone());
                s.album = None;
            }
            SongFacet::Album => {
                s.album = at
                    .and_then(|i| self.groups.albums.get(i))
                    .map(|v| v.0.clone())
            }
        }
    }

    pub fn visible_facets(&mut self, genre: bool, artist: bool, album: bool) {
        self.selection.genre.take_if(|_| !genre);
        self.selection.artist.take_if(|_| !artist);
        self.selection.album.take_if(|_| !album);
    }

    pub fn filter(&mut self, query: SongQuery<'_>, track: Option<usize>) -> SongFocus {
        let selected = track.and_then(|i| self.groups.rows.get(i).copied());
        self.rebuild(query);
        self.focus(selected.and_then(|at| self.groups.rows.binary_search(&at).ok()))
    }

    fn rebuild(&mut self, query: SongQuery<'_>) {
        self.groups = self.songs.groups(
            &mut self.selection,
            query.text,
            query.search_genre,
            query.ignore_leading_the,
        );
    }

    fn focus(&self, track: Option<usize>) -> SongFocus {
        let s = &self.selection;
        let g = &self.groups;
        SongFocus {
            genre: s
                .genre
                .as_ref()
                .and_then(|n| g.genres.iter().position(|v| v == n)),
            artist: s
                .artist
                .as_ref()
                .and_then(|n| g.artists.iter().position(|v| &v.0 == n)),
            album: s
                .album
                .as_ref()
                .and_then(|n| g.albums.iter().position(|v| &v.0 == n)),
            track,
        }
    }
}

impl SongList {
    fn identity(&self, i: usize) -> Option<(&str, Option<usize>)> {
        match &self.storage {
            Storage::Pinned(list) => Some((list.get(i)?.uri, list.source_row(i))),
            Storage::Scan(tracks) => Some((&tracks.get(i)?.uri, None)),
        }
    }
    fn anchor(&self, i: usize) -> Option<(String, Option<usize>)> {
        self.identity(i)
            .map(|(uri, source)| (uri.to_owned(), source))
    }
}
