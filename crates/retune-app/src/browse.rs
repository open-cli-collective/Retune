//! Source revisions, lazy indexes and bounded search history.
use crate::library::BrowseSnapshot;
use retune_core::{
    browse::BrowseIndex,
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
    indexes: BrowseIndexes,
}

#[derive(Clone, Default)]
pub struct BrowseIndexes {
    pub navigation: Arc<OnceLock<Option<BrowseIndex>>>,
    pub search: Arc<OnceLock<Option<SearchIndex>>>,
}

struct SearchCandidates {
    query: String,
    positions: Arc<Vec<usize>>,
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
            }
            self.indexes.navigation = Arc::default();
            self.searches.clear();
            self.version += 1;
            self.metadata = metadata;
            self.source = Some(source);
        }
        self.version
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
    ) -> Result<Arc<OnceLock<Option<BrowseIndex>>>, String> {
        if self.catalog_source(revision, snapshot).is_none() {
            return Err("Library changed before playback. Select the track again.".into());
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
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryMatches {
    pub revision: u64,
    // None means the complete cached source still matches.
    pub matching_ids: Option<Vec<u64>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub source_ordered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_secs: Option<u64>,
}

pub fn matches_query(track: &TrackRecord, query: &str) -> bool {
    query.is_empty()
        || [&track.name, &track.art, &track.alb, &track.cat]
            .iter()
            .any(|value| value.to_lowercase().contains(query))
}

pub fn query_matches(
    library: &Library,
    source: SourceId,
    query: &str,
    revision: u64,
    revisions: &Mutex<BrowseSession>,
) -> QueryMatches {
    let query = query.trim().to_lowercase();
    // An unchanged complete source already carries its duration.
    let complete = QueryMatches {
        revision,
        matching_ids: None,
        source_ordered: false,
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
            positions.len() >= index.source_len().div_ceil(16)
                && tracks.len() <= index.source_len().saturating_mul(8)
        });
    let mut emit = |i: usize| {
        total_secs += tracks[i].duration.as_secs();
        ids.push(tracks[i].id.0);
    };
    if let Some(index) = order {
        let mut selected = vec![false; tracks.len()];
        for &i in &positions {
            selected[i] = true;
        }
        for row in 0..index.source_len() {
            let i = index.storage_position(row).expect("indexed source row");
            if selected[i] {
                emit(i);
            }
        }
    } else {
        positions.iter().copied().for_each(emit);
    }
    revisions
        .lock()
        .expect("browse revision mutex poisoned")
        .remember(revision, query, positions, tracks.len());
    QueryMatches {
        revision,
        matching_ids: Some(ids),
        source_ordered: order.is_some(),
        total_secs: Some(total_secs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
