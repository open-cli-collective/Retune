//! Player actions and the work that follows from playback.
use super::{AppEvent, Services};
use crate::{
    library::BrowseSnapshot,
    message::UserMessage,
    playback::{
        PendingRetry, PlayOutcome, PlayRequest, PlaybackAuthorizationPrompt, PlaybackDurableEffect,
        PlaybackEffect, PlaybackRequests, PlaybackSources, PlaybackWorker, PreloadRequest,
        TransportPreference,
    },
    playback_resources::PlaybackResource,
    playlists::{PlaylistCache, PlaylistSnapshot},
    unix_now,
};
use std::{future::Future, sync::Arc};

impl PlaybackSources for Services {
    fn library(&self) -> BrowseSnapshot {
        self.library.browse_snapshot(None)
    }
    fn playlists(&self) -> Result<Arc<PlaylistCache>, String> {
        self.playlists.read_snapshot()
    }
    async fn authorized_playlist(&self, id: &str) -> Result<PlaylistSnapshot, String> {
        self.playlists
            .authorized_playlist(&self.spotify_session, id)
            .await
    }
}

impl Services {
    pub(super) fn requests(&self) -> PlaybackRequests<'_, Self> {
        PlaybackRequests {
            application: &self.application,
            player: &self.playback,
            session: &self.spotify_session,
            sources: self,
            catalog: &self.spotify_catalog,
        }
    }

    pub async fn play(
        self: &Arc<Self>,
        request: PlayRequest,
        disconnected_target: Option<&str>,
    ) -> Result<PlayOutcome, UserMessage> {
        self.requests()
            .start(request, disconnected_target, |effect| {
                self.handle_playback(effect)
            })
            .await
            .map_err(Into::into)
    }

    /// Plays what `find` returns, unless something newer plays by then.
    pub(super) async fn play_found(
        self: &Arc<Self>,
        find: impl Future<Output = Result<PlayRequest, UserMessage>>,
    ) -> Result<PlayOutcome, UserMessage> {
        self.requests()
            .start_found(find, |effect| self.handle_playback(effect))
            .await
    }

    pub async fn preload(&self, request: PreloadRequest<'_>) {
        self.playback.preload(self, request).await;
    }

    /// After `stop`, playing starts the current track again.
    pub async fn set_playing(self: &Arc<Self>, playing: bool) -> Result<(), UserMessage> {
        self.requests()
            .set_playing(Some(playing), |effect| self.handle_playback(effect))
            .await
            .map_err(Into::into)
    }

    pub async fn toggle_playback(self: &Arc<Self>) -> Result<(), UserMessage> {
        self.requests()
            .set_playing(None, |effect| self.handle_playback(effect))
            .await
            .map_err(Into::into)
    }

    /// Stops at the current track and keeps the queue.
    pub async fn stop(&self) -> Result<(), UserMessage> {
        let client = self.provider().ok();
        let intent = self.playback.stop(client.as_deref()).await?;
        self.abandon_start(intent, "Playback was stopped.");
        Ok(())
    }

    /// Plays the track at a position of `playback.queue()`.
    pub async fn play_queued(
        self: &Arc<Self>,
        revision: u64,
        index: usize,
    ) -> Result<PlayOutcome, UserMessage> {
        self.requests()
            .play_queued(revision, index, |effect| self.handle_playback(effect))
            .await
            .map_err(Into::into)
    }

    pub(super) async fn add_resources(
        &self,
        resources: Vec<PlaybackResource>,
    ) -> Result<(), String> {
        self.requests().add(resources).await
    }

    /// 1 plays the next track, -1 the previous one.
    pub async fn step(self: &Arc<Self>, direction: i8) -> Result<(), UserMessage> {
        self.requests()
            .step(direction, |effect| self.handle_playback(effect))
            .await
            .map_err(Into::into)
    }

    pub async fn seek(&self, seconds: u64) -> Result<(), UserMessage> {
        let client = self.provider().ok();
        self.playback
            .seek(client.as_deref(), seconds)
            .await
            .map_err(Into::into)
    }

    /// A play request that waits until the user allows Spotify playback.
    pub fn pending_play(&self) -> Option<PlaybackAuthorizationPrompt> {
        self.playback.pending_prompt()
    }

    pub fn cancel_pending_play(&self) {
        self.playback.begin_play_intent();
    }

    /// Volume, repeat and shuffle. They apply at once and are saved.
    pub async fn set_transport(&self, preference: TransportPreference) -> Result<(), UserMessage> {
        self.playback
            .set_preference(
                &self.settings,
                &self.spotify_session,
                preference,
                |previous, current| self.settings_changed(previous, current),
                |event| self.emit(AppEvent::Player(event)),
            )
            .await
            .map_err(Into::into)
    }

    pub(super) async fn resume_pending(self: &Arc<Self>, claim: Option<PendingRetry>) {
        if let Err(error) = self
            .requests()
            .resume(claim, |effect| self.handle_playback(effect))
            .await
        {
            self.notify_error(error);
        }
    }

    pub(super) fn handle_playback(self: &Arc<Self>, effect: PlaybackEffect) {
        match effect {
            PlaybackEffect::PlayerState { state, started } => {
                let _ = self.emit(AppEvent::Player(state));
                self.playback_started(started);
            }
            PlaybackEffect::OperationError { message, play } => {
                self.playback_failed(play, &message);
                self.notify_error(message);
            }
            PlaybackEffect::OperationRecovered => {
                let _ = self.emit(AppEvent::OperationRecovered);
            }
            PlaybackEffect::ConnectionRefresh => {
                let services = Arc::clone(self);
                crate::tasks::spawn(async move {
                    if let Err(error) = services.publish_connection().await {
                        services.notify_error(error);
                    }
                });
            }
            PlaybackEffect::AuthorizationRequired(prompt) => {
                let _ = self.emit(AppEvent::PlaybackAuthorizationRequired(prompt));
            }
            PlaybackEffect::Persist(effect) => {
                if let Err(error) = self.playback_effects.submit(effect) {
                    self.notify_error(error);
                }
            }
        }
    }

    /// Saves play counts and scrobbles in order, apart from the player.
    /// Returns the listener, which only ends when it is aborted.
    pub(super) fn start_playback(
        self: &Arc<Self>,
        worker: PlaybackWorker,
    ) -> tokio::task::JoinHandle<()> {
        let services = Arc::clone(self);
        crate::tasks::spawn(worker.run(move |effect| {
            let services = Arc::clone(&services);
            async move {
                match effect {
                    PlaybackDurableEffect::RecordPlay(uri) => services.record_play(uri).await,
                    PlaybackDurableEffect::Listening(fact) => {
                        services.lastfm.handle_listening_fact(fact).await;
                    }
                }
            }
        }));
        let resolver = Arc::clone(self);
        let handler = Arc::clone(self);
        crate::tasks::spawn(self.playback.listen(
            move || resolver.provider(),
            move |effect| handler.handle_playback(effect),
        ))
    }

    async fn record_play(self: &Arc<Self>, uri: String) {
        let services = Arc::clone(self);
        match crate::tasks::spawn_blocking(move || services.library.record_play(&uri, unix_now()))
            .await
        {
            Ok(Ok(true)) => {
                if let Err(error) = self.emit(AppEvent::LibraryChanged) {
                    self.notify_error(error);
                }
            }
            Ok(Ok(false)) => {}
            Ok(Err(error)) => self.notify_error(error),
            Err(error) => self.notify_error(error.to_string()),
        }
    }
}
