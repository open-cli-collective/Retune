//! Lists of tracks to show and to play from, the same for every source.
use super::{views::validate_browse_input, Services};
use crate::{
    library_view::{BrowseTracks, Projection, RatingView, SelectionDto, TrackView},
    message::UserMessage,
    playback::{PlayOutcome, PlayRequest, PlayingQueue, QueueRequest},
    playback_resources::{
        LibraryOrder, LibraryQueue, PlaybackResource, PlaylistQueue, OUTSIDE_LIBRARY,
    },
    playlist_view::PlaylistRow,
    track_order::{SortColumn, TrackSort},
    BrowseRequest,
};
use retune_core::model::{Library, SourceId, TrackId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, Serializer};
use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, OnceLock},
};

#[derive(Clone, Debug, PartialEq)]
pub enum ListSource {
    /// What is playing, in the order it plays.
    Queue,
    /// All music.
    Library,
    /// A playlist's ID.
    Playlist(String),
}

/// Which tracks of the library. The default is all music.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct TrackFilter {
    pub source: SourceId,
    /// Words to find.
    pub query: Option<String>,
    pub genres: Vec<String>,
    pub artists: Vec<String>,
    pub albums: Vec<String>,
    /// Only tracks that were played, or only those that never were.
    pub played: Option<bool>,
    /// Only tracks with a rating, or only those without. A track without its
    /// own has the rating of its album.
    pub rated: Option<bool>,
}

impl TrackFilter {
    fn marks(&self) -> Marks {
        Marks {
            played: self.played,
            rated: self.rated,
        }
    }
}

/// What a lookup of the browser cannot narrow by.
#[derive(Clone, Copy, PartialEq)]
struct Marks {
    played: Option<bool>,
    rated: Option<bool>,
}

impl Marks {
    fn any(self) -> bool {
        self.played.is_some() || self.rated.is_some()
    }

    fn keep(self, row: &TrackView<'_>) -> bool {
        self.played
            .is_none_or(|played| played == (row.play_count > 0))
            && self.rated.is_none_or(|rated| rated == row.rating.is_some())
    }
}

impl Default for TrackFilter {
    fn default() -> Self {
        Self {
            source: SourceId::Music,
            query: None,
            genres: vec![],
            artists: vec![],
            albums: vec![],
            played: None,
            rated: None,
        }
    }
}

/// How to order tracks. Without a column, a library follows artist, album and
/// track, and a playlist its own order. Whether a leading "The" counts is a
/// setting.
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Sort {
    pub column: Option<SortColumn>,
    /// Highest or last first.
    pub desc: bool,
}

/// A library ID, or an address such as `spotify:track:...`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum TrackRef {
    Id(u64),
    Uri(String),
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TrackPage {
    pub genres: Vec<String>,
    pub artists: Vec<String>,
    pub albums: Vec<String>,
    /// Only when the filter names one album.
    pub album_rating: Option<u8>,
    pub total_secs: u64,
    pub tracks: Vec<Track>,
}

/// A track of the library.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: u64,
    pub uri: String,
    pub name: String,
    pub artist: String,
    pub album: String,
    /// "Uncategorized" if there is none.
    pub genre: String,
    pub disc: Option<u32>,
    pub track: Option<u32>,
    pub duration_secs: u64,
    pub enabled: bool,
    pub play_count: u32,
    /// In seconds since 1970, as is `added_at`.
    pub last_played_at: Option<u64>,
    pub added_at: Option<u64>,
    pub release_date: Option<String>,
    pub kind: Option<String>,
    pub bitrate_kbps: Option<u32>,
    /// The genre is not the one Spotify or the file gave.
    pub genre_edited: bool,
    pub is_local: bool,
    pub rating: Option<RatingView>,
}

impl Track {
    fn new(row: TrackView<'_>) -> Self {
        let text = |value: Option<&str>| value.unwrap_or_default().to_owned();
        Self {
            id: row.id,
            uri: row.uri.into(),
            name: row.name.into(),
            artist: text(row.art),
            album: text(row.alb),
            genre: text(row.cat),
            disc: row.disc_no,
            track: row.track_no,
            duration_secs: row.duration_secs,
            enabled: row.enabled,
            play_count: row.play_count,
            last_played_at: row.last_played_at,
            added_at: row.added_at,
            release_date: row.release_date.map(Into::into),
            kind: row.kind.map(Into::into),
            bitrate_kbps: row.bitrate_kbps,
            genre_edited: row.overridden,
            is_local: row.is_local,
            rating: row.rating,
        }
    }
}

