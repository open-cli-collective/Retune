//! What is playing, as last reported, for frontends that ask instead of
//! following the events.
use super::{AppEvent, Services};
use crate::{
    lastfm::importer::model::ImportApplyFinished,
    playback::{PlayOutcome, PlayerStateEvent},
};
use std::{future::Future, sync::Arc, time::Duration};
use tokio::sync::watch;

/// Spotify can need several seconds to connect and load a track.
const START_LIMIT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(crate) struct Player {
    state: PlayerStateEvent,
    /// The last problem since work began.
    problem: Option<String>,
    starting: Starting,
}

/// A play request reports nothing until its first track plays.
#[derive(Default)]
enum Starting {
    #[default]
    No,
    /// Reports can still be about what played before, which is this.
    Asked(PlayerStateEvent),
    /// The new queue has replaced the old one.
    Accepted,
}

impl Starting {
    fn is_over(&self, now: &PlayerStateEvent) -> bool {
        let place = |state: &PlayerStateEvent| (state.queue_revision, state.queue_index);
        now.is_playing
            && match self {
                Self::No | Self::Accepted => true,
                Self::Asked(before) => {
                    !before.is_playing
                        || before.uri != now.uri
                        || place(before) != place(now)
                        || now.elapsed < before.elapsed
                }
            }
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
                    if player.starting.is_over(state) {
                        player.starting = Starting::No;
                    }
                    player.state = state.clone();
                });
                return;
            }
            _ => return,
        };
        player.send_modify(|player| player.problem = Some(problem.clone()));
    }

    /// A problem leaves the failed track selected but not playing.
    fn is_finished(&self) -> bool {
        if self.problem.is_some() {
            return !self.state.is_playing;
        }
        matches!(self.starting, Starting::No) && (self.state.uri.is_none() || self.state.stopped)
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

    /// Playback starts in the background. This returns once it has, or fails
    /// with the reason it did not.
    pub async fn until_started(
        &self,
        play: impl Future<Output = Result<PlayOutcome, String>>,
    ) -> Result<PlayOutcome, String> {
        let set = |starting| {
            self.player.send_modify(|player| player.starting = starting);
        };
        self.player.send_modify(|player| {
            player.problem = None;
            player.starting = Starting::Asked(player.state.clone());
        });
        let outcome = play.await;
        if !matches!(outcome, Ok(PlayOutcome::Started)) {
            set(Starting::No);
            return outcome;
        }
        self.player.send_modify(|player| {
            if matches!(player.starting, Starting::Asked(_)) {
                player.starting = Starting::Accepted;
            }
        });
        let mut player = self.player.subscribe();
        let started =
            player.wait_for(|now| matches!(now.starting, Starting::No) || now.problem.is_some());
        let started = tokio::time::timeout(START_LIMIT, started)
            .await
            .map(|now| now.map(|now| now.problem.clone()));
        set(Starting::No);
        match started {
            Ok(Ok(None)) => outcome,
            Ok(Ok(Some(problem))) => Err(problem),
            _ => Err("Playback has not started.".into()),
        }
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

    #[test]
    fn a_track_that_is_still_starting_is_not_finished() {
        let player = Player::watch();
        let finished = || player.borrow().is_finished();
        assert!(finished(), "nothing was played");

        player.send_modify(|player| player.starting = Starting::Accepted);
        Player::observe(&player, &report(None, false));
        assert!(!finished(), "still starting");
        Player::observe(&player, &report(Some("a"), true));
        assert!(!finished(), "playing");
        Player::observe(&player, &report(None, false));
        assert!(finished(), "played to the end");

        player.send_modify(|player| player.starting = Starting::Accepted);
        Player::observe(&player, &AppEvent::OperationError("no device".into()));
        assert!(finished(), "never started");
    }

    #[test]
    fn the_track_before_does_not_count_as_started() {
        let player = Player::watch();
        let waiting = || !matches!(player.borrow().starting, Starting::No);
        Player::observe(&player, &report(Some("a"), true));
        player.send_modify(|player| player.starting = Starting::Asked(player.state.clone()));
        Player::observe(&player, &report(Some("a"), true));
        assert!(waiting(), "the position of the track before");
        Player::observe(&player, &report(Some("b"), true));
        assert!(!waiting());
    }
}
