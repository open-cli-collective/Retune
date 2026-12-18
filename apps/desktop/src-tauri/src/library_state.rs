use std::{
    collections::VecDeque,
    hash::{BuildHasher, RandomState},
    sync::{Arc, Condvar, LockResult, Mutex, MutexGuard, OnceLock},
};

use retune_core::model::{
    AlbumKey, Library, Rating, TrackId, TrackRecord, TrackState, UnknownTrack,
};

use crate::{
    restore_latch::RestoreMutationState,
    store::{FsOverlayStore, OverlayStore, UserEdit},
};

// These updates never change search inputs, source membership or storage order.
const UPDATE_WINDOW: usize = 128;
const MAX_CHANGED_ROWS: usize = 10_000;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RowChange {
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

type UriPositions = Arc<OnceLock<UriIndex>>;

pub(crate) struct PublishedLibrary {
    positions: UriPositions,
    pub(crate) snapshot: Arc<Library>,
    metadata: u64,
    stats: u64,
    changes: VecDeque<RowChange>,
}

pub(crate) struct BrowseSnapshot {
    positions: UriPositions,
    pub(crate) library: Arc<Library>,
    pub(crate) metadata: u64,
    pub(crate) stats: u64,
    // None requires a full refresh. Removed recordings have no visible position.
    pub(crate) changed: Option<Vec<RowChange>>,
}

impl BrowseSnapshot {
    pub(crate) fn track_at_uri(&self, uri: &str) -> Option<&TrackRecord> {
        self.position_at_uri(uri).map(|i| &self.library.tracks()[i])
    }

    pub(crate) fn position_at_uri(&self, uri: &str) -> Option<usize> {
        self.positions
            .get_or_init(|| UriIndex::build(&self.library))
            .find(&self.library, uri)
    }
}

impl PublishedLibrary {
    pub(crate) fn new(library: Library) -> Self {
        Self {
            positions: Default::default(),
            snapshot: Arc::new(library),
            metadata: 0,
            stats: 0,
            changes: VecDeque::new(),
        }
    }

    fn replace(&mut self, library: Library) {
        self.snapshot = Arc::new(library);
        self.positions = Default::default();
        self.metadata += 1;
        self.stats = 0;
        self.changes.clear();
    }

    fn publish_change(&mut self, library: Library, change: RowChange) {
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

    pub(crate) fn browse_snapshot(&self, known_stats: Option<u64>) -> BrowseSnapshot {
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

#[derive(Clone)]
pub(crate) struct LibraryState {
    current: Arc<Mutex<PublishedLibrary>>,
    store: Arc<FsOverlayStore>,
    write_gate: Arc<Mutex<()>>,
    transaction: Arc<LibraryTransactionState>,
    restore_mutations: Arc<RestoreMutationState>,
}

#[derive(Clone)]
pub(crate) struct LibraryOwner {
    library: Arc<Mutex<PublishedLibrary>>,
    store: Arc<FsOverlayStore>,
    write_gate: Arc<Mutex<()>>,
    transaction: Arc<LibraryTransactionState>,
    restore_mutations: Arc<RestoreMutationState>,
}

pub(crate) struct LibraryTransactionState {
    active: Mutex<bool>,
    changed: Condvar,
}

impl Default for LibraryTransactionState {
    fn default() -> Self {
        Self {
            active: Mutex::new(false),
            changed: Condvar::new(),
        }
    }
}

pub(crate) struct LibraryTransactionGuard {
    state: Arc<LibraryTransactionState>,
}

impl Drop for LibraryTransactionGuard {
    fn drop(&mut self) {
        let mut active = self
            .state
            .active
            .lock()
            .expect("library transaction mutex poisoned");
        *active = false;
        self.state.changed.notify_all();
    }
}

pub(crate) struct LibraryRestore<'a> {
    state: &'a LibraryState,
    _write_gate: MutexGuard<'a, ()>,
    _transaction: LibraryTransactionGuard,
}

/// Legacy callers borrow the current library without being able to replace it.
pub(crate) struct LibraryReadGuard<'a>(MutexGuard<'a, PublishedLibrary>);

impl std::ops::Deref for LibraryReadGuard<'_> {
    type Target = Library;

    fn deref(&self) -> &Library {
        &self.0.snapshot
    }
}

fn published_library(current: &Mutex<PublishedLibrary>) -> Arc<Library> {
    Arc::clone(&current.lock().expect("library mutex poisoned").snapshot)
}

impl LibraryState {
    #[cfg(test)]
    pub(crate) fn new(current: Library, store: FsOverlayStore) -> Self {
        Self::new_with_restore_state(current, store, Arc::new(RestoreMutationState::default()))
    }

    pub(crate) fn new_with_restore_state(
        current: Library,
        store: FsOverlayStore,
        restore_mutations: Arc<RestoreMutationState>,
    ) -> Self {
        Self {
            current: Arc::new(Mutex::new(PublishedLibrary::new(current))),
            store: Arc::new(store),
            write_gate: Arc::new(Mutex::new(())),
            transaction: Arc::new(LibraryTransactionState::default()),
            restore_mutations,
        }
    }

    pub(crate) fn lock(&self) -> LockResult<LibraryReadGuard<'_>> {
        self.current
            .lock()
            .map(LibraryReadGuard)
            .map_err(|error| std::sync::PoisonError::new(LibraryReadGuard(error.into_inner())))
    }

    // Projections retain the published revision while writers prepare a new one.
    pub(crate) fn read_snapshot(&self) -> Arc<Library> {
        published_library(&self.current)
    }

    pub(crate) fn browse_snapshot(&self, known_stats: Option<u64>) -> BrowseSnapshot {
        self.current
            .lock()
            .expect("library mutex poisoned")
            .browse_snapshot(known_stats)
    }

    pub(crate) fn snapshot(&self) -> Library {
        self.read_snapshot().as_ref().clone()
    }

    #[cfg(test)]
    pub(crate) fn arm_save(&self, hook: Arc<crate::store::SaveHook>) {
        self.store.arm_save(hook);
    }

    pub(crate) fn owner(&self) -> LibraryOwner {
        LibraryOwner {
            library: Arc::clone(&self.current),
            store: Arc::clone(&self.store),
            write_gate: Arc::clone(&self.write_gate),
            transaction: Arc::clone(&self.transaction),
            restore_mutations: Arc::clone(&self.restore_mutations),
        }
    }

    pub(crate) fn begin_transaction(&self) -> Result<LibraryTransactionGuard, String> {
        begin_transaction(&self.transaction, &self.restore_mutations)
    }

    pub(crate) fn mutate<T>(
        &self,
        mutation: impl FnOnce(&mut Library) -> Result<T, String>,
    ) -> Result<T, String> {
        self.owner().mutate(mutation)
    }

    pub(crate) fn click_track_star(&self, id: TrackId, rating: Rating) -> Result<(), String> {
        self.edit_track(id, |track| track.click_star(rating))
    }

    pub(crate) fn set_track_enabled(&self, id: TrackId, enabled: bool) -> Result<(), String> {
        self.edit_track(id, |track| track.enabled = enabled)
    }

    fn edit_track(&self, id: TrackId, update: impl FnOnce(&mut TrackState)) -> Result<(), String> {
        let _transaction = wait_for_transaction(&self.transaction)?;
        let _gate = self.write_gate.lock().expect("library write gate poisoned");
        self.restore_mutations.ensure_allowed()?;
        let before = self.read_snapshot();
        let position = before
            .track_position(id)
            .ok_or_else(|| UnknownTrack(id).to_string())?;
        let original = TrackState::from(&before.tracks()[position]);
        let mut track = original;
        update(&mut track);
        if original == track {
            return Ok(());
        }
        save_edit(
            self.store.as_ref(),
            &self.current,
            &self.restore_mutations,
            before,
            UserEdit::Track(position, track),
            RowChange::Overlay(Arc::from([position])),
        )
    }

    // Get Info can submit unchanged text alongside a new rating. Inspect
    // the actual saved differences before deciding whether positions are safe.
    pub(crate) fn edit_tracks(
        &self,
        edit: impl FnOnce(&mut Library) -> Result<(), String>,
    ) -> Result<(), String> {
        self.owner().mutate_with_change(edit, |before, after| {
            let mut positions = Vec::new();
            if before.tracks().len() != after.tracks().len() {
                return None;
            }
            for (i, (old, new)) in before.tracks().iter().zip(after.tracks()).enumerate() {
                if old == new {
                    continue;
                }
                let mut expected = old.clone();
                expected.rating = new.rating;
                expected.enabled = new.enabled;
                if &expected != new {
                    return None;
                }
                positions.push(i);
            }
            Some(RowChange::Overlay(positions.into()))
        })
    }

    pub(crate) fn set_album_rating(
        &self,
        key: AlbumKey,
        rating: Option<Rating>,
    ) -> Result<(), String> {
        let _transaction = wait_for_transaction(&self.transaction)?;
        let _gate = self.write_gate.lock().expect("library write gate poisoned");
        self.restore_mutations.ensure_allowed()?;
        let before = self.read_snapshot();
        if before.album_rating(&key) == rating {
            return Ok(());
        }
        // Only inherited rows need redraws. The selected album and global
        // edit count still change when every row has an explicit override.
        let positions = before
            .tracks()
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                t.source == key.source && t.art == key.art && t.alb == key.alb && t.rating.is_none()
            })
            .map(|(i, _)| i)
            .collect();
        save_edit(
            self.store.as_ref(),
            &self.current,
            &self.restore_mutations,
            before,
            UserEdit::Album(key, rating),
            RowChange::Overlay(positions),
        )
    }

    pub(crate) async fn mutate_async<T: Send + 'static>(
        &self,
        mutation: impl FnOnce(&mut Library) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        self.owner().mutate_async(mutation).await
    }

    #[cfg(test)]
    pub(crate) fn mutate_in_transaction<T>(
        &self,
        mutation: impl FnOnce(&mut Library) -> Result<T, String>,
    ) -> Result<T, String> {
        let write_gate = self.write_gate.lock().expect("library write gate poisoned");
        self.restore_mutations.ensure_allowed()?;
        let mut next = self.snapshot();
        let value = mutation(&mut next)?;
        save_library_candidate(
            self.store.as_ref(),
            &self.current,
            next,
            &self.restore_mutations,
        )?;
        drop(write_gate);
        Ok(value)
    }

    pub(crate) async fn replace_in_transaction<T: Send + 'static>(
        &self,
        transaction: LibraryTransactionGuard,
        next: Library,
        owner: T,
    ) -> Result<(LibraryTransactionGuard, T), String> {
        let current = Arc::clone(&self.current);
        let store = Arc::clone(&self.store);
        let write_gate = Arc::clone(&self.write_gate);
        let restore_mutations = Arc::clone(&self.restore_mutations);
        tauri::async_runtime::spawn(async move {
            tauri::async_runtime::spawn_blocking(move || {
                let _write_gate = write_gate.lock().expect("library write gate poisoned");
                restore_mutations.ensure_allowed()?;
                save_library_candidate(store.as_ref(), &current, next, &restore_mutations)?;
                Ok::<_, String>((transaction, owner))
            })
            .await
            .map_err(|error| error.to_string())?
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub(crate) fn install_in_transaction(
        &self,
        _transaction: &LibraryTransactionGuard,
        next: Library,
    ) {
        self.current
            .lock()
            .expect("library mutex poisoned")
            .replace(next);
    }

    pub(crate) fn record_play(&self, uri: &str, played_at: u64) -> Result<bool, String> {
        record_play_with(
            self.store.as_ref(),
            &self.current,
            &self.write_gate,
            &self.transaction,
            &self.restore_mutations,
            uri,
            played_at,
        )
    }

    pub(crate) fn begin_restore(&self) -> Result<LibraryRestore<'_>, String> {
        let transaction = self.begin_transaction()?;
        let write_gate = self.write_gate.lock().expect("library write gate poisoned");
        self.restore_mutations.ensure_allowed()?;
        Ok(LibraryRestore {
            state: self,
            _write_gate: write_gate,
            _transaction: transaction,
        })
    }
}

impl LibraryOwner {
    pub(crate) fn read<T>(&self, read: impl FnOnce(&Library) -> T) -> Result<T, String> {
        let current = self.library.lock().expect("library mutex poisoned");
        Ok(read(&current.snapshot))
    }

    pub(crate) fn mutate<T>(
        &self,
        mutation: impl FnOnce(&mut Library) -> Result<T, String>,
    ) -> Result<T, String> {
        self.mutate_with_change(mutation, |_, _| None)
    }

    fn mutate_with_change<T>(
        &self,
        mutation: impl FnOnce(&mut Library) -> Result<T, String>,
        classify: impl FnOnce(&Library, &Library) -> Option<RowChange>,
    ) -> Result<T, String> {
        let _transaction_state = wait_for_transaction(self.transaction.as_ref())?;
        let write_gate = self.write_gate.lock().expect("library write gate poisoned");
        #[cfg(test)]
        self.restore_mutations.after_wait();
        self.restore_mutations.ensure_allowed()?;
        let current = published_library(&self.library);
        let mut next = current.as_ref().clone();
        let value = mutation(&mut next)?;
        if *current == next {
            return Ok(value);
        }
        let change = classify(&current, &next);
        save_and_publish(
            self.store.as_ref(),
            &self.library,
            next,
            &self.restore_mutations,
            |published, saved| match change {
                Some(change) => published.publish_change(saved, change),
                None => published.replace(saved),
            },
        )?;
        drop(write_gate);
        Ok(value)
    }

    pub(crate) async fn mutate_async<R: Send + 'static>(
        &self,
        mutation: impl FnOnce(&mut Library) -> Result<R, String> + Send + 'static,
    ) -> Result<R, String> {
        self.mutate_async_owned(mutation, ())
            .await
            .map(|(value, ())| value)
    }

    pub(crate) async fn mutate_async_owned<R: Send + 'static, O: Send + 'static>(
        &self,
        mutation: impl FnOnce(&mut Library) -> Result<R, String> + Send + 'static,
        owner: O,
    ) -> Result<(R, O), String> {
        let library = Arc::clone(&self.library);
        let store = Arc::clone(&self.store);
        let write_gate = Arc::clone(&self.write_gate);
        let transaction = Arc::clone(&self.transaction);
        let restore_mutations = Arc::clone(&self.restore_mutations);
        tauri::async_runtime::spawn(async move {
            tauri::async_runtime::spawn_blocking(move || {
                let _transaction_state = wait_for_transaction(&transaction)?;
                let _write_gate = write_gate.lock().expect("library write gate poisoned");
                restore_mutations.ensure_allowed()?;
                let current = published_library(&library);
                let mut next = current.as_ref().clone();
                let value = mutation(&mut next)?;
                if *current == next {
                    return Ok((value, owner));
                }
                save_library_candidate(store.as_ref(), &library, next, &restore_mutations)?;
                Ok::<_, String>((value, owner))
            })
            .await
            .map_err(|error| error.to_string())?
        })
        .await
        .map_err(|error| error.to_string())?
    }
}

