//! Published catalog, lazy URI lookup and bounded overlay history.
use retune_core::model::{AlbumKey, Library, Rating, TrackRecord, TrackState};
use std::{
    collections::{HashMap, VecDeque},
    hash::{BuildHasher, RandomState},
    sync::{Arc, OnceLock},
};
pub enum UserEdit {
    Track(usize, TrackState),
    Album(AlbumKey, Option<Rating>),
}

impl UserEdit {
    pub fn apply(&self, library: &mut Library) {
        match self {
            Self::Album(key, rating) => library.set_album_rating(key.clone(), *rating),
            Self::Track(position, state) => library
                .apply_track_state(*position, *state)
                .expect("edit prepared against the same catalog under the write gate"),
        }
    }

    pub fn candidate(&self, before: &Library) -> Library {
        let mut next = before.clone();
        self.apply(&mut next);
        next
    }
}

// These updates never change search inputs, source membership or storage order.
const UPDATE_WINDOW: usize = 128;
const MAX_CHANGED_ROWS: usize = 10_000;

#[derive(Clone, Debug, PartialEq)]
pub enum RowChange {
    Play(Option<usize>),
    Plays(Arc<[usize]>),
    Overlay(Arc<[usize]>),
}

impl RowChange {
    fn len(&self) -> usize {
        match self {
            Self::Play(_) => 1,
            Self::Plays(positions) | Self::Overlay(positions) => positions.len(),
        }
    }
}

// Store only row positions. URI strings stay in the catalog and comparisons
// always use the caller's snapshot, including its current playback overlay.
struct UriIndex {
    hash: RandomState,
    heads: Vec<usize>,
    next: Vec<usize>,
}

impl UriIndex {
    fn build(library: &Library) -> Self {
        let tracks = library.tracks();
        let end = tracks.len();
        let mut index = Self {
            hash: RandomState::new(),
            heads: vec![end; end.max(1)],
            next: Vec::with_capacity(end),
        };
        for (position, track) in tracks.iter().enumerate() {
            let bucket = index.bucket(&track.uri);
            index.next.push(index.heads[bucket]);
            index.heads[bucket] = position;
        }
        index
    }

    fn bucket(&self, uri: &str) -> usize {
        self.hash.hash_one(uri) as usize % self.heads.len()
    }

    fn find(&self, library: &Library, uri: &str) -> Option<usize> {
        let mut position = self.heads[self.bucket(uri)];
        while let Some(track) = library.tracks().get(position) {
            if track.uri == uri {
                return Some(position);
            }
            position = self.next[position];
        }
        None
    }
}

#[derive(Default)]
struct CatalogIndexes {
    identity: crate::SessionId,
    uris: OnceLock<UriIndex>,
    displaced: OnceLock<HashMap<u64, usize>>,
    playlist: crate::playlists::PlaylistPositions,
}
type UriPositions = Arc<CatalogIndexes>;

/// A wakeup carries only versions, never a reference to the catalog.
/// Metadata changes reset the stats cursor. Neither value is a display handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LibraryRevision {
    pub metadata: u64,
    pub stats: u64,
}

/// Each subscriber observes the latest publication independently. Keep the
/// watch guard private so a host cannot hold it across a library write.
pub struct LibraryChanges(tokio::sync::watch::Receiver<LibraryRevision>);

impl LibraryChanges {
    /// Read the latest versions and mark them seen before pulling a snapshot.
    pub fn current(&mut self) -> LibraryRevision {
        *self.0.borrow_and_update()
    }

    /// Multiple writes may coalesce. None means the session was dropped.
    #[cfg(test)]
    pub async fn changed(&mut self) -> Option<LibraryRevision> {
        self.0.changed().await.ok()?;
        Some(self.current())
    }
}

pub struct LibrarySession {
    positions: UriPositions,
    snapshot: Arc<Library>,
    metadata: u64,
    stats: u64,
    changes: VecDeque<RowChange>,
    revisions: OnceLock<tokio::sync::watch::Sender<LibraryRevision>>,
}

