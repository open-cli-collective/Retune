use std::sync::{Arc, Mutex};

#[cfg(test)]
use retune_spotify::client::{SpotifyClient, Transport};

use crate::store::{self, FsCooldownStore, FsSpotifyLibraryStore, SpotifyLibraryState};

fn save_membership_candidate(
    store: &FsSpotifyLibraryStore,
    current: &Mutex<Arc<PublishedMembership>>,
    next: SpotifyLibraryState,
    restore_mutations: &crate::restore_latch::RestoreMutationState,
) -> store::StoreResult<()> {
    let existed_before = match store.exists() {
        Ok(existed) => existed,
        Err(error) => {
            restore_mutations.mark_recovery_required();
            return Err(error.into());
        }
    };
    match store.save(&next) {
        Ok(()) => {
            *current.lock().expect("Spotify library mutex poisoned") =
                PublishedMembership::new(next);
            Ok(())
        }
        Err(error) => {
            let disk = match store.exists() {
                Ok(false) if !existed_before => Ok(None),
                Ok(true) => store.load().map(Some),
                Ok(false) => {
                    Err(std::io::Error::other("Spotify library file disappeared after save").into())
                }
                Err(error) => Err(error.into()),
            };
            let before = current
                .lock()
                .expect("Spotify library mutex poisoned")
                .clone();
            match disk {
                Ok(Some(actual)) if actual == next => {
                    *current.lock().expect("Spotify library mutex poisoned") =
                        PublishedMembership::new(actual);
                }
                Ok(Some(actual)) if &actual == before.state() => {}
                Ok(None) if !existed_before => {}
                _ => restore_mutations.mark_recovery_required(),
            }
            Err(error)
        }
    }
}

#[cfg(test)]
pub(crate) use retune_app::spotify_actions::{
    apply_track_removal, preserve_track_before_removal, remove_from_library,
};
pub(crate) use retune_app::spotify_actions::{save_album_locked, save_tracks_locked};
pub(crate) use retune_app::spotify_sync::PublishedMembership;
#[derive(Clone)]
pub(crate) struct SpotifyMembership {
    gate: Arc<tokio::sync::Mutex<()>>,
    current: Arc<Mutex<Arc<PublishedMembership>>>,
    store: FsSpotifyLibraryStore,
    restore_mutations: Arc<crate::restore_latch::RestoreMutationState>,
}

pub(crate) struct SpotifyMembershipGuard {
    gate: Option<tokio::sync::OwnedMutexGuard<()>>,
    current: Arc<Mutex<Arc<PublishedMembership>>>,
    store: FsSpotifyLibraryStore,
    restore_mutations: Arc<crate::restore_latch::RestoreMutationState>,
}

impl retune_app::spotify_sync::Membership for SpotifyMembership {
    type Guard = SpotifyMembershipGuard;
    fn published(&self) -> Arc<PublishedMembership> {
        self.published()
    }
    async fn lock(&self) -> Self::Guard {
        self.lock().await
    }
}
impl SpotifyMembership {
    #[cfg(test)]
    pub(crate) fn new(current: SpotifyLibraryState, store: FsSpotifyLibraryStore) -> Self {
        Self::new_with_restore_state(
            current,
            store,
            Arc::new(crate::restore_latch::RestoreMutationState::default()),
        )
    }

    pub(crate) fn new_with_restore_state(
        current: SpotifyLibraryState,
        store: FsSpotifyLibraryStore,
        restore_mutations: Arc<crate::restore_latch::RestoreMutationState>,
    ) -> Self {
        Self {
            gate: Arc::new(tokio::sync::Mutex::new(())),
            current: Arc::new(Mutex::new(PublishedMembership::new(current))),
            store,
            restore_mutations,
        }
    }

    pub(crate) fn inspect<R>(&self, read: impl FnOnce(&SpotifyLibraryState) -> R) -> R {
        let state = self.current.lock().expect("Spotify library mutex poisoned");
        read(state.state())
    }

    #[cfg(test)]
    pub(crate) fn snapshot(&self) -> SpotifyLibraryState {
        self.inspect(Clone::clone)
    }

    pub(crate) fn published(&self) -> Arc<PublishedMembership> {
        self.current
            .lock()
            .expect("Spotify library mutex poisoned")
            .clone()
    }