impl LibraryRestore<'_> {
    pub(crate) fn snapshot(&self) -> Library {
        self.state.snapshot()
    }

    pub(crate) fn replace(&self, next: Library) -> Result<(), String> {
        save_library_candidate(
            self.state.store.as_ref(),
            &self.state.current,
            next,
            &self.state.restore_mutations,
        )
    }

    pub(crate) fn install_recovered(&self, next: Library) {
        self.state
            .current
            .lock()
            .expect("library mutex poisoned")
            .replace(next);
    }
}

fn begin_transaction(
    state: &Arc<LibraryTransactionState>,
    restore_mutations: &RestoreMutationState,
) -> Result<LibraryTransactionGuard, String> {
    let mut active = state
        .active
        .lock()
        .map_err(|_| "library transaction mutex poisoned".to_string())?;
    if *active {
        return Err("Another library transaction is already applying.".to_string());
    }
    restore_mutations.ensure_allowed()?;
    *active = true;
    drop(active);
    Ok(LibraryTransactionGuard {
        state: Arc::clone(state),
    })
}

fn wait_for_transaction(state: &LibraryTransactionState) -> Result<MutexGuard<'_, bool>, String> {
    let mut active = state
        .active
        .lock()
        .map_err(|_| "library transaction mutex poisoned".to_string())?;
    while *active {
        active = state
            .changed
            .wait(active)
            .map_err(|_| "library transaction mutex poisoned".to_string())?;
    }
    Ok(active)
}

