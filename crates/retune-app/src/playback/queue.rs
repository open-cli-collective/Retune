use std::sync::{Arc, OnceLock};

use retune_core::model::Library;

use super::SnapshotTrack;
use crate::playback_resources::OUTSIDE_LIBRARY;

#[derive(Debug)]
pub struct QueueTracks(Rows, Option<super::PlaylistRevision>);

#[derive(Debug)]
enum Rows {
    Explicit(Vec<SnapshotTrack>),
    Library {
        library: Arc<Library>,
        positions: Vec<usize>,
        loaded: Vec<OnceLock<Box<SnapshotTrack>>>,
    },
    /// Sharing keeps adding one track cheap, and older snapshots as they are.
    Extended {
        first: Arc<QueueTracks>,
        added: Vec<Arc<SnapshotTrack>>,
    },
}

impl From<Vec<SnapshotTrack>> for QueueTracks {
    fn from(value: Vec<SnapshotTrack>) -> Self {
        Self(Rows::Explicit(value), None)
    }
}

impl QueueTracks {
    pub fn with_playlist_revision(mut self, revision: super::PlaylistRevision) -> Self {
        self.1 = Some(revision);
        self
    }
    pub(super) fn playlist_revision(&self) -> Option<&super::PlaylistRevision> {
        match &self.0 {
            Rows::Extended { first, .. } => first.playlist_revision(),
            _ => self.1.as_ref(),
        }
    }

    pub(super) fn extended(self: &Arc<Self>, tracks: Vec<SnapshotTrack>) -> Self {
        // Beyond every ID that the first tracks can have.
        const ADDED: u64 = OUTSIDE_LIBRARY + (1 << 32);
        let (first, mut added) = match &self.0 {
            Rows::Extended { first, added } => (Arc::clone(first), added.clone()),
            _ => (Arc::clone(self), vec![]),
        };
        // A queue from another frontend has its added tracks among the first.
        let taken = match &first.0 {
            Rows::Explicit(rows) => rows.iter().map(|track| track.id).max(),
            _ => None,
        };
        let next = taken.map_or(ADDED, |id| ADDED.max(id + 1));
        for mut track in tracks {
            if track.id >= OUTSIDE_LIBRARY {
                track.id = next + added.len() as u64;
            }
            added.push(Arc::new(track));
        }
        Self(Rows::Extended { first, added }, None)
    }

    /// Pin the catalog that owns these storage positions. Repeated
    /// occurrences are valid, but a foreign position must fail before play.
    pub fn indexed(library: Arc<Library>, positions: Vec<usize>) -> Result<Self, &'static str> {
        let len = library.tracks().len();
        if positions.iter().any(|&i| i >= len) {
            return Err("Invalid playback queue position.");
        }
        let loaded = (0..positions.len()).map(|_| OnceLock::new()).collect();
        Ok(Self(
            Rows::Library {
                library,
                positions,
                loaded,
            },
            None,
        ))
    }

    #[cfg(test)]
    pub fn library_positions(&self) -> Option<&[usize]> {
        match &self.0 {
            Rows::Explicit(_) | Rows::Extended { .. } => None,
            Rows::Library { positions, .. } => Some(positions),
        }
    }

    #[cfg(test)]
    pub(super) fn explicit_mut(&mut self) -> &mut Vec<SnapshotTrack> {
        let Rows::Explicit(rows) = &mut self.0 else {
            unreachable!()
        };
        rows
    }

    #[cfg(test)]
    pub(super) fn loaded_count(&self) -> usize {
        let Rows::Library { loaded, .. } = &self.0 else {
            unreachable!()
        };
        loaded.iter().filter(|slot| slot.get().is_some()).count()
    }

    pub(super) fn len(&self) -> usize {
        match &self.0 {
            Rows::Explicit(rows) => rows.len(),
            Rows::Library { positions, .. } => positions.len(),
            Rows::Extended { first, added } => first.len() + added.len(),
        }
    }

    pub(super) fn at(&self, i: usize) -> &SnapshotTrack {
        match &self.0 {
            Rows::Explicit(rows) => &rows[i],
            Rows::Library {
                library,
                positions,
                loaded,
            } => loaded[i].get_or_init(|| {
                let track = &library.tracks()[positions[i]];
                Box::new(SnapshotTrack::from_library(track.id.0, track))
            }),
            Rows::Extended { first, added } => match i.checked_sub(first.len()) {
                Some(i) => &added[i],
                None => first.at(i),
            },
        }
    }

    fn duration_secs(&self, i: usize) -> u64 {
        match &self.0 {
            Rows::Explicit(rows) => rows[i].duration_secs,
            Rows::Library {
                library, positions, ..
            } => library.tracks()[positions[i]].duration.as_secs(),
            Rows::Extended { first, added } => match i.checked_sub(first.len()) {
                Some(i) => added[i].duration_secs,
                None => first.duration_secs(i),
            },
        }
    }

    // Queue scans must not populate the metadata cache.
    pub(super) fn identity(&self, i: usize) -> (u64, &str) {
        match &self.0 {
            Rows::Explicit(rows) => (rows[i].id, &rows[i].uri),
            Rows::Library {
                library, positions, ..
            } => {
                let track = &library.tracks()[positions[i]];
                (track.id.0, &track.uri)
            }
            Rows::Extended { first, added } => match i.checked_sub(first.len()) {
                Some(i) => (added[i].id, &added[i].uri),
                None => first.identity(i),
            },
        }
    }
}

