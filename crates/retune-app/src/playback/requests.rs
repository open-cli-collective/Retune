//! Native playback orchestration shared by desktop and headless hosts.
use super::{
    LiveClient, PendingRetry, PlayOutcome, PlayRequest, Playback, PlaybackEffect, PlaylistRevision,
    QueueRequest, QueueTracks, SnapshotTrack,
};
use crate::message::UserMessage;
use crate::{
    library::BrowseSnapshot,
    playback_resources::{self, finish_resources, resolve_resources, PlaybackResource},
    playlists::{PlaylistCache, PlaylistSnapshot},
    spotify_session::SpotifySession,
    Application,
};
use retune_spotify::catalog::SpotifyCatalog;
use std::{
    future::Future,
    sync::{Arc, Mutex},
};

/// Hosts supply current snapshots and enforce account access to named playlists.
pub trait PlaybackSources: Sync {
    fn library(&self) -> BrowseSnapshot;
    fn playlists(&self) -> Result<Arc<PlaylistCache>, UserMessage>;
    fn authorized_playlist(
        &self,
        id: &str,
    ) -> impl Future<Output = Result<PlaylistSnapshot, UserMessage>> + Send;
}

pub struct PlaybackRequests<'a, S> {
    pub application: &'a Application,
    pub player: &'a Playback,
    pub session: &'a SpotifySession,
    pub sources: &'a S,
    pub catalog: &'a Arc<Mutex<SpotifyCatalog>>,
}

