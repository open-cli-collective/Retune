//! Shadow account checks, discovery, refresh scheduling and publication.
use crate::{
    message::{MessageCode, UserMessage},
    persistence::WritePolicy,
    playlist_lifecycle::PlaylistLifecycle,
    playlist_remote as playlists,
    playlist_state::{PlaylistState, PlaylistStore},
    playlist_view::{playlist_list_view, PlaylistListView},
    playlists::{CachedPlaylist, PlaylistCache, PlaylistSnapshot},
    spotify_session::SpotifySession,
};
use retune_spotify::tokens::PlaybackCredentials;
use serde::Serialize;
use std::future::Future;

pub trait ShadowReader: Sized + Send + Sync {
    fn connect(
        saved: &PlaybackCredentials,
    ) -> impl Future<Output = Result<Self, UserMessage>> + Send;
    fn discover(
        &self,
        account: &str,
    ) -> impl Future<Output = Result<Vec<Candidate>, UserMessage>> + Send;
    fn fetch(
        &self,
        id: &str,
        account: &str,
        cached: Option<&CachedPlaylist>,
        progress: impl Fn(Progress) + Send + Sync,
    ) -> impl Future<Output = Result<CachedPlaylist, UserMessage>> + Send;
}
#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub account: String,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub completed: usize,
    pub total: usize,
}

pub fn apply_refresh(
    previous: &mut CachedPlaylist,
    fetched: Result<CachedPlaylist, UserMessage>,
    now: u64,
) -> Result<(), UserMessage> {
    match fetched {
        Ok(fetched) => {
            *previous = fetched;
            Ok(())
        }
        Err(error) => {
            let shadow = previous
                .shadow
                .as_mut()
                .ok_or("This playlist is no longer shadowed.")?;
            shadow.attempted_at = now;
            shadow.error = Some(error.clone());
            Err(error)
        }
    }
}

async fn shadow_credentials(
    session: &SpotifySession,
) -> Result<retune_spotify::tokens::PlaybackCredentials, UserMessage> {
    session
        .provider()?
        .load_tokens()
        .await?
        .and_then(|t| t.playback_credentials)
        .ok_or_else(|| MessageCode::ShadowingNotAuthorized.into())
}