/// The queue as it plays, so shuffled if shuffle is on. It shares the tracks,
/// and stays as it is when the queue changes.
#[derive(Clone, Debug)]
pub struct PlayingQueue {
    revision: u64,
    snapshot: Option<super::Snapshot>,
}

impl PlayingQueue {
    pub(super) fn new(revision: u64, snapshot: Option<super::Snapshot>) -> Self {
        Self { revision, snapshot }
    }

    /// The same as `SessionState::queue_revision` until the queue changes.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Where the current track is.
    pub fn index(&self) -> Option<usize> {
        self.snapshot.as_ref().map(|snapshot| snapshot.index)
    }

    pub fn len(&self) -> usize {
        self.snapshot.as_ref().map_or(0, super::Snapshot::len)
    }

    pub fn get(&self, index: usize) -> Option<&SnapshotTrack> {
        let snapshot = self.snapshot.as_ref()?;
        (index < snapshot.len()).then(|| snapshot.track_at(index))
    }

    /// The first place a track has.
    pub fn position(&self, uri: &str) -> Option<usize> {
        let snapshot = self.snapshot.as_ref()?;
        (0..snapshot.len()).find(|&index| snapshot.uri_at(index) == uri)
    }

    /// How long all tracks play together. Loads none of their metadata.
    pub fn duration_secs(&self) -> u64 {
        let Some(snapshot) = &self.snapshot else {
            return 0;
        };
        let duration = |&index: &usize| snapshot.tracks.duration_secs(index);
        snapshot.order.iter().map(duration).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::super::Snapshot;
    use super::*;
    use retune_core::model::NewTrack;

    #[test]
    fn scans_and_snapshot_clones_share_only_requested_metadata() {
        let mut library = Library::new();
        for name in ["one", "two"] {
            library.add(NewTrack {
                uri: format!("file:///{name}"),
                name: name.into(),
                ..Default::default()
            });
        }
        let library = Arc::new(library);
        assert!(QueueTracks::indexed(library.clone(), vec![0, 2]).is_err());
        let queue = QueueTracks::indexed(library, vec![1, 0, 1]).unwrap();
        assert_eq!(queue.loaded_count(), 0);
        let snapshot = Snapshot::from_queue(queue, 1);
        let copy = snapshot.clone();
        assert_eq!(copy.current().name, "one");
        assert!(std::ptr::eq(copy.current(), snapshot.current()));
        assert_eq!(snapshot.tracks.identity(2).1, "file:///two");
        assert_eq!(snapshot.tracks.loaded_count(), 1);
    }
}
