use crate::{restore_latch::RestoreMutationState, store::FsOverlayStore};
#[cfg(test)]
pub(crate) use retune_app::persistence::LibraryTransactionGuard;
pub(crate) type LibraryState =
    retune_app::persistence::LibraryState<FsOverlayStore, RestoreMutationState>;
pub(crate) type LibraryOwner =
    retune_app::persistence::LibraryOwner<FsOverlayStore, RestoreMutationState>;

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    use crate::store::OverlayStore;
    use retune_core::model::{Library, NewTrack, Rating, TrackId};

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
        let store = FsOverlayStore::new(directory.path());
        let state = LibraryState::new(Library::new(), store.clone());
        let hook = crate::store::SaveHook::new(true);
        store.arm_save(Arc::clone(&hook));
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
}
