//! What is playing, as last reported, for frontends that ask instead of
//! following the events.
use super::{AppEvent, Services};
use crate::{
    lastfm::importer::model::ImportApplyFinished,
    playback::{PlayOutcome, PlayerStateEvent},
};
use std::{future::Future, sync::Arc, time::Duration};
use tokio::sync::{oneshot, watch};

/// Spotify can need several seconds to connect and load a track.
const START_LIMIT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(crate) struct Player {
    state: PlayerStateEvent,
    /// The last problem since work began.
    problem: Option<String>,
    /// The newest play request that has not started yet.
    starting: Option<Starting>,
    requests: u64,
}

/// A play request reports nothing until its first track plays.
struct Starting {
    request: u64,
    /// Until the new queue has replaced the old one, reports can still be
    /// about what played before, which is this.
    before: Option<PlayerStateEvent>,
    done: oneshot::Sender<Result<(), String>>,
}

impl Starting {
    fn is_over(&self, now: &PlayerStateEvent) -> bool {
        let place = |state: &PlayerStateEvent| (state.queue_revision, state.queue_index);
        now.is_playing
            && self.before.as_ref().is_none_or(|before| {
                !before.is_playing
                    || before.uri != now.uri
                    || place(before) != place(now)
                    || now.elapsed < before.elapsed
            })
    }
}

/// Nothing may wait for a request whose caller has gone.
struct Waiting<'a> {
    player: &'a watch::Sender<Player>,
    request: u64,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.player.send_if_modified(|player| {
            let mine = player.is_starting(self.request);
            if mine {
                player.starting = None;
            }
            mine
        });
    }
}

impl Player {
    pub(super) fn watch() -> Arc<watch::Sender<Self>> {
        Arc::new(watch::Sender::new(Self::default()))
    }

    pub(super) fn observe(player: &watch::Sender<Self>, event: &AppEvent) {
        let problem = match event {
            AppEvent::OperationError(error) => error,
            AppEvent::ImportApplyFinished(ImportApplyFinished::Failed { message, .. }) => message,
            AppEvent::Player(state) => {
                player.send_modify(|player| {
                    let starting = player.starting.as_ref();
                    if starting.is_some_and(|starting| starting.is_over(state)) {
                        player.settle(Ok(()));
                    }
                    player.state = state.clone();
                });
                return;
            }
            _ => return,
        };
        player.send_modify(|player| player.problem = Some(problem.clone()));
    }

    fn is_starting(&self, request: u64) -> bool {
        let starting = self.starting.as_ref();
        starting.is_some_and(|starting| starting.request == request)
    }

    fn settle(&mut self, result: Result<(), String>) {
        if let Some(starting) = self.starting.take() {
            let _ = starting.done.send(result);
        }
    }

    /// A problem leaves the failed track selected but not playing.
    fn is_finished(&self) -> bool {
        self.starting.is_none()
            && match self.problem {
                Some(_) => !self.state.is_playing,
                None => self.state.uri.is_none() || self.state.stopped,
            }
    }

    async fn until_started(
        player: &watch::Sender<Self>,
        play: impl Future<Output = Result<PlayOutcome, String>>,
    ) -> Result<PlayOutcome, String> {
        let (done, started) = oneshot::channel();
        let mut request = 0;
        player.send_modify(|player| {
            player.settle(Err("Something else was played instead.".into()));
            player.problem = None;
            player.requests += 1;
            request = player.requests;
            player.starting = Some(Starting {
                request,
                before: Some(player.state.clone()),
                done,
            });
        });
        let _waiting = Waiting { player, request };
        let outcome = play.await?;
        if !matches!(outcome, PlayOutcome::Started) {
            return Ok(outcome);
        }
        player.send_modify(|player| {
            let starting = player.starting.as_mut();
            if let Some(mine) = starting.filter(|starting| starting.request == request) {
                mine.before = None;
            }
        });
        match tokio::time::timeout(START_LIMIT, started).await {
            Ok(Ok(result)) => result.map(|()| outcome),
            _ => Err("Playback has not started.".into()),
        }
    }
}

impl Services {
    /// What is playing, as last reported. While playing, the position can be a
    /// second behind.
    pub fn player(&self) -> PlayerStateEvent {
        self.player.borrow().state.clone()
    }

