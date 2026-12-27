//! Playback order and the current session projected for subscribers.
//! Track storage, transport and view navigation live outside these values.
use serde::{Deserialize, Serialize};
use std::{
    ops::{Deref, Range},
    sync::Arc,
};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotTrack {
    pub id: u64,
    pub uri: String,
    pub name: String,
    pub art: String,
    pub alb: String,
    pub duration_secs: u64,
}

impl SnapshotTrack {
    /// A playlist alias may carry an occurrence ID distinct from the catalog ID.
    pub fn from_library(id: u64, track: &crate::TrackRecord) -> SnapshotTrack {
        SnapshotTrack {
            id,
            uri: track.uri.clone(),
            name: track.name.clone(),
            art: track.art.clone(),
            alb: track.alb.clone(),
            duration_secs: track.duration.as_secs(),
        }
    }
}

#[derive(
    Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct SessionState {
    /// Zero-based offset in the active (filtered and possibly shuffled) queue.
    pub queue_index: Option<usize>,
    pub queue_length: usize,
    /// Changes with the tracks in the queue or their order, so that a frontend
    /// knows when to read the queue again.
    pub queue_revision: u64,
    pub track_id: Option<u64>,
    pub uri: Option<String>,
    pub elapsed: u64,
    pub is_playing: bool,
    /// Stopped at this track. Playing starts it again from its beginning.
    pub stopped: bool,
    pub external: bool,
    pub name: Option<String>,
    #[serde(rename = "artist")]
    pub art: Option<String>,
    #[serde(rename = "album")]
    pub alb: Option<String>,
    pub duration_secs: Option<u64>,
    pub volume_supported: bool,
    pub shuffle: bool,
}

impl SessionState {
    pub fn active(
        queue_index: usize,
        queue_length: usize,
        track: &SnapshotTrack,
        elapsed: u64,
        is_playing: bool,
        volume_supported: bool,
        shuffle: bool,
    ) -> Self {
        Self {
            queue_index: Some(queue_index),
            queue_length,
            queue_revision: 0,
            track_id: Some(track.id),
            uri: Some(track.uri.clone()),
            elapsed,
            is_playing,
            stopped: false,
            external: false,
            name: Some(track.name.clone()),
            art: Some(track.art.clone()),
            alb: Some(track.alb.clone()),
            duration_secs: Some(track.duration_secs),
            volume_supported,
            shuffle,
        }
    }
}

/// Playback positions in a pinned queue. Clones and contiguous runs share
/// the same order. Only an edit needs independent storage.
#[derive(Clone, Debug)]
pub struct PlaybackOrder {
    positions: Arc<Vec<usize>>,
    range: Range<usize>,
}

impl Deref for PlaybackOrder {
    type Target = [usize];

    fn deref(&self) -> &Self::Target {
        &self.positions[self.range.clone()]
    }
}

impl PlaybackOrder {
    pub fn canonical(len: usize) -> Self {
        Self {
            positions: Arc::new((0..len).collect()),
            range: 0..len,
        }
    }

    /// An order that was saved. Each occurrence may be in it once.
    pub fn from_positions(positions: Vec<usize>, original_len: usize) -> Option<Self> {
        let mut seen = vec![false; original_len];
        let valid = positions
            .iter()
            .all(|&at| at < original_len && !std::mem::replace(&mut seen[at], true));
        let range = 0..positions.len();
        valid.then(|| Self {
            positions: Arc::new(positions),
            range,
        })
    }

    /// Narrow to a run relative to the current order, without copying it.
    pub fn restrict(&mut self, range: Range<usize>) {
        assert!(range.start <= range.end && range.end <= self.len());
        self.range = self.range.start + range.start..self.range.start + range.end;
    }

    fn editable(&mut self) -> &mut Vec<usize> {
        if self.range != (0..self.positions.len()) {
            self.positions = Arc::new(self.to_vec());
            self.range = 0..self.positions.len();
        }
        Arc::make_mut(&mut self.positions)
    }

    /// Occurrences added to the original order play after all others.
    pub fn extend(&mut self, added: Range<usize>) {
        let positions = self.editable();
        positions.extend(added);
        self.range.end = positions.len();
    }

    pub fn permute_from(&mut self, start: usize, permute: impl FnOnce(&mut [usize])) {
        if self.len().saturating_sub(start) > 1 {
            permute(&mut self.editable()[start..]);
        }
    }

    /// Restore the original order of surviving occurrences. A complete queue
    /// can be regenerated linearly. A filtered queue must keep its exclusions.
    pub fn restore(&mut self, current: usize, original_len: usize) -> usize {
        let occurrence = self[current];
        if self.len() == original_len {
            *self = Self::canonical(original_len);
            return occurrence;
        }
        self.editable().sort_unstable();
        self.binary_search(&occurrence)
            .expect("current occurrence is retained")
    }

    /// Keep the order shared if no occurrence is excluded.
    pub fn remove_matching(&mut self, mut remove: impl FnMut(usize) -> bool) -> bool {
        let Some(first) = self.iter().position(|&i| remove(i)) else {
            return false;
        };
        let mut index = 0;
        let positions = self.editable();
        positions.retain(|&i| {
            let keep = index < first || (index != first && !remove(i));
            index += 1;
            keep
        });
        self.range.end = positions.len();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_share_positions_and_edits_leave_older_views_intact() {
        let original = PlaybackOrder::canonical(8);
        let mut run = original.clone();
        run.restrict(1..7);
        run.restrict(1..5);
        assert_eq!(&*run, [2, 3, 4, 5]);
        assert!(!run.remove_matching(|i| i == 6));
        assert!(Arc::ptr_eq(&original.positions, &run.positions));
        run.permute_from(1, |suffix| suffix.reverse());
        assert_eq!(&*run, [2, 5, 4, 3]);
        let saved = run.clone();
        assert!(run.remove_matching(|i| i % 2 == 0));
        assert_eq!(&*run, [5, 3]);
        assert_eq!(&*saved, [2, 5, 4, 3]);
        run.extend(8..10);
        assert_eq!(&*run, [5, 3, 8, 9]);
        assert_eq!(&*original, [0, 1, 2, 3, 4, 5, 6, 7]);
    }
}