    pub(crate) async fn lock(&self) -> SpotifyMembershipGuard {
        SpotifyMembershipGuard {
            gate: Some(Arc::clone(&self.gate).lock_owned().await),
            current: Arc::clone(&self.current),
            store: self.store.clone(),
            restore_mutations: Arc::clone(&self.restore_mutations),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_for_test(&self, current: SpotifyLibraryState) {
        *self.current.lock().expect("Spotify library mutex poisoned") =
            PublishedMembership::new(current);
    }
}

impl retune_app::spotify_sync::MembershipGuard for SpotifyMembershipGuard {
    fn published(&self) -> Arc<PublishedMembership> {
        self.current
            .lock()
            .expect("Spotify library mutex poisoned")
            .clone()
    }
    fn install(&self, state: SpotifyLibraryState) {
        self.install(state)
    }
}
impl SpotifyMembershipGuard {
    pub(crate) fn inspect<R>(&self, read: impl FnOnce(&SpotifyLibraryState) -> R) -> R {
        let state = self.current.lock().expect("Spotify library mutex poisoned");
        read(state.state())
    }

    pub(crate) fn snapshot(&self) -> SpotifyLibraryState {
        self.inspect(Clone::clone)
    }

    pub(crate) async fn replace(&mut self, next: SpotifyLibraryState) -> store::StoreResult<()> {
        self.replace_owned(next, ()).await
    }

    pub(crate) async fn replace_owned<T: Send + 'static>(
        &mut self,
        next: SpotifyLibraryState,
        owner: T,
    ) -> store::StoreResult<T> {
        self.restore_mutations
            .ensure_allowed()
            .map_err(std::io::Error::other)?;
        let gate = self.gate.take().expect("membership guard is active");
        let store = self.store.clone();
        let current_for_save = Arc::clone(&self.current);
        let restore_mutations = Arc::clone(&self.restore_mutations);
        let completion = tauri::async_runtime::spawn(async move {
            tauri::async_runtime::spawn_blocking(move || {
                save_membership_candidate(&store, &current_for_save, next, &restore_mutations)
            })
            .await
            .map_err(|error| std::io::Error::other(error.to_string()))??;
            Ok::<_, store::StoreError>((gate, owner))
        });
        let (gate, owner) = completion
            .await
            .map_err(|error| std::io::Error::other(error.to_string()))??;
        self.gate = Some(gate);
        Ok(owner)
    }

    pub(crate) fn install(&self, next: SpotifyLibraryState) {
        *self.current.lock().expect("Spotify library mutex poisoned") =
            PublishedMembership::new(next);
    }

    pub(crate) fn take_gate(&mut self) -> tokio::sync::OwnedMutexGuard<()> {
        self.gate.take().expect("membership guard is active")
    }

    pub(crate) fn restore_gate(&mut self, gate: tokio::sync::OwnedMutexGuard<()>) {
        debug_assert!(self.gate.is_none());
        self.gate = Some(gate);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SpotifyActionFailureKind {
    RateLimited,
    QuotaExhausted,
    Other,
}

#[derive(Debug)]
pub(crate) struct SpotifyActionFailure {
    pub(crate) kind: SpotifyActionFailureKind,
    pub(crate) message: String,
    pub(crate) endpoint_family: Option<String>,
    pub(crate) retry_at: Option<u64>,
    pub(crate) ambiguous_outcome: bool,
    pub(crate) source: Option<Box<dyn std::error::Error + Send + Sync>>,
}

pub(crate) fn record_cooldown(
    cooldown_store: &FsCooldownStore,
    endpoint: &str,
    kind: store::CooldownKind,
    deadline: u64,
    now: u64,
) -> Result<(), String> {
    cooldown_store
        .record_cooldown(endpoint, kind, deadline, now)
        .map_err(|error| error.to_string())
}

impl SpotifyActionFailure {
    pub(crate) fn other(message: impl Into<String>) -> Self {
        Self {
            kind: SpotifyActionFailureKind::Other,
            message: message.into(),
            endpoint_family: None,
            retry_at: None,
            ambiguous_outcome: false,
            source: None,
        }
    }

    pub(crate) fn into_message(self) -> String {
        self.message
    }
}

impl std::fmt::Display for SpotifyActionFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for SpotifyActionFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_ref()
            .map(|source| source.as_ref() as &(dyn std::error::Error + 'static))
    }
}

impl From<String> for SpotifyActionFailure {
    fn from(message: String) -> Self {
        Self::other(message)
    }
}

impl From<store::StoreError> for SpotifyActionFailure {
    fn from(error: store::StoreError) -> Self {
        Self {
            kind: SpotifyActionFailureKind::Other,
            message: error.to_string(),
            endpoint_family: None,
            retry_at: None,
            ambiguous_outcome: false,
            source: Some(Box::new(error)),
        }
    }
}

struct SpotifyActionCooldown {
    endpoint: String,
    kind: store::CooldownKind,
    deadline: u64,
}

fn classify_spotify_action_error(
    error: &retune_spotify::Error,
    now: u64,
) -> (
    SpotifyActionFailureKind,
    Option<u64>,
    Option<SpotifyActionCooldown>,
) {
    match error {
        retune_spotify::Error::RateLimited {
            endpoint,
            retry_after_secs,
        } => {
            let deadline = now.saturating_add(*retry_after_secs);
            (
                SpotifyActionFailureKind::RateLimited,
                Some(deadline),
                Some(SpotifyActionCooldown {
                    endpoint: endpoint.clone(),
                    kind: store::CooldownKind::Transient,
                    deadline,
                }),
            )
        }
        retune_spotify::Error::QuotaExceeded {
            endpoint,
            retry_after_secs,
        } => {
            let deadline = retry_after_secs.map(|seconds| now.saturating_add(seconds));
            (
                SpotifyActionFailureKind::QuotaExhausted,
                deadline,
                deadline.map(|deadline| SpotifyActionCooldown {
                    endpoint: endpoint.clone(),
                    kind: store::CooldownKind::Quota,
                    deadline,
                }),
            )
        }
        _ => (SpotifyActionFailureKind::Other, None, None),
    }
}

fn spotify_action_failure(
    cooldown_store: &FsCooldownStore,
    error: retune_spotify::Error,
    now: u64,
) -> SpotifyActionFailure {
    let (kind, retry_at, cooldown) = classify_spotify_action_error(&error, now);
    let endpoint_family = error
        .endpoint()
        .map(retune_spotify::client::endpoint_family);
    let ambiguous_outcome = error.ambiguous_outcome();
    if let Some(cooldown) = cooldown {
        if let Err(persist_error) = record_cooldown(
            cooldown_store,
            &cooldown.endpoint,
            cooldown.kind,
            cooldown.deadline,
            now,
        ) {
            log::warn!("Could not persist Spotify action cooldown: {persist_error}");
        }
    }
    SpotifyActionFailure {
        kind,
        message: error.to_string(),
        endpoint_family,
        retry_at,
        ambiguous_outcome,
        source: Some(Box::new(error)),
    }
}

impl retune_app::spotify_actions::ActionGuard for SpotifyMembershipGuard {
    type Error = SpotifyActionFailure;
    type Gate = tokio::sync::OwnedMutexGuard<()>;
    async fn replace(&mut self, next: SpotifyLibraryState) -> Result<(), Self::Error> {
        self.replace(next).await.map_err(Into::into)
    }
    fn take_gate(&mut self) -> Self::Gate {
        self.take_gate()
    }
    fn restore_gate(&mut self, gate: Self::Gate) {
        self.restore_gate(gate)
    }
}
impl retune_app::spotify_actions::ActionErrors<SpotifyActionFailure> for FsCooldownStore {
    async fn failure(
        &self,
        error: retune_spotify::Error,
        now: Option<u64>,
    ) -> SpotifyActionFailure {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            spotify_action_failure(&store, error, now.unwrap_or_else(crate::unix_now))
        })
        .await
        .unwrap_or_else(|e| SpotifyActionFailure::other(e.to_string()))
    }
}

#[cfg(test)]
pub(crate) async fn save_tracks<T: Transport>(
    provider: &SpotifyClient<T>,
    membership: &SpotifyMembership,
    library_owner: &crate::library_state::LibraryOwner,
    cooldown_store: &FsCooldownStore,
    uris: Vec<String>,
    cached_tracks: Vec<retune_core::model::NewTrack>,
    added_at: u64,
) -> Result<Vec<u64>, SpotifyActionFailure> {
    let mut membership = membership.lock().await;
    save_tracks_locked(
        provider,
        &mut membership,
        library_owner,
        cooldown_store,
        uris,
        cached_tracks,
        added_at,
    )
    .await
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{mpsc, Arc, Mutex},
        time::{Duration, Instant},
    };

