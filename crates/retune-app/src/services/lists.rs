//! Lists of tracks to show and to play from, the same for every source.
use super::Services;
use crate::{
    library_view::{BrowseTracks, Projection, SelectionDto},
    playback::{PlayOutcome, PlayRequest, PlayingQueue, QueueRequest},
    playback_resources::{LibraryOrder, LibraryQueue, PlaybackResource, PlaylistQueue},
    playlist_view::PlaylistRow,
    BrowseRequest,
};
use retune_core::model::{Library, TrackId};
use serde::Serialize;
use std::{
    collections::HashMap,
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

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListRow<'a> {
    /// Only for tracks in the library.
    pub id: Option<u64>,
    pub uri: &'a str,
    pub name: &'a str,
    pub art: &'a str,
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

impl Services {
    pub async fn track_list(self: &Arc<Self>, source: ListSource) -> Result<TrackList, String> {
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
    ) -> Result<PlayOutcome, String> {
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

    /// Plays tracks of the library, in this order.
    pub async fn play_tracks(self: &Arc<Self>, ids: &[u64]) -> Result<PlayOutcome, String> {
        let library = self.library.read_snapshot();
        let tracks = ids.iter().filter_map(|&id| library.get(TrackId(id)));
        let tracks = tracks.map(|track| PlaybackResource {
            id: track.id.0,
            uri: track.uri.clone(),
        });
        let queue = QueueRequest::Resources(tracks.collect());
        self.play(PlayRequest { queue, start: None }, None).await
    }
}

#[cfg(test)]
mod tests;
