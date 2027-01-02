//! Playlist publication and ordered views shared by application hosts.
use retune_core::model::SourceId;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, Weak},
};
pub const TRACK_METADATA_VERSION: u8 = 2;
/// A generation travels with the precise immutable cache it identifies.
#[derive(Clone)]
pub struct PlaylistSnapshot {
    owner: crate::SessionId,
    cache: Arc<PlaylistCache>,
    generation: u64,
}
impl PlaylistSnapshot {
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn cache(&self) -> &PlaylistCache {
        &self.cache
    }
    pub fn into_cache(self) -> Arc<PlaylistCache> {
        self.cache
    }
}
// One mapping per catalog, in original playlist order. A weak cache identity
// distinguishes even unrelated hosts with equal generation numbers.
struct Mapping {
    cache: Weak<PlaylistCache>,
    playlist: usize,
    positions: Arc<[usize]>,
}

#[derive(Default)]
pub(crate) struct PlaylistPositions(Mutex<Option<Mapping>>);

impl PlaylistPositions {
    pub(crate) fn resolve<E>(
        &self,
        snapshot: &PlaylistSnapshot,
        playlist: usize,
        build: impl FnOnce() -> Result<Option<Vec<usize>>, E>,
    ) -> Result<Option<Arc<[usize]>>, E> {
        let cache = Arc::downgrade(&snapshot.cache);
        {
            let slot = self.0.lock().expect("playlist positions poisoned");
            if let Some(hit) = slot
                .as_ref()
                .filter(|entry| entry.playlist == playlist && entry.cache.ptr_eq(&cache))
            {
                return Ok(Some(Arc::clone(&hit.positions)));
            }
        }
        // Concurrent misses can race safely. Never hold the lock during a scan.
        let Some(rows) = build()? else {
            return Ok(None);
        };
        let positions: Arc<[usize]> = rows.into();
        *self.0.lock().expect("playlist positions poisoned") = Some(Mapping {
            cache,
            playlist,
            positions: Arc::clone(&positions),
        });
        Ok(Some(positions))
    }

    #[cfg(test)]
    pub(crate) fn clear(&self) {
        *self.0.lock().unwrap() = None;
    }
}

pub struct PlaylistSession {
    owner: crate::SessionId,
    cache: Arc<PlaylistCache>,
    authoritative: bool,
    revision: u64,
}

