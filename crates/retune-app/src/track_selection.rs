//! Per-view track selection. IDs outlive a re-sort, positions do not.
use retune_core::model::TrackId;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Default, Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct TrackSelection {
    pub ids: Vec<TrackId>,
    pub anchor: Option<TrackId>,
}

impl TrackSelection {
    pub fn select(&mut self, order: &[TrackId], id: TrackId, extend: bool, toggle: bool) {
        if extend {
            if let Some(anchor) = self.anchor {
                let position = |target| order.iter().position(|&row| row == target);
                if let (Some(a), Some(b)) = (position(anchor), position(id)) {
                    self.ids.clear();
                    self.ids.extend_from_slice(&order[a.min(b)..=a.max(b)]);
                    return;
                }
            }
        }
        self.anchor = Some(id);
        if toggle {
            if let Some(i) = self.ids.iter().position(|&row| row == id) {
                self.ids.remove(i);
                return;
            }
        } else {
            self.ids.clear();
        }
        self.ids.push(id);
    }

    pub fn select_all(&mut self, order: &[TrackId]) {
        self.ids.clear();
        self.ids.extend_from_slice(order);
        self.anchor = self
            .anchor
            .filter(|id| order.contains(id))
            .or_else(|| order.first().copied());
    }

    /// Check only the requested IDs, including a toggled-off anchor. Stop
    /// scanning as soon as all of them have appeared in the projection.
    pub fn retain_visible(&mut self, rows: impl Iterator<Item = TrackId>) -> bool {
        let mut missing: HashSet<_> = self.ids.iter().copied().chain(self.anchor).collect();
        for id in rows {
            missing.remove(&id);
            if missing.is_empty() {
                return false;
            }
        }
        self.ids.retain(|id| !missing.contains(id));
        self.anchor = self.anchor.filter(|id| !missing.contains(id));
        !missing.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_and_toggle_preserve_anchor_until_it_leaves_the_view() {
        let rows = [4, 8, 2].map(TrackId);
        let mut selection = TrackSelection::default();
        selection.select(&rows, TrackId(2), false, false);
        selection.select(&rows, TrackId(4), true, false);
        assert_eq!(selection.ids, rows);
        selection.select(&rows, TrackId(8), false, true);
        assert_eq!(selection.ids, [TrackId(4), TrackId(2)]);
        assert!(!selection.retain_visible(rows.into_iter().rev()));
        assert_eq!(selection.anchor, Some(TrackId(8)));
        assert!(selection.retain_visible([TrackId(2)].into_iter()));
        assert_eq!(selection.ids, [TrackId(2)]);
        assert_eq!(selection.anchor, None);
        selection.select_all(&rows);
        assert_eq!(selection.anchor, Some(TrackId(4)));
    }
}
