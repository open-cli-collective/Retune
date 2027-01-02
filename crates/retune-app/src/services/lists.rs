//! Lists of tracks to show and to play from, the same for every source.
mod songs;
pub use songs::{
    Song, SongBrowser, SongFacet, SongFocus, SongGroups, SongList, SongPlayback, SongQuery,
    SongRead, SongReply, SongSelection, SongView,
};
mod updates;
use super::{views::validate_browse_input, Services};
use crate::library::BrowseSnapshot;
use crate::{
    library_view::{BrowseTracks, Projection, RatingView, SelectionDto, TrackView},
    message::UserMessage,
    playback::{PlayOutcome, PlayRequest, PlayingQueue, QueueRequest},
    playback_resources::{PlaybackResource, PlaylistQueue, OUTSIDE_LIBRARY},
    playlist_view::PlaylistRow,
    track_order::{SortColumn, TrackSort},
    BrowseRequest,
};
use retune_core::model::{SourceId, TrackId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, Serializer};
use std::{future::Future, sync::Arc};
pub use updates::{TrackActivity, TrackCursor};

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
    snapshot: BrowseSnapshot,
    follows_activity: bool,
    rows: Rows,
    duration_secs: u64,
}

enum Rows {
    Queue(PlayingQueue),
    Library(crate::application::LibraryPlan),
    Playlist {
        queue: PlaylistQueue,
        rows: Vec<PlaylistEntry>,
        order: Option<Vec<u32>>,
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
    fn new(snapshot: BrowseSnapshot, rows: Rows) -> Self {
        let position = |&position: &usize| snapshot.library().tracks()[position].duration.as_secs();
        let duration_secs = match &rows {
            Rows::Queue(queue) => queue.duration_secs(),
            Rows::Library(plan) => (0..plan.len())
                .filter_map(|row| plan.position(row))
                .map(|row| position(&row))
                .sum(),
            Rows::Playlist { rows, .. } => rows
                .iter()
                .map(|row| match row {
                    PlaylistEntry::Library(row) => position(row),
                    PlaylistEntry::Outside(track) => track.duration_secs,
                })
                .sum(),
        };
        Self {
            snapshot,
            follows_activity: false,
            rows,
            duration_secs,
        }
    }

    pub fn len(&self) -> usize {
        match &self.rows {
            Rows::Queue(queue) => queue.len(),
            Rows::Library(plan) => plan.len(),
            Rows::Playlist { rows, .. } => rows.len(),
        }
    }

    /// Visible positions are an increasing subsequence of this list.
    fn playback_queue(&self, visible: Option<&[usize]>) -> Option<QueueRequest> {
        Some(match &self.rows {
            Rows::Library(plan) => QueueRequest::Library(match visible {
                Some(rows) => plan.selected_queue(rows),
                None => plan.queue(),
            }),
            Rows::Playlist { queue, order, .. } => {
                // PlaylistQueue accepts only a full permutation.
                if visible.is_some_and(|rows| rows.len() != self.len()) {
                    return None;
                }
                let mut queue = queue.clone();
                queue.positions = order
                    .as_ref()
                    .map(|order| order.iter().map(|&at| at as usize).collect());
                QueueRequest::Playlist(queue)
            }
            Rows::Queue(_) => return None,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How long all of it plays.
    pub fn duration_secs(&self) -> u64 {
        self.duration_secs
    }

    /// Session-local guard for edits by source position.
    pub fn playlist_generation(&self) -> Option<u64> {
        match &self.rows {
            Rows::Playlist { queue, .. } => Some(queue.generation),
            _ => None,
        }
    }

    /// For the queue, its `SessionState::queue_revision`.
    pub fn queue_revision(&self) -> Option<u64> {
        match &self.rows {
            Rows::Queue(queue) => Some(queue.revision()),
            _ => None,
        }
    }

    /// Translate a displayed row back to its source, preserving repeats.
    /// Selection and playback take display indexes. Playlist edits take source indexes.
    pub fn source_row(&self, index: usize) -> Option<usize> {
        if index >= self.len() {
            return None;
        }
        match &self.rows {
            Rows::Library(plan) => plan.source_row(index),
            Rows::Playlist { order, .. } => match order {
                Some(order) => order.get(index).map(|&row| row as usize),
                None => Some(index),
            },
            Rows::Queue(_) => Some(index),
        }
    }

    pub fn get(&self, index: usize) -> Option<ListRow<'_>> {
        match &self.rows {
            Rows::Queue(queue) => queue.get(index).map(|track| ListRow {
                // A queue numbers tracks outside the library too.
                id: Some(track.id).filter(|id| {
                    self.snapshot
                        .visible_position(*id)
                        .is_some_and(|row| self.snapshot.library().tracks()[row].uri == track.uri)
                }),
                uri: &track.uri,
                name: &track.name,
                art: &track.art,
                alb: &track.alb,
                duration_secs: track.duration_secs,
                enabled: true,
            }),
            Rows::Library(plan) => plan.position(index).map(|row| self.library_row(row)),
            Rows::Playlist { rows, .. } => rows.get(self.source_row(index)?).map(|row| match row {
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

    /// Complete library metadata from this list's snapshot. An external
    /// row or a queue entry without a matching identity returns None.
    pub fn library_track(&self, index: usize) -> Option<Track> {
        self.library_view(index, true).map(Track::new)
    }

    fn library_view(&self, index: usize, include_rating: bool) -> Option<TrackView<'_>> {
        let position = match &self.rows {
            Rows::Library(plan) => plan.position(index)?,
            Rows::Playlist { rows, .. } => match rows.get(self.source_row(index)?)? {
                PlaylistEntry::Library(row) => *row,
                PlaylistEntry::Outside(_) => return None,
            },
            Rows::Queue(_) => self.snapshot.visible_position(self.get(index)?.id?)?,
        };
        let library = self.snapshot.library();
        let track = library.tracks().get(position)?;
        Some(TrackView::from_track(
            track,
            if include_rating {
                library.effective_rating(track)
            } else {
                None
            },
        ))
    }

    /// The first row with a track.
    pub fn position(&self, uri: &str) -> Option<usize> {
        match &self.rows {
            Rows::Queue(queue) => queue.position(uri),
            _ => (0..self.len()).find(|&row| self.get(row).is_some_and(|row| row.uri == uri)),
        }
    }

    fn library_row(&self, position: usize) -> ListRow<'_> {
        let track = &self.snapshot.library().tracks()[position];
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

fn resources(
    snapshot: &BrowseSnapshot,
    tracks: Vec<TrackRef>,
) -> Result<Vec<PlaybackResource>, String> {
    let library = snapshot.library();
    // One track is found soonest by looking for it. Many need an index.
    let many = tracks.len() > 1;
    let resource = |(index, track): (usize, TrackRef)| match track {
        TrackRef::Id(id) => {
            let row = many.then(|| snapshot.visible_position(id)).flatten();
            // The library also knows the IDs that tracks had before a merge.
            row.and_then(|row| library.tracks().get(row))
                .or_else(|| library.get(TrackId(id)))
                .map(|track| PlaybackResource {
                    id,
                    uri: track.uri.clone(),
                })
                .ok_or_else(|| format!("unknown track id {id}"))
        }
        TrackRef::Uri(uri) => {
            let track = if many {
                snapshot.resolved_track(&uri)
            } else {
                snapshot.play_position(&uri).map(|at| &library.tracks()[at])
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
    #[schemars(with = "Vec<ListRow<'a>>")]
    #[serde(serialize_with = "serialize_rows")]
    tracks: &'a TrackList,
}

fn serialize_rows<S: Serializer>(list: &TrackList, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq((0..list.len()).filter_map(|row| list.get(row)))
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
            tracks: list,
        }
        .serialize(serializer)
    }
}

/// A playlist's rows, in the order asked for.
#[derive(JsonSchema)]
#[schemars(with = "Vec<PlaylistTrack<'static>>")]
pub struct PlaylistTracks {
    list: TrackList,
}

#[derive(Serialize, JsonSchema)]
struct PlaylistTrack<'a> {
    /// The place in the playlist, from 0.
    position: usize,
    #[serde(flatten)]
    row: ListRow<'a>,
}

impl PlaylistTracks {
    pub fn generation(&self) -> u64 {
        self.list
            .playlist_generation()
            .expect("a playlist always has a queue")
    }

    /// Each row, and its place in the playlist.
    pub fn rows(&self) -> impl Iterator<Item = (usize, ListRow<'_>)> {
        (0..self.list.len()).filter_map(|at| Some((self.list.source_row(at)?, self.list.get(at)?)))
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
            let snapshot = services.library.browse_snapshot(None);
            services
                .plan_rows(&snapshot, filter, sort)
                .map(crate::application::LibraryPlan::into_queue)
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
        Ok(PlaylistTracks {
            list: self.playlist_list(id, sort).await?,
        })
    }

    /// Keep a compact display order for play_list, including duplicate rows.
    pub async fn playlist_list(
        self: &Arc<Self>,
        id: String,
        sort: Sort,
    ) -> Result<TrackList, UserMessage> {
        let mut list = self.track_list(ListSource::Playlist(id)).await?;
        let Rows::Playlist {
            queue,
            rows,
            order: display,
        } = &mut list.rows
        else {
            return Err("The playlist could not be read.".into());
        };
        if let Some(order) = self.sorted_positions(queue, sort).await? {
            if order.len() != rows.len() || order.iter().any(|&at| at as usize >= rows.len()) {
                return Err("The playlist changed while sorting.".into());
            }
            *display = Some(order);
        }
        list.follows_activity = self.sort(sort).follows_activity();
        Ok(list)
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
    }

    async fn resources(&self, tracks: Vec<TrackRef>) -> Result<Vec<PlaybackResource>, String> {
        let library = self.library.browse_snapshot(None);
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
                let library = self.library.browse_snapshot(None);
                let queue = self.playback.queue().await;
                Ok(TrackList::new(library, Rows::Queue(queue)))
            }
            ListSource::Library => {
                self.library_list(TrackFilter::default(), Sort::default())
                    .await
            }
            ListSource::Playlist(id) => {
                self.playlist_tracks(
                    id,
                    None,
                    None,
                    |_| {},
                    |reply| {
                        let library = reply.snapshot.pinned();
                        let known =
                            |id: u64| library.visible_position(id).map(PlaylistEntry::Library);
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
                        Ok(TrackList::new(
                            library,
                            Rows::Playlist {
                                queue,
                                rows,
                                order: None,
                            },
                        ))
                    },
                )
                .await
            }
        }
    }

    fn plan_rows(
        &self,
        snapshot: &BrowseSnapshot,
        filter: TrackFilter,
        sort: Sort,
    ) -> Result<crate::application::LibraryPlan, UserMessage> {
        let marks = filter.marks();
        let (request, selection) = self.track_lookup(filter, sort);
        validate_browse_input(&selection, request.query.as_deref())?;
        let keep = |row: &TrackView<'_>| marks.keep(row);
        self.application.library_plan(
            snapshot,
            request,
            selection,
            if marks.any() { Some(&keep) } else { None },
        )
    }

    /// Pin the displayed order for a virtualized native list and play_list.
    pub async fn library_list(
        self: &Arc<Self>,
        filter: TrackFilter,
        sort: Sort,
    ) -> Result<TrackList, UserMessage> {
        let services = self.clone();
        crate::tasks::spawn_blocking(move || {
            let snapshot = services.library.browse_snapshot(None);
            let follows_activity = filter.marks().any() || services.sort(sort).follows_activity();
            let plan = services.plan_rows(&snapshot, filter, sort)?;
            let mut list = TrackList::new(snapshot, Rows::Library(plan));
            list.follows_activity = follows_activity;
            Ok(list)
        })
        .await
        .map_err(|error| error.to_string())?
    }

    /// Plays a list. Without a position, shuffle may choose the first track,
    /// and the queue plays on where it is. Fails once the list has changed.
    pub async fn play_list(
        self: &Arc<Self>,
        list: &TrackList,
        start: Option<usize>,
    ) -> Result<PlayOutcome, UserMessage> {
        if let Rows::Queue(queue) = &list.rows {
            let index = start.or(queue.index()).unwrap_or(0);
            return self.play_queued(queue.revision(), index).await;
        }
        let queue = list.playback_queue(None).expect("complete non-queue list");
        self.play(PlayRequest { queue, start }, None).await
    }
}

#[cfg(test)]
mod tests;