impl<S: PlaylistStore, P: WritePolicy> PlaylistState<S, P> {
    pub async fn list(
        &self,
        session: &SpotifySession,
        uris: &[String],
    ) -> Result<Vec<PlaylistListView>, UserMessage> {
        playlists::validate_playlist_uris(uris)?;
        let cache = self.read_snapshot()?;
        let account = if cache.playlists.iter().any(|p| p.shadow.is_some()) {
            shadow_credentials(session).await.ok().map(|c| c.username)
        } else {
            None
        };
        Ok(cache
            .playlists
            .iter()
            .filter(|p| {
                p.shadow
                    .as_ref()
                    .is_none_or(|s| Some(&s.account) == account.as_ref())
            })
            .map(|p| playlist_list_view(p, uris))
            .collect())
    }
    pub async fn authorized_playlist(
        &self,
        session: &SpotifySession,
        id: &str,
    ) -> Result<PlaylistSnapshot, UserMessage> {
        playlists::validate_playlist_id(id)?;
        let snapshot = self.versioned_snapshot()?;
        let playlist = snapshot
            .cache()
            .playlists
            .iter()
            .find(|p| p.id == id)
            .ok_or(MessageCode::PlaylistNotFound)?;
        if let Some(shadow) = &playlist.shadow {
            if shadow_credentials(session).await?.username != shadow.account {
                return Err(MessageCode::ShadowOfOtherAccount.into());
            }
        }
        Ok(snapshot)
    }
}
impl<S: PlaylistStore, P: WritePolicy, F: Fn() -> Result<(), String> + Clone + Send + 'static>
    PlaylistLifecycle<'_, S, P, F>
{
    pub async fn discover<R: ShadowReader>(&self) -> Result<Vec<Candidate>, UserMessage> {
        let revision = self.session.revision();
        let credentials = shadow_credentials(self.session).await?;
        let reader = R::connect(&credentials).await?;
        let candidates = tokio::time::timeout(
            std::time::Duration::from_secs(90),
            reader.discover(&credentials.username),
        )
        .await
        .map_err(|_| {
            MessageCode::SpotifyUnreachable.saying("Playlist discovery timed out. Try again.")
        })??;
        let _commit = self.session.commit_revision(revision).await?;
        Ok(candidates)
    }
    /// Waits for running edits, then releases the mutation gate so that slow
    /// shadow fetches never hold up playlist edits.
    async fn settled_cache(&self) -> Result<std::sync::Arc<PlaylistCache>, UserMessage> {
        let (_operation, cache) = self.state.begin_read().await?;
        Ok(cache)
    }
    pub async fn shadow<R: ShadowReader>(
        &self,
        id: String,
        account: Option<String>,
        progress: impl Fn(Progress) + Send + Sync,
    ) -> Result<(), UserMessage> {
        playlists::validate_playlist_id(&id)?;

        let revision = self.session.revision();
        let _fetching = self.state.shadow_gate.lock().await;
        let cache = self.settled_cache().await?;
        let credentials = shadow_credentials(self.session).await?;
        if account.as_ref().is_some_and(|a| a != &credentials.username) {
            return Err(MessageCode::SpotifyConnectionChanged
                .saying("Spotify account changed. Discover playlists again."));
        }
        let previous = cache.playlists.iter().find(|p| p.id == id);
        if previous.is_some_and(|p| p.owned) {
            return Err(MessageCode::PlaylistAlreadySynced.into());
        }
        let reader = R::connect(&credentials).await?;
        let fetched = tokio::time::timeout(
            std::time::Duration::from_secs(180),
            reader.fetch(&id, &credentials.username, previous, progress),
        )
        .await
        .map_err(|_| {
            MessageCode::SpotifyUnreachable
                .saying("Shadowing timed out. Existing tracks are unchanged.")
        })??;
        let (operation, mut cache) = self.state.begin_mutation().await?;
        if let Some(previous) = cache.playlists.iter_mut().find(|p| p.id == id) {
            if previous.owned {
                return Err(MessageCode::PlaylistAlreadySynced.into());
            }
            *previous = fetched;
        } else {
            cache.playlists.push(fetched);
        }
        self.save(operation, cache, Some(revision)).await
    }
    pub async fn stop_shadowing(&self, id: String) -> Result<(), UserMessage> {
        let revision = self.session.revision();
        playlists::validate_playlist_id(&id)?;

        let (operation, mut cache) = self.state.begin_mutation().await?;
        let guard = self.session.commit_revision(revision).await?;
        let credentials = shadow_credentials(self.session).await?;
        let index = cache
            .playlists
            .iter()
            .position(|p| {
                p.id == id
                    && p.shadow
                        .as_ref()
                        .is_some_and(|s| s.account == credentials.username)
            })
            .ok_or_else(|| {
                MessageCode::ShadowOfOtherAccount
                    .saying("This shadow is unavailable for the current Spotify account.")
            })?;
        cache.playlists.remove(index);
        self.publish(operation, cache, Some(guard)).await
    }
    pub async fn refresh<R: ShadowReader>(
        &self,
        id: Option<String>,
        force: bool,
        clock: impl Fn() -> u64,
        progress: impl Fn(Progress) + Send + Sync,
    ) -> Result<(), UserMessage> {
        if let Some(id) = &id {
            playlists::validate_playlist_id(id)?;
        }

        let revision = self.session.revision();
        let _fetching = self.state.shadow_gate.lock().await;
        let cache = self.settled_cache().await?;
        let credentials = shadow_credentials(self.session).await?;
        let now = clock();
        let due = cache
            .playlists
            .iter()
            .filter(|p| {
                id.as_ref().is_none_or(|id| id == &p.id)
                    && p.shadow
                        .as_ref()
                        .is_some_and(|s| s.account == credentials.username && (force || s.due(now)))
            })
            .collect::<Vec<_>>();
        if due.is_empty() {
            return Ok(());
        }
        let reader = R::connect(&credentials).await;
        let mut results = Vec::with_capacity(due.len());
        for previous in due {
            let fetched = match &reader {
                Ok(reader) => tokio::time::timeout(
                    std::time::Duration::from_secs(180),
                    reader.fetch(
                        &previous.id,
                        &credentials.username,
                        Some(previous),
                        &progress,
                    ),
                )
                .await
                .map_err(|_| MessageCode::SpotifyUnreachable.saying("Playlist refresh timed out."))
                .and_then(|r| r),
                Err(error) => Err(error.clone()),
            };
            results.push((previous.id.as_str(), fetched, clock()));
        }
        // Edits may have landed during the fetch. Replace only shadows that remain.
        let (operation, mut current) = self.state.begin_mutation().await?;
        let mut failure = None;
        for (id, fetched, attempted) in results {
            let Some(playlist) = current.playlists.iter_mut().find(|p| {
                p.id == id
                    && p.shadow
                        .as_ref()
                        .is_some_and(|s| s.account == credentials.username)
            }) else {
                continue;
            };
            if let Err(error) = apply_refresh(playlist, fetched, attempted) {
                failure = Some(error);
            }
        }
        self.save(operation, current, Some(revision)).await?;
        failure.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playlists::{Shadow, TRACK_METADATA_VERSION};
    use retune_spotify::tokens::{CachedTokenStore, InMemoryTokenStore, TokenStore, Tokens};
    use std::sync::Arc;
    use tokio::sync::Semaphore;

    #[derive(Clone)]
    struct Store;
    impl PlaylistStore for Store {
        fn exists(&self) -> Result<bool, String> {
            Ok(false)
        }
        fn load(&self) -> Result<PlaylistCache, String> {
            unreachable!()
        }
        fn save(&self, _: &PlaylistCache) -> Result<(), String> {
            Ok(())
        }
    }
    #[derive(Default)]
    struct Policy;
    impl WritePolicy for Policy {
        fn ensure_allowed(&self) -> Result<(), crate::message::UserMessage> {
            Ok(())
        }
        fn mark_recovery_required(&self) {
            panic!()
        }
    }

    static STARTED: Semaphore = Semaphore::const_new(0);
    static FINISH: Semaphore = Semaphore::const_new(0);
    struct SlowReader;
    impl ShadowReader for SlowReader {
        async fn connect(_: &PlaybackCredentials) -> Result<Self, UserMessage> {
            Ok(Self)
        }
        async fn discover(&self, _: &str) -> Result<Vec<Candidate>, UserMessage> {
            unreachable!()
        }
        async fn fetch(
            &self,
            _: &str,
            _: &str,
            cached: Option<&CachedPlaylist>,
            _: impl Fn(Progress) + Send + Sync,
        ) -> Result<CachedPlaylist, UserMessage> {
            STARTED.add_permits(1);
            FINISH.acquire().await.unwrap().forget();
            let mut fetched = cached.unwrap().clone();
            fetched.name = "Refreshed".into();
            Ok(fetched)
        }
    }

    fn playlist(id: &str, shadow: Option<Shadow>) -> CachedPlaylist {
        CachedPlaylist {
            id: id.into(),
            name: id.into(),
            snapshot_id: "s".into(),
            owned: shadow.is_none(),
            owner: None,
            track_count: 0,
            tracks: Vec::<String>::new().into(),
            shadow,
            track_metadata_version: TRACK_METADATA_VERSION,
            spotify_tracks: Default::default(),
        }
    }

    #[tokio::test]
    #[ignore = "compares read-only shadow preflight with copying the same settled cache"]
    async fn audit_shadow_snapshot() {
        let state = PlaylistState::<_, Policy>::new(
            PlaylistCache {
                playlists: (0..1000)
                    .map(|id| playlist(&format!("playlist-{id}"), None))
                    .collect(),
            },
            Store,
        );
        let mut times = [vec![], vec![]];
        for n in 0..36 {
            for offset in 0..2 {
                let arm = (n + offset) % 2;
                let start = std::time::Instant::now();
                if arm == 0 {
                    std::hint::black_box(state.begin_mutation().await.unwrap());
                } else {
                    std::hint::black_box(state.begin_read().await.unwrap());
                }
                if n >= 5 {
                    times[arm].push(start.elapsed().as_nanos());
                }
            }
        }
        for (arm, mut samples) in times.into_iter().enumerate() {
            samples.sort_unstable();
            println!("shadow snapshot arm={arm} median_ns={}", samples[15]);
        }
    }

    #[tokio::test]
    async fn slow_shadow_refresh_neither_blocks_nor_overwrites_edits() {
        let shadow = || {
            Some(Shadow {
                account: "user".into(),
                refreshed_at: 0,
                attempted_at: 0,
                error: None,
            })
        };
        let store: Box<dyn TokenStore> = Box::new(InMemoryTokenStore::new(Some(Tokens {
            access: "access".into(),
            refresh: "refresh".into(),
            expires_at: u64::MAX,
            scopes: String::new(),
            playback_credentials: Some(PlaybackCredentials {
                username: "user".into(),
                auth_data: vec![1],
            }),
        })));
        let session = SpotifySession::configured(
            "client",
            Arc::new(CachedTokenStore::new(store)),
            Default::default(),
        );
        for stopped in [false, true] {
            let state = PlaylistState::<_, Policy>::new(
                PlaylistCache {
                    playlists: vec![playlist("shadow", shadow()), playlist("mine", None)],
                },
                Store,
            );
            let service = PlaylistLifecycle {
                state: &state,
                session: &session,
                changed: || Ok(()),
            };
            let current = state.read_snapshot().unwrap();
            let settled = service.settled_cache().await.unwrap();
            assert!(Arc::ptr_eq(&current, &settled));
            drop(settled);
            let refresh = service.refresh::<SlowReader>(None, true, || 100, |_| {});
            let edit = async {
                STARTED.acquire().await.unwrap().forget();
                let (operation, mut cache) =
                    tokio::time::timeout(std::time::Duration::from_secs(1), state.begin_mutation())
                        .await
                        .expect("a shadow refresh blocked a playlist edit")
                        .unwrap();
                cache.playlists[1].name = "Edited".into();
                if stopped {
                    cache.playlists.remove(0);
                }
                drop(state.commit(operation, cache).await.unwrap());
                FINISH.add_permits(1);
            };
            let (refreshed, ()) = tokio::join!(refresh, edit);
            refreshed.unwrap();
            let names = state
                .snapshot()
                .unwrap()
                .playlists
                .into_iter()
                .map(|p| p.name)
                .collect::<Vec<_>>();
            assert_eq!(
                names,
                if stopped {
                    vec!["Edited"]
                } else {
                    vec!["Refreshed", "Edited"]
                }
            );
        }
    }
}
