//! Handing what is playing over to another program.
use super::LiveClient;
use super::{
    is_file_uri, play_outcome_from_error, step_index, LoadCause, NeutralEvent, PlayOutcome,
    Playback, PlaybackError, PlayerBackend, QueueTracks, Snapshot, SnapshotTrack,
};
use crate::message::UserMessage;
use retune_core::playback::PlaybackOrder;
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};

/// How long audio may take to report where it paused.
const PAUSE_LIMIT: Duration = Duration::from_secs(1);

/// The queue, and the place in it.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PlaybackSession {
    tracks: Vec<SnapshotTrack>,
    /// Positions in `tracks`, in the order they play.
    order: Vec<usize>,
    index: usize,
    stopped: bool,
    place: Place,
}

/// What another program left, until it is loaded here.
#[derive(Clone)]
pub(super) struct Incoming {
    pub(super) snapshot: Snapshot,
    stopped: bool,
    place: Place,
    /// Left to the next program. Only loaded here if that cannot start.
    leaving: bool,
}

impl Incoming {
    // These do what they would if the queue were loaded.

    pub(super) fn step(&mut self, direction: i8, wrap: bool) {
        let len = self.snapshot.len();
        match step_index(self.snapshot.index, len, direction, wrap) {
            Some(next) => {
                self.snapshot.index = next;
                (self.stopped, self.place) = (false, Place::START);
            }
            None => self.stop(),
        }
    }

    fn stop(&mut self) {
        self.stopped = true;
        self.place = Place {
            playing: false,
            ..Place::START
        };
    }

    pub(super) fn set_playing(&mut self, playing: Option<bool>) {
        let playing = playing.unwrap_or(self.stopped || !self.place.playing);
        self.place.playing = playing;
        self.stopped &= !playing;
    }
}

/// Where a track goes on.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(super) struct Place {
    pub(super) playing: bool,
    pub(super) position_ms: u32,
    /// This play is in the play count already.
    pub(super) counted: bool,
    /// What Last.fm needs to judge the whole play, not only its rest.
    pub(super) played_ms: u64,
    pub(super) skipped: bool,
}

impl Place {
    pub(super) const START: Self = Self {
        playing: true,
        position_ms: 0,
        counted: false,
        played_ms: 0,
        skipped: false,
    };
}

impl PlaybackSession {
    fn new(left: &Incoming) -> Self {
        let Snapshot {
            tracks,
            order,
            index,
        } = &left.snapshot;
        Self {
            tracks: (0..tracks.len()).map(|at| tracks.at(at).clone()).collect(),
            order: order.to_vec(),
            index: *index,
            stopped: left.stopped,
            place: left.place,
        }
    }

    /// None if it is damaged.
    fn incoming(self) -> Option<Incoming> {
        let order = PlaybackOrder::from_positions(self.order, self.tracks.len())?;
        (self.index < order.len()).then(|| Incoming {
            snapshot: Snapshot {
                tracks: Arc::new(QueueTracks::from(self.tracks)),
                order,
                index: self.index,
            },
            stopped: self.stopped,
            place: self.place,
            leaving: false,
        })
    }
}

impl Playback {
    /// Falls silent and returns what was playing. Another device keeps
    /// playing: only this program gives it up. After `keep`, `take_over` goes on
    /// with it here.
    pub async fn hand_over(
        &self,
        client: Option<&LiveClient>,
    ) -> Result<Option<PlaybackSession>, UserMessage> {
        // Until the end, so that nothing else loads or takes over meanwhile.
        let mut backend = self.backend.lock().await;
        let mut left = None;
        if !self.edit_incoming(|incoming| {
            incoming.leaving = true;
            left = Some(incoming.clone());
        }) {
            left = self.give_up(&mut backend, client).await?;
            let mut pending = self.pending.lock().unwrap();
            // What waits for its turn must not play after this.
            self.next_play_intent(&mut pending);
            self.incoming.lock().unwrap().clone_from(&left);
        }
        drop(backend);
        Ok(left.as_ref().map(PlaybackSession::new))
    }

    /// The next program could not start, so what was left to it stays here.
    pub fn keep(&self) {
        self.edit_incoming(|left| left.leaving = false);
    }