pub struct BrowseSnapshot {
    positions: UriPositions,
    library: Arc<Library>,
    pub metadata: u64,
    pub stats: u64,
    // None requires a full refresh. Removed recordings have no visible position.
    pub changed: Option<Vec<RowChange>>,
}

impl BrowseSnapshot {
    pub(crate) fn identity(&self) -> crate::SessionId {
        self.positions.identity
    }

    pub fn library(&self) -> &Library {
        &self.library
    }
    pub fn shared_library(&self) -> Arc<Library> {
        Arc::clone(&self.library)
    }

    /// Exact visible IDs only. Dense catalogs need no allocation. After a
    /// removal, index just the displaced IDs once for all readers.
    pub(crate) fn visible_position(&self, id: u64) -> Option<usize> {
        let tracks = self.library.tracks();
        if let Some(row) = usize::try_from(id)
            .ok()
            .filter(|&row| tracks.get(row).is_some_and(|track| track.id.0 == id))
        {
            return Some(row);
        }
        self.positions
            .displaced
            .get_or_init(|| {
                tracks
                    .iter()
                    .enumerate()
                    .filter_map(|(row, track)| {
                        (track.id.0 != row as u64).then_some((track.id.0, row))
                    })
                    .collect()
            })
            .get(&id)
            .copied()
    }

    pub(crate) fn pinned(&self) -> Self {
        Self {
            library: self.shared_library(),
            positions: self.positions.clone(),
            metadata: self.metadata,
            stats: self.stats,
            changed: None,
        }
    }

    pub(crate) fn playlist_positions(&self) -> &crate::playlists::PlaylistPositions {
        &self.positions.playlist
    }

    pub(crate) fn has_uri_index(&self) -> bool {
        self.positions.uris.get().is_some()
    }

    // A single play should not pay to build a catalog index. Reuse the
    // playlist lookup when available, and leave cold libraries unindexed.
    pub(crate) fn play_position(&self, uri: &str) -> Option<usize> {
        let canonical = self.library.canonical_uri(uri);
        match self.positions.uris.get() {
            Some(index) => index.find(&self.library, canonical),
            None => self
                .library
                .tracks()
                .iter()
                .position(|track| track.uri == canonical),
        }
    }

    /// Resolve library overlays without changing the provider URI stored by the caller.
    pub fn resolved_track(&self, uri: &str) -> Option<&TrackRecord> {
        self.track_at_uri(self.library.canonical_uri(uri))
    }

    pub fn track_at_uri(&self, uri: &str) -> Option<&TrackRecord> {
        self.position_at_uri(uri).map(|i| &self.library.tracks()[i])
    }

    pub fn position_at_uri(&self, uri: &str) -> Option<usize> {
        self.positions
            .uris
            .get_or_init(|| UriIndex::build(&self.library))
            .find(&self.library, uri)
    }
}

impl LibrarySession {
    pub fn new(library: Library) -> Self {
        Self {
            positions: Default::default(),
            snapshot: Arc::new(library),
            metadata: 0,
            stats: 0,
            changes: VecDeque::new(),
            revisions: OnceLock::new(),
        }
    }

    fn revision(&self) -> LibraryRevision {
        LibraryRevision {
            metadata: self.metadata,
            stats: self.stats,
        }
    }

    /// Subscribe before taking the first snapshot to avoid a missed update.
    /// The existing bounded row history supplies deltas to slow subscribers.
    pub fn subscribe(&self) -> LibraryChanges {
        let sender = self
            .revisions
            .get_or_init(|| tokio::sync::watch::channel(self.revision()).0);
        LibraryChanges(sender.subscribe())
    }

    fn notify(&mut self) {
        if let Some(sender) = self.revisions.get() {
            // The last observer left. A future subscription starts from
            // the then-current revision, so retire this channel.
            if sender.send(self.revision()).is_err() {
                self.revisions.take();
            }
        }
    }

