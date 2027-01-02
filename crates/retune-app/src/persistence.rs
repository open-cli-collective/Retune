//! Library mutations and recovery. Only the host knows how to store a checkpoint or journal entry.
use crate::library::{BrowseSnapshot, LibrarySession, RowChange, UserEdit};
use crate::message::{MessageCode, UserMessage};
use crate::track_edits::{GetInfoEdit, GetInfoTargets, StructuralEdit};
use retune_core::model::{AlbumKey, Library, Rating, TrackId, TrackState, UnknownTrack};
use std::sync::{Arc, Condvar, LockResult, Mutex, MutexGuard};

pub trait WritePolicy: Send + Sync + 'static {
    fn ensure_allowed(&self) -> Result<(), UserMessage>;
    fn mark_recovery_required(&self);
}

pub trait OverlayStore: Send + Sync + 'static {
    type Error: std::fmt::Display;
    /// Some hosts can prove a failed reload means replacement was impossible.
    fn replacement_impossible(_error: &Self::Error) -> bool {
        false
    }

    fn load(&self) -> Result<Option<Library>, Self::Error>;
    fn save(&self, library: &Library) -> Result<(), Self::Error>;

    /// Fold committed edits into their checkpoint without changing the live
    /// library. Stores with no sidecar have nothing to do.
    fn checkpoint_if_dirty(&self, _minimum_age: std::time::Duration) -> Result<(), Self::Error> {
        Ok(())
    }

    fn save_history(
        &self,
        next: &Library,
        _batch: &retune_core::model::PlayBatch,
    ) -> Result<(), Self::Error> {
        self.save(next)
    }

    fn save_edit(&self, before: &Library, edit: &UserEdit) -> Result<(), Self::Error> {
        self.save(&edit.candidate(before))
    }

    /// Hosts without an ordered journal can persist the verified candidate.
    fn save_structural(&self, next: &Library, _edit: &StructuralEdit) -> Result<(), Self::Error> {
        self.save(next)
    }

    fn exists(&self) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

pub struct LibraryState<S, P> {
    current: Arc<Mutex<LibrarySession>>,
    pub(crate) fingerprints: Arc<Mutex<retune_core::model::LibraryFingerprint>>,
    store: Arc<S>,
    write_gate: Arc<Mutex<()>>,
    transaction: Arc<LibraryTransactionState>,
    restore_mutations: Arc<P>,
}

impl<S, P> Clone for LibraryState<S, P> {
    fn clone(&self) -> Self {
        Self {
            current: Arc::clone(&self.current),
            fingerprints: Arc::clone(&self.fingerprints),
            store: Arc::clone(&self.store),
            write_gate: Arc::clone(&self.write_gate),
            transaction: Arc::clone(&self.transaction),
            restore_mutations: Arc::clone(&self.restore_mutations),
        }
    }
}

/// Restricted mutation surface for integrations that do not own recovery.
pub struct LibraryOwner<S, P>(LibraryState<S, P>);
impl<S, P> Clone for LibraryOwner<S, P> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

struct LibraryTransactionState {
    active: Mutex<bool>,
    changed: Condvar,
    #[cfg(test)]
    edit_waiting: tokio::sync::Notify,
}

impl Default for LibraryTransactionState {
    fn default() -> Self {
        Self {
            active: Mutex::new(false),
            changed: Condvar::new(),
            #[cfg(test)]
            edit_waiting: Default::default(),
        }
    }
}

pub struct LibraryTransactionGuard {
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

pub struct LibraryRestore<'a, S, P> {
    state: &'a LibraryState<S, P>,
    _write_gate: MutexGuard<'a, ()>,
    _transaction: LibraryTransactionGuard,
}

/// Legacy callers borrow the current library without being able to replace it.
pub struct LibraryReadGuard<'a>(MutexGuard<'a, LibrarySession>);

impl std::ops::Deref for LibraryReadGuard<'_> {
    type Target = Library;

    fn deref(&self) -> &Library {
        self.0.snapshot()
    }
}