fn save_library_candidate(
    store: &impl OverlayStore,
    current: &Mutex<PublishedLibrary>,
    next: Library,
    restore_mutations: &RestoreMutationState,
) -> Result<(), String> {
    save_and_publish(
        store,
        current,
        next,
        restore_mutations,
        PublishedLibrary::replace,
    )
}

fn save_and_publish(
    store: &impl OverlayStore,
    current: &Mutex<PublishedLibrary>,
    next: Library,
    restore_mutations: &RestoreMutationState,
    publish: impl FnOnce(&mut PublishedLibrary, Library),
) -> Result<(), String> {
    commit(
        store,
        current,
        restore_mutations,
        || store.save(&next),
        || next.clone(),
    )?;
    publish(&mut current.lock().expect("library mutex poisoned"), next);
    Ok(())
}

// Caller owns the write gate. The old snapshot remains readable during I/O.
// With an outstanding reader the core detaches only the affected track page.
fn save_edit(
    store: &impl OverlayStore,
    current: &Mutex<PublishedLibrary>,
    restore_mutations: &RestoreMutationState,
    before: Arc<Library>,
    edit: UserEdit,
    change: RowChange,
) -> Result<(), String> {
    commit(
        store,
        current,
        restore_mutations,
        || store.save_edit(&before, &edit),
        || edit.candidate(&before),
    )?;
    drop(before);
    let mut published = current.lock().expect("library mutex poisoned");
    edit.apply(Arc::make_mut(&mut published.snapshot));
    published.note_change(change);
    Ok(())
}