    pub fn snapshot(&self) -> &Arc<Library> {
        &self.snapshot
    }

    /// Publish a catalog replacement and invalidate all derived positions.
    pub fn replace(&mut self, library: Library) {
        self.snapshot = Arc::new(library);
        self.positions = Default::default();
        self.metadata += 1;
        self.stats = 0;
        self.changes.clear();
        self.notify();
    }

    /// Apply a persisted edit prepared against this snapshot under the host write gate.
    pub fn apply_edit(&mut self, edit: &UserEdit, change: RowChange) {
        edit.apply(Arc::make_mut(&mut self.snapshot));
        self.note_change(change);
    }

    /// The host must preserve catalog order, URIs and searchable metadata.
    /// Use replace for structural changes.
    pub fn publish_change(&mut self, library: Library, change: RowChange) {
        self.snapshot = Arc::new(library);
        self.note_change(change);
    }

    fn note_change(&mut self, change: RowChange) {
        self.stats += 1;
        self.changes.push_back(change);
        // An oversized edit drops even its own entry. Only readers that
        // missed it need full rows, and search candidates remain usable.
        let mut rows: usize = self.changes.iter().map(RowChange::len).sum();
        while self.changes.len() > UPDATE_WINDOW || rows > MAX_CHANGED_ROWS {
            rows -= self
                .changes
                .pop_front()
                .expect("nonempty update window")
                .len();
        }
        self.notify();
    }