fn published_library(current: &Mutex<LibrarySession>) -> Arc<Library> {
    Arc::clone(current.lock().expect("library mutex poisoned").snapshot())
}

impl<S: OverlayStore, P: WritePolicy> LibraryState<S, P> {
    #[cfg(test)]
    pub fn new(current: Library, store: S) -> Self
    where
        P: Default,
    {
        Self::new_with_restore_state(current, store, Arc::default())
    }

    #[cfg(test)]
    pub fn new_with_restore_state(current: Library, store: S, restore_mutations: Arc<P>) -> Self {
        Self::from_checkpoint(current, store, restore_mutations, Default::default())
    }

    pub fn from_checkpoint(
        current: Library,
        store: S,
        restore_mutations: Arc<P>,
        fingerprints: retune_core::model::LibraryFingerprint,
    ) -> Self {
        Self {
            current: Arc::new(Mutex::new(LibrarySession::new(current))),
            fingerprints: Arc::new(Mutex::new(fingerprints)),
            store: Arc::new(store),
            write_gate: Arc::new(Mutex::new(())),
            transaction: Arc::new(LibraryTransactionState::default()),
            restore_mutations,
        }
    }

    pub fn lock(&self) -> LockResult<LibraryReadGuard<'_>> {
        self.current
            .lock()
            .map(LibraryReadGuard)
            .map_err(|error| std::sync::PoisonError::new(LibraryReadGuard(error.into_inner())))
    }

    // Projections retain the published revision while writers prepare a new one.
    pub fn read_snapshot(&self) -> Arc<Library> {
        published_library(&self.current)
    }

    pub fn browse_snapshot(&self, known_stats: Option<u64>) -> BrowseSnapshot {
        self.current
            .lock()
            .expect("library mutex poisoned")
            .browse_snapshot(known_stats)
    }

    pub fn snapshot(&self) -> Library {
        self.read_snapshot().as_ref().clone()
    }

    pub fn owner(&self) -> LibraryOwner<S, P> {
        LibraryOwner(self.clone())
    }

    pub fn subscribe(&self) -> crate::library::LibraryChanges {
        self.current
            .lock()
            .expect("library mutex poisoned")
            .subscribe()
    }

    pub fn begin_transaction(&self) -> Result<LibraryTransactionGuard, UserMessage> {
        begin_transaction(&self.transaction, self.restore_mutations.as_ref())
    }

    pub fn mutate<T>(
        &self,
        mutation: impl FnOnce(&mut Library) -> Result<T, UserMessage>,
    ) -> Result<T, UserMessage> {
        self.owner().mutate(mutation)
    }

    // A maintenance write may already hold the disk gate. Do not block
    // transaction admission while waiting for it. A transaction may start
    // during that wait, so always recheck admission in the original order.
    fn edit_guards(&self) -> Result<(MutexGuard<'_, bool>, MutexGuard<'_, ()>), UserMessage> {
        loop {
            let active = wait_for_transaction(&self.transaction)?;
            if let Ok(gate) = self.write_gate.try_lock() {
                self.restore_mutations.ensure_allowed()?;
                return Ok((active, gate));
            }
            drop(active);
            #[cfg(test)]
            self.transaction.edit_waiting.notify_one();
            drop(self.write_gate.lock().expect("library write gate poisoned"));
        }
    }

    #[cfg(test)]
    pub(crate) async fn edit_waiting(&self) {
        self.transaction.edit_waiting.notified().await;
    }

    pub fn click_track_star(&self, id: TrackId, rating: Rating) -> Result<(), UserMessage> {
        self.edit_track(id, |track| track.click_star(rating))
    }

    pub fn set_track_enabled(&self, id: TrackId, enabled: bool) -> Result<(), UserMessage> {
        self.edit_track(id, |track| track.enabled = enabled)
    }

    fn edit_track(
        &self,
        id: TrackId,
        update: impl FnOnce(&mut TrackState),
    ) -> Result<(), UserMessage> {
        let (_transaction, _gate) = self.edit_guards()?;
        let before = self.read_snapshot();
        let position = before
            .track_position(id)
            .ok_or_else(|| MessageCode::TrackNotInLibrary.saying(UnknownTrack(id).to_string()))?;
        let original = TrackState::from(&before.tracks()[position]);
        let mut track = original;
        update(&mut track);
        if original == track {
            return Ok(());
        }
        save_edit(
            self.store.as_ref(),
            &self.current,
            self.restore_mutations.as_ref(),
            before,
            UserEdit::Track(position, track),
            RowChange::Overlay(Arc::from([position])),
        )
    }

    pub fn save_get_info(
        &self,
        targets: GetInfoTargets,
        edit: GetInfoEdit,
    ) -> Result<(), UserMessage> {
        self.owner()
            .mutate_recorded(
                |library| {
                    targets.apply(library, &edit)?;
                    Ok((
                        (),
                        Some(StructuralEdit::Metadata(targets.compact(), Box::new(edit))),
                    ))
                },
                Self::overlay_change,
            )?
            .finish()
    }

    // Get Info can submit unchanged text alongside a new rating. Inspect
    // the actual saved differences before deciding whether positions are safe.
    #[cfg(test)]
    pub fn edit_tracks(
        &self,
        edit: impl FnOnce(&mut Library) -> Result<(), UserMessage>,
    ) -> Result<(), UserMessage> {
        self.owner().mutate_with_change(edit, Self::overlay_change)
    }

    fn overlay_change(before: &Library, after: &Library) -> Option<RowChange> {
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
    }

    pub fn set_album_rating(
        &self,
        key: AlbumKey,
        rating: Option<Rating>,
    ) -> Result<(), UserMessage> {
        let (_transaction, _gate) = self.edit_guards()?;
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
            self.restore_mutations.as_ref(),
            before,
            UserEdit::Album(key, rating),
            RowChange::Overlay(positions),
        )
    }

    pub async fn mutate_async<T: Send + 'static>(
        &self,
        mutation: impl FnOnce(&mut Library) -> Result<T, UserMessage> + Send + 'static,
    ) -> Result<T, UserMessage> {
        self.owner().mutate_async(mutation).await
    }

    pub(crate) async fn structural_async<T: Send + 'static>(
        &self,
        mutation: impl FnOnce(&mut Library) -> Result<(T, Option<StructuralEdit>), UserMessage>
            + Send
            + 'static,
    ) -> Result<Publication<T>, UserMessage> {
        let writer = self.owner();
        tokio::task::spawn_blocking(move || writer.mutate_recorded(mutation, |_, _| None))
            .await
            .map_err(|e| e.to_string())?
    }

    pub(crate) async fn persist_history_in_transaction(
        &self,
        transaction: LibraryTransactionGuard,
        next: Library,
        batch: retune_core::model::PlayBatch,
    ) -> Result<LibraryTransactionGuard, UserMessage> {
        assert!(
            Arc::ptr_eq(&transaction.state, &self.transaction),
            "foreign library transaction"
        );
        let owner = self.clone();
        tokio::task::spawn_blocking(move || {
            let _gate = owner
                .write_gate
                .lock()
                .expect("library write gate poisoned");
            owner.restore_mutations.ensure_allowed()?;
            commit(
                owner.store.as_ref(),
                &owner.current,
                owner.restore_mutations.as_ref(),
                || owner.store.save_history(&next, &batch),
                || next.clone(),
            )?;
            let change = RowChange::Plays(batch.visible_positions(&next).into());
            owner
                .current
                .lock()
                .expect("library mutex poisoned")
                .publish_change(next, change);
            Ok(transaction)
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn replace_in_transaction<T: Send + 'static>(
        &self,
        transaction: LibraryTransactionGuard,
        next: Library,
        owner: T,
    ) -> Result<(LibraryTransactionGuard, T), UserMessage> {
        assert!(
            Arc::ptr_eq(&transaction.state, &self.transaction),
            "foreign library transaction"
        );
        let current = Arc::clone(&self.current);
        let store = Arc::clone(&self.store);
        let write_gate = Arc::clone(&self.write_gate);
        let restore_mutations = Arc::clone(&self.restore_mutations);
        tokio::task::spawn_blocking(move || {
            let _write_gate = write_gate.lock().expect("library write gate poisoned");
            restore_mutations.ensure_allowed()?;
            save_library_candidate(store.as_ref(), &current, next, restore_mutations.as_ref())?;
            Ok::<_, UserMessage>((transaction, owner))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub fn install_in_transaction(&self, transaction: &LibraryTransactionGuard, next: Library) {
        assert!(
            Arc::ptr_eq(&transaction.state, &self.transaction),
            "foreign library transaction"
        );
        self.current
            .lock()
            .expect("library mutex poisoned")
            .replace(next);
    }

    pub fn record_play(&self, uri: &str, played_at: u64) -> Result<bool, UserMessage> {
        let (_transaction, _gate) = self.edit_guards()?;
        let snapshot = self.browse_snapshot(None);
        let position = snapshot.play_position(uri);
        let before = snapshot.shared_library();
        drop(snapshot);
        if let Some(position) = position {
            let mut track = TrackState::from(&before.tracks()[position]);
            track.record_play(played_at);
            save_edit(
                self.store.as_ref(),
                &self.current,
                self.restore_mutations.as_ref(),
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
            save_and_publish(
                self.store.as_ref(),
                &self.current,
                next,
                self.restore_mutations.as_ref(),
                None,
                |current, saved| {
                    current.publish_change(saved, RowChange::Play(None));
                },
            )?;
        }
        Ok(true)
    }

    /// The same lock order as ordinary edits, but maintenance must not
    /// compete with a transaction or cause a sync to return LibraryBusy.
    pub(crate) fn checkpoint_if_idle(
        &self,
        minimum_age: std::time::Duration,
    ) -> Result<(), UserMessage> {
        let Ok(active) = self.transaction.active.try_lock() else {
            return Ok(());
        };
        if *active {
            return Ok(());
        }
        let Ok(_gate) = self.write_gate.try_lock() else {
            return Ok(());
        };
        // Allow async transactions to start preparing their changes while
        // maintenance owns the disk. Their blocking writes take the same gate.
        drop(active);
        self.restore_mutations.ensure_allowed()?;
        self.store
            .checkpoint_if_dirty(minimum_age)
            .map_err(|error| MessageCode::ChangeNotSaved.saying(error.to_string()))
    }

    /// Multi-file commits write outside the overlay store. Join the same
    /// writer queue as maintenance before touching the library on disk.
    pub(crate) fn commit_gate(&self) -> Result<MutexGuard<'_, ()>, UserMessage> {
        let gate = self.write_gate.lock().expect("library write gate poisoned");
        self.restore_mutations.ensure_allowed()?;
        Ok(gate)
    }

    #[cfg(test)]
    pub(crate) fn store_for_test(&self) -> &S {
        &self.store
    }

    pub fn begin_restore(&self) -> Result<LibraryRestore<'_, S, P>, UserMessage> {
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

impl<S: OverlayStore, P: WritePolicy> LibraryOwner<S, P> {
    pub(crate) fn browse_snapshot(&self) -> BrowseSnapshot {
        self.0.browse_snapshot(None)
    }

    pub fn read<T>(&self, read: impl FnOnce(&Library) -> T) -> Result<T, UserMessage> {
        Ok(read(&self.0.read_snapshot()))
    }

    pub fn mutate<T>(
        &self,
        mutation: impl FnOnce(&mut Library) -> Result<T, UserMessage>,
    ) -> Result<T, UserMessage> {
        self.mutate_with_change(mutation, |_, _| None)
    }

    fn mutate_with_change<T>(
        &self,
        mutation: impl FnOnce(&mut Library) -> Result<T, UserMessage>,
        classify: impl FnOnce(&Library, &Library) -> Option<RowChange>,
    ) -> Result<T, UserMessage> {
        self.mutate_recorded(
            |library| mutation(library).map(|value| (value, None)),
            classify,
        )?
        .finish()
    }

    fn mutate_recorded<T>(
        &self,
        mutation: impl FnOnce(&mut Library) -> Result<(T, Option<StructuralEdit>), UserMessage>,
        classify: impl FnOnce(&Library, &Library) -> Option<RowChange>,
    ) -> Result<Publication<T>, UserMessage> {
        let (_transaction, write_gate) = self.0.edit_guards()?;
        let current = published_library(&self.0.current);
        let mut next = current.as_ref().clone();
        let (value, record) = mutation(&mut next)?;
        if *current == next {
            return Ok(Publication {
                value,
                status: Ok(()),
            });
        }
        let change = classify(&current, &next);
        let status = save_and_publish(
            self.0.store.as_ref(),
            &self.0.current,
            next,
            self.0.restore_mutations.as_ref(),
            record.as_ref(),
            |published, saved| match change {
                Some(change) => published.publish_change(saved, change),
                None => published.replace(saved),
            },
        );
        // Only reconciliation can replace this snapshot on an error while
        // we own the write gate. Keep the decision for post-publication effects.
        if let Err(error) = &status {
            if Arc::ptr_eq(&current, &published_library(&self.0.current)) {
                return Err(error.clone());
            }
        }
        drop(write_gate);
        Ok(Publication { value, status })
    }

    pub async fn mutate_async<R: Send + 'static>(
        &self,
        mutation: impl FnOnce(&mut Library) -> Result<R, UserMessage> + Send + 'static,
    ) -> Result<R, UserMessage> {
        self.mutate_async_owned(mutation, ())
            .await
            .map(|(value, ())| value)
    }

    pub async fn mutate_async_owned<R: Send + 'static, O: Send + 'static>(
        &self,
        mutation: impl FnOnce(&mut Library) -> Result<R, UserMessage> + Send + 'static,
        owner: O,
    ) -> Result<(R, O), UserMessage> {
        let writer = self.clone();
        tokio::task::spawn_blocking(move || {
            // Retain the caller's ownership token until publication, even if
            // the awaiting future is cancelled while the store is blocked.
            writer.mutate(mutation).map(|value| (value, owner))
        })
        .await
        .map_err(|error| error.to_string())?
    }
}

impl<S: OverlayStore, P: WritePolicy> LibraryRestore<'_, S, P> {
    pub fn snapshot(&self) -> Library {
        self.state.snapshot()
    }

    #[cfg(test)]
    pub fn replace(&self, next: Library) -> Result<(), UserMessage> {
        save_library_candidate(
            self.state.store.as_ref(),
            &self.state.current,
            next,
            self.state.restore_mutations.as_ref(),
        )
    }

    pub fn install_recovered(&self, next: Library) {
        self.state
            .current
            .lock()
            .expect("library mutex poisoned")
            .replace(next);
    }
}

fn begin_transaction(
    state: &Arc<LibraryTransactionState>,
    restore_mutations: &impl WritePolicy,
) -> Result<LibraryTransactionGuard, UserMessage> {
    let mut active = state
        .active
        .lock()
        .map_err(|_| "library transaction mutex poisoned".to_string())?;
    if *active {
        return Err(MessageCode::LibraryBusy.into());
    }
    restore_mutations.ensure_allowed()?;
    *active = true;
    drop(active);
    Ok(LibraryTransactionGuard {
        state: Arc::clone(state),
    })
}

fn wait_for_transaction(
    state: &LibraryTransactionState,
) -> Result<MutexGuard<'_, bool>, UserMessage> {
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
    current: &Mutex<LibrarySession>,
    next: Library,
    restore_mutations: &impl WritePolicy,
) -> Result<(), UserMessage> {
    save_and_publish(
        store,
        current,
        next,
        restore_mutations,
        None,
        LibrarySession::replace,
    )
}

pub(crate) struct Publication<T> {
    pub value: T,
    pub status: Result<(), UserMessage>,
}

impl<T> Publication<T> {
    pub fn finish(self) -> Result<T, UserMessage> {
        self.status.map(|()| self.value)
    }
}

fn save_and_publish(
    store: &impl OverlayStore,
    current: &Mutex<LibrarySession>,
    next: Library,
    restore_mutations: &impl WritePolicy,
    record: Option<&StructuralEdit>,
    publish: impl FnOnce(&mut LibrarySession, Library),
) -> Result<(), UserMessage> {
    commit(
        store,
        current,
        restore_mutations,
        || match record {
            Some(edit) => store.save_structural(&next, edit),
            None => store.save(&next),
        },
        || next.clone(),
    )?;
    publish(&mut current.lock().expect("library mutex poisoned"), next);
    Ok(())
}

// Caller owns the write gate. The old snapshot remains readable during I/O.
// With an outstanding reader the core detaches only the affected track page.
fn save_edit(
    store: &impl OverlayStore,
    current: &Mutex<LibrarySession>,
    restore_mutations: &impl WritePolicy,
    before: Arc<Library>,
    edit: UserEdit,
    change: RowChange,
) -> Result<(), UserMessage> {
    commit(
        store,
        current,
        restore_mutations,
        || store.save_edit(&before, &edit),
        || edit.candidate(&before),
    )?;
    drop(before);
    let mut published = current.lock().expect("library mutex poisoned");
    published.apply_edit(&edit, change);
    Ok(())
}

fn commit<S: OverlayStore>(
    store: &S,
    current: &Mutex<LibrarySession>,
    restore_mutations: &impl WritePolicy,
    save: impl FnOnce() -> Result<(), S::Error>,
    candidate: impl FnOnce() -> Library,
) -> Result<(), UserMessage> {
    let existed_before = match store.exists() {
        Ok(existed) => existed,
        Err(error) => {
            restore_mutations.mark_recovery_required();
            return Err(MessageCode::ChangeNotSaved.saying(error.to_string()));
        }
    };
    match save() {
        Ok(()) => Ok(()),
        Err(error) => {
            let message = MessageCode::ChangeNotSaved.saying(error.to_string());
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
                Err(error) if S::replacement_impossible(&error) => {}
                _ => restore_mutations.mark_recovery_required(),
            }
            Err(message)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retune_core::model::NewTrack;

    #[derive(Default)]
    struct AllowWrites;
    impl WritePolicy for AllowWrites {
        fn ensure_allowed(&self) -> Result<(), crate::message::UserMessage> {
            Ok(())
        }
        fn mark_recovery_required(&self) {
            panic!("unexpected recovery")
        }
    }
    #[derive(Clone)]
    struct BlockingStore {
        state: Arc<Mutex<(bool, bool)>>,
        changed: Arc<Condvar>,
    }

    impl OverlayStore for BlockingStore {
        type Error = String;
        fn load(&self) -> Result<Option<Library>, String> {
            Ok(None)
        }

        fn save(&self, _: &Library) -> Result<(), String> {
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
    fn integration_reads_pin_the_snapshot_without_holding_the_writer_lock() {
        let state = LibraryState::<_, AllowWrites>::new(
            Library::new(),
            BlockingStore {
                state: Arc::default(),
                changed: Arc::default(),
            },
        );
        state
            .owner()
            .read(|_| assert!(state.current.try_lock().is_ok()))
            .unwrap();
    }

    #[test]
    fn persistence_does_not_hold_the_library_read_guard() {
        let mut current = Library::new();
        current.add(NewTrack {
            uri: "file:///song.mp3".into(),
            ..NewTrack::default()
        });
        let store = BlockingStore {
            state: Arc::default(),
            changed: Arc::default(),
        };
        let library = LibraryState::<_, AllowWrites>::new(current, store.clone());
        let worker = {
            let library = library.clone();
            std::thread::spawn(move || library.record_play("file:///song.mp3", 1))
        };
        let mut state = store.state.lock().unwrap();
        while !state.0 {
            state = store.changed.wait(state).unwrap();
        }
        assert!(
            library.current.try_lock().is_ok(),
            "save must not retain the library guard"
        );
        state.1 = true;
        store.changed.notify_all();
        drop(state);
        assert!(worker.join().unwrap().unwrap());
    }
}
