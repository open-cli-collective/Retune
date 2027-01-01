//! Source revisions, lazy indexes and bounded search history.
use crate::{
    library::BrowseSnapshot,
    message::{MessageCode, UserMessage},
    track_order::{TextRanks, TrackSort},
};
use retune_core::{
    browse::{BrowseIndex, Selection},
    model::{Library, SourceId, TrackRecord},
    search::SearchIndex,
};
use serde::Serialize;
use std::sync::{Arc, Mutex, OnceLock};
#[derive(Default)]
pub struct BrowseSession {
    catalog: Option<crate::SessionId>,
    metadata: u64,
    source: Option<SourceId>,
    version: u64,
    searches: Vec<SearchCandidates>,
    /// The order last sent, after the one it replaced. A click can arrive
    /// before the host has seen the newer order.
    displays: Vec<DisplayOrder>,
    display_version: u64,
    indexes: BrowseIndexes,
}

#[derive(Clone, Default)]
pub struct BrowseIndexes {
    pub navigation: Arc<OnceLock<Option<BrowseIndex>>>,
    pub search: Arc<OnceLock<Option<SearchIndex>>>,
    pub ranks: Arc<TextRanks>,
}

/// The complete source in one sorted order.
#[derive(Clone)]
pub struct DisplayOrder {
    pub revision: u64,
    sort: TrackSort,
    /// The activity this order reflects, if activity can change it.
    stats: Option<u64>,
    positions: Arc<[u32]>,
    /// The place of each library track, for sorting a few of them.
    places: Arc<[u32]>,
}

impl DisplayOrder {
    /// Source rows from first to last.
    pub fn positions(&self) -> &[u32] {
        &self.positions
    }
}

/// How a host's copy of the order becomes the current one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayUpdate {
    pub revision: u64,
    /// One row left the first place for the second.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved: Option<(usize, usize)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub positions: Option<Arc<[u32]>>,
}

impl DisplayUpdate {
    fn between(known: Option<&DisplayOrder>, next: &DisplayOrder) -> Self {
        let mut update = Self {
            revision: next.revision,
            ..Default::default()
        };
        match known {
            Some(known) if known.revision == next.revision => {}
            Some(known) if single_move(&known.positions, &next.positions).is_some() => {
                update.moved = single_move(&known.positions, &next.positions);
            }
            _ => update.positions = Some(Arc::clone(&next.positions)),
        }
        update
    }
}

fn single_move(before: &[u32], after: &[u32]) -> Option<(usize, usize)> {
    if before.len() != after.len() {
        return None;
    }
    let first = before.iter().zip(after).position(|(a, b)| a != b)?;
    let last = before.iter().zip(after).rposition(|(a, b)| a != b)?;
    if before[first] == after[last] && before[first + 1..=last] == after[first..last] {
        Some((first, last))
    } else if before[last] == after[first] && before[first..last] == after[first + 1..=last] {
        Some((last, first))
    } else {
        None
    }
}

struct SearchCandidates {
    query: String,
    positions: Arc<Vec<usize>>,
}

/// Detach disposable caches only. Existing queries finish with their own
/// handles, and the last large allocation drops outside the session lock.
pub(crate) fn release_caches(session: &Mutex<BrowseSession>) {
    let old = {
        let mut state = session.lock().expect("browse revision mutex poisoned");
        (
            std::mem::take(&mut state.searches),
            std::mem::take(&mut state.indexes.search),
            std::mem::take(&mut state.indexes.ranks),
        )
    };
    drop(old);
}

impl BrowseSession {
    pub fn indexes(&self) -> &BrowseIndexes {
        &self.indexes
    }
    pub fn version_for(&mut self, snapshot: &BrowseSnapshot, source: SourceId) -> u64 {
        let metadata = snapshot.metadata;
        let changed = self.metadata != metadata || self.catalog != Some(snapshot.identity());
        if self.source != Some(source) || changed {
            if changed {
                self.catalog = Some(snapshot.identity());
                self.indexes.search = Arc::default();
                self.indexes.ranks = Arc::default();
            }
            self.indexes.navigation = Arc::default();
            self.searches.clear();
            self.displays.clear();
            self.version += 1;
            self.metadata = metadata;
            self.source = Some(source);
        }
        self.version
    }

