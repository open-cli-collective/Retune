//! Pull activity patches from the same bounded history used by desktop.
//! Cursors pin neither the library nor the lifetime of Services.
use super::{Rows, Services, TrackList};
use crate::{
    library::{LibraryChanges, RowChange},
    library_view::{rating_view, RatingView},
    SessionId,
};
use std::collections::HashMap;

/// One cursor per materialized view. Reopen the list after a missed window.
/// Playlist membership and settings still have their own invalidations.
pub struct TrackCursor {
    catalog: SessionId,
    stats: u64,
    follows_activity: bool,
}

pub struct TrackActivity {
    pub enabled: bool,
    pub play_count: u32,
    pub last_played_at: Option<u64>,
    pub rating: Option<RatingView>,
}

impl TrackList {
    /// A playing queue has its own revision and immutable playback metadata.
    pub fn cursor(&self) -> Option<TrackCursor> {
        (!matches!(self.rows, Rows::Queue(_))).then_some(TrackCursor {
            catalog: self.snapshot.identity(),
            stats: self.snapshot.stats,
            follows_activity: self.follows_activity,
        })
    }
}

impl Services {
    /// Subscribe before loading the first list, then call track_updates
    /// after each wakeup. An existing LibraryChanged listener works too.
    pub fn library_changes(&self) -> LibraryChanges {
        self.library.subscribe()
    }

    /// Latest values by library ID, including changes outside the visible
    /// filter. Apply to every occurrence. None requires a new list.
    pub fn track_updates(&self, cursor: &mut TrackCursor) -> Option<HashMap<u64, TrackActivity>> {
        let view = self.library.browse_snapshot(Some(cursor.stats));
        if view.identity() != cursor.catalog
            || (cursor.follows_activity && view.stats != cursor.stats)
        {
            return None;
        }
        let mut updates = HashMap::new();
        let library = view.library();
        for change in view.changed.as_ref()? {
            let rows = match change {
                RowChange::Play(position) => position.as_slice(),
                RowChange::Plays(rows) | RowChange::Overlay(rows) => rows.as_ref(),
            };
            for &row in rows {
                let track = library.tracks().get(row)?;
                updates.entry(track.id.0).or_insert_with(|| TrackActivity {
                    enabled: track.enabled,
                    play_count: track.play_count,
                    last_played_at: track.last_played_at,
                    rating: library.effective_rating(track).map(rating_view),
                });
            }
        }
        cursor.stats = view.stats;
        Some(updates)
    }
}