#[derive(Debug, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListRow<'a> {
    /// Only for tracks in the library.
    pub id: Option<u64>,
    pub uri: &'a str,
    pub name: &'a str,
    #[serde(rename = "artist")]
    pub art: &'a str,
    #[serde(rename = "album")]
    pub alb: &'a str,
    pub duration_secs: u64,
    /// Tracks that are not enabled only play when chosen.
    pub enabled: bool,
}

/// A list as it was when it was read. Reading a row copies nothing, so a
/// frontend can keep the list and only ask for the rows in view.
pub struct TrackList {
    library: Arc<Library>,
    rows: Rows,
    duration_secs: u64,
    /// Only made when queue rows are read.
    positions: OnceLock<HashMap<u64, usize>>,
}

enum Rows {
    Queue(PlayingQueue),
    Library {
        revision: u64,
        positions: Vec<usize>,
    },
    Playlist {
        queue: PlaylistQueue,
        rows: Vec<PlaylistEntry>,
    },
}

enum PlaylistEntry {
    Library(usize),
    Outside(Box<Outside>),
}

struct Outside {
    uri: String,
    name: String,
    art: String,
    alb: String,
    duration_secs: u64,
}

impl TrackList {
    fn new(library: Arc<Library>, rows: Rows) -> Self {
        let position = |&position: &usize| library.tracks()[position].duration.as_secs();
        let duration_secs = match &rows {
            Rows::Queue(queue) => queue.duration_secs(),
            Rows::Library { positions, .. } => positions.iter().map(position).sum(),
            Rows::Playlist { rows, .. } => rows
                .iter()
                .map(|row| match row {
                    PlaylistEntry::Library(row) => position(row),
                    PlaylistEntry::Outside(track) => track.duration_secs,
                })
                .sum(),
        };
        Self {
            library,
            rows,
            duration_secs,
            positions: OnceLock::new(),
        }
    }

    pub fn len(&self) -> usize {
        match &self.rows {
            Rows::Queue(queue) => queue.len(),
            Rows::Library { positions, .. } => positions.len(),
            Rows::Playlist { rows, .. } => rows.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How long all of it plays.
    pub fn duration_secs(&self) -> u64 {
        self.duration_secs
    }

    /// For the queue, its `SessionState::queue_revision`.
    pub fn queue_revision(&self) -> Option<u64> {
        match &self.rows {
            Rows::Queue(queue) => Some(queue.revision()),
            _ => None,
        }
    }

    pub fn get(&self, index: usize) -> Option<ListRow<'_>> {
        match &self.rows {
            Rows::Queue(queue) => queue.get(index).map(|track| ListRow {
                // A queue numbers tracks outside the library too.
                id: Some(track.id).filter(|id| {
                    let positions = self.positions.get_or_init(|| positions(&self.library));
                    positions
                        .get(id)
                        .is_some_and(|&row| self.library.tracks()[row].uri == track.uri)
                }),
                uri: &track.uri,
                name: &track.name,
                art: &track.art,
                alb: &track.alb,
                duration_secs: track.duration_secs,
                enabled: true,
            }),
            Rows::Library { positions, .. } => {
                positions.get(index).map(|&row| self.library_row(row))
            }
            Rows::Playlist { rows, .. } => rows.get(index).map(|row| match row {
                PlaylistEntry::Library(row) => self.library_row(*row),
                PlaylistEntry::Outside(track) => ListRow {
                    id: None,
                    uri: &track.uri,
                    name: &track.name,
                    art: &track.art,
                    alb: &track.alb,
                    duration_secs: track.duration_secs,
                    enabled: true,
                },
            }),
        }
    }

    /// The first row with a track.
    pub fn position(&self, uri: &str) -> Option<usize> {
        match &self.rows {
            Rows::Queue(queue) => queue.position(uri),
            _ => (0..self.len()).find(|&row| self.get(row).is_some_and(|row| row.uri == uri)),
        }
    }

    fn library_row(&self, position: usize) -> ListRow<'_> {
        let track = &self.library.tracks()[position];
        ListRow {
            id: Some(track.id.0),
            uri: &track.uri,
            name: &track.name,
            art: &track.art,
            alb: &track.alb,
            duration_secs: track.duration.as_secs(),
            enabled: track.enabled,
        }
    }
}

/// Looking up many tracks one by one can scan the library for each.
fn positions(library: &Library) -> HashMap<u64, usize> {
    let ids = library.tracks().iter().map(|track| track.id.0);
    ids.enumerate().map(|(row, id)| (id, row)).collect()
}