    /// The library order that is current for this sort and activity.
    fn display_order(&self, revision: u64, sort: TrackSort, stats: u64) -> Option<&DisplayOrder> {
        self.displays.last().filter(|order| {
            self.version == revision
                && order.sort == sort
                && order.stats.is_none_or(|expected| expected == stats)
        })
    }

    /// Playback follows the order the user clicked, even if a play count
    /// changed between rendering and dispatch. Enabled state is checked live.
    pub fn pinned_order(&self, revision: u64, token: u64) -> Option<DisplayOrder> {
        self.displays
            .iter()
            .find(|order| self.version == revision && order.revision == token)
            .cloned()
    }

    fn publish_order(&mut self, revision: u64, mut order: DisplayOrder) -> DisplayOrder {
        if self.version == revision {
            if let Some(last) = self.displays.last_mut() {
                if last.sort == order.sort && last.positions == order.positions {
                    last.stats = order.stats;
                    return last.clone();
                }
            }
        }
        self.display_version += 1;
        order.revision = self.display_version;
        // A late order cannot name rows of a newer library.
        if self.version == revision {
            if self.displays.len() == 2 {
                self.displays.remove(0);
            }
            self.displays.push(order.clone());
        }
        order
    }

    pub fn catalog_source(&self, revision: u64, snapshot: &BrowseSnapshot) -> Option<SourceId> {
        self.source.filter(|_| {
            self.version == revision
                && self.metadata == snapshot.metadata
                && self.catalog == Some(snapshot.identity())
        })
    }

    pub fn playback_index(
        &self,
        revision: u64,
        snapshot: &BrowseSnapshot,
    ) -> Result<Arc<OnceLock<Option<BrowseIndex>>>, UserMessage> {
        if self.catalog_source(revision, snapshot).is_none() {
            return Err(MessageCode::LibraryChanged.into());
        }
        Ok(Arc::clone(&self.indexes.navigation))
    }

    pub fn candidates(&self, revision: u64, query: &str) -> Option<Arc<Vec<usize>>> {
        if self.version != revision {
            return None;
        }
        // Every hit must contain every substring of the normalized query.
        self.searches
            .iter()
            .filter(|entry| query.contains(&entry.query))
            .min_by_key(|entry| entry.positions.len())
            .map(|entry| Arc::clone(&entry.positions))
    }

    fn remember(&mut self, revision: u64, query: String, positions: Vec<usize>, limit: usize) {
        if self.version != revision {
            return;
        }
        // Bound both retained search text and total track positions. Entries are
        // newest first so backspacing can reuse a recent, broader result.
        self.searches.retain(|entry| entry.query != query);
        self.searches.insert(
            0,
            SearchCandidates {
                query,
                positions: Arc::new(positions),
            },
        );
        self.searches.truncate(8);
        let mut retained = 0;
        self.searches.retain(|entry| {
            retained += entry.positions.len();
            retained <= limit
        });
    }
}