    async fn give_up(
        &self,
        backend: &mut PlayerBackend,
        client: Option<&LiveClient>,
    ) -> Result<Option<Incoming>, UserMessage> {
        let (playing, here) = {
            let state = self.state.lock().await;
            if state.reducer.snapshot().is_none() || state.reducer.state().external {
                return Ok(None);
            }
            let here = backend.is_local() || state.file.is_active();
            (state.reducer.will_play(), here)
        };
        if here && playing {
            if let Err(error) = self.set_playing_locked(backend, client, false).await {
                log::warn!("Could not pause before the handover: {error}");
            }
            // The exact position arrives as an event.
            let paused = async {
                while self.state.lock().await.reducer.state().is_playing {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            let _ = tokio::time::timeout(PAUSE_LIMIT, paused).await;
        }
        let session = {
            let state = self.state.lock().await;
            let Some(snapshot) = state.reducer.snapshot() else {
                return Ok(None);
            };
            let place = Place {
                playing,
                ..state.reducer.place()
            };
            Incoming {
                snapshot: snapshot.clone(),
                stopped: state.reducer.state().stopped,
                place,
                leaving: true,
            }
        };
        if here {
            self.stop_locked(backend, client).await?;
        }
        Ok(Some(session))
    }

    /// Keeps what another program left for `take_over`. Whatever is played
    /// before that replaces it.
    pub fn expect_session(&self, session: PlaybackSession) -> Result<(), UserMessage> {
        let incoming = session.incoming().ok_or("The queue is damaged.")?;
        let _pending = self.pending.lock().unwrap();
        *self.incoming.lock().unwrap() = Some(incoming);
        Ok(())
    }

    /// Returns whether there is one. If not, it may be in the reducer as soon
    /// as the backend can be locked.
    pub(super) fn edit_incoming(&self, edit: impl FnOnce(&mut Incoming)) -> bool {
        let _pending = self.pending.lock().unwrap();
        let mut incoming = self.incoming.lock().unwrap();
        incoming.as_mut().map(edit).is_some()
    }

    /// Stopping before the queue is here must not lose it.
    pub(super) fn stop_incoming(&self) -> bool {
        self.edit_incoming(Incoming::stop)
    }

    fn claim_incoming(&self) -> Option<(Incoming, u64)> {
        let mut pending = self.pending.lock().unwrap();
        let left = self
            .incoming
            .lock()
            .unwrap()
            .take_if(|left| !left.leaving)?;
        Some((left, self.next_play_intent(&mut pending)))
    }

    /// Goes on with the expected session, if nothing newer was played.
    pub async fn take_over(
        &self,
        client: Option<Arc<LiveClient>>,
    ) -> Result<PlayOutcome, UserMessage> {
        let mut backend = self.backend.lock().await;
        let Some((left, intent)) = self.claim_incoming() else {
            return Ok(PlayOutcome::Started);
        };
        let Incoming {
            snapshot,
            stopped,
            place,
            leaving: _,
        } = left;
        let on_device =
            !self.local_requested() && !is_file_uri(&snapshot.current().uri) && !place.playing;
        let mut state = self.state.lock().await;
        state.reducer.set_snapshot(Some(snapshot));
        // Another device cannot load a track without playing it.
        if stopped || on_device {
            state.reducer.stop();
            let _ = self.events.send(NeutralEvent::StateChanged {
                generation: state.generation,
            });
            return Ok(PlayOutcome::Started);
        }
        drop(state);
        let loaded = self
            .load_current_at(&mut backend, client, LoadCause::Manual, intent, place)
            .await;
        if loaded.is_err() {
            // Play then tries again.
            self.state.lock().await.reducer.stop();
        }
        loaded
            .map(|()| PlayOutcome::Started)
            .or_else(|error: PlaybackError| play_outcome_from_error(error, intent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::{PlaybackBackend, RepeatMode};

    fn session(stopped: bool, place: Place) -> PlaybackSession {
        let track = |id: u64| SnapshotTrack {
            id,
            uri: format!("spotify:track:{id}"),
            name: format!("Song {id}"),
            art: String::new(),
            alb: String::new(),
            duration_secs: 200,
        };
        PlaybackSession {
            tracks: (0..4).map(track).collect(),
            order: vec![2, 0, 3],
            index: 1,
            stopped,
            place,
        }
    }

    fn saved(session: &PlaybackSession) -> serde_json::Value {
        serde_json::to_value(session).unwrap()
    }

    #[tokio::test]
    async fn a_queue_survives_the_handover_even_if_it_cannot_play() {
        let place = Place {
            position_ms: 90_500,
            ..Place::START
        };
        for stopped in [true, false] {
            let left: PlaybackSession =
                serde_json::from_value(saved(&session(stopped, place))).unwrap();
            let player = Playback::default();
            player.expect_session(left).unwrap();
            // Switching again at once leaves it to the next one as it is.
            let next = player.hand_over(None).await.unwrap().unwrap();
            assert_eq!(saved(&next), saved(&session(stopped, place)));
            // Starting up goes on, but no longer plays what the next one has.
            player.take_over(None).await.unwrap();
            assert_eq!(player.queue().await.len(), 0);
            player.keep();
            // Changing where Spotify plays is not something newer to play.
            player.set_requested_backend(PlaybackBackend::Local);
            // There is no Spotify session to play with.
            assert_eq!(player.take_over(None).await.is_ok(), stopped);
            let again = player.hand_over(None).await.unwrap().unwrap();
            let expected = session(
                true,
                Place {
                    playing: false,
                    ..Place::START
                },
            );
            assert_eq!(saved(&again), saved(&expected));
        }
    }

    #[tokio::test]
    async fn a_damaged_queue_is_refused() {
        for (order, index) in [(vec![0, 0], 0), (vec![4], 0), (vec![0, 1], 2), (vec![], 0)] {
            let mut left = session(true, Place::START);
            (left.order, left.index) = (order, index);
            let player = Playback::default();
            assert!(player.expect_session(left).is_err());
            assert!(player.hand_over(None).await.unwrap().is_none());
        }
    }

    #[tokio::test]
    async fn what_the_user_does_before_the_queue_is_here_wins() {
        let player = Playback::default();
        let left = session(false, Place::START);
        player.expect_session(left).unwrap();
        player.begin_play_intent();
        player.take_over(None).await.unwrap();
        assert!(player.hand_over(None).await.unwrap().is_none(), "played");

        let left = session(false, Place::START);
        player.expect_session(left).unwrap();
        player.stop(None).await.unwrap();
        player.take_over(None).await.unwrap();
        let kept = player.hand_over(None).await.unwrap().unwrap();
        assert!(kept.stopped && kept.tracks.len() == 4, "stopped");
    }

    #[tokio::test]
    async fn transport_before_the_queue_is_here_reaches_it() {
        let track = |left: &PlaybackSession| left.order[left.index];
        for (direction, expected) in [(1, 3), (-1, 2)] {
            let player = Playback::default();
            let place = Place {
                position_ms: 90_500,
                ..Place::START
            };
            player.expect_session(session(true, place)).unwrap();
            match direction {
                1 => player.next(None).await.unwrap(),
                _ => player.prev(None).await.unwrap(),
            };
            assert!(player.play_queued(None, 0, 0).await.is_err());
            let left = player.hand_over(None).await.unwrap().unwrap();
            assert_eq!(track(&left), expected);
            assert_eq!((left.stopped, left.place), (false, Place::START));
        }

        // The last track, without and with repeat.
        for (repeat, expected) in [(RepeatMode::Off, (3, true)), (RepeatMode::All, (2, false))] {
            let player = Playback::default();
            player.state.lock().await.reducer.set_repeat(repeat);
            player.expect_session(session(false, Place::START)).unwrap();
            player.next(None).await.unwrap();
            player.next(None).await.unwrap();
            let left = player.hand_over(None).await.unwrap().unwrap();
            assert_eq!((track(&left), left.stopped), expected);
        }

        let player = Playback::default();
        let place = Place {
            position_ms: 90_500,
            counted: true,
            played_ms: 90_500,
            ..Place::START
        };
        player.expect_session(session(false, place)).unwrap();
        player.stop(None).await.unwrap();
        player.set_playing(None, true).await.unwrap();
        let left = player.hand_over(None).await.unwrap().unwrap();
        assert_eq!((left.stopped, left.place), (false, Place::START));

        let player = Playback::default();
        player.expect_session(session(false, Place::START)).unwrap();
        player.set_playing(None, false).await.unwrap();
        let left = player.hand_over(None).await.unwrap().unwrap();
        assert!(!left.place.playing && !left.stopped);
        player.toggle(None).await.unwrap();
        let left = player.hand_over(None).await.unwrap().unwrap();
        assert_eq!((track(&left), left.place), (0, Place::START));
    }

    #[tokio::test]
    async fn changes_before_the_queue_is_here_reach_it() {
        let player = Playback::default();
        let left = session(true, Place::START);
        let added = SnapshotTrack {
            id: 9,
            ..left.tracks[0].clone()
        };
        player.expect_session(left).unwrap();
        player.add_tracks(vec![added]).await;
        player.exclude_track(3).await;
        player.take_over(None).await.unwrap();
        assert_eq!(player.test_queue_ids().await, [2, 0, 9]);
    }
}
