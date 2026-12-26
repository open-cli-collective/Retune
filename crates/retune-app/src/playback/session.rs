//! Handing what is playing over to another program.
use super::LiveClient;
use super::{
    is_file_uri, play_outcome_from_error, LoadCause, NeutralEvent, PlayOutcome, Playback,
    PlaybackError, QueueTracks, Snapshot, SnapshotTrack,
};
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
    fn new(snapshot: &Snapshot, stopped: bool, place: Place) -> Self {
        let tracks = &snapshot.tracks;
        Self {
            tracks: (0..tracks.len()).map(|at| tracks.at(at).clone()).collect(),
            order: snapshot.order.to_vec(),
            index: snapshot.index,
            stopped,
            place,
        }
    }

    fn snapshot(self) -> Option<Snapshot> {
        let order = PlaybackOrder::from_positions(self.order, self.tracks.len())?;
        (self.index < order.len()).then(|| Snapshot {
            tracks: Arc::new(QueueTracks::from(self.tracks)),
            order,
            index: self.index,
        })
    }
}

impl Playback {
    /// Falls silent and returns what was playing. Another device keeps
    /// playing: only this program gives it up.
    pub async fn hand_over(
        &self,
        client: Option<&LiveClient>,
    ) -> Result<Option<PlaybackSession>, String> {
        let playing = {
            let state = self.state.lock().await;
            if state.reducer.snapshot().is_none() || state.reducer.state().external {
                return Ok(None);
            }
            state.reducer.will_play()
        };
        let here = self.plays_here().await;
        if here && playing {
            if let Err(error) = self.set_playing(client, false).await {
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
            PlaybackSession::new(snapshot, state.reducer.state().stopped, place)
        };
        if here {
            self.stop(client).await?;
        }
        Ok(Some(session))
    }

    async fn plays_here(&self) -> bool {
        let backend = self.backend.lock().await;
        backend.is_local() || self.state.lock().await.file.is_active()
    }

    /// Keeps a session from `hand_over` for `take_over`. Whatever is played
    /// before that replaces it.
    pub fn expect_session(&self, session: Option<PlaybackSession>) {
        let _pending = self.pending.lock().unwrap();
        *self.incoming.lock().unwrap() = session;
    }

    /// Stopping before the queue is here must not lose it.
    pub(super) fn stop_incoming(&self) -> bool {
        let _pending = self.pending.lock().unwrap();
        let mut incoming = self.incoming.lock().unwrap();
        incoming.as_mut().map(|left| left.stopped = true).is_some()
    }

    fn claim_session(&self) -> Option<(PlaybackSession, u64)> {
        let mut pending = self.pending.lock().unwrap();
        let session = self.incoming.lock().unwrap().take()?;
        Some((session, self.next_play_intent(&mut pending)))
    }

    /// Goes on with the expected session, if nothing newer was played.
    pub async fn take_over(&self, client: Option<Arc<LiveClient>>) -> Result<PlayOutcome, String> {
        let Some((session, intent)) = self.claim_session() else {
            return Ok(PlayOutcome::Started);
        };
        let (stopped, place) = (session.stopped, session.place);
        let snapshot = session.snapshot().ok_or("The queue is damaged.")?;
        let mut backend = self.backend.lock().await;
        if !self.is_current_play_intent(intent) {
            return Ok(PlayOutcome::Started);
        }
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
    use crate::playback::PlaybackBackend;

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
            player.expect_session(Some(left));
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
            player.expect_session(Some(left));
            assert!(player.take_over(None).await.is_err());
            assert!(player.hand_over(None).await.unwrap().is_none());
        }
    }

    #[tokio::test]
    async fn what_the_user_does_before_the_queue_is_here_wins() {
        let player = Playback::default();
        player.expect_session(Some(session(false, Place::START)));
        player.begin_play_intent();
        player.take_over(None).await.unwrap();
        assert!(player.hand_over(None).await.unwrap().is_none(), "played");

        player.expect_session(Some(session(false, Place::START)));
        player.stop(None).await.unwrap();
        player.take_over(None).await.unwrap();
        let kept = player.hand_over(None).await.unwrap().unwrap();
        assert!(kept.stopped && kept.tracks.len() == 4, "stopped");
    }
}