fn commit(
    store: &impl OverlayStore,
    current: &Mutex<PublishedLibrary>,
    restore_mutations: &RestoreMutationState,
    save: impl FnOnce() -> crate::store::StoreResult<()>,
    candidate: impl FnOnce() -> Library,
) -> Result<(), String> {
    let existed_before = match store.exists() {
        Ok(existed) => existed,
        Err(error) => {
            restore_mutations.mark_recovery_required();
            return Err(error.to_string());
        }
    };
    match save() {
        Ok(()) => Ok(()),
        Err(error) => {
            let message = error.to_string();
            let before = published_library(current);
            match store.load() {
                Ok(Some(actual)) if actual == candidate() => {
                    current
                        .lock()
                        .expect("library mutex poisoned")
                        .replace(actual);
                }
                Ok(Some(actual)) if actual == *before => {}
                Ok(None) if !existed_before => {}
                Err(crate::store::StoreError::Io(error))
                    if error.kind() == std::io::ErrorKind::IsADirectory => {}
                _ => restore_mutations.mark_recovery_required(),
            }
            Err(message)
        }
    }
}

pub(crate) fn record_play_with(
    store: &impl OverlayStore,
    library: &Mutex<PublishedLibrary>,
    write_gate: &Mutex<()>,
    transaction: &LibraryTransactionState,
    restore_mutations: &RestoreMutationState,
    uri: &str,
    played_at: u64,
) -> Result<bool, String> {
    let _transaction_state = wait_for_transaction(transaction)?;
    let _write_gate = write_gate.lock().expect("library write gate poisoned");
    restore_mutations.ensure_allowed()?;
    let before = published_library(library);
    let canonical = before.canonical_uri(uri);
    if let Some(position) = before
        .tracks()
        .iter()
        .position(|track| track.uri == canonical)
    {
        let mut track = TrackState::from(&before.tracks()[position]);
        track.record_play(played_at);
        save_edit(
            store,
            library,
            restore_mutations,
            before,
            UserEdit::Track(position, track),
            RowChange::Play(Some(position)),
        )?;
    } else {
        // Removed recordings are archived in the checkpoint.
        let mut next = before.as_ref().clone();
        if !next.record_play(uri, played_at) {
            return Ok(false);
        }
        save_and_publish(store, library, next, restore_mutations, |current, saved| {
            current.publish_change(saved, RowChange::Play(None));
        })?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar,
    };

    use retune_core::model::NewTrack;

    use super::*;

    #[test]
    fn single_track_edits_coalesce_without_rewriting_the_catalog() {
        let directory = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(directory.path());
        let mut library = crate::fixture::library();
        let id = library.tracks()[0].id;
        let uri = library.tracks()[0].uri.clone();
        let rating = Rating::new(4).unwrap();
        store.save(&library).unwrap();
        let path = directory.path().join("library.json");
        let checkpoint = std::fs::read(&path).unwrap();
        let owner = LibraryState::new(library.clone(), store.clone());
        owner.set_track_enabled(id, false).unwrap();
        owner.click_track_star(id, rating).unwrap();
        owner.record_play(&uri, 5).unwrap();
        owner.click_track_star(id, rating).unwrap();
        library.set_track_enabled(id, false).unwrap();
        library.click_track_star(id, rating).unwrap();
        library.record_play(&uri, 5);
        library.click_track_star(id, rating).unwrap();
        assert_eq!(store.load().unwrap().unwrap(), library);
        assert_eq!(owner.snapshot(), library);
        assert_eq!(std::fs::read(path).unwrap(), checkpoint);
        owner.set_track_enabled(id, false).unwrap();
        assert!(owner.set_track_enabled(TrackId(u64::MAX), true).is_err());
        assert_eq!(owner.browse_snapshot(Some(0)).stats, 4);
    }

    #[test]
    fn uri_lookup_checks_the_full_key_through_collisions() {
        let library = crate::fixture::library();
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
        let mut library = crate::fixture::library();
        let id = library.tracks()[0].id;
        let uri = library.tracks()[0].uri.clone();
        let mut current = PublishedLibrary::new(library.clone());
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
        let mut current = PublishedLibrary::new(Library::new());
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
        let mut current = PublishedLibrary::new(Library::new());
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

    #[tokio::test]
    async fn unchanged_mutations_skip_the_save() {
        let directory = tempfile::tempdir().unwrap();
        let state = LibraryState::new(Library::new(), FsOverlayStore::new(directory.path()));

        assert_eq!(state.mutate(|_| Ok(7)).unwrap(), 7);
        assert_eq!(state.mutate_async(|_| Ok(8)).await.unwrap(), 8);
        assert!(FsOverlayStore::new(directory.path())
            .load()
            .unwrap()
            .is_none());
    }

    #[test]
    fn failed_owner_save_does_not_swap_live_memory() {
        let directory = tempfile::tempdir().unwrap();
        let state = LibraryState::new(Library::new(), FsOverlayStore::new(directory.path()));
        let hook = crate::store::SaveHook::new(true);
        state.arm_save(Arc::clone(&hook));
        let owner = state.owner();
        let worker = std::thread::spawn(move || {
            owner.mutate(|library| {
                library.add(NewTrack {
                    uri: "file:///rejected.mp3".into(),
                    ..NewTrack::default()
                });
                Ok(())
            })
        });
        hook.wait_until_reached();
        hook.release();

        assert!(worker.join().unwrap().is_err());
        assert!(state.snapshot().tracks().is_empty());
    }

    #[test]
    fn owner_reconciles_after_parent_sync_failure() {
        let directory = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(directory.path());
        let state = LibraryState::new(Library::new(), store.clone());
        let path = directory.path().join("library.json");
        crate::persistence::fail_next_atomic_write(
            &path,
            crate::persistence::FailureStage::ParentSync,
        );

        let error = state
            .mutate(|library| {
                library.add(NewTrack {
                    uri: "file:///replacement.mp3".into(),
                    ..NewTrack::default()
                });
                Ok(())
            })
            .unwrap_err();
        assert!(error.contains("injected atomic-write failure"));
        assert_eq!(state.snapshot().tracks().len(), 1);
        assert_eq!(store.load().unwrap(), Some(state.snapshot()));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn transaction_save_does_not_block_tokio_and_publishes_atomically() {
        let directory = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(directory.path());
        let control = store.clone();
        let state = Arc::new(LibraryState::new(Library::new(), store));
        let hook = crate::store::SaveHook::new(false);
        control.arm_save(Arc::clone(&hook));
        let transaction = state.begin_transaction().unwrap();
        let mut next = Library::new();
        next.add(NewTrack {
            uri: "file:///after.mp3".into(),
            ..NewTrack::default()
        });
        let save = {
            let state = Arc::clone(&state);
            tokio::spawn(async move { state.replace_in_transaction(transaction, next, ()).await })
        };
        while !hook.is_reached() {
            tokio::task::yield_now().await;
        }
        hook.wait_until_reached();

        let unrelated = tokio::spawn(async { 7 });
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_millis(50), unrelated)
                .await
                .unwrap()
                .unwrap(),
            7
        );
        assert!(!save.is_finished());
        assert!(state.snapshot().tracks().is_empty());

        hook.release();
        let (transaction, ()) = save.await.unwrap().unwrap();
        assert_eq!(state.snapshot().tracks().len(), 1);
        assert_eq!(control.load().unwrap(), Some(state.snapshot()));
        let mut queued = {
            let state = Arc::clone(&state);
            tokio::spawn(async move {
                state
                    .mutate_async(|library| {
                        library.add(NewTrack {
                            uri: "file:///queued.mp3".into(),
                            ..NewTrack::default()
                        });
                        Ok(())
                    })
                    .await
            })
        };
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut queued)
                .await
                .is_err()
        );
        drop(transaction);
        queued.await.unwrap().unwrap();
        assert_eq!(state.snapshot().tracks().len(), 2);
    }

    #[test]
    fn restore_save_does_not_hold_library_read_mutex() {
        let directory = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(directory.path());
        let control = store.clone();
        let state = LibraryState::new(Library::new(), store);
        let restore = state.begin_restore().unwrap();
        let hook = crate::store::SaveHook::new(false);
        control.arm_save(Arc::clone(&hook));
        let mut next = Library::new();
        next.add(NewTrack {
            uri: "file:///after.mp3".into(),
            ..NewTrack::default()
        });

        std::thread::scope(|scope| {
            let reader = scope.spawn(|| {
                hook.wait_until_reached();
                assert!(state.snapshot().tracks().is_empty());
                hook.release();
            });
            restore.replace(next).unwrap();
            reader.join().unwrap();
        });
        assert_eq!(state.snapshot().tracks().len(), 1);
    }

    #[test]
    fn queued_mutation_checks_restore_latch_after_transaction_wait() {
        let directory = tempfile::tempdir().unwrap();
        let restore_mutations = Arc::new(RestoreMutationState::default());
        let state = Arc::new(LibraryState::new_with_restore_state(
            Library::new(),
            FsOverlayStore::new(directory.path()),
            Arc::clone(&restore_mutations),
        ));
        let restore = state.begin_restore().unwrap();
        let hook = restore_mutations.arm_after_wait();
        let mutated = Arc::new(AtomicBool::new(false));
        let worker = {
            let state = Arc::clone(&state);
            let mutated = Arc::clone(&mutated);
            std::thread::spawn(move || {
                state.mutate(|_| {
                    mutated.store(true, Ordering::SeqCst);
                    Ok(())
                })
            })
        };

        drop(restore);
        hook.wait_until_reached();
        restore_mutations.mark_recovery_required();
        hook.release();

        assert!(worker.join().unwrap().is_err());
        assert!(!mutated.load(Ordering::SeqCst));
        assert!(FsOverlayStore::new(directory.path())
            .load()
            .unwrap()
            .is_none());
    }

    struct BlockingStore {
        state: Mutex<(bool, bool)>,
        changed: Condvar,
    }

    impl OverlayStore for BlockingStore {
        fn load(&self) -> crate::store::StoreResult<Option<Library>> {
            Ok(None)
        }

        fn save(&self, _: &Library) -> crate::store::StoreResult<()> {
            let mut state = self.state.lock().unwrap();
            state.0 = true;
            self.changed.notify_all();
            while !state.1 {
                state = self.changed.wait(state).unwrap();
            }
            Ok(())
        }
    }

    #[test]
    fn persistence_does_not_hold_the_library_read_guard() {
        let mut current = Library::new();
        current.add(NewTrack {
            uri: "file:///song.mp3".into(),
            ..NewTrack::default()
        });
        let library = Arc::new(Mutex::new(PublishedLibrary::new(current)));
        let store = Arc::new(BlockingStore {
            state: Mutex::new((false, false)),
            changed: Condvar::new(),
        });
        let worker = {
            let library = Arc::clone(&library);
            let store = Arc::clone(&store);
            std::thread::spawn(move || {
                record_play_with(
                    store.as_ref(),
                    &library,
                    &Mutex::new(()),
                    &LibraryTransactionState::default(),
                    &RestoreMutationState::default(),
                    "file:///song.mp3",
                    1,
                )
            })
        };
        let mut state = store.state.lock().unwrap();
        while !state.0 {
            state = store.changed.wait(state).unwrap();
        }
        assert!(
            library.try_lock().is_ok(),
            "save must not retain the library guard"
        );
        state.1 = true;
        store.changed.notify_all();
        drop(state);
        assert!(worker.join().unwrap().unwrap());
    }
}