fn resources(library: &Library, tracks: Vec<TrackRef>) -> Result<Vec<PlaybackResource>, String> {
    // One track is found soonest by looking for it. Many need an index.
    let many = tracks.len() > 1;
    let any = |uri: bool| {
        many && tracks
            .iter()
            .any(|track| matches!(track, TrackRef::Uri(_)) == uri)
    };
    let by_uri = any(true).then(|| library.tracks_by_uri());
    let by_id = any(false).then(|| positions(library));
    let resource = |(index, track): (usize, TrackRef)| match track {
        TrackRef::Id(id) => {
            let row = by_id.as_ref().and_then(|rows| rows.get(&id));
            // The library also knows the IDs that tracks had before a merge.
            row.and_then(|&row| library.tracks().get(row))
                .or_else(|| library.get(TrackId(id)))
                .map(|track| PlaybackResource {
                    id,
                    uri: track.uri.clone(),
                })
                .ok_or_else(|| format!("unknown track id {id}"))
        }
        TrackRef::Uri(uri) => {
            let track = match &by_uri {
                Some(tracks) => tracks.get(uri.as_str()).copied(),
                None => library.get_by_uri(&uri),
            };
            let id = track.map_or(OUTSIDE_LIBRARY + index as u64, |track| track.id.0);
            Ok(PlaybackResource { id, uri })
        }
    };
    tracks.into_iter().enumerate().map(resource).collect()
}

/// The queue as a reply.
#[derive(JsonSchema)]
#[schemars(with = "QueueReply<'static>")]
pub struct Queue(pub TrackList);

#[derive(Serialize, JsonSchema)]
#[serde(rename = "Queue")]
struct QueueReply<'a> {
    /// The position of the current track.
    index: Option<usize>,
    /// For `playQueued`.
    revision: Option<u64>,
    tracks: Vec<ListRow<'a>>,
}

impl Serialize for Queue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let list = &self.0;
        let index = match &list.rows {
            Rows::Queue(queue) => queue.index(),
            _ => None,
        };
        QueueReply {
            index,
            revision: list.queue_revision(),
            tracks: (0..list.len()).filter_map(|row| list.get(row)).collect(),
        }
        .serialize(serializer)
    }
}

/// A playlist's rows, in the order asked for.
#[derive(JsonSchema)]
#[schemars(with = "Vec<PlaylistTrack<'static>>")]
pub struct PlaylistTracks {
    list: TrackList,
    order: Option<Vec<u32>>,
}

#[derive(Serialize, JsonSchema)]
struct PlaylistTrack<'a> {
    /// The place in the playlist, from 0.
    position: usize,
    #[serde(flatten)]
    row: ListRow<'a>,
}

impl PlaylistTracks {
    /// Each row, and its place in the playlist.
    pub fn rows(&self) -> impl Iterator<Item = (usize, ListRow<'_>)> {
        let count = self.order.as_ref().map_or(self.list.len(), Vec::len);
        (0..count).filter_map(|at| {
            let place = self.order.as_ref().map_or(at, |order| order[at] as usize);
            Some((place, self.list.get(place)?))
        })
    }
}

impl Serialize for PlaylistTracks {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let row = |(position, row)| PlaylistTrack { position, row };
        serializer.collect_seq(self.rows().map(row))
    }
}

impl Services {
    /// Answers at once, for a frontend that draws from this.
    pub fn track(&self, id: u64) -> Option<Track> {
        let library = self.library.read_snapshot();
        let track = library.get(TrackId(id))?;
        let rating = library.effective_rating(track);
        Some(Track::new(TrackView::from_track(track, rating)))
    }

    fn sort(&self, sort: Sort) -> TrackSort {
        TrackSort {
            column: sort.column,
            desc: sort.desc,
            ignore_leading_the: self.settings.shared().ignore_leading_the,
        }
    }

    fn track_lookup(&self, filter: TrackFilter, sort: Sort) -> (BrowseRequest, SelectionDto) {
        let request = BrowseRequest {
            source: filter.source,
            query: filter.query,
            known_revision: None,
            known_stats: None,
            sort: self.sort(sort),
        };
        let selection = SelectionDto {
            cat: filter.genres,
            art: filter.artists,
            alb: filter.albums,
        };
        (request, selection)
    }