    /// Returns when playback has stopped and the importer has nothing left to
    /// do. Paused playback has not stopped. Fails with the last problem since
    /// the work began.
    pub async fn wait_until_idle(&self) -> Result<PlayerStateEvent, String> {
        self.import_finished().await;
        let mut player = self.player.subscribe();
        let last = player
            .wait_for(Player::is_finished)
            .await
            .map_err(|error| error.to_string())?;
        last.problem
            .clone()
            .map_or_else(|| Ok(last.state.clone()), Err)
    }

    /// Call before starting work that `wait_until_idle` should judge.
    pub(crate) fn forget_problem(&self) {
        self.player.send_modify(|player| player.problem = None);
    }

    /// The request that is starting has failed. Other problems, such as those
    /// of an import, say nothing about it.
    pub(super) fn playback_failed(&self, error: &str) {
        self.player.send_modify(|player| {
            player.problem = Some(error.to_owned());
            player.settle(Err(error.to_owned()));
        });
    }

    /// Nothing will play for the request that is starting.
    pub(super) fn abandon_start(&self, reason: &str) {
        self.player
            .send_modify(|player| player.settle(Err(reason.to_owned())));
    }

    /// Playback starts in the background. This returns once it has, or fails
    /// with the reason it did not.
    pub async fn until_started(
        &self,
        play: impl Future<Output = Result<PlayOutcome, String>>,
    ) -> Result<PlayOutcome, String> {
        Player::until_started(&self.player, play).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(uri: Option<&str>, is_playing: bool) -> AppEvent {
        AppEvent::Player(PlayerStateEvent {
            uri: uri.map(Into::into),
            is_playing,
            ..PlayerStateEvent::default()
        })
    }

    /// A request that gets as far as this, and what has become of it.
    async fn begin(
        player: &watch::Sender<Player>,
        outcome: Result<PlayOutcome, String>,
    ) -> std::pin::Pin<Box<impl Future<Output = Result<PlayOutcome, String>> + '_>> {
        let mut request = Box::pin(Player::until_started(player, async { outcome }));
        let soon = std::time::Duration::ZERO;
        let _ = tokio::time::timeout(soon, &mut request).await;
        request
    }

    #[tokio::test(start_paused = true)]
    async fn a_track_that_is_still_starting_is_not_finished() {
        let player = Player::watch();
        let finished = || player.borrow().is_finished();
        assert!(finished(), "nothing was played");

        let request = begin(&player, Ok(PlayOutcome::Started)).await;
        Player::observe(&player, &report(None, false));
        assert!(!finished(), "still starting");
        Player::observe(&player, &AppEvent::OperationError("an import".into()));
        assert!(!finished(), "that was about something else");
        Player::observe(&player, &report(Some("a"), true));
        assert!(!finished(), "playing");
        assert!(request.await.is_ok());
        Player::observe(&player, &report(None, false));
        assert!(finished(), "played to the end");

        let request = begin(&player, Ok(PlayOutcome::Started)).await;
        assert!(!finished());
        drop(request);
        assert!(finished(), "nobody waits for it");
    }

    #[tokio::test(start_paused = true)]
    async fn the_track_before_does_not_count_as_started() {
        let player = Player::watch();
        let waiting = || player.borrow().starting.is_some();
        Player::observe(&player, &report(Some("a"), true));
        let play = std::future::pending::<Result<PlayOutcome, String>>();
        let mut request = Box::pin(Player::until_started(&player, play));
        let soon = std::time::Duration::ZERO;
        assert!(tokio::time::timeout(soon, &mut request).await.is_err());
        Player::observe(&player, &report(Some("a"), true));
        assert!(waiting(), "the position of the track before");
        Player::observe(&player, &report(Some("b"), true));
        assert!(!waiting());
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_that_is_replaced_has_not_started() {
        let player = Player::watch();
        let first = begin(&player, Ok(PlayOutcome::Started)).await;
        let second = begin(&player, Err("no such track".into())).await;
        assert!(first.await.unwrap_err().contains("instead"));
        drop(second);

        // What becomes of the first one must not end the second one.
        let first = begin(&player, Ok(PlayOutcome::Started)).await;
        let second = begin(&player, Ok(PlayOutcome::Started)).await;
        drop(first);
        assert!(player.borrow().starting.is_some());
        Player::observe(&player, &report(Some("b"), true));
        assert!(second.await.is_ok());
        assert!(begin(&player, Ok(PlayOutcome::Started))
            .await
            .await
            .unwrap_err()
            .contains("has not started"));
    }
}
