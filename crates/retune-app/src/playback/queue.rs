use std::sync::{Arc, OnceLock};

use retune_core::model::Library;

use super::SnapshotTrack;

#[derive(Debug)]
pub struct QueueTracks(Rows);

#[derive(Debug)]
enum Rows {
    Explicit(Vec<SnapshotTrack>),
    Library {
        library: Arc<Library>,
        positions: Vec<usize>,
        loaded: Vec<OnceLock<Box<SnapshotTrack>>>,
    },
}

impl From<Vec<SnapshotTrack>> for QueueTracks {
    fn from(value: Vec<SnapshotTrack>) -> Self {
        Self(Rows::Explicit(value))
    }
}

impl QueueTracks {
    /// Pin the catalog that owns these storage positions. Repeated
    /// occurrences are valid, but a foreign position must fail before play.
    pub fn indexed(library: Arc<Library>, positions: Vec<usize>) -> Result<Self, &'static str> {
        let len = library.tracks().len();
        if positions.iter().any(|&i| i >= len) {
            return Err("Invalid playback queue position.");
        }
        let loaded = (0..positions.len()).map(|_| OnceLock::new()).collect();
        Ok(Self(Rows::Library {
            library,
            positions,
            loaded,
        }))
    }

    pub fn library_positions(&self) -> Option<&[usize]> {
        match &self.0 {
            Rows::Explicit(_) => None,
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
        }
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