    /// Tracks of the library, copied, with what they can be narrowed by.
    pub async fn tracks(
        self: &Arc<Self>,
        filter: TrackFilter,
        sort: Sort,
    ) -> Result<TrackPage, UserMessage> {
        let services = Arc::clone(self);
        crate::tasks::spawn_blocking(move || {
            let marks = filter.marks();
            let (request, selection) = services.track_lookup(filter, sort);
            validate_browse_input(&selection, request.query.as_deref())?;
            let snapshot = services.library.browse_snapshot(None);
            let reply = services.application.inspect(&snapshot, request, selection);
            let Projection::Browse(view) = reply.view else {
                return Err("The library view is incomplete.".into());
            };
            let BrowseTracks::Tracks(rows) = &view.tracks else {
                return Err("The library view is incomplete.".into());
            };
            let tracks: Vec<_> = rows
                .iter()
                .filter(|row| marks.keep(row))
                .map(Track::new)
                .collect();
            Ok(TrackPage {
                genres: view.facets.cats.unwrap_or_default(),
                artists: view.facets.arts.unwrap_or_default(),
                albums: view.facets.albs.unwrap_or_default(),
                album_rating: view.album_rating,
                total_secs: tracks.iter().map(|track| track.duration_secs).sum(),
                tracks,
            })
        })
        .await
        .map_err(|error| error.to_string())?
    }

    /// Plays what `tracks` lists.
    pub async fn play_library(
        self: &Arc<Self>,
        filter: TrackFilter,
        sort: Sort,
        start: Option<usize>,
    ) -> Result<PlayOutcome, UserMessage> {
        let services = Arc::clone(self);
        let find = crate::tasks::spawn_blocking(move || {
            let marks = filter.marks();
            let (request, selection) = services.track_lookup(filter, sort);
            validate_browse_input(&selection, request.query.as_deref())?;
            let snapshot = services.library.browse_snapshot(None);
            let keep = |row: &TrackView<'_>| marks.keep(row);
            let keep: Option<&dyn Fn(&TrackView<'_>) -> bool> =
                if marks.any() { Some(&keep) } else { None };
            services
                .application
                .library_queue(&snapshot, request, selection, keep)
        });
        self.play_found(async {
            let queue = find.await.map_err(|error| error.to_string())??;
            let queue = QueueRequest::Library(queue);
            Ok(PlayRequest { queue, start })
        })
        .await
    }

    /// The sorted positions, or none in the playlist's own order.
    async fn sorted_positions(
        &self,
        queue: &PlaylistQueue,
        sort: Sort,
    ) -> Result<Option<Vec<u32>>, UserMessage> {
        if sort.column.is_none() {
            return Ok(None);
        }
        let order = self.playlist_order(queue.clone(), self.sort(sort));
        order.await.map(Some)
    }

    pub async fn sorted_playlist(
        self: &Arc<Self>,
        id: String,
        sort: Sort,
    ) -> Result<PlaylistTracks, UserMessage> {
        let list = self.track_list(ListSource::Playlist(id)).await?;
        let Rows::Playlist { queue, .. } = &list.rows else {
            return Err("The playlist could not be read.".into());
        };
        let order = self.sorted_positions(queue, sort).await?;
        Ok(PlaylistTracks { list, order })
    }

    /// Plays what `sorted_playlist` lists. `start` is a place in that order.
    pub async fn play_playlist(
        self: &Arc<Self>,
        id: &str,
        sort: Sort,
        start: Option<usize>,
    ) -> Result<PlayOutcome, UserMessage> {
        self.play_found(async {
            let mut queue = self
                .playlist_tracks(id.into(), None, None, |_| {}, |reply| Ok(reply.queue))
                .await?;
            let order = self.sorted_positions(&queue, sort).await?;
            queue.positions = order.map(|order| order.into_iter().map(|at| at as usize).collect());
            let queue = QueueRequest::Playlist(queue);
            Ok(PlayRequest { queue, start })
        })
        .await
    }

    /// Plays tracks in this order, whether or not they are in the library.
    pub async fn play_tracks(
        self: &Arc<Self>,
        tracks: &[TrackRef],
        start: Option<usize>,
    ) -> Result<PlayOutcome, UserMessage> {
        self.play_tracks_from(async { Ok(tracks.to_vec()) }, start)
            .await
    }

    /// Pauses or resumes the track if it is the current one, and says whether
    /// it is.
    pub async fn toggle_if_current(
        self: &Arc<Self>,
        track: &TrackRef,
    ) -> Result<bool, UserMessage> {
        let player = self.player();
        let current = !player.external
            && match track {
                TrackRef::Id(id) => player.track_id == Some(*id),
                TrackRef::Uri(uri) => player.uri.as_ref() == Some(uri),
            };
        if current {
            self.toggle_playback().await?;
        }
        Ok(current)
    }

    /// Plays the tracks that `find` returns, such as those of an album on
    /// Spotify. Whatever is played or stopped while it looks wins.
    pub async fn play_tracks_from(
        self: &Arc<Self>,
        find: impl Future<Output = Result<Vec<TrackRef>, UserMessage>>,
        start: Option<usize>,
    ) -> Result<PlayOutcome, UserMessage> {
        self.play_found(async {
            let queue = QueueRequest::Resources(self.resources(find.await?).await?);
            Ok(PlayRequest { queue, start })
        })
        .await
    }

    /// Whether the library has any music, without listing it.
    pub fn has_music(&self) -> bool {
        let library = self.library.read_snapshot();
        let mut tracks = library.tracks().iter();
        tracks.any(|track| track.source == SourceId::Music)
    }

    /// Adds tracks to the end of the queue. If there is none, they wait there
    /// until something plays them.
    pub async fn add_to_queue(&self, tracks: &[TrackRef]) -> Result<(), UserMessage> {
        self.add_resources(self.resources(tracks.to_vec()).await?)
            .await
            .map_err(Into::into)
    }

    async fn resources(&self, tracks: Vec<TrackRef>) -> Result<Vec<PlaybackResource>, String> {
        let library = self.library.read_snapshot();
        crate::tasks::spawn_blocking(move || resources(&library, tracks))
            .await
            .map_err(|error| error.to_string())?
    }

    pub async fn track_list(
        self: &Arc<Self>,
        source: ListSource,
    ) -> Result<TrackList, UserMessage> {
        match source {
            ListSource::Queue => {
                let library = self.library.read_snapshot();
                let queue = self.playback.queue().await;
                Ok(TrackList::new(library, Rows::Queue(queue)))
            }
            ListSource::Library => {
                let services = Arc::clone(self);
                crate::tasks::spawn_blocking(move || services.all_music())
                    .await
                    .map_err(|error| error.to_string())?
                    .map_err(Into::into)
            }
            ListSource::Playlist(id) => {
                self.playlist_tracks(
                    id,
                    None,
                    None,
                    |_| {},
                    |reply| {
                        let library = reply.library;
                        let positions = positions(&library);
                        let known =
                            |id: u64| positions.get(&id).copied().map(PlaylistEntry::Library);
                        let row = |row: PlaylistRow<'_>| match row {
                            PlaylistRow::Catalog(id) => known(id),
                            PlaylistRow::Full(track) => track.id.and_then(known),
                            PlaylistRow::External(track) => {
                                Some(PlaylistEntry::Outside(Box::new(Outside {
                                    uri: track.0.into(),
                                    name: track.1.into(),
                                    art: track.2.into(),
                                    alb: track.3.into(),
                                    duration_secs: track.4,
                                })))
                            }
                        };
                        let rows = reply.rows.unwrap_or_default().into_iter();
                        let rows = rows
                            .map(row)
                            .collect::<Option<_>>()
                            .ok_or("The playlist could not be read.")?;
                        let queue = reply.queue;
                        Ok(TrackList::new(library, Rows::Playlist { queue, rows }))
                    },
                )
                .await
            }
        }
    }