impl PlaylistSession {
    pub fn new(cache: PlaylistCache) -> Self {
        Self {
            cache: Arc::new(cache),
            owner: crate::SessionId::default(),
            authoritative: true,
            revision: 0,
        }
    }
    pub fn snapshot(&self) -> Option<PlaylistSnapshot> {
        self.authoritative.then(|| PlaylistSnapshot {
            owner: self.owner,
            cache: Arc::clone(&self.cache),
            generation: self.revision,
        })
    }
    pub fn invalidate(&mut self) {
        self.authoritative = false;
    }
    /// Only for reconciling the local file after an uncertain write.
    pub fn recovery_cache(&self) -> Arc<PlaylistCache> {
        Arc::clone(&self.cache)
    }
    pub fn install_unconfirmed(&mut self, next: PlaylistCache) {
        self.invalidate();
        self.cache = Arc::new(next);
    }
    pub fn publish(&mut self, next: PlaylistCache) {
        self.cache = Arc::new(next);
        self.authoritative = true;
        self.revision += 1;
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shadow {
    pub account: String,
    pub refreshed_at: u64,
    pub attempted_at: u64,
    /// Why the last refresh failed.
    #[serde(flatten, with = "crate::message::saved_error")]
    pub error: Option<crate::message::UserMessage>,
}

impl Shadow {
    pub(crate) fn due(&self, now: u64) -> bool {
        now.saturating_sub(self.refreshed_at) >= 6 * 60 * 60
            && now.saturating_sub(self.attempted_at) >= 15 * 60
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct PlaylistCache {
    #[serde(deserialize_with = "read_playlists")]
    pub playlists: Vec<CachedPlaylist>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct CachedPlaylist {
    pub id: String,
    pub name: String,
    pub snapshot_id: String,
    pub owned: bool,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub track_count: usize,
    pub tracks: PlaylistOrder,
    #[serde(default)]
    pub track_metadata_version: u8,
    #[serde(default)]
    pub shadow: Option<Shadow>,
    #[serde(default, alias = "non_library_tracks")]
    pub spotify_tracks: Arc<[CachedTrack]>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct CachedTrack {
    pub uri: String,
    pub name: String,
    pub art: String,
    pub alb: String,
    pub duration: u64,
    #[serde(default)]
    pub disc_no: Option<u32>,
    #[serde(default)]
    pub track_no: Option<u32>,
    #[serde(default)]
    pub release_date: Option<String>,
}

/// The URI sequence is authoritative, including gaps in legacy metadata and
/// duplicate occurrences. Aligned metadata already contains that exact list.
#[derive(Clone, Debug, Deserialize)]
#[serde(from = "Vec<String>")]
pub struct PlaylistOrder {
    source: UriSource,
    positions: Option<Arc<[usize]>>,
}

#[derive(Clone, Debug)]
enum UriSource {
    Metadata(Arc<[CachedTrack]>),
    Explicit(Arc<[String]>),
}

impl From<Vec<String>> for PlaylistOrder {
    fn from(uris: Vec<String>) -> Self {
        Self {
            source: UriSource::Explicit(uris.into()),
            positions: None,
        }
    }
}

impl Default for PlaylistOrder {
    fn default() -> Self {
        Vec::new().into()
    }
}

impl PlaylistOrder {
    pub fn metadata(rows: Arc<[CachedTrack]>) -> Self {
        Self {
            source: UriSource::Metadata(rows),
            positions: None,
        }
    }

    fn reuse_metadata(&mut self, rows: &Arc<[CachedTrack]>) {
        if self.len() != rows.len() {
            return;
        }
        if self.iter().eq(rows.iter().map(|t| &t.uri)) {
            *self = Self::metadata(Arc::clone(rows));
            return;
        }
        // A saved reorder leaves the metadata array in its original order.
        // Positions resolve URI text only. Display metadata continues to use
        // the first matching record, even when a URI occurs multiple times.
        let by_uri: HashMap<_, _> = rows
            .iter()
            .enumerate()
            .map(|(i, row)| (row.uri.as_str(), i))
            .collect();
        let positions = self
            .iter()
            .map(|uri| by_uri.get(uri.as_str()).copied())
            .collect::<Option<Arc<[usize]>>>();
        if positions.is_some() {
            *self = Self {
                source: UriSource::Metadata(Arc::clone(rows)),
                positions,
            };
        }
    }

    pub fn len(&self) -> usize {
        match &self.source {
            UriSource::Metadata(rows) => rows.len(),
            UriSource::Explicit(uris) => uris.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, i: usize) -> Option<&String> {
        let i = match &self.positions {
            Some(order) => *order.get(i)?,
            None => i,
        };
        match &self.source {
            UriSource::Metadata(rows) => rows.get(i).map(|row| &row.uri),
            UriSource::Explicit(uris) => uris.get(i),
        }
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &String> + Clone {
        (0..self.len()).map(|i| &self[i])
    }
}

impl std::ops::Index<usize> for PlaylistOrder {
    type Output = String;
    fn index(&self, i: usize) -> &String {
        self.get(i).expect("playlist position out of bounds")
    }
}

impl PartialEq for PlaylistOrder {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

impl Eq for PlaylistOrder {}

impl Serialize for PlaylistOrder {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

fn read_playlists<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<CachedPlaylist>, D::Error> {
    struct Lists;
    impl<'de> serde::de::Visitor<'de> for Lists {
        type Value = Vec<CachedPlaylist>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a sequence of playlists")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            let mut lists = Vec::new();
            while let Some(mut list) = seq.next_element::<CachedPlaylist>()? {
                list.tracks.reuse_metadata(&list.spotify_tracks);
                lists.push(list);
            }
            Ok(lists)
        }
    }
    d.deserialize_seq(Lists)
}

/// Reuse the metadata already shown in playlists; membership remains owned by
/// SpotifyMembership. Technical fields absent from older caches stay unknown.
pub fn cached_library_tracks(
    cache: &PlaylistCache,
    uris: &[String],
) -> Vec<retune_core::model::NewTrack> {
    let wanted = uris.iter().map(String::as_str).collect::<HashSet<_>>();
    let mut seen = HashSet::new();
    cache
        .playlists
        .iter()
        .flat_map(|playlist| playlist.spotify_tracks.iter())
        .filter(|track| {
            wanted.contains(track.uri.as_str())
                && !track.name.is_empty()
                && !track.art.is_empty()
                && !track.alb.is_empty()
                && track.duration > 0
                && seen.insert(track.uri.as_str())
        })
        .take(wanted.len())
        .map(|track| retune_core::model::NewTrack {
            uri: track.uri.clone(),
            source: retune_core::model::SourceId::Music,
            name: track.name.clone(),
            art: track.art.clone(),
            alb: track.alb.clone(),
            cat: retune_core::UNCATEGORIZED.into(),
            duration: std::time::Duration::from_millis(track.duration),
            disc_no: track.disc_no,
            track_no: track.track_no,
            release_date: track.release_date.clone(),
            kind: Some("Spotify".into()),
            ..Default::default()
        })
        .collect()
}

/// Apply a range move after validating its bounds and destination.
pub fn reorder_uris(order: &mut PlaylistOrder, start: usize, insert_before: usize, length: usize) {
    let len = order.len();
    let positions = order.positions.get_or_insert_with(|| (0..len).collect());
    let positions = Arc::make_mut(positions);
    let destination = if insert_before > start {
        insert_before.saturating_sub(length)
    } else {
        insert_before
    };
    if destination < start {
        positions[destination..start + length].rotate_right(length);
    } else if destination > start {
        positions[start..destination + length].rotate_left(length);
    }
}

#[derive(Debug, PartialEq)]
pub enum RowPlan {
    Reuse,
    Project(Option<SourceId>),
}

pub fn plan_rows(
    id: &str,
    snapshot: &PlaylistSnapshot,
    view: &crate::library::BrowseSnapshot,
    known: Option<&str>,
    catalog: Option<(u64, u64)>,
    source_for: impl FnOnce(u64, u64) -> Option<SourceId>,
) -> (String, RowPlan) {
    let metadata = view.metadata;
    let stats = view.stats;
    let revision = format!(
        "{}:{}:{}:{metadata}:{stats}:{id}",
        snapshot.owner.0,
        snapshot.generation,
        view.identity().0
    );
    let plan = if known == Some(&revision) {
        RowPlan::Reuse
    } else {
        let source = catalog
            .filter(|&(_, cursor)| cursor == stats)
            .and_then(|(version, _)| source_for(version, metadata));
        RowPlan::Project(source)
    };
    (revision, plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uncertain_writes_disable_new_reads_until_publication() {
        let mut session = PlaylistSession::new(PlaylistCache::default());
        let pinned = session.snapshot().unwrap();
        session.install_unconfirmed(PlaylistCache::default());
        assert!(session.snapshot().is_none());
        assert!(!Arc::ptr_eq(&pinned.cache, &session.recovery_cache()));
        session.publish(PlaylistCache::default());
        assert_eq!(
            session.snapshot().unwrap().generation(),
            pinned.generation() + 1
        );
    }
    #[test]
    fn complete_and_reordered_uri_sequences_borrow_metadata_and_round_trip() {
        let wire = |uris: &[&str]| {
            serde_json::json!({"playlists": [{
                "id":"p", "name":"Mix", "snapshot_id":"s", "owned":true, "tracks":uris,
                "non_library_tracks": (["a","b","a"].map(|uri| serde_json::json!({
                    "uri":uri, "name":"n", "art":"artist", "alb":"album", "duration":1
                })))
            }]})
        };
        for uris in [
            vec!["a", "b", "a"],
            vec!["a", "a", "b"],
            vec!["a", "missing", "b"],
            vec!["a", "missing"],
            vec![],
        ] {
            let cache: PlaylistCache = serde_json::from_value(wire(&uris)).unwrap();
            let list = &cache.playlists[0];
            let complete = uris.len() == 3 && !uris.contains(&"missing");
            assert_eq!(
                matches!(list.tracks.source, UriSource::Metadata(_)),
                complete
            );
            assert_eq!(list.tracks.positions.is_some(), uris == ["a", "a", "b"]);
            if let UriSource::Metadata(rows) = &list.tracks.source {
                assert!(Arc::ptr_eq(rows, &list.spotify_tracks));
            }
            assert_eq!(list.tracks.iter().collect::<Vec<_>>(), uris);
            let saved = serde_json::to_value(&cache).unwrap();
            assert_eq!(saved["playlists"][0]["tracks"], serde_json::json!(uris));
            assert_eq!(
                serde_json::from_value::<PlaylistCache>(saved).unwrap(),
                cache
            );
        }
    }

    #[test]
    fn range_moves_only_detach_positions_from_older_snapshots() {
        let original: PlaylistOrder = ["a", "b", "c", "d", "a"].map(String::from).to_vec().into();
        let mut next = original.clone();
        reorder_uris(&mut next, 1, 5, 2);
        assert_eq!(next.iter().collect::<Vec<_>>(), ["a", "d", "a", "b", "c"]);
        let previous = next.clone();
        reorder_uris(&mut next, 3, 1, 2);
        assert_eq!(original, next);
        assert_eq!(
            previous.iter().collect::<Vec<_>>(),
            ["a", "d", "a", "b", "c"]
        );
        assert!(next.get(5).is_none());
        assert!(std::ptr::eq(&original[1], &previous[3]));
    }

    #[test]
    fn playlist_reuse_requires_current_rows_and_catalog_cursors() {
        let source = |rev, metadata| (rev == 11 && metadata == 3).then_some(SourceId::Music);
        let session = PlaylistSession::new(PlaylistCache::default());
        let mut snapshot = session.snapshot().unwrap();
        let library = crate::library::LibrarySession::new(retune_core::model::Library::new());
        let mut view = library.browse_snapshot(None);
        let (initial, _) = plan_rows("a", &snapshot, &view, None, None, source);
        let other = PlaylistSession::new(PlaylistCache::default())
            .snapshot()
            .unwrap();
        let foreign = crate::library::LibrarySession::new(retune_core::model::Library::new())
            .browse_snapshot(None);
        for (list, rows) in [(&snapshot, &foreign), (&other, &view)] {
            assert_eq!(
                plan_rows("a", list, rows, Some(&initial), None, source).1,
                RowPlan::Project(None)
            );
        }
        snapshot.generation = 2;
        view.metadata = 3;
        view.stats = 4;
        let (token, _) = plan_rows("a", &snapshot, &view, None, None, source);
        let mut plan = |id: &str, generation, metadata, stats, catalog| {
            snapshot.generation = generation;
            view.metadata = metadata;
            view.stats = stats;
            plan_rows(id, &snapshot, &view, Some(&token), catalog, source).1
        };
        assert_eq!(plan("a", 2, 3, 4, None), RowPlan::Reuse);
        for (id, generation, metadata, stats) in [
            ("b", 2, 3, 4),
            ("a", 5, 3, 4),
            ("a", 2, 5, 4),
            ("a", 2, 3, 5),
        ] {
            assert_eq!(
                plan(id, generation, metadata, stats, None),
                RowPlan::Project(None)
            );
        }
        assert_eq!(
            plan("a", 5, 3, 4, Some((11, 4))),
            RowPlan::Project(Some(SourceId::Music))
        );
        for cursor in [(10, 4), (11, 3)] {
            assert_eq!(plan("a", 5, 3, 4, Some(cursor)), RowPlan::Project(None));
        }
        assert_eq!(plan("a", 5, 6, 4, Some((11, 4))), RowPlan::Project(None));
    }
}