impl<S: PlaybackSources> PlaybackRequests<'_, S> {
    pub async fn start(
        &self,
        request: PlayRequest,
        disconnected_target: Option<&str>,
        emit: impl FnMut(PlaybackEffect),
    ) -> Result<PlayOutcome, UserMessage> {
        let Some((request, intent)) = self.player.begin_request(request, disconnected_target)?
        else {
            return Ok(PlayOutcome::Connect);
        };
        self.execute(request, intent, emit).await
    }

    /// Finding the tracks can take a while. This takes its place first, so that
    /// whatever the user plays or stops meanwhile wins.
    pub async fn start_found(
        &self,
        find: impl Future<Output = Result<PlayRequest, UserMessage>>,
        emit: impl FnMut(PlaybackEffect),
    ) -> Result<PlayOutcome, UserMessage> {
        let intent = self.player.begin_play_intent();
        let request = find.await;
        if !self.player.is_current_play_intent(intent) {
            return Ok(PlayOutcome::Started);
        }
        self.execute(request?, intent, emit).await
    }

    pub async fn resume(
        &self,
        claim: Option<PendingRetry>,
        emit: impl FnMut(PlaybackEffect),
    ) -> Result<(), UserMessage> {
        match claim {
            Some(PendingRetry::Connected(request, intent)) => {
                self.execute(request, intent, emit).await?;
            }
            Some(PendingRetry::Authorized(retry)) => {
                let checked = async {
                    if let Some(source) = retry.playlist() {
                        let playlist = self.sources.authorized_playlist(&source.id).await?;
                        source.validate(playlist.generation(), self.sources.library().metadata)?;
                    }
                    self.session.provider()
                }
                .await;
                let client = match checked {
                    Ok(client) => client,
                    Err(error) => {
                        // A newer click may have invalidated this claim during
                        // the host's asynchronous playlist access check.
                        return if self.player.discard_retry(retry) {
                            Err(error)
                        } else {
                            Ok(())
                        };
                    }
                };
                let outcome = self.player.resume_authorized(retry, client).await?;
                self.player
                    .publish_outcome(&outcome, self.session, emit)
                    .await;
            }
            None => {}
        }
        Ok(())
    }

    pub async fn take_over(&self, emit: impl FnMut(PlaybackEffect)) -> Result<(), UserMessage> {
        let client = self.session.provider().ok();
        let outcome = self.player.take_over(client).await?;
        self.player
            .publish_outcome(&outcome, self.session, emit)
            .await;
        Ok(())
    }

    pub async fn step(
        &self,
        direction: i8,
        emit: impl FnMut(PlaybackEffect),
    ) -> Result<(), UserMessage> {
        let client = self.session.provider().ok();
        let outcome = if direction < 0 {
            self.player.prev(client).await?
        } else {
            self.player.next(client).await?
        };
        self.player
            .publish_outcome(&outcome, self.session, emit)
            .await;
        Ok(())
    }

    /// Plays, pauses, or does the other of the two. A stopped track starts
    /// again from its beginning.
    pub async fn set_playing(
        &self,
        playing: Option<bool>,
        emit: impl FnMut(PlaybackEffect),
    ) -> Result<(), UserMessage> {
        let client = self.session.provider().ok();
        if playing != Some(false) {
            if let Some(outcome) = self.player.restart(client.clone()).await? {
                self.player
                    .publish_outcome(&outcome, self.session, emit)
                    .await;
                return Ok(());
            }
        }
        match playing {
            Some(playing) => self.player.set_playing(client.as_deref(), playing).await,
            None => self.player.toggle(client.as_deref()).await,
        }
    }

    pub async fn play_queued(
        &self,
        revision: u64,
        index: usize,
        emit: impl FnMut(PlaybackEffect),
    ) -> Result<PlayOutcome, UserMessage> {
        let client = self.session.provider().ok();
        let outcome = self.player.play_queued(client, revision, index).await?;
        self.player
            .publish_outcome(&outcome, self.session, emit)
            .await;
        Ok(outcome)
    }

    /// Adds tracks to the end of the queue. One that is not enabled is only
    /// added when it was chosen by itself.
    pub async fn add(&self, resources: Vec<PlaybackResource>) -> Result<(), UserMessage> {
        let client = self.session.provider().ok();
        let start = (resources.len() == 1).then_some(0);
        let (tracks, _) = self
            .resolve_tracks(resources, start, client.as_deref())
            .await?;
        self.player.add_tracks(tracks).await;
        Ok(())
    }

    async fn resolve_tracks(
        &self,
        resources: Vec<PlaybackResource>,
        start: Option<usize>,
        client: Option<&LiveClient>,
    ) -> Result<(Vec<SnapshotTrack>, usize), UserMessage> {
        let library = self.sources.library();
        let playlists = self.sources.playlists()?;
        let catalog = Arc::clone(self.catalog);
        resolve_resources(resources, start, library, playlists, catalog, client).await
    }

    async fn execute(
        &self,
        request: PlayRequest,
        intent: u64,
        emit: impl FnMut(PlaybackEffect),
    ) -> Result<PlayOutcome, UserMessage> {
        if !self.player.is_current_play_intent(intent) {
            return Ok(PlayOutcome::Started);
        }
        let client = self.session.provider().ok();
        let resolved = self.resolve(request, client.as_deref()).await;
        if !self.player.is_current_play_intent(intent) {
            return Ok(PlayOutcome::Started);
        }
        let (tracks, index) = resolved?;
        let outcome = self
            .player
            .play_for_intent(client, tracks, index, intent)
            .await?;
        self.player
            .publish_outcome(&outcome, self.session, emit)
            .await;
        Ok(outcome)
    }

    async fn resolve(
        &self,
        request: PlayRequest,
        client: Option<&LiveClient>,
    ) -> Result<(QueueTracks, Option<usize>), UserMessage> {
        let PlayRequest {
            queue,
            start: start_index,
        } = request;
        let (snapshot, resolved_index) = match queue {
            QueueRequest::Library(queue) => {
                // Only explicit positions bound the work before resolution.
                // Source and display handles can name the entire catalog.
                const INLINE_ROWS: usize = 128;
                let small = matches!(&queue.order, playback_resources::LibraryOrder::Positions(rows) if rows.len() <= INLINE_ROWS);
                let view = self.sources.library();
                let resolve = self
                    .application
                    .pin_library_queue(view, queue, start_index)?;
                if small {
                    resolve()?
                } else {
                    tokio::task::spawn_blocking(resolve)
                        .await
                        .map_err(|error| error.to_string())??
                }
            }
            QueueRequest::Playlist(queue) => {
                let revision = PlaylistRevision {
                    id: queue.id.clone(),
                    generation: queue.generation,
                    metadata: queue.metadata,
                };
                let snapshot = self.sources.authorized_playlist(&queue.id).await?;
                let view = self.sources.library();
                let catalog = Arc::clone(self.catalog);
                let prepared = tokio::task::spawn_blocking(move || {
                    playback_resources::resolve_playlist(
                        &queue,
                        &snapshot,
                        &view,
                        start_index,
                        &catalog,
                    )
                })
                .await
                .map_err(|error| error.to_string())??;
                let (tracks, start) = match prepared {
                    playback_resources::PlaylistResolution::Indexed(queue, start) => (queue, start),
                    playback_resources::PlaylistResolution::Mixed(rows) => {
                        let (tracks, start) = finish_resources(rows, start_index, client).await?;
                        (tracks.into(), start)
                    }
                };
                (tracks.with_playlist_revision(revision), start)
            }
            QueueRequest::Resources(resources) => {
                let (tracks, start) = self.resolve_tracks(resources, start_index, client).await?;
                (tracks.into(), start)
            }
        };

        Ok((snapshot, start_index.map(|_| resolved_index)))
    }
}