    pub fn browse_snapshot(&self, known_stats: Option<u64>) -> BrowseSnapshot {
        let changed = known_stats.and_then(|known| {
            let gap = usize::try_from(self.stats.checked_sub(known)?).ok()?;
            let start = self.changes.len().checked_sub(gap)?;
            Some(self.changes.range(start..).cloned().collect())
        });
        BrowseSnapshot {
            positions: Arc::clone(&self.positions),
            library: Arc::clone(&self.snapshot),
            metadata: self.metadata,
            stats: self.stats,
            changed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Library {
        let mut library = Library::new();
        library.add_all((0..129).map(|i| retune_core::model::NewTrack {
            uri: format!("spotify:track:{i}"),
            ..Default::default()
        }));
        library
    }
    #[test]
    fn exact_positions_allocate_only_for_displaced_ids_and_follow_the_snapshot() {
        let mut library = fixture();
        let mut session = LibrarySession::new(library.clone());
        let dense = session.browse_snapshot(None);
        for (i, track) in library.tracks().iter().enumerate() {
            assert_eq!(dense.visible_position(track.id.0), Some(i));
        }
        assert!(dense.positions.displaced.get().is_none());
        let removed = library.tracks()[127].uri.clone();
        library.remove_uris(&[removed]);
        session.replace(library);
        let sparse = session.browse_snapshot(None);
        assert_eq!(sparse.visible_position(128), Some(127));
        assert_eq!(sparse.visible_position(127), None);
        assert_eq!(sparse.visible_position(u64::MAX), None);
        assert_eq!(sparse.positions.displaced.get().unwrap().len(), 1);
        let again = session.browse_snapshot(None);
        assert!(Arc::ptr_eq(&sparse.positions, &again.positions));
        assert_eq!(again.visible_position(128), Some(127));
        assert_eq!(dense.visible_position(128), Some(128));
    }

    #[test]
    fn detached_library_cannot_replace_a_snapshots_catalog() {
        let session = LibrarySession::new(fixture());
        let snapshot = session.browse_snapshot(None);
        let mut detached = snapshot.shared_library();
        *Arc::make_mut(&mut detached) = Library::new();
        let uri = &snapshot.library().tracks()[0].uri;
        assert_eq!(snapshot.position_at_uri(uri), Some(0));
        assert_eq!(session.browse_snapshot(None).position_at_uri(uri), Some(0));
    }

    #[test]
    fn plays_follow_aliases_without_allocating_a_cold_index() {
        use retune_core::model::{MergePlayCount, TrackMergeOptions, TrackMergeTarget};
        let mut library = fixture();
        let ids = [library.tracks()[0].id, library.tracks()[1].id];
        library
            .merge_tracks(
                &ids,
                TrackMergeTarget::Existing(ids[0]),
                TrackMergeOptions {
                    edit: Default::default(),
                    rating: None,
                    play_count: MergePlayCount::Highest,
                    merged_at: 123,
                },
            )
            .unwrap();
        let snapshot = LibrarySession::new(library).browse_snapshot(None);
        let target = snapshot.library().track_position(ids[0]);
        assert!(target.is_some());
        assert_eq!(snapshot.play_position("spotify:track:1"), target);
        assert!(snapshot.positions.uris.get().is_none());
        assert_eq!(snapshot.position_at_uri("spotify:track:0"), target);
        assert_eq!(snapshot.play_position("spotify:track:1"), target);
        assert_eq!(snapshot.play_position("missing"), None);
    }

    #[test]
    fn uri_lookup_checks_the_full_key_through_collisions() {
        let library = fixture();
        let end = library.tracks().len();
        // Force every position into one chain, including the last partial page.
        let index = UriIndex {
            hash: RandomState::new(),
            heads: vec![0],
            next: (1..=end).collect(),
        };
        for (i, track) in library.tracks().iter().enumerate() {
            assert_eq!(index.find(&library, &track.uri), Some(i));
        }
        assert!(index.find(&library, "missing").is_none());
    }

    #[test]
    fn uri_positions_follow_the_catalog_but_read_the_current_overlay() {
        let mut library = fixture();
        let id = library.tracks()[0].id;
        let uri = library.tracks()[0].uri.clone();
        let mut current = LibrarySession::new(library.clone());
        let before = current.browse_snapshot(None);
        assert!(before.track_at_uri(&uri).unwrap().enabled);
        library.set_track_enabled(id, false).unwrap();
        current.publish_change(library, RowChange::Overlay(Arc::from([0])));
        let after = current.browse_snapshot(None);
        assert!(Arc::ptr_eq(&before.positions, &after.positions));
        assert!(!after.track_at_uri(&uri).unwrap().enabled);
        current.replace(Library::new());
        assert!(current.browse_snapshot(None).track_at_uri(&uri).is_none());
        assert!(before.track_at_uri(&uri).unwrap().enabled);
    }

    #[test]
    fn playback_window_rolls_without_expiring_current_readers() {
        let mut current = LibrarySession::new(Library::new());
        for i in 0..UPDATE_WINDOW * 3 {
            current.publish_change(Library::new(), RowChange::Play(Some(i)));
            let fresh = current.browse_snapshot(Some(i as u64));
            assert_eq!(fresh.changed, Some(vec![RowChange::Play(Some(i))]));
            assert_eq!(fresh.metadata, 0);
        }
        assert!(current.browse_snapshot(Some(0)).changed.is_none());
        let oldest = current.stats - UPDATE_WINDOW as u64;
        assert_eq!(
            current.browse_snapshot(Some(oldest)).changed.unwrap().len(),
            UPDATE_WINDOW
        );
        assert!(current.browse_snapshot(Some(oldest - 1)).changed.is_none());
        current.replace(Library::new());
        assert_eq!(current.metadata, 1);
        assert!(current.changes.is_empty());
    }

    #[test]
    fn bulky_edits_expire_old_cursors_without_changing_search_metadata() {
        let mut current = LibrarySession::new(Library::new());
        current.publish_change(
            Library::new(),
            RowChange::Overlay(vec![0; MAX_CHANGED_ROWS + 1].into()),
        );
        assert!(current.browse_snapshot(Some(0)).changed.is_none());
        assert!(current.changes.is_empty());
        current.publish_change(Library::new(), RowChange::Play(Some(0)));
        assert!(current.browse_snapshot(Some(1)).changed.is_some());
        assert_eq!(current.metadata, 0);
    }
}
