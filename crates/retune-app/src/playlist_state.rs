use crate::message::{MessageCode, UserMessage};
use crate::playlists::{PlaylistSession, PlaylistSnapshot};
use std::sync::{Arc, Mutex};

use tokio::sync::{Mutex as AsyncMutex, MutexGuard as AsyncMutexGuard, OwnedMutexGuard};

use crate::{persistence::WritePolicy, playlists::PlaylistCache};

pub trait PlaylistStore: Clone + Send + Sync + 'static {
    fn exists(&self) -> Result<bool, String>;
    fn load(&self) -> Result<PlaylistCache, String>;
    fn save(&self, cache: &PlaylistCache) -> Result<(), String>;
}

fn save_playlist_candidate(
    store: &impl PlaylistStore,
    current: &Mutex<PlaylistSession>,
    next: PlaylistCache,
    restore_mutations: &impl WritePolicy,
) -> Result<(), UserMessage> {
    let existed_before = match store.exists() {
        Ok(existed) => existed,
        Err(error) => {
            restore_mutations.mark_recovery_required();
            return Err(MessageCode::ChangeNotSaved.saying(error));
        }
    };
    match store.save(&next) {
        Ok(()) => {
            current
                .lock()
                .expect("playlist mutex poisoned")
                .publish(next);
            Ok(())
        }
        Err(error) => {
            let message = error;
            let disk = match store.exists() {
                Ok(false) if !existed_before => Ok(None),
                Ok(true) => store.load().map(Some),
                Ok(false) => Err("playlist file disappeared after save".to_string()),
                Err(error) => Err(error),
            };
            let mut state = current.lock().expect("playlist mutex poisoned");
            let before = state.recovery_cache();
            state.invalidate();
            match disk {
                Ok(None) => {}
                Ok(Some(actual)) if actual == next => state.install_unconfirmed(next),
                Ok(Some(actual)) if actual == *before => {}
                _ => restore_mutations.mark_recovery_required(),
            }
            Err(MessageCode::ChangeNotSaved.saying(message))
        }
    }
}

pub struct PlaylistState<S, P> {
    current: Arc<Mutex<PlaylistSession>>,
    mutation_gate: Arc<AsyncMutex<()>>,
    // Serializes shadow fetches. Always taken before `mutation_gate`.
    pub(crate) shadow_gate: AsyncMutex<()>,
    pub(crate) reauth_notified: std::sync::atomic::AtomicBool,
    store: S,
    restore_mutations: Arc<P>,
}

pub struct PlaylistOperation {
    _guard: OwnedMutexGuard<()>,
    current: Arc<Mutex<PlaylistSession>>,
    remote_outcome_uncertain: bool,
}

impl PlaylistOperation {
    pub fn remote_started(&mut self) {
        self.remote_outcome_uncertain = true;
    }

    pub fn remote_resolved(&mut self) {
        self.remote_outcome_uncertain = false;
    }
}

impl Drop for PlaylistOperation {
    fn drop(&mut self) {
        if self.remote_outcome_uncertain {
            self.current
                .lock()
                .expect("playlist mutex poisoned")
                .invalidate();
        }
    }
}

pub struct PlaylistRestore<'a, S, P> {
    state: &'a PlaylistState<S, P>,
    _mutation_guard: AsyncMutexGuard<'a, ()>,
}

impl<S: PlaylistStore, P: WritePolicy> PlaylistState<S, P> {
    #[cfg(test)]
    pub fn new(current: PlaylistCache, store: S) -> Self
    where
        P: Default,
    {
        Self::new_with_restore_state(current, store, Arc::new(P::default()))
    }

    pub fn new_with_restore_state(
        current: PlaylistCache,
        store: S,
        restore_mutations: Arc<P>,
    ) -> Self {
        Self {
            current: Arc::new(Mutex::new(PlaylistSession::new(current))),
            mutation_gate: Arc::new(AsyncMutex::new(())),
            shadow_gate: AsyncMutex::new(()),
            reauth_notified: Default::default(),
            store,
            restore_mutations,
        }
    }

    pub fn snapshot(&self) -> Result<PlaylistCache, UserMessage> {
        self.read_snapshot().map(|cache| cache.as_ref().clone())
    }

