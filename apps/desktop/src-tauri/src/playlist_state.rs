use crate::{
    playlists::PlaylistCache, restore_latch::RestoreMutationState, store::FsPlaylistStore,
};
pub(crate) type PlaylistState =
    retune_app::playlist_state::PlaylistState<FsPlaylistStore, RestoreMutationState>;
impl retune_app::playlist_state::PlaylistStore for FsPlaylistStore {
    fn exists(&self) -> Result<bool, String> {
        self.exists().map_err(|e| e.to_string())
    }
    fn load(&self) -> Result<PlaylistCache, String> {
        self.load().map_err(|e| e.to_string())
    }
    fn save(&self, cache: &PlaylistCache) -> Result<(), String> {
        self.save(cache).map_err(|e| e.to_string())
    }
}
#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use std::sync::atomic::{AtomicBool, Ordering};

    use retune_spotify::client::{fake_client, Response};

    use super::*;

    fn playlist(id: &str) -> crate::playlists::CachedPlaylist {
        crate::playlists::CachedPlaylist {
            id: id.into(),
            name: id.into(),
            snapshot_id: "snapshot".into(),
            owned: true,
            owner: None,
            track_count: 0,
            tracks: Default::default(),
            shadow: None,
            track_metadata_version: crate::playlists::TRACK_METADATA_VERSION,
            spotify_tracks: Default::default(),
        }
    }

    #[tokio::test]
    async fn readers_share_a_generation_and_respect_cache_authority() {
        let directory = tempfile::tempdir().unwrap();
        let state = PlaylistState::new(
            PlaylistCache::default(),
            FsPlaylistStore::new(directory.path()),
        );
        let snapshot = state.versioned_snapshot().unwrap();
        let revision = snapshot.generation();
        let old = snapshot.into_cache();
        assert!(Arc::ptr_eq(&old, &state.read_snapshot().unwrap()));
        state
            .begin_restore()
            .await
            .unwrap()
            .install_recovered(PlaylistCache {
                playlists: vec![playlist("new")],
            });
        assert!(old.playlists.is_empty());
        assert_ne!(revision, state.versioned_snapshot().unwrap().generation());
        assert_eq!(state.read_snapshot().unwrap().playlists[0].id, "new");

        let (mut operation, _) = state.begin_mutation().await.unwrap();
        operation.remote_started();
        drop(operation);
        assert!(state.read_snapshot().is_err());
        assert!(state.snapshot().is_err());
    }

    #[test]
    fn queued_mutation_checks_restore_latch_after_async_gate_wait() {
        let directory = tempfile::tempdir().unwrap();
        let restore_mutations = Arc::new(RestoreMutationState::default());
        let state = Arc::new(PlaylistState::new_with_restore_state(
            PlaylistCache::default(),
            FsPlaylistStore::new(directory.path()),
            Arc::clone(&restore_mutations),
        ));
        let restore = tauri::async_runtime::block_on(state.begin_restore()).unwrap();
        let hook = restore_mutations.arm_after_wait();
        let worker = {
            let state = Arc::clone(&state);
            std::thread::spawn(move || {
                tauri::async_runtime::block_on(state.begin_mutation()).map(|_| ())
            })
        };

        drop(restore);
        hook.wait_until_reached();
        restore_mutations.mark_recovery_required();
        hook.release();

        assert!(worker.join().unwrap().is_err());
        assert_eq!(
            FsPlaylistStore::new(directory.path()).load().unwrap(),
            PlaylistCache::default()
        );
    }

    #[tokio::test]
    async fn concurrent_remote_mutations_both_survive_in_memory_and_on_disk() {
        let directory = tempfile::tempdir().unwrap();
        let store = FsPlaylistStore::new(directory.path());
        let state = Arc::new(PlaylistState::new(
            PlaylistCache {
                playlists: vec![playlist("first"), playlist("second")],
            },
            store.clone(),
        ));
        let client = Arc::new(fake_client(
            [
                Response::json(200, serde_json::Value::Null),
                Response::json(200, serde_json::Value::Null),
            ],
            &retune_spotify::auth::SCOPES,
        ));
        let barrier = Arc::new(tokio::sync::Barrier::new(3));
        let mut workers = Vec::new();
        for id in ["first", "second"] {
            let state = Arc::clone(&state);
            let client = Arc::clone(&client);
            let barrier = Arc::clone(&barrier);
            workers.push(tokio::spawn(async move {
                barrier.wait().await;
                let (mut operation, mut cache) = state.begin_mutation().await.unwrap();
                operation.remote_started();
                crate::playlists::unfollow(client.as_ref(), &mut cache, id)
                    .await
                    .unwrap();
                operation.remote_resolved();
                state.commit(operation, cache).await.unwrap();
            }));
        }
        barrier.wait().await;
        for worker in workers {
            worker.await.unwrap();
        }

        let current = state.snapshot().unwrap();
        assert!(current.playlists.is_empty());
        assert_eq!(store.load().unwrap(), current);
        let requests = client.transport().requests();
        assert_eq!(requests.len(), 2);
        let playlist_uris = requests
            .iter()
            .filter_map(|request| url::Url::parse(&request.url).ok())
            .filter(|url| url.path() == "/v1/me/library")
            .flat_map(|url| {
                url.query_pairs()
                    .filter(|(key, _)| key == "uris")
                    .map(|(_, uri)| uri.into_owned())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        assert!(playlist_uris.contains(&"spotify:playlist:first".into()));
        assert!(playlist_uris.contains(&"spotify:playlist:second".into()));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn aborted_playlist_save_finishes_disk_and_memory_commit() {
        let directory = tempfile::tempdir().unwrap();
        let store = FsPlaylistStore::new(directory.path());
        let control = store.clone();
        let state = Arc::new(PlaylistState::new(
            PlaylistCache {
                playlists: vec![playlist("before"), playlist("after")],
            },
            store,
        ));
        let hook = crate::store::SaveHook::new(false);
        control.arm_save(Arc::clone(&hook));

        let notified = Arc::new(AtomicBool::new(false));
        let commit = {
            let notified = notified.clone();
            let state = Arc::clone(&state);
            tokio::spawn(async move {
                let session = retune_app::spotify_session::SpotifySession::default();
                retune_app::playlist_lifecycle::PlaylistLifecycle {
                    state: &state,
                    session: &session,
                    changed: move || {
                        notified.store(true, Ordering::Release);
                        Ok(())
                    },
                }
                .reorder_sidebar(&["after".into(), "before".into()])
                .await
            })
        };
        hook.wait_until_reached();
        commit.abort();
        hook.release();
        assert!(matches!(commit.await, Err(error) if error.is_cancelled()));

        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            loop {
                if notified.load(Ordering::Acquire) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(state.snapshot().unwrap().playlists[0].id, "after");
        assert_eq!(control.load().unwrap(), state.snapshot().unwrap());
    }

    #[tokio::test]
    async fn cancellation_after_fake_remote_success_invalidates_the_cache() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(PlaylistState::new(
            PlaylistCache {
                playlists: vec![playlist("before")],
            },
            FsPlaylistStore::new(directory.path()),
        ));
        let remote_committed = Arc::new(AtomicBool::new(false));
        let reached = Arc::new(tokio::sync::Notify::new());
        let mutation = {
            let state = Arc::clone(&state);
            let remote_committed = Arc::clone(&remote_committed);
            let reached = Arc::clone(&reached);
            tokio::spawn(async move {
                let (mut operation, _cache) = state.begin_mutation().await.unwrap();
                operation.remote_started();
                remote_committed.store(true, Ordering::SeqCst);
                reached.notify_one();
                std::future::pending::<()>().await;
                operation.remote_resolved();
            })
        };
        reached.notified().await;
        assert!(remote_committed.load(Ordering::SeqCst));

        mutation.abort();
        assert!(mutation.await.unwrap_err().is_cancelled());
        assert!(state.snapshot().is_err());
        assert!(state.begin_mutation().await.is_err());
    }
}
