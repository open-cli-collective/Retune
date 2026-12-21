use super::{HistoryChange, Library, TrackId, TrackRecord};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

// Positions address active rows followed by removed survivors. The ID binds
// each position to the precise order established by earlier journal frames.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayBatch(Vec<(usize, TrackId, u32, Option<u64>)>);

impl Library {
    fn history_row(&self, i: usize) -> Option<&TrackRecord> {
        if i < self.tracks.len() {
            self.tracks.get(i)
        } else {
            self.decisions.removed.get(i - self.tracks.len())
        }
    }

    fn history_row_mut(&mut self, i: usize) -> &mut TrackRecord {
        let n = self.tracks.len();
        if i < n {
            &mut self.tracks[i]
        } else {
            &mut Arc::make_mut(&mut self.decisions).removed[i - n]
        }
    }

    pub(super) fn apply_positioned_history(
        &mut self,
        changes: &[HistoryChange<'_>],
    ) -> Vec<Option<usize>> {
        let positions = self.uri_positions(changes.iter().map(|update| update.uri), true);
        for (change, position) in changes.iter().zip(&positions) {
            if let Some(i) = position {
                change.apply(self.history_row_mut(*i));
            }
        }
        positions
    }

    pub fn apply_play_increments(
        &mut self,
        increments: &std::collections::BTreeMap<String, u64>,
        latest: &std::collections::BTreeMap<String, u64>,
    ) -> PlayBatch {
        let changes = increments
            .iter()
            .map(|(uri, count)| HistoryChange {
                uri,
                count: super::HistoryCount::Add(*count),
                earliest: None,
                latest: latest.get(uri).copied(),
            })
            .collect::<Vec<_>>();

        let mut rows: Vec<_> = self
            .apply_positioned_history(&changes)
            .into_iter()
            .flatten()
            .collect();
        rows.sort_unstable();
        rows.dedup();
        PlayBatch(
            rows.into_iter()
                .map(|i| {
                    let t = self.history_row(i).expect("resolved row");
                    (i, t.id, t.play_count, t.last_played_at)
                })
                .collect(),
        )
    }
}

impl PlayBatch {
    pub fn visible_positions(&self, library: &Library) -> Vec<usize> {
        self.0
            .iter()
            .map(|row| row.0)
            .take_while(|&i| i < library.tracks.len())
            .collect()
    }

    pub fn replay(&self, library: &mut Library) -> Result<(), String> {
        let mut previous = None;
        for &(i, id, count, time) in &self.0 {
            let t = library.history_row(i).ok_or("Missing history target")?;
            if previous.is_some_and(|p| p >= i)
                || id != t.id
                || count < t.play_count
                || time < t.last_played_at
            {
                return Err("History record conflicts with the library".into());
            }
            previous = Some(i);
        }
        for &(i, _, count, time) in &self.0 {
            let t = library.history_row_mut(i);
            t.play_count = count;
            t.last_played_at = time;
        }
        Ok(())
    }
}

#[test]
fn absolute_history_checks_every_target_before_mutating() {
    let mut lib = Library::new();
    lib.add_all(["a", "b"].map(|uri| super::NewTrack {
        uri: uri.into(),
        ..Default::default()
    }));
    lib.remove_tracks(&[lib.tracks()[1].id]).unwrap();
    let mut next = lib.clone();
    let mut batch = next.apply_play_increments(
        &[("a".into(), 3), ("b".into(), 5)].into(),
        &[("b".into(), 7)].into(),
    );
    assert_eq!(batch.visible_positions(&lib), [0]);
    let mut replayed = lib.clone();
    for _ in 0..2 {
        batch.replay(&mut replayed).unwrap();
        assert_eq!(replayed, next);
    }
    batch.0[1].1 = TrackId(999);
    let original = lib.clone();
    assert!(batch.replay(&mut lib).is_err());
    assert_eq!(original, lib);
}
