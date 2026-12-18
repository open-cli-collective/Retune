use std::sync::{Arc, OnceLock};

use retune_core::model::Library;

use super::SnapshotTrack;
use crate::playback_resources::from_library;

#[derive(Debug)]
pub(crate) enum QueueTracks {
    Explicit(Vec<SnapshotTrack>),
    Library {
        library: Arc<Library>,
        positions: Vec<usize>,
        loaded: Vec<OnceLock<Box<SnapshotTrack>>>,
    },
}

impl From<Vec<SnapshotTrack>> for QueueTracks {
    fn from(value: Vec<SnapshotTrack>) -> Self {
        Self::Explicit(value)
    }
}

impl QueueTracks {
    // Positions are validated against this exact snapshot by resolve_library.
    pub(crate) fn indexed(library: Arc<Library>, positions: Vec<usize>) -> Self {
        let loaded = (0..positions.len()).map(|_| OnceLock::new()).collect();
        Self::Library {
            library,
            positions,
            loaded,
        }
    }

    pub(super) fn len(&self) -> usize {
        match self {
            Self::Explicit(rows) => rows.len(),
            Self::Library { positions, .. } => positions.len(),
        }
    }

    pub(super) fn at(&self, i: usize) -> &SnapshotTrack {
        match self {
            Self::Explicit(rows) => &rows[i],
            Self::Library {
                library,
                positions,
                loaded,
            } => loaded[i].get_or_init(|| {
                let track = &library.tracks()[positions[i]];
                Box::new(from_library(track.id.0, track))
            }),
        }
    }

    // Queue scans must not populate the metadata cache.
    pub(super) fn identity(&self, i: usize) -> (u64, &str) {
        match self {
            Self::Explicit(rows) => (rows[i].id, &rows[i].uri),
            Self::Library {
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
        let queue = QueueTracks::indexed(Arc::new(library), vec![1, 0, 1]);
        let snapshot = Snapshot::from_queue(queue, 1);
        let copy = snapshot.clone();
        assert_eq!(copy.current().name, "one");
        assert!(std::ptr::eq(copy.current(), snapshot.current()));
        assert_eq!(snapshot.tracks.identity(2).1, "file:///two");
        let QueueTracks::Library { loaded, .. } = snapshot.tracks.as_ref() else {
            unreachable!()
        };
        assert_eq!(loaded.iter().filter(|slot| slot.get().is_some()).count(), 1);
    }
}
