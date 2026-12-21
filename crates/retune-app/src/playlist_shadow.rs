//! Shadow account checks, discovery, refresh scheduling and publication.
use crate::{
    persistence::WritePolicy,
    playlist_lifecycle::PlaylistLifecycle,
    playlist_remote as playlists,
    playlist_state::{PlaylistState, PlaylistStore},
    playlist_view::{playlist_list_view, PlaylistListView},
    playlists::{CachedPlaylist, PlaylistSnapshot},
    spotify_session::SpotifySession,
};
use retune_spotify::tokens::PlaybackCredentials;
use serde::Serialize;
use std::future::Future;

pub trait ShadowReader: Sized + Send + Sync {
    fn connect(saved: &PlaybackCredentials) -> impl Future<Output = Result<Self, String>> + Send;
    fn discover(
        &self,
        account: &str,
    ) -> impl Future<Output = Result<Vec<Candidate>, String>> + Send;
    fn fetch(
        &self,
        id: &str,
        account: &str,
        cached: Option<&CachedPlaylist>,
        progress: impl Fn(Progress) + Send + Sync,
    ) -> impl Future<Output = Result<CachedPlaylist, String>> + Send;
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub account: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub completed: usize,
    pub total: usize,
}

pub fn apply_refresh(
    previous: &mut CachedPlaylist,
    fetched: Result<CachedPlaylist, String>,
    now: u64,
) -> Result<(), String> {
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
) -> Result<retune_spotify::tokens::PlaybackCredentials, String> {
    session.provider()?.load_tokens().await.map_err(|e| e.to_string())?
        .and_then(|t| t.playback_credentials)
        .ok_or_else(|| "Connect to Spotify and authorize built-in playback in File → Account to shadow playlists.".into())
}

impl<S: PlaylistStore, P: WritePolicy> PlaylistState<S, P> {
    pub async fn list(
        &self,
        session: &SpotifySession,
        uris: &[String],
    ) -> Result<Vec<PlaylistListView>, String> {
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
    ) -> Result<PlaylistSnapshot, String> {
        playlists::validate_playlist_id(id)?;
        let snapshot = self.versioned_snapshot()?;
        let playlist = snapshot
            .cache()
            .playlists
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| format!("Unknown playlist {id}"))?;
        if let Some(shadow) = &playlist.shadow {
            if shadow_credentials(session).await?.username != shadow.account {
                return Err("This shadow belongs to another Spotify account.".into());
            }
        }
        Ok(snapshot)
    }
}
impl<S: PlaylistStore, P: WritePolicy, F: Fn() -> Result<(), String> + Clone + Send + 'static>
    PlaylistLifecycle<'_, S, P, F>
{
    pub async fn discover<R: ShadowReader>(&self) -> Result<Vec<Candidate>, String> {
        let revision = self.session.revision();
        let credentials = shadow_credentials(self.session).await?;
        let reader = R::connect(&credentials).await?;
        let candidates = tokio::time::timeout(
            std::time::Duration::from_secs(90),
            reader.discover(&credentials.username),
        )
        .await
        .map_err(|_| "Playlist discovery timed out. Try again.".to_string())??;
        let _commit = self.session.commit_revision(revision).await?;
        Ok(candidates)
    }
    pub async fn shadow<R: ShadowReader>(
        &self,
        id: String,
        account: Option<String>,
        progress: impl Fn(Progress) + Send + Sync,
    ) -> Result<(), String> {
        playlists::validate_playlist_id(&id)?;

        let revision = self.session.revision();
        let (operation, mut cache) = self.state.begin_mutation().await?;
        let credentials = shadow_credentials(self.session).await?;
        if account.as_ref().is_some_and(|a| a != &credentials.username) {
            return Err("Spotify account changed. Discover playlists again.".into());
        }
        let previous = cache.playlists.iter().find(|p| p.id == id);
        if previous.is_some_and(|p| p.owned) {
            return Err("Your own playlists already sync with Retune.".into());
        }
        let reader = R::connect(&credentials).await?;
        let fetched = tokio::time::timeout(
            std::time::Duration::from_secs(180),
            reader.fetch(&id, &credentials.username, previous, progress),
        )
        .await
        .map_err(|_| "Shadowing timed out. Existing tracks are unchanged.".to_string())??;
        if let Some(previous) = cache.playlists.iter_mut().find(|p| p.id == id) {
            *previous = fetched;
        } else {
            cache.playlists.push(fetched);
        }
        self.save(operation, cache, Some(revision)).await
    }
    pub async fn stop_shadowing(&self, id: String) -> Result<(), String> {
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
                "This shadow is unavailable for the current Spotify account.".to_string()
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
    ) -> Result<(), String> {
        if let Some(id) = &id {
            playlists::validate_playlist_id(id)?;
        }

        let revision = self.session.revision();
        let (operation, mut cache) = self.state.begin_mutation().await?;
        let credentials = shadow_credentials(self.session).await?;
        let now = clock();
        let indices = cache
            .playlists
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                id.as_ref().is_none_or(|id| id == &p.id)
                    && p.shadow
                        .as_ref()
                        .is_some_and(|s| s.account == credentials.username && (force || s.due(now)))
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        if indices.is_empty() {
            return Ok(());
        }
        let reader = R::connect(&credentials).await;
        let mut failure = None;
        for index in indices {
            let previous = &cache.playlists[index];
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
                .map_err(|_| "Playlist refresh timed out.".to_string())
                .and_then(|r| r),
                Err(error) => Err(error.clone()),
            };
            if let Err(error) = apply_refresh(&mut cache.playlists[index], fetched, clock()) {
                failure = Some(error);
            }
        }
        self.save(operation, cache, Some(revision)).await?;
        failure.map_or(Ok(()), Err)
    }
}
