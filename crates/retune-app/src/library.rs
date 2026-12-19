//! Published catalog, lazy URI lookup and bounded overlay history.
use retune_core::model::{AlbumKey, Library, Rating, TrackRecord, TrackState};
use std::{
    collections::VecDeque,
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
    Overlay(Arc<[usize]>),
}

impl RowChange {
    fn len(&self) -> usize {
        match self {
            Self::Play(_) => 1,
            Self::Overlay(positions) => positions.len(),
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
    uris: OnceLock<UriIndex>,
    playlist: crate::playlists::PlaylistPositions,
}
type UriPositions = Arc<CatalogIndexes>;

/// Metadata revisions are local to a session. A weak identity distinguishes
/// equal revisions without keeping an obsolete catalog index alive.
#[derive(Default)]
pub(crate) struct CatalogIdentity(std::sync::Weak<CatalogIndexes>);

impl CatalogIdentity {
    pub(crate) fn matches(&self, snapshot: &BrowseSnapshot) -> bool {
        self.0.as_ptr() == Arc::as_ptr(&snapshot.positions)
    }
}

pub struct LibrarySession {
    positions: UriPositions,
    snapshot: Arc<Library>,
    metadata: u64,
    stats: u64,
    changes: VecDeque<RowChange>,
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
    pub(crate) fn identity(&self) -> CatalogIdentity {
        CatalogIdentity(Arc::downgrade(&self.positions))
    }

    pub fn library(&self) -> &Library {
        &self.library
    }
    pub fn shared_library(&self) -> Arc<Library> {
        Arc::clone(&self.library)
    }

    pub(crate) fn playlist_positions(&self) -> &crate::playlists::PlaylistPositions {
        &self.positions.playlist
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
