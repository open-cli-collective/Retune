//! What is playing, as last reported, for frontends that ask instead of
//! following the events.
use super::{AppEvent, Services};
use crate::{
    lastfm::importer::model::ImportApplyFinished,
    message::{MessageCode, UserMessage},
    playback::{PlayOutcome, PlayTicket, PlayerStateEvent},
};
use std::{cmp::Ordering, future::Future, sync::Arc, time::Duration};
use tokio::sync::{oneshot, watch};

/// Spotify can need several seconds to connect and load a track.
const START_LIMIT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(crate) struct Player {
    state: PlayerStateEvent,
    /// The last problem since work began.
    problem: Option<UserMessage>,
    /// The newest play request that has not started yet.
    starting: Option<Starting>,
    requests: u64,
}

/// A play request reports nothing until its first track plays.
struct Starting {
    request: u64,
    /// Tells reports about it from those about what played before.
    ticket: PlayTicket,
    done: oneshot::Sender<Result<(), UserMessage>>,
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
            AppEvent::OperationError(error) => error.clone(),
            AppEvent::ImportApplyFinished(ImportApplyFinished::Failed { message, .. }) => {
                message.clone().into()
            }
            AppEvent::Player(state) => {
                player.send_modify(|player| player.state = state.clone());
                return;
            }
            _ => return,
        };
        player.send_modify(|player| player.problem = Some(problem));
    }

    fn is_starting(&self, request: u64) -> bool {
        let starting = self.starting.as_ref();
        starting.is_some_and(|starting| starting.request == request)
    }

    fn settle(&mut self, result: Result<(), UserMessage>) {
        if let Some(starting) = self.starting.take() {
            let _ = starting.done.send(result);
        }
    }

    /// Settles the request that is starting, if `judge` has a result for its
    /// play intent. One that has not begun its intent yet will still play.
    fn judge(
        player: &watch::Sender<Self>,
        judge: impl FnOnce(u64) -> Option<Result<(), UserMessage>>,
    ) {
        player.send_if_modified(|player| {
            let intent = player.starting.as_ref().and_then(|s| s.ticket.intent());
            let result = intent.and_then(judge);
            result.map(|result| player.settle(result)).is_some()
        });
    }

    fn started(player: &watch::Sender<Self>, play: u64) {
        Self::judge(player, |intent| match intent.cmp(&play) {
            Ordering::Less => Some(Err(MessageCode::PlaybackReplaced.into())),
            Ordering::Equal => Some(Ok(())),
            Ordering::Greater => None,
        });
    }

    fn failed(player: &watch::Sender<Self>, play: u64, error: &UserMessage) {
        player.send_modify(|player| player.problem = Some(error.clone()));
        Self::judge(player, |intent| {
            (intent == play).then(|| Err(error.clone()))
        });
    }

    fn abandon(player: &watch::Sender<Self>, before: u64, reason: MessageCode) {
        Self::judge(player, |intent| {
            (intent < before).then(|| Err(reason.into()))
        });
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
        play: impl Future<Output = Result<PlayOutcome, UserMessage>>,
    ) -> Result<PlayOutcome, UserMessage> {
        let (done, started) = oneshot::channel();
        let ticket = PlayTicket::default();
        let mut request = 0;
        player.send_modify(|player| {
            player.settle(Err(MessageCode::PlaybackReplaced.into()));
            player.problem = None;
            player.requests += 1;
            request = player.requests;
            player.starting = Some(Starting {
                request,
                ticket: ticket.clone(),
                done,
            });
        });
        let _waiting = Waiting { player, request };
        let outcome = ticket.follow(play).await?;
        if !matches!(outcome, PlayOutcome::Started) {
            return Ok(outcome);
        }
        match tokio::time::timeout(START_LIMIT, started).await {
            Ok(Ok(result)) => result.map(|()| outcome),
            _ => Err(MessageCode::PlaybackNotStarted.into()),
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
    pub async fn wait_until_idle(&self) -> Result<PlayerStateEvent, UserMessage> {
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

    /// The music of this play intent was heard.
    pub(super) fn playback_started(&self, play: u64) {
        Player::started(&self.player, play);
    }

    /// Playback for this intent has failed. Other problems, such as those of
    /// an import, say nothing about it.
    pub(super) fn playback_failed(&self, play: u64, error: &UserMessage) {
        Player::failed(&self.player, play, error);
    }

    /// Nothing will play for requests from before this intent.
    pub(super) fn abandon_start(&self, before: u64, reason: MessageCode) {
        Player::abandon(&self.player, before, reason);
    }

    /// Playback starts in the background. This returns once it has, or fails
    /// with the reason it did not.
    pub async fn until_started(
        &self,
        play: impl Future<Output = Result<PlayOutcome, UserMessage>>,
    ) -> Result<PlayOutcome, UserMessage> {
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

    /// A request that begins this intent, and what has become of it.
    async fn begin(
        player: &watch::Sender<Player>,
        intent: u64,
        outcome: Result<PlayOutcome, UserMessage>,
    ) -> std::pin::Pin<Box<impl Future<Output = Result<PlayOutcome, UserMessage>> + '_>> {
        let play = async move {
            crate::playback::test_play_intent(intent);
            outcome
        };
        let mut request = Box::pin(Player::until_started(player, play));
        let soon = std::time::Duration::ZERO;
        let _ = tokio::time::timeout(soon, &mut request).await;
        request
    }

    #[tokio::test(start_paused = true)]
    async fn a_track_that_is_still_starting_is_not_finished() {
        let player = Player::watch();
        let finished = || player.borrow().is_finished();
        assert!(finished(), "nothing was played");

        let request = begin(&player, 1, Ok(PlayOutcome::Started)).await;
        Player::observe(&player, &report(None, false));
        assert!(!finished(), "still starting");
        Player::observe(&player, &AppEvent::OperationError("an import".into()));
        assert!(!finished(), "that was about something else");
        Player::observe(&player, &report(Some("a"), true));
        Player::started(&player, 1);
        assert!(!finished(), "playing");
        assert!(request.await.is_ok());
        Player::observe(&player, &report(None, false));
        assert!(finished(), "played to the end");

        let request = begin(&player, 2, Ok(PlayOutcome::Started)).await;
        assert!(!finished());
        drop(request);
        assert!(finished(), "nobody waits for it");
    }

    #[tokio::test(start_paused = true)]
    async fn only_reports_about_a_request_settle_it() {
        let player = Player::watch();
        let started = || Ok(PlayOutcome::Started);
        let waiting = || player.borrow().starting.is_some();

        // The queue before can go on to its next track, or fail to, while the
        // new one is prepared.
        let play = std::future::pending::<Result<PlayOutcome, UserMessage>>();
        let mut early = Box::pin(Player::until_started(&player, play));
        let soon = std::time::Duration::ZERO;
        assert!(tokio::time::timeout(soon, &mut early).await.is_err());
        Player::started(&player, 1);
        Player::abandon(&player, 2, MessageCode::PlaybackStopped);
        assert!(waiting());
        drop(early);

        let request = begin(&player, 3, started()).await;
        Player::observe(&player, &report(Some("b"), true));
        Player::started(&player, 1);
        Player::failed(&player, 1, &"the track before".into());
        // This stop was slow, and is older than the request.
        Player::abandon(&player, 2, MessageCode::PlaybackStopped);
        assert!(waiting());
        Player::failed(&player, 3, &"unavailable".into());
        assert_eq!(request.await.unwrap_err().message, "unavailable");

        let request = begin(&player, 4, started()).await;
        Player::abandon(&player, 5, MessageCode::PlaybackStopped);
        assert_eq!(
            request.await.unwrap_err().reason,
            MessageCode::PlaybackStopped
        );

        let request = begin(&player, 6, started()).await;
        Player::started(&player, 7);
        assert_eq!(
            request.await.unwrap_err().reason,
            MessageCode::PlaybackReplaced
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_that_is_replaced_has_not_started() {
        let player = Player::watch();
        let started = || Ok(PlayOutcome::Started);
        let first = begin(&player, 1, started()).await;
        let second = begin(&player, 2, Err("no such track".into())).await;
        assert_eq!(
            first.await.unwrap_err().reason,
            MessageCode::PlaybackReplaced
        );
        drop(second);

        // What becomes of the first one must not end the second one.
        let first = begin(&player, 3, started()).await;
        let second = begin(&player, 4, started()).await;
        drop(first);
        assert!(player.borrow().starting.is_some());
        Player::started(&player, 4);
        assert!(second.await.is_ok());
        let late = begin(&player, 5, started()).await.await;
        assert_eq!(late.unwrap_err().reason, MessageCode::PlaybackNotStarted);
    }
}