/// Sort the complete source, or reuse the last result. Sorting happens
/// outside the lock because playback pins its order under it.
pub(crate) fn display_order(
    snapshot: &BrowseSnapshot,
    revisions: &Mutex<BrowseSession>,
    revision: u64,
    indexes: &BrowseIndexes,
    index: &BrowseIndex,
    sort: TrackSort,
    known: Option<u64>,
) -> (DisplayOrder, DisplayUpdate) {
    let lock = || revisions.lock().expect("browse revision mutex poisoned");
    let (current, known) = {
        let state = lock();
        (
            state.display_order(revision, sort, snapshot.stats).cloned(),
            known.and_then(|token| state.pinned_order(revision, token)),
        )
    };
    let order = current.unwrap_or_else(|| {
        let library = snapshot.library();
        let position = |row| index.storage_position(row).expect("row of this source");
        let positions = indexes.ranks.order_library(
            library,
            (0..index.source_len()).map(position),
            sort,
            &Selection::default(),
        );
        let mut places = vec![0; library.tracks().len()];
        for (place, &row) in positions.iter().enumerate() {
            places[position(row as usize)] = place as u32;
        }
        let order = DisplayOrder {
            revision: 0,
            sort,
            stats: sort.follows_activity().then_some(snapshot.stats),
            positions: positions.into(),
            places: places.into(),
        };
        lock().publish_order(revision, order)
    });
    let update = DisplayUpdate::between(known.as_ref(), &order);
    (order, update)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryMatches {
    pub revision: u64,
    // None means the complete cached source still matches.
    pub matching_ids: Option<Vec<u64>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub source_ordered: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub display_ordered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_secs: Option<u64>,
}

pub fn matches_query(track: &TrackRecord, query: &str) -> bool {
    query.is_empty()
        || [&track.name, &track.art, &track.alb, &track.cat]
            .iter()
            .any(|value| value.to_lowercase().contains(query))
}

#[cfg(test)]
pub fn query_matches(
    library: &Library,
    source: SourceId,
    query: &str,
    revision: u64,
    revisions: &Mutex<BrowseSession>,
) -> QueryMatches {
    ordered_matches(library, source, query, revision, revisions, None)
}

pub(crate) fn ordered_matches(
    library: &Library,
    source: SourceId,
    query: &str,
    revision: u64,
    revisions: &Mutex<BrowseSession>,
    display: Option<&DisplayOrder>,
) -> QueryMatches {
    let query = query.trim().to_lowercase();
    // An unchanged complete source already carries its duration.
    let complete = QueryMatches {
        revision,
        matching_ids: None,
        source_ordered: false,
        display_ordered: false,
        total_secs: None,
    };
    if query.is_empty() {
        return complete;
    }
    // Build only on demand, outside the revision lock. A late query may
    // finish using its own index but cannot populate a newer generation.
    let (previous, slot, navigation) = {
        let state = revisions.lock().expect("browse revision mutex poisoned");
        let slot = (state.version == revision && !query.contains('\0'))
            .then(|| Arc::clone(&state.indexes.search));
        let navigation = (state.version == revision && state.source == Some(source))
            .then(|| Arc::clone(&state.indexes.navigation));
        (state.candidates(revision, &query), slot, navigation)
    };
    let index = slot.as_ref().and_then(|slot| {
        slot.get_or_init(|| SearchIndex::build(library, 32 * 1024 * 1024))
            .as_ref()
    });
    let matches = |i, track: &TrackRecord| {
        index
            .and_then(|index| index.matches(i, &query))
            .unwrap_or_else(|| matches_query(track, &query))
    };
    let tracks = library.tracks();
    let mut positions = Vec::new();
    // Only partial results are cached, so a refinement cannot match all.
    if let Some(prior) = previous {
        for &index in prior.iter() {
            if matches(index, &tracks[index]) {
                positions.push(index);
            }
        }
    } else {
        let mut count = 0;
        for (index, track) in tracks.iter().enumerate() {
            if track.source == source {
                count += 1;
                if matches(index, track) {
                    positions.push(index);
                }
            }
        }
        if positions.len() == count {
            return complete;
        }
    }
    let mut total_secs = 0;
    let mut ids = Vec::with_capacity(positions.len());
    // Keep candidates in storage order for locality on the next keystroke.
    // Broad matches can reuse the source order without a host-side hash set.
    let order = navigation
        .as_ref()
        .and_then(|slot| slot.get()?.as_ref())
        .filter(|index| {
            positions.len()
                >= index
                    .source_len()
                    .div_ceil(if display.is_some() { 128 } else { 16 })
                && tracks.len() <= index.source_len().saturating_mul(8)
        });
    let mut emit = |i: usize| {
        total_secs += tracks[i].duration.as_secs();
        ids.push(tracks[i].id.0);
    };
    let display_ordered = display.is_some();
    if let Some(index) = order {
        let mut selected = vec![false; tracks.len()];
        for &i in &positions {
            selected[i] = true;
        }
        let mut visit = |row| {
            let i = index.storage_position(row).expect("validated source row");
            if selected[i] {
                emit(i);
            }
        };
        if let Some(display) = display {
            for &row in display.positions() {
                visit(row as usize);
            }
        } else {
            (0..index.source_len()).for_each(visit);
        }
    } else if let Some(display) = display {
        let mut sorted = positions.clone();
        sorted.sort_unstable_by_key(|&i| display.places[i]);
        sorted.into_iter().for_each(emit);
    } else {
        positions.iter().copied().for_each(emit);
    }
    if let Some(slot) = slot {
        let mut state = revisions.lock().expect("browse revision mutex poisoned");
        if Arc::ptr_eq(&slot, &state.indexes.search) {
            state.remember(revision, query, positions, tracks.len());
        }
    }
    QueryMatches {
        revision,
        matching_ids: Some(ids),
        source_ordered: order.is_some() && !display_ordered,
        display_ordered,
        total_secs: Some(total_secs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track_order::SortColumn;
    use retune_core::model::{NewTrack, Rating};
    fn fixture_snapshot() -> BrowseSnapshot {
        crate::library::LibrarySession::new(fixture_library()).browse_snapshot(None)
    }
    fn fixture_library() -> Library {
        let mut library = Library::new();
        for name in ["The Eagles", "Eagles", "Queen", "Other"] {
            library.add(NewTrack {
                uri: format!("local:{name}"),
                name: name.into(),
                ..Default::default()
            });
        }
        library
    }
    #[test]
    fn browse_revision_is_bound_to_one_source_and_metadata_generation() {
        let mut versions = BrowseSession::default();
        let one = fixture_snapshot();
        let two = fixture_snapshot();
        let revision = versions.version_for(&one, SourceId::Music);
        assert!(versions.playback_index(revision, &one).is_ok());
        assert!(versions.playback_index(revision, &two).is_err());
        let first = Arc::clone(&versions.indexes.navigation);
        assert_eq!(revision, versions.version_for(&one, SourceId::Music));
        assert!(Arc::ptr_eq(&first, &versions.indexes.navigation));
        let podcasts = versions.version_for(&one, SourceId::Podcasts);
        assert_ne!(revision, podcasts);
        assert!(versions.playback_index(revision, &one).is_err());
        assert!(!Arc::ptr_eq(&first, &versions.indexes.navigation));
        let returned = versions.version_for(&one, SourceId::Music);
        assert_ne!(returned, revision);
        let previous = Arc::clone(&versions.indexes.navigation);
        assert_ne!(returned, versions.version_for(&two, SourceId::Music));
        assert!(!Arc::ptr_eq(&previous, &versions.indexes.navigation));
    }

    #[test]
    fn search_index_is_lazy_and_tracks_only_metadata_revisions() {
        let mut library = fixture_library();
        let revisions = Mutex::new(BrowseSession::default());
        let source = SourceId::Music;
        let rev = revisions
            .lock()
            .unwrap()
            .version_for(&fixture_snapshot(), source);
        let old = Arc::clone(&revisions.lock().unwrap().indexes.search);
        let cleared = query_matches(&library, source, "  ", rev, &revisions);
        assert_eq!(
            serde_json::to_value(cleared).unwrap(),
            serde_json::json!({"revision": rev, "matchingIds": null})
        );
        assert!(old.get().is_none());
        let search = |lib: &Library, version| {
            query_matches(lib, source, "eag", version, &revisions).matching_ids
        };
        let hits = search(&library, rev);
        assert!(old.get().unwrap().is_some());
        let id = library.tracks()[0].id;
        library.set_track_enabled(id, false).unwrap();
        library
            .click_track_star(id, Rating::new(3).unwrap())
            .unwrap();
        assert_eq!(search(&library, rev), hits);
        assert!(Arc::ptr_eq(&old, &revisions.lock().unwrap().indexes.search));
        let next = revisions
            .lock()
            .unwrap()
            .version_for(&fixture_snapshot(), source);
        let new = Arc::clone(&revisions.lock().unwrap().indexes.search);
        assert!(!Arc::ptr_eq(&old, &new));
        search(&library, rev);
        assert!(new.get().is_none());
        library.add(NewTrack {
            uri: "local:extra".into(),
            name: "Eagle".into(),
            ..Default::default()
        });
        assert_eq!(
            search(&library, next),
            query_matches(&library, source, "eag", next, &Mutex::default()).matching_ids
        );
        assert!(new.get().unwrap().is_some());
    }

    #[test]
    fn search_refinements_and_backspacing_agree_with_cold_scans() {
        let library = Arc::new(fixture_library());
        let revisions = Mutex::new(BrowseSession::default());
        let source = SourceId::Music;
        let version = revisions
            .lock()
            .unwrap()
            .version_for(&fixture_snapshot(), source);
        for query in [
            "  EAG ",
            "eagles",
            "the eagles",
            "eag",
            "eaglezzz",
            "eaglezzzz",
            "queen",
            "",
        ] {
            let hits = query_matches(&library, source, query, version, &revisions);
            let cold = query_matches(&library, source, query, version, &Mutex::default());
            assert_eq!(hits.matching_ids, cold.matching_ids);
            assert_eq!(hits.total_secs, cold.total_secs);
        }
        let mut state = revisions.lock().unwrap();
        assert!(state.candidates(version, "eaglezzzzz").unwrap().is_empty());
        assert!(state.candidates(version, "eagles").is_some());
        let next = state.version_for(&fixture_snapshot(), source);
        state.remember(version, "late".into(), vec![0], 10);
        assert!(state.searches.is_empty());
        assert!(state.candidates(next, "eagles").is_none());
    }

    #[test]
    fn broad_hits_use_source_order_without_reordering_the_candidate_cache() {
        let mut library = Library::new();
        for (artist, name) in [("Z", "hit"), ("B", "miss"), ("A", "hit again")] {
            library.add(NewTrack {
                uri: artist.into(),
                art: artist.into(),
                name: name.into(),
                ..Default::default()
            });
        }
        let snapshot = crate::library::LibrarySession::new(library).browse_snapshot(Some(0));
        let library = snapshot.library();
        let mut state = BrowseSession::default();
        let source = SourceId::Music;
        let rev = state.version_for(&snapshot, source);
        state
            .indexes
            .navigation
            .get_or_init(|| BrowseIndex::build(library, source, 1 << 20));
        let state = Mutex::new(state);
        let hits = query_matches(library, source, "hit", rev, &state);
        assert!(hits.source_ordered);
        assert_eq!(
            hits.matching_ids.unwrap(),
            [library.tracks()[2].id.0, library.tracks()[0].id.0]
        );
        assert_eq!(
            state
                .lock()
                .unwrap()
                .candidates(rev, "hit")
                .unwrap()
                .as_slice(),
            [0, 2]
        );
        assert!(!query_matches(library, source, "hit", rev + 1, &state).source_ordered);
    }

    #[test]
    fn a_sorted_library_sends_only_what_changed() {
        let session = crate::library::LibrarySession::new(fixture_library());
        let snapshot = session.browse_snapshot(None);
        let state = Mutex::new(BrowseSession::default());
        let source = SourceId::Music;
        let revision = state.lock().unwrap().version_for(&snapshot, source);
        let indexes = state.lock().unwrap().indexes().clone();
        let index = BrowseIndex::build(snapshot.library(), source, 1 << 20).unwrap();
        let sort = |column, desc| TrackSort {
            column: Some(column),
            desc,
            ignore_leading_the: false,
        };
        let show = |snapshot: &BrowseSnapshot, sort, known| {
            display_order(snapshot, &state, revision, &indexes, &index, sort, known)
        };
        // Stored as The Eagles, Eagles, Queen, Other.
        let by_name = sort(SortColumn::Name, false);
        let (order, first) = show(&snapshot, by_name, None);
        assert_eq!(first.positions.as_deref(), Some(&[1, 3, 2, 0][..]));
        let known = Some(first.revision);
        let unchanged = DisplayUpdate {
            revision: first.revision,
            ..Default::default()
        };
        assert_eq!(show(&snapshot, by_name, known).1, unchanged);

        let library = snapshot.library();
        let hits = |query| {
            let found = ordered_matches(library, source, query, revision, &state, Some(&order));
            assert!(found.display_ordered && !found.source_ordered);
            found.matching_ids.unwrap()
        };
        let id = |row: usize| library.tracks()[row].id.0;
        assert_eq!(hits("eag"), [id(1), id(0)]);

        let by_plays = sort(SortColumn::Plays, true);
        let played = show(&snapshot, by_plays, known).1;
        assert_eq!(played.positions.as_deref(), Some(&[0, 1, 2, 3][..]));
        let mut library = fixture_library();
        let third = library.tracks()[2].uri.clone();
        assert!(library.record_play(&third, 5));
        let mut later = crate::library::LibrarySession::new(library).browse_snapshot(None);
        later.stats = snapshot.stats + 1;
        let moved = show(&later, by_plays, Some(played.revision)).1;
        assert_eq!((moved.moved, moved.positions), (Some((2, 0)), None));
        // A click may still name the order it was made on, but no older one.
        let state = state.lock().unwrap();
        assert!(state.pinned_order(revision, played.revision).is_some());
        assert!(state.pinned_order(revision, first.revision).is_none());
        assert!(state.pinned_order(revision + 1, moved.revision).is_none());
    }

    #[test]
    fn only_a_single_move_is_sent_as_one() {
        assert_eq!(single_move(&[0, 1, 2, 3], &[1, 2, 0, 3]), Some((0, 2)));
        assert_eq!(single_move(&[0, 1, 2, 3], &[0, 3, 1, 2]), Some((3, 1)));
        assert_eq!(single_move(&[0, 1, 2, 3], &[0, 2, 1, 3]), Some((1, 2)));
        assert_eq!(single_move(&[0, 1, 2, 3], &[3, 2, 1, 0]), None);
        assert_eq!(single_move(&[0, 1], &[0, 1]), None);
        assert_eq!(single_move(&[0, 1], &[0, 1, 2]), None);
    }

    #[test]
    fn releasing_search_and_sort_caches_keeps_playback_and_active_readers() {
        let snapshot = fixture_snapshot();
        let state = Mutex::new(BrowseSession::default());
        let source = SourceId::Music;
        let rev = state.lock().unwrap().version_for(&snapshot, source);
        let search = || query_matches(snapshot.library(), source, "eag", rev, &state).matching_ids;
        let before = search();
        let (reader, ranks, navigation) = {
            let mut s = state.lock().unwrap();
            for i in 0..8 {
                s.remember(rev, i.to_string(), vec![0; 500], 4000);
            }
            assert_eq!(
                s.searches.iter().map(|v| v.positions.len()).sum::<usize>(),
                4000
            );
            (
                s.indexes.search.clone(),
                Arc::downgrade(&s.indexes.ranks),
                s.playback_index(rev, &snapshot).unwrap(),
            )
        };
        let old = Arc::downgrade(&reader);
        release_caches(&state);
        assert!(ranks.upgrade().is_none());
        assert!(reader.get().unwrap().is_some());
        {
            let s = state.lock().unwrap();
            assert!(s.searches.is_empty());
            assert!(s.indexes.search.get().is_none());
            assert!(Arc::ptr_eq(
                &navigation,
                &s.playback_index(rev, &snapshot).unwrap()
            ));
        }
        drop(reader);
        assert!(old.upgrade().is_none());
        assert_eq!(search(), before);
    }

    #[test]
    fn search_history_bounds_entries_and_retained_positions() {
        let mut state = BrowseSession::default();
        for i in 0..12 {
            state.remember(0, i.to_string(), vec![], 3);
        }
        assert_eq!(state.searches.len(), 8);
        state.remember(0, "first".into(), vec![0, 1], 3);
        state.remember(0, "second".into(), vec![1, 2], 3);
        assert_eq!(state.searches.len(), 1);
        assert_eq!(state.searches[0].query, "second");
    }
}