    use retune_core::model::{Library, NewTrack, SourceId};
    use retune_spotify::{
        client::{fake_client, Request, Response, SendFuture, SpotifyClient, Transport},
        tokens::{InMemoryTokenStore, Tokens},
    };

    use super::{
        classify_spotify_action_error, remove_from_library, save_tracks, spotify_action_failure,
        SpotifyActionFailureKind, SpotifyMembership,
    };
    use crate::store::{FsCooldownStore, FsOverlayStore, OverlayStore, SpotifyLibraryState};

    fn album(i: usize) -> crate::store::SavedAlbumRecord {
        crate::store::SavedAlbumRecord {
            uri: format!("spotify:album:{i:022}"),
            name: format!("Album {i}"),
            artists: vec!["Artist".into()],
            release_date: None,
            album_type: Some("album".into()),
            added_at: Some(1),
            track_uris: (i * 10..i * 10 + 10)
                .map(|j| format!("spotify:track:{j:022}"))
                .collect(),
        }
    }

    #[tokio::test]
    #[ignore = "temporary exact membership, release storage audit"]
    async fn audit_membership_commits() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::store::FsSpotifyLibraryStore::new(dir.path());
        let mut state = SpotifyLibraryState {
            complete: true,
            account_id: "test".into(),
            ..Default::default()
        };
        for i in 0..50_000 {
            state.add_saved_track(format!("spotify:track:{i:022}"), Some(1));
        }
        for i in 0..5000 {
            state.add_saved_album(album(i));
        }
        store.save(&state).unwrap();
        let owner = SpotifyMembership::new(state, store.clone());
        let mut guard = owner.lock().await;
        let mut times: [Vec<_>; 6] = Default::default();
        let uri = format!("spotify:track:{:022}", 60000);
        let probe = format!("spotify:track:{:022}", 1);
        let extra = album(6000);
        assert!(owner.published().album_contains(&probe));
        for _ in 0..7 {
            for op in 0..5 {
                let held = (op == 4).then(|| owner.published());
                let start = Instant::now();
                let mut next = guard.snapshot();
                match op {
                    0 | 4 => next.add_saved_track(uri.clone(), Some(5)),
                    1 => {
                        next.saved_tracks.remove(&uri);
                    }
                    2 => next.add_saved_album(extra.clone()),
                    _ => {
                        next.saved_albums.remove(&extra.uri);
                    }
                }
                guard.replace(next).await.unwrap();
                times[op].push(start.elapsed().as_nanos());
                drop(held);
                let start = Instant::now();
                assert!(owner.published().album_contains(&probe));
                if op == 0 {
                    times[5].push(start.elapsed().as_nanos());
                }
                if op == 4 {
                    let mut next = guard.snapshot();
                    next.saved_tracks.remove(&uri);
                    guard.replace(next).await.unwrap();
                    assert!(owner.published().album_contains(&probe));
                }
            }
        }
        for (name, mut samples) in ["save", "remove", "album", "unAlbum", "pinned", "index"]
            .into_iter()
            .zip(times)
        {
            samples.sort();
            eprintln!("MEMBER {name} {}", samples[3]);
        }
        let start = Instant::now();
        let loaded = store.load().unwrap();
        eprintln!("MEMBER reload {}", start.elapsed().as_nanos());
        assert_eq!(loaded, owner.snapshot());
    }

    #[tokio::test]
    async fn album_index_is_lazy_and_shared_only_until_replacement() {
        let directory = tempfile::tempdir().unwrap();
        let state = SpotifyLibraryState {
            account_id: "before".into(),
            complete: true,
            ..Default::default()
        };
        let membership = SpotifyMembership::new(
            state.clone(),
            crate::store::FsSpotifyLibraryStore::new(directory.path()),
        );
        let first = membership.published();
        assert!(!first.album_index_ready());
        assert!(!first.album_contains("missing"));
        let second = membership.published();
        assert!(Arc::ptr_eq(&first, &second));
        assert!(second.album_index_ready());
        membership
            .lock()
            .await
            .replace(SpotifyLibraryState {
                account_id: "after".into(),
                ..state
            })
            .await
            .unwrap();
        assert!(!membership.published().album_index_ready());
        assert!(first.album_index_ready());
    }

    struct BlockingTransport {
        started: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl Transport for BlockingTransport {
        fn send(&self, _request: Request) -> SendFuture<'_> {
            Box::pin(async move {
                self.started.send(()).unwrap();
                self.release.lock().unwrap().recv().unwrap();
                Ok(Response::json(204, serde_json::Value::Null))
            })
        }
    }

    #[test]
    fn spotify_action_classification_preserves_typed_kind_and_supplied_deadline() {
        let quota = retune_spotify::Error::QuotaExceeded {
            endpoint: "/me/library".into(),
            retry_after_secs: Some(120),
        };
        let (kind, retry_at, cooldown) = classify_spotify_action_error(&quota, 1_000);
        assert_eq!(kind, SpotifyActionFailureKind::QuotaExhausted);
        assert_eq!(retry_at, Some(1_120));
        let cooldown = cooldown.unwrap();
        assert_eq!(cooldown.endpoint, "/me/library");
        assert_eq!(cooldown.kind, crate::store::CooldownKind::Quota);
        assert_eq!(cooldown.deadline, 1_120);
        let unknown = retune_spotify::Error::QuotaExceeded {
            endpoint: "/me/library".into(),
            retry_after_secs: None,
        };
        let (kind, retry_at, cooldown) = classify_spotify_action_error(&unknown, 1_000);
        assert_eq!(kind, SpotifyActionFailureKind::QuotaExhausted);
        assert_eq!(retry_at, None);
        assert!(cooldown.is_none());
    }

    #[test]
    fn cooldown_persistence_failure_does_not_erase_retry_deadline() {
        let directory = tempfile::tempdir().unwrap();
        let blocked = directory.path().join("not-a-directory");
        std::fs::write(&blocked, b"blocked").unwrap();
        let store = FsCooldownStore::new(&blocked);

        let failure = spotify_action_failure(
            &store,
            retune_spotify::Error::RateLimited {
                endpoint: "/me/library".into(),
                retry_after_secs: 17,
            },
            1_000,
        );

        assert_eq!(failure.kind, SpotifyActionFailureKind::RateLimited);
        assert_eq!(failure.retry_at, Some(1_017));
    }

    #[tokio::test]
    async fn rate_limited_removal_persists_typed_deadline_and_source() {
        let directory = tempfile::tempdir().unwrap();
        let store = FsCooldownStore::new(directory.path());
        let client = fake_client([Response::rate_limited("301")], "user-library-modify");

        let failure = remove_from_library(&client, &store, &["spotify:track:one".into()], 1_000)
            .await
            .unwrap_err();

        assert_eq!(failure.kind, SpotifyActionFailureKind::RateLimited);
        assert_eq!(failure.endpoint_family.as_deref(), Some("/me/library"));
        assert_eq!(failure.retry_at, Some(1_301));
        assert!(!failure.ambiguous_outcome);
        assert!(std::error::Error::source(&failure).is_some());
        assert_eq!(
            store.cooldowns(1_000).unwrap()["/me/library"].deadline,
            1_301
        );
    }

    #[test]
    fn ambiguous_mutation_metadata_does_not_depend_on_display_text() {
        let directory = tempfile::tempdir().unwrap();
        let store = FsCooldownStore::new(directory.path());
        let failure = spotify_action_failure(
            &store,
            retune_spotify::Error::AmbiguousMutation {
                endpoint: "/me/tracks".into(),
                status: None,
                detail: "translated transport detail".into(),
                source: None,
            },
            1_000,
        );

        assert_eq!(failure.endpoint_family.as_deref(), Some("/me/tracks"));
        assert!(failure.ambiguous_outcome);
        assert!(std::error::Error::source(&failure).is_some());
    }

    #[test]
    fn store_io_source_remains_discoverable_through_action_failure() {
        let failure = super::SpotifyActionFailure::from(crate::store::StoreError::Io(
            std::io::Error::other("disk unavailable"),
        ));
        let store_error = std::error::Error::source(&failure).unwrap();

        assert!(store_error.source().is_some());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn membership_save_does_not_block_tokio_and_publishes_atomically() {
        let directory = tempfile::tempdir().unwrap();
        let store = crate::store::FsSpotifyLibraryStore::new(directory.path());
        let control = store.clone();
        let membership = Arc::new(SpotifyMembership::new(
            SpotifyLibraryState {
                account_id: "before".into(),
                ..SpotifyLibraryState::default()
            },
            store,
        ));
        let hook = crate::store::SaveHook::new(false);
        control.arm_save(Arc::clone(&hook));
        let save = {
            let membership = Arc::clone(&membership);
            tokio::spawn(async move {
                let mut guard = membership.lock().await;
                guard
                    .replace(SpotifyLibraryState {
                        account_id: "after".into(),
                        ..SpotifyLibraryState::default()
                    })
                    .await
            })
        };
        while !hook.is_reached() {
            tokio::task::yield_now().await;
        }
        hook.wait_until_reached();

        let unrelated = tokio::spawn(async { 7 });
        assert_eq!(
            tokio::time::timeout(Duration::from_millis(50), unrelated)
                .await
                .unwrap()
                .unwrap(),
            7
        );
        assert!(!save.is_finished());
        assert_eq!(membership.snapshot().account_id, "before");

        hook.release();
        save.await.unwrap().unwrap();
        assert_eq!(membership.snapshot().account_id, "after");
        assert_eq!(control.load().unwrap(), membership.snapshot());
    }

    fn attach_library_store(
        state: &mut crate::AppState,
        path: &std::path::Path,
    ) -> crate::store::FsOverlayStore {
        let store = crate::store::FsOverlayStore::new(path);
        state.library = crate::library_state::LibraryState::new_with_restore_state(
            state.library.snapshot(),
            store.clone(),
            Arc::clone(&state.restore_mutations),
        );
        store
    }

    #[tokio::test]
    async fn unsave_retains_album_track_and_retries_without_a_second_remote_write() {
        let directory = tempfile::tempdir().unwrap();
        let mut library = Library::new();
        let uri = "spotify:track:one".to_owned();
        let id = library.upsert(NewTrack {
            uri: uri.clone(),
            name: "One".into(),
            source: SourceId::Music,
            ..Default::default()
        });
        let mut current = SpotifyLibraryState {
            account_id: "account".into(),
            complete: true,
            ..Default::default()
        };
        current.add_saved_track(uri.clone(), Some(1));
        current.add_saved_album(crate::store::SavedAlbumRecord {
            uri: "spotify:album:one".into(),
            name: "One".into(),
            artists: vec![],
            release_date: None,
            album_type: None,
            added_at: None,
            track_uris: vec![uri.clone()],
        });
        let mut state = crate::test_app_state(
            directory.path(),
            library,
            current,
            crate::lastfm::Service::new_for_test(directory.path(), true, false),
            crate::lastfm_import::Service::new(directory.path()),
        );
        let _store = attach_library_store(&mut state, directory.path());
        let client = fake_client(
            [Response::json(204, serde_json::Value::Null)],
            "user-library-modify",
        );
        for _ in 0..2 {
            let mut guard = state.spotify_membership.lock().await;
            let excluded = retune_app::spotify_actions::remove_track(
                &client,
                &mut guard,
                &state.library.owner(),
                &state.cooldown_store,
                uri.clone(),
                || 1000,
            )
            .await
            .unwrap();
            assert_eq!(excluded, Some(id.0));
            assert!(!guard.snapshot().saved_tracks.contains_key(&uri));
            assert!(
                !state
                    .library
                    .read_snapshot()
                    .get_by_uri(&uri)
                    .unwrap()
                    .enabled
            );
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn saved_track_library_commit_is_nonblocking_and_keeps_membership_owned() {
        let directory = tempfile::tempdir().unwrap();
        let mut state = crate::test_app_state(
            directory.path(),
            Library::new(),
            SpotifyLibraryState {
                account_id: "account".into(),
                complete: true,
                ..SpotifyLibraryState::default()
            },
            crate::lastfm::Service::new_for_test(directory.path(), true, false),
            crate::lastfm_import::Service::new(directory.path()),
        );
        let store = attach_library_store(&mut state, directory.path());
        let state = Arc::new(state);
        let hook = crate::store::SaveHook::new(false);
        store.arm_save(Arc::clone(&hook));
        let client = Arc::new(fake_client(
            [Response::json(204, serde_json::Value::Null)],
            "user-library-modify",
        ));
        let track = NewTrack {
            uri: "spotify:track:one".into(),
            name: "One".into(),
            source: SourceId::Music,
            ..NewTrack::default()
        };
        let save = {
            let state = Arc::clone(&state);
            let client = Arc::clone(&client);
            tokio::spawn(async move {
                let library_owner = state.library.owner();
                save_tracks(
                    client.as_ref(),
                    &state.spotify_membership,
                    &library_owner,
                    &state.cooldown_store,
                    vec![track.uri.clone()],
                    vec![track],
                    10,
                )
                .await
            })
        };
        while !hook.is_reached() {
            tokio::task::yield_now().await;
        }
        hook.wait_until_reached();

        assert_eq!(tokio::spawn(async { 7 }).await.unwrap(), 7);
        assert!(state.library.snapshot().tracks().is_empty());
        assert!(
            tokio::time::timeout(Duration::from_millis(20), state.spotify_membership.lock())
                .await
                .is_err()
        );

        hook.release();
        assert_eq!(save.await.unwrap().unwrap().len(), 1);
        assert_eq!(state.library.snapshot().tracks().len(), 1);
    }

    #[tokio::test]
    async fn save_tracks_owns_lock_and_replays_after_overlay_persistence_failure() {
        let directory = tempfile::tempdir().unwrap();
        let lastfm = crate::lastfm::Service::new_for_test(directory.path(), true, false);
        let importer = crate::lastfm_import::Service::new(directory.path());
        let mut state = crate::test_app_state(
            directory.path(),
            Library::new(),
            SpotifyLibraryState {
                account_id: "account".into(),
                complete: true,
                ..SpotifyLibraryState::default()
            },
            lastfm,
            importer,
        );
        let store = attach_library_store(&mut state, directory.path());
        let state = Arc::new(state);
        let client = Arc::new(fake_client(
            [
                Response::json(204, serde_json::Value::Null),
                Response::json(204, serde_json::Value::Null),
            ],
            "user-library-modify",
        ));
        let track = NewTrack {
            uri: "spotify:track:one".into(),
            name: "One".into(),
            source: SourceId::Music,
            ..NewTrack::default()
        };

        let gate = state.spotify_membership.lock().await;
        let library_path = directory.path().join("library.json");
        let hook = crate::store::SaveHook::new(true);
        store.arm_save(Arc::clone(&hook));
        let blocked = tokio::spawn({
            let state = Arc::clone(&state);
            let client = Arc::clone(&client);
            let track = track.clone();
            async move {
                let library_owner = state.library.owner();
                save_tracks(
                    client.as_ref(),
                    &state.spotify_membership,
                    &library_owner,
                    &state.cooldown_store,
                    vec![track.uri.clone()],
                    vec![track],
                    10,
                )
                .await
            }
        });
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), async {
                while client.transport().requests().is_empty() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .is_err()
        );
        drop(gate);
        while !hook.is_reached() {
            tokio::task::yield_now().await;
        }
        hook.wait_until_reached();
        hook.release();

        assert!(blocked.await.unwrap().is_err());
        assert!(state
            .spotify_membership
            .snapshot()
            .saved_tracks
            .contains_key("spotify:track:one"));
        assert!(crate::store::FsSpotifyLibraryStore::new(directory.path())
            .load()
            .unwrap()
            .saved_tracks
            .contains_key("spotify:track:one"));
        assert!(state.library.lock().unwrap().tracks().is_empty());
        assert!(!library_path.exists());
        assert_eq!(client.transport().requests().len(), 1);

        let library_owner = state.library.owner();
        let ids = save_tracks(
            client.as_ref(),
            &state.spotify_membership,
            &library_owner,
            &state.cooldown_store,
            vec![track.uri.clone()],
            vec![track],
            10,
        )
        .await
        .unwrap();
        assert_eq!(ids.len(), 1);
        assert!(state
            .spotify_membership
            .snapshot()
            .saved_tracks
            .contains_key("spotify:track:one"));
        assert_eq!(state.library.lock().unwrap().tracks().len(), 1);
        assert_eq!(
            FsOverlayStore::new(directory.path())
                .load()
                .unwrap()
                .unwrap()
                .tracks()
                .len(),
            1
        );
        assert_eq!(client.transport().requests().len(), 2);
    }

    #[test]
    fn save_tracks_rechecks_ids_after_library_transaction() {
        let directory = tempfile::tempdir().unwrap();
        let mut library = Library::new();
        let track = NewTrack {
            uri: "spotify:track:one".into(),
            name: "One".into(),
            source: SourceId::Music,
            ..NewTrack::default()
        };
        let stale_id = library.add(track.clone()).0;
        let state = Arc::new(crate::test_app_state(
            directory.path(),
            library,
            SpotifyLibraryState {
                account_id: "account".into(),
                complete: true,
                ..SpotifyLibraryState::default()
            },
            crate::lastfm::Service::new_for_test(directory.path(), true, false),
            crate::lastfm_import::Service::new(directory.path()),
        ));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let client = Arc::new(SpotifyClient::new(
            "client",
            BlockingTransport {
                started: started_tx,
                release: Mutex::new(release_rx),
            },
            InMemoryTokenStore::new(Some(Tokens {
                access: "access".into(),
                refresh: "refresh".into(),
                expires_at: u64::MAX,
                scopes: "user-library-modify".into(),
                playback_credentials: None,
            })),
        ));
        let (result_tx, result_rx) = mpsc::channel();
        let worker = std::thread::spawn({
            let state = Arc::clone(&state);
            let client = Arc::clone(&client);
            move || {
                let result = tauri::async_runtime::block_on(async {
                    let library_owner = state.library.owner();
                    save_tracks(
                        client.as_ref(),
                        &state.spotify_membership,
                        &library_owner,
                        &state.cooldown_store,
                        vec![track.uri],
                        vec![],
                        10,
                    )
                    .await
                });
                result_tx.send(result).unwrap();
            }
        });

        started_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let transaction = state.library.begin_restore().unwrap();
        transaction.replace(Library::new()).unwrap();
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        while !state
            .spotify_membership
            .snapshot()
            .saved_tracks
            .contains_key("spotify:track:one")
        {
            assert!(Instant::now() < deadline, "membership save did not finish");
            std::thread::yield_now();
        }
        assert!(result_rx.recv_timeout(Duration::from_millis(20)).is_err());
        drop(transaction);

        let failure = result_rx
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
            .unwrap_err();
        worker.join().unwrap();
        assert!(failure.message.contains("retry the action"));
        assert!(state.library.lock().unwrap().tracks().is_empty());
        let durable = FsOverlayStore::new(directory.path())
            .load()
            .unwrap()
            .unwrap();
        assert!(durable.tracks().is_empty());
        assert!(durable.get(retune_core::model::TrackId(stale_id)).is_none());
    }

    #[tokio::test]
    async fn saving_85_cached_playlist_tracks_uses_only_three_batched_writes() {
        let directory = tempfile::tempdir().unwrap();
        let state = crate::test_app_state(
            directory.path(),
            Library::new(),
            SpotifyLibraryState {
                account_id: "account".into(),
                complete: true,
                ..Default::default()
            },
            crate::lastfm::Service::new_for_test(directory.path(), true, false),
            crate::lastfm_import::Service::new(directory.path()),
        );
        let client = fake_client(
            (0..3).map(|_| Response::json(204, serde_json::Value::Null)),
            "user-library-modify",
        );
        let cached_tracks = (0..85)
            .map(|index| crate::playlists::CachedTrack {
                uri: format!("spotify:track:{index}"),
                name: format!("Song {index}"),
                art: "Artist".into(),
                alb: "Album".into(),
                duration: 123000,
                disc_no: Some(1),
                track_no: Some(index + 1),
                release_date: Some("2020".into()),
            })
            .collect::<Vec<_>>();
        let mut uris = cached_tracks
            .iter()
            .map(|track| track.uri.clone())
            .collect::<Vec<_>>();
        let cache = crate::playlists::PlaylistCache {
            playlists: vec![crate::playlists::CachedPlaylist {
                id: "mine".into(),
                name: "Mine".into(),
                snapshot_id: "version".into(),
                owned: true,
                owner: None,
                track_count: uris.len(),
                tracks: uris.clone().into(),
                track_metadata_version: 1,
                shadow: None,
                spotify_tracks: cached_tracks.into(),
            }],
        };
        // Simulate loading the existing playlist cache after a restart with an empty catalog.
        let cache: crate::playlists::PlaylistCache =
            serde_json::from_slice(&serde_json::to_vec(&cache).unwrap()).unwrap();
        uris.push(uris[0].clone());
        let seeds = retune_app::playlists::cached_library_tracks(&cache, &uris);
        let ids = save_tracks(
            &client,
            &state.spotify_membership,
            &state.library.owner(),
            &state.cooldown_store,
            uris,
            seeds,
            10,
        )
        .await
        .unwrap();
        assert_eq!(ids.len(), 85);
        assert_eq!(state.spotify_membership.snapshot().saved_tracks.len(), 85);
        let library = state.library.snapshot();
        assert_eq!(library.tracks().len(), 85);
        assert_eq!(library.tracks()[0].track_no, Some(1));
        assert_eq!(library.tracks()[0].release_date.as_deref(), Some("2020"));
        let requests = client.transport().requests();
        assert_eq!(requests.len(), 3);
        for (request, expected) in requests.iter().zip([40, 40, 5]) {
            assert_eq!(request.method, retune_spotify::client::Method::Put);
            let url = url::Url::parse(&request.url).unwrap();
            assert_eq!(url.path(), "/v1/me/library");
            assert_eq!(
                url.query_pairs()
                    .find(|(key, _)| key == "uris")
                    .unwrap()
                    .1
                    .split(',')
                    .count(),
                expected
            );
        }
    }

    #[tokio::test]
    async fn uncached_track_save_fetches_track_but_not_optional_artist() {
        let directory = tempfile::tempdir().unwrap();
        let state = crate::test_app_state(
            directory.path(),
            Library::new(),
            SpotifyLibraryState {
                account_id: "account".into(),
                complete: true,
                ..Default::default()
            },
            crate::lastfm::Service::new_for_test(directory.path(), true, false),
            crate::lastfm_import::Service::new(directory.path()),
        );
        let client = fake_client(
            [
                Response::json(
                    200,
                    serde_json::json!({"uri":"spotify:track:one","name":"One","duration_ms":123000,"artists":[{"id":"artist","name":"Artist"}],"album":{"id":"album","uri":"spotify:album:album","name":"Album"}}),
                ),
                Response::json(204, serde_json::Value::Null),
            ],
            "user-library-modify",
        );
        save_tracks(
            &client,
            &state.spotify_membership,
            &state.library.owner(),
            &state.cooldown_store,
            vec!["spotify:track:one".into()],
            vec![],
            10,
        )
        .await
        .unwrap();
        let requests = client.transport().requests();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].url.ends_with("/tracks/one"));
        assert_eq!(requests[1].method, retune_spotify::client::Method::Put);
        assert_eq!(state.library.snapshot().tracks()[0].art, "Artist");
    }

    #[tokio::test]
    async fn membership_persistence_failure_does_not_advance_local_state() {
        let directory = tempfile::tempdir().unwrap();
        let lastfm = crate::lastfm::Service::new_for_test(directory.path(), true, false);
        let importer = crate::lastfm_import::Service::new(directory.path());
        let state = crate::test_app_state(
            directory.path(),
            Library::new(),
            SpotifyLibraryState {
                account_id: "account".into(),
                complete: true,
                ..SpotifyLibraryState::default()
            },
            lastfm,
            importer,
        );
        let client = fake_client(
            [Response::json(204, serde_json::Value::Null)],
            "user-library-modify",
        );
        let track = NewTrack {
            uri: "spotify:track:one".into(),
            name: "One".into(),
            source: SourceId::Music,
            ..NewTrack::default()
        };
        std::fs::create_dir(directory.path().join("spotify-library.json")).unwrap();

        let library_owner = state.library.owner();
        let result = save_tracks(
            &client,
            &state.spotify_membership,
            &library_owner,
            &state.cooldown_store,
            vec![track.uri.clone()],
            vec![track],
            10,
        )
        .await;

        assert!(result.is_err());
        assert!(state.spotify_membership.snapshot().saved_tracks.is_empty());
        assert!(state.library.lock().unwrap().tracks().is_empty());
        assert_eq!(client.transport().requests().len(), 1);
    }
}