    fn all_music(&self) -> Result<TrackList, String> {
        let snapshot = self.library.browse_snapshot(None);
        let library = snapshot.shared_library();
        let reply =
            self.application
                .inspect(&snapshot, BrowseRequest::default(), SelectionDto::default());
        let Projection::Browse(view) = reply.view else {
            return Err("The library is unavailable.".into());
        };
        let (BrowseTracks::Tracks(rows), Some(revision)) = (&view.tracks, view.queue_revision)
        else {
            return Err("The library is unavailable.".into());
        };
        let stored = positions(&library);
        let positions = rows
            .ids()
            .filter_map(|id| stored.get(&id).copied())
            .collect();
        Ok(TrackList::new(
            library,
            Rows::Library {
                revision,
                positions,
            },
        ))
    }

    /// Plays a list. Without a position, shuffle may choose the first track,
    /// and the queue plays on where it is. Fails once the list has changed.
    pub async fn play_list(
        self: &Arc<Self>,
        list: &TrackList,
        start: Option<usize>,
    ) -> Result<PlayOutcome, UserMessage> {
        let queue = match &list.rows {
            Rows::Queue(queue) => {
                let index = start.or(queue.index()).unwrap_or(0);
                return self.play_queued(queue.revision(), index).await;
            }
            Rows::Library { revision, .. } => QueueRequest::Library(LibraryQueue {
                revision: *revision,
                order: LibraryOrder::Source,
            }),
            Rows::Playlist { queue, .. } => QueueRequest::Playlist(queue.clone()),
        };
        self.play(PlayRequest { queue, start }, None).await
    }
}

#[cfg(test)]
mod tests;