    pub fn read_snapshot(&self) -> Result<Arc<PlaylistCache>, UserMessage> {
        self.versioned_snapshot().map(PlaylistSnapshot::into_cache)
    }
    pub fn versioned_snapshot(&self) -> Result<PlaylistSnapshot, UserMessage> {
        self.current
            .lock()
            .expect("playlist mutex poisoned")
            .snapshot()
            .ok_or_else(|| {
                MessageCode::PlaylistsOutdated.saying(
                    "Playlist data must be refreshed from Spotify before it can be used again.",
                )
            })
    }
    pub fn cached_library_tracks(&self, uris: &[String]) -> Vec<retune_core::model::NewTrack> {
        let Ok(cache) = self.read_snapshot() else {
            return Vec::new();
        };
        crate::playlists::cached_library_tracks(&cache, uris)
    }
    pub async fn begin_mutation(&self) -> Result<(PlaylistOperation, PlaylistCache), UserMessage> {
        let (operation, cache) = self.begin_read().await?;
        Ok((operation, cache.as_ref().clone()))
    }

    /// Observe a settled playlist revision without copying its records.
    /// The caller drops the operation before starting any provider work.
    pub(crate) async fn begin_read(
        &self,
    ) -> Result<(PlaylistOperation, Arc<PlaylistCache>), UserMessage> {
        let guard = Arc::clone(&self.mutation_gate).lock_owned().await;
        self.restore_mutations.ensure_allowed()?;
        let cache = self
            .read_snapshot()
            .map_err(|_| MessageCode::PlaylistsOutdated)?;
        Ok((
            PlaylistOperation {
                _guard: guard,
                current: Arc::clone(&self.current),
                remote_outcome_uncertain: false,
            },
            cache,
        ))
    }

    pub async fn begin_sync(&self) -> Result<(PlaylistOperation, Arc<PlaylistCache>), UserMessage> {
        let guard = Arc::clone(&self.mutation_gate).lock_owned().await;
        self.restore_mutations.ensure_allowed()?;
        Ok((
            PlaylistOperation {
                _guard: guard,
                current: Arc::clone(&self.current),
                remote_outcome_uncertain: false,
            },
            self.read_snapshot().unwrap_or_else(|_| {
                // Spotify cannot restore local shadows. Sync filters them by account.
                let prior = self
                    .current
                    .lock()
                    .expect("playlist mutex poisoned")
                    .recovery_cache();
                Arc::new(PlaylistCache {
                    playlists: prior
                        .playlists
                        .iter()
                        .filter(|p| p.shadow.is_some())
                        .cloned()
                        .collect(),
                })
            }),
        ))
    }

    #[cfg(test)]
    pub async fn commit(
        &self,
        operation: PlaylistOperation,
        next: PlaylistCache,
    ) -> Result<PlaylistOperation, UserMessage> {
        self.commit_guarded(operation, next, None, || Ok(())).await
    }
    pub(crate) async fn commit_guarded(
        &self,
        mut operation: PlaylistOperation,
        next: PlaylistCache,
        session: Option<tokio::sync::OwnedRwLockReadGuard<()>>,
        changed: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) -> Result<PlaylistOperation, UserMessage> {
        self.restore_mutations.ensure_allowed()?;
        let store = self.store.clone();
        let current = Arc::clone(&self.current);
        if !Arc::ptr_eq(&current, &operation.current) {
            return Err("Playlist operation belongs to another session.".into());
        }
        let restore_mutations = Arc::clone(&self.restore_mutations);
        // The blocking job owns the gate even if the initiating task is cancelled.
        tokio::task::spawn_blocking(move || {
            let _session = session;
            let result =
                save_playlist_candidate(&store, &current, next, restore_mutations.as_ref());
            if result.is_err() {
                current
                    .lock()
                    .expect("playlist mutex poisoned")
                    .invalidate();
            }
            operation.remote_resolved();
            result?;
            changed()?;
            Ok(operation)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    pub async fn begin_restore(&self) -> Result<PlaylistRestore<'_, S, P>, UserMessage> {
        let mutation_guard = self.mutation_gate.lock().await;
        self.restore_mutations.ensure_allowed()?;
        Ok(PlaylistRestore {
            state: self,
            _mutation_guard: mutation_guard,
        })
    }
}

impl<S, P> PlaylistRestore<'_, S, P> {
    pub fn snapshot(&self) -> PlaylistCache {
        self.state
            .current
            .lock()
            .expect("playlist mutex poisoned")
            .recovery_cache()
            .as_ref()
            .clone()
    }

    pub fn install_recovered(&self, next: PlaylistCache) {
        self.state
            .current
            .lock()
            .expect("playlist mutex poisoned")
            .publish(next);
    }
}
