use std::collections::VecDeque;

use super::{
    empty_event, ListeningFact, NeutralEvent, NeutralState, Place, PlayerStateEvent, RepeatMode,
    Snapshot,
};
use crate::message::{MessageCode, UserMessage};

fn duration_secs_ceil(duration_ms: Option<u32>) -> u64 {
    duration_ms
        .map(|value| u64::from(value).saturating_add(999) / 1000)
        .unwrap_or_default()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ReducerAction {
    Emit(PlayerStateEvent),
    Error(UserMessage),
    TrackCompleted(String),
    Advance,
    PreloadNext,
    Reload,
    Invalidate,
    Reconnect,
}

#[derive(Clone, Debug)]
struct LoadIntent {
    id: u64,
    uri: String,
    playing: bool,
    session_retried: bool,
}

// Allow isolated catalog gaps without walking an entire queue during an outage.
const MAX_SPOTIFY_FAILURES: u8 = 3;

pub(super) struct EventReducer {
    spotify_failures: u8,
    generation: u64,
    snapshot: Option<Snapshot>,
    queue_revision: u64,
    state: PlayerStateEvent,
    next_intent: u64,
    latest_intent: Option<u64>,
    /// The play intent that chose what is loaded, also after the queue has
    /// advanced by itself.
    play: u64,
    /// The last one of these that was heard.
    started: u64,
    preload_reserved: bool,
    pending: VecDeque<LoadIntent>,
    current: Option<(u64, LoadIntent)>,
    repeat: RepeatMode,
    play_threshold_percent: u8,
    previous_position_ms: u32,
    counted: bool,
    listening_uri: Option<String>,
    listening_track: Option<super::SnapshotTrack>,
    listening_generation: u64,
    played_ms: u64,
    last_progress_ms: u32,
    /// Whether this play skipped a part.
    skipped: bool,
    /// What another program played of the track that loads.
    resumed: Option<Place>,
    listening_facts: VecDeque<ListeningFact>,
    shuffle: bool,
}

impl Default for EventReducer {
    fn default() -> Self {
        Self {
            spotify_failures: 0,
            generation: 0,
            snapshot: None,
            queue_revision: 0,
            state: empty_event(false, false),
            next_intent: 0,
            latest_intent: None,
            play: 0,
            started: 0,
            preload_reserved: false,
            pending: VecDeque::new(),
            current: None,
            repeat: RepeatMode::Off,
            play_threshold_percent: 100,
            previous_position_ms: 0,
            counted: false,
            listening_uri: None,
            listening_track: None,
            listening_generation: 0,
            played_ms: 0,
            last_progress_ms: 0,
            skipped: false,
            resumed: None,
            listening_facts: VecDeque::new(),
            shuffle: false,
        }
    }
}

impl EventReducer {
    pub(super) fn activate(&mut self, generation: u64) {
        self.generation = generation;
        self.forget_loads();
        self.reset_playthrough();
        self.listening_facts.clear();
    }

    pub(super) fn recover(&mut self, generation: u64) {
        self.generation = generation;
        self.forget_loads();
        self.reset_listening();
        self.listening_facts.clear();
    }

    pub(super) fn set_snapshot(&mut self, snapshot: Option<Snapshot>) {
        if self.snapshot.is_some() || snapshot.is_some() {
            self.queue_changed();
        }
        self.snapshot = snapshot;
    }

    /// Every edit of the tracks or their order ends here.
    fn queue_changed(&mut self) {
        self.queue_revision = self.queue_revision.wrapping_add(1);
        self.state.queue_revision = self.queue_revision;
    }

    pub(super) fn queue(&self) -> super::PlayingQueue {
        super::PlayingQueue::new(self.queue_revision, self.snapshot.clone())
    }

    pub(super) fn exclude_matching(&mut self, excluded: &impl Fn(u64) -> bool) -> bool {
        let changed = self
            .snapshot
            .as_mut()
            .is_some_and(|snapshot| snapshot.exclude_matching(excluded));
        if changed {
            self.queue_changed();
            self.refresh_queue_position();
        }
        changed
    }

    pub(super) fn add(
        &mut self,
        tracks: Vec<super::SnapshotTrack>,
        permute: impl FnOnce(&mut [usize]),
    ) {
        if let Some(snapshot) = &mut self.snapshot {
            snapshot.add(tracks);
            self.queue_changed();
            self.refresh_queue_position();
            return;
        }
        let snapshot = Snapshot::new_with(tracks, None, self.shuffle, permute);
        self.set_snapshot(Some(snapshot));
        // Another app may be playing on the device that this one shows.
        if !self.state.external {
            self.stop();
        }
    }

    /// Stops at the current track and keeps the queue. Events of the load
    /// that was playing no longer apply.
    pub(super) fn stop(&mut self) {
        self.forget_loads();
        self.reset_playthrough();
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        self.state = PlayerStateEvent {
            queue_revision: self.queue_revision,
            stopped: true,
            ..PlayerStateEvent::active(
                snapshot.index,
                snapshot.len(),
                snapshot.current(),
                0,
                false,
                self.state.volume_supported,
                self.shuffle,
            )
        };
    }

    /// Forgets the queue too. Returns the state to publish.
    pub(super) fn clear(&mut self) -> PlayerStateEvent {
        self.forget_loads();
        self.reset_playthrough();
        self.set_snapshot(None);
        self.state = PlayerStateEvent {
            queue_revision: self.queue_revision,
            ..empty_event(false, self.shuffle)
        };
        self.state.clone()
    }

    fn forget_loads(&mut self) {
        self.spotify_failures = 0;
        self.pending.clear();
        self.current = None;
        self.latest_intent = None;
    }

    pub(super) fn snapshot_mut(&mut self) -> Option<&mut Snapshot> {
        self.snapshot.as_mut()
    }

    pub(super) fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()
    }

    pub(super) fn state(&self) -> &PlayerStateEvent {
        &self.state
    }

    pub(super) fn position_ms(&self) -> u32 {
        self.previous_position_ms
    }

    pub(super) fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    pub(super) fn shuffle(&self) -> bool {
        self.shuffle
    }

    pub(super) fn set_shuffle_with(&mut self, shuffle: bool, permute: impl FnOnce(&mut [usize])) {
        if self.shuffle == shuffle {
            return;
        }
        if let Some(snapshot) = &mut self.snapshot {
            snapshot.set_shuffle_with(shuffle, permute);
            self.queue_changed();
        }
        self.shuffle = shuffle;
        self.state.shuffle = shuffle;
        self.refresh_queue_position();
    }

    pub(super) fn refresh_queue_position(&mut self) {
        if let Some(snapshot) = &self.snapshot {
            if self.state.queue_index.is_some() {
                self.state.queue_index = Some(snapshot.index);
                self.state.queue_length = snapshot.len();
            }
        }
    }

    pub(super) fn set_repeat(&mut self, repeat: RepeatMode) {
        self.repeat = repeat;
    }

    pub(super) fn set_play_threshold_percent(&mut self, percent: u8) {
        self.play_threshold_percent = percent;
    }

    pub(super) fn take_listening_facts(&mut self) -> Vec<ListeningFact> {
        self.listening_facts.drain(..).collect()
    }

    // Librespot has one preload slot. Once the player asks for the next
    // track, protect that slot until the next real load, even across seeks.
    pub(super) fn accepts_hint(&self, uri: &str) -> bool {
        !self.preload_reserved
            && self
                .snapshot()
                .is_none_or(|s| s.identity_at(s.index).1 != uri)
            && self.state.uri.as_deref() != Some(uri)
            && !self.pending.iter().any(|intent| intent.uri == uri)
    }

    pub(super) fn queue_load(&mut self, uri: &str, playing: bool) {
        self.preload_reserved = false;
        self.state.stopped = false;
        self.reset_playthrough();
        self.next_intent = self.next_intent.wrapping_add(1);
        let intent = LoadIntent {
            id: self.next_intent,
            uri: uri.to_owned(),
            playing,
            session_retried: false,
        };
        self.latest_intent = Some(intent.id);
        self.pending.push_back(intent);
    }

    /// Queues a load that continues the current playthrough. It keeps the
    /// position for a retry, and does not count an already counted play again.
    pub(super) fn queue_resume(
        &mut self,
        uri: &str,
        playing: bool,
        position_ms: u32,
        counted: bool,
    ) {
        self.queue_load(uri, playing);
        self.previous_position_ms = position_ms;
        self.counted = counted;
    }

    pub(super) fn set_play(&mut self, intent: u64) {
        self.spotify_failures = 0;
        self.play = intent;
    }

    pub(super) fn play(&self) -> u64 {
        self.play
    }

    pub(super) fn started(&self) -> u64 {
        self.started
    }

    pub(super) fn queue_place(&mut self, uri: &str, place: Place) {
        self.queue_resume(uri, place.playing, place.position_ms, place.counted);
        self.resumed = (place != Place::START).then_some(place);
    }

    /// Whether it plays, or will as soon as it has loaded.
    pub(super) fn will_play(&self) -> bool {
        let loading = self.pending.back();
        loading.map_or(self.state.is_playing, |load| load.playing)
    }

    /// Where the current track is.
    pub(super) fn place(&self) -> Place {
        let loading = !self.pending.is_empty();
        // Other devices only report seconds.
        let position_ms = match self.previous_position_ms {
            exact if loading || u64::from(exact) / 1000 == self.state.elapsed => exact,
            _ => u32::try_from(self.state.elapsed * 1000).unwrap_or(u32::MAX),
        };
        // It may not have played since the last program handed it over.
        let (played_ms, skipped) = self
            .resumed
            .map_or((self.played_ms, self.skipped), |place| {
                (place.played_ms, place.skipped)
            });
        Place {
            playing: self.will_play(),
            position_ms,
            counted: self.counted,
            played_ms,
            skipped,
        }
    }

    pub(super) fn counted(&self) -> bool {
        self.counted
    }

    pub(super) fn session_retry(&self, event: &NeutralEvent) -> Option<(String, bool, u32)> {
        let NeutralEvent::Unavailable {
            generation,
            request_id,
            uri,
        } = event
        else {
            return None;
        };
        let intent = self.current_intent(*request_id, uri)?;
        if *generation != self.generation
            || intent.session_retried
            || self.snapshot.as_ref()?.current().uri != *uri
        {
            return None;
        }
        Some((uri.clone(), intent.playing, self.previous_position_ms))
    }

    pub(super) fn queue_session_retry(
        &mut self,
        event: &NeutralEvent,
    ) -> Option<(String, bool, u32)> {
        let retry = self.session_retry(event)?;
        let resumed = self.resumed;
        self.queue_resume(&retry.0, retry.1, retry.2, self.counted);
        self.resumed = resumed;
        self.pending.back_mut()?.session_retried = true;
        Some(retry)
    }

    pub(super) fn handle(&mut self, event: NeutralEvent) -> Vec<ReducerAction> {
        let mut actions = self.reduce(event);
        self.state.queue_revision = self.queue_revision;
        for action in &mut actions {
            if let ReducerAction::Emit(state) = action {
                state.queue_revision = self.queue_revision;
            }
        }
        actions
    }

    fn reduce(&mut self, event: NeutralEvent) -> Vec<ReducerAction> {
        if event.generation() != self.generation {
            return vec![];
        }
        match event {
            NeutralEvent::StateChanged { .. } => {
                if self.snapshot.is_some() && self.state.queue_index.is_some() {
                    vec![ReducerAction::Emit(self.state.clone())]
                } else {
                    vec![]
                }
            }
            // The device may still report the track it was playing.
            NeutralEvent::ConnectState { .. } if self.state.stopped => vec![],
            NeutralEvent::ConnectState { state, .. } => self.connect_state(state),
            NeutralEvent::Error { message, .. } | NeutralEvent::Refused { message, .. } => {
                vec![ReducerAction::Error(message)]
            }
            // Disconnected means the local player/event channel died, not that
            // the Spotify control session dropped. Rebuild active playback now;
            // leave idle playback invalid until it is used again.
            NeutralEvent::Disconnected { .. } => {
                if self.state.is_playing {
                    vec![ReducerAction::Invalidate, ReducerAction::Reconnect]
                } else {
                    vec![ReducerAction::Invalidate]
                }
            }
            NeutralEvent::RequestIdChanged { request_id, .. } => {
                if let Some(intent) = self.pending.pop_front() {
                    self.current = Some((request_id, intent));
                }
                vec![]
            }
            NeutralEvent::Loading {
                request_id,
                uri,
                position_ms,
                ..
            } => {
                let Some(intent) = self.current_intent(request_id, &uri) else {
                    return vec![];
                };
                self.emit_track(&uri, position_ms, intent.playing)
            }
            NeutralEvent::Playing {
                request_id,
                uri,
                position_ms,
                ..
            } => {
                if self.accepts(request_id, &uri) {
                    self.spotify_failures = 0;
                    self.track_event(&uri, position_ms, true)
                } else {
                    vec![]
                }
            }
            NeutralEvent::Paused {
                request_id,
                uri,
                position_ms,
                ..
            } => {
                if self.accepts(request_id, &uri) {
                    self.track_event(&uri, position_ms, false)
                } else {
                    vec![]
                }
            }
            NeutralEvent::Interrupted {
                request_id,
                uri,
                position_ms,
                ..
            } => {
                if !self.accepts(request_id, &uri) {
                    return vec![];
                }
                let mut actions = self.track_event(&uri, position_ms, false);
                actions.push(ReducerAction::Error(MessageCode::NoAudioDevice.into()));
                actions
            }
            NeutralEvent::PositionChanged {
                request_id,
                uri,
                position_ms,
                ..
            } => self.position_changed(request_id, &uri, position_ms),
            NeutralEvent::PreloadSuggested {
                request_id, uri, ..
            } => {
                if self.accepts(request_id, &uri) {
                    self.preload_reserved = true;
                    vec![ReducerAction::PreloadNext]
                } else {
                    vec![]
                }
            }
            NeutralEvent::Seeked {
                request_id,
                uri,
                position_ms,
                ..
            }
            | NeutralEvent::PositionCorrection {
                request_id,
                uri,
                position_ms,
                ..
            } => {
                if !self.accepts(request_id, &uri) {
                    return vec![];
                }
                self.previous_position_ms = position_ms;
                self.last_progress_ms = position_ms;
                self.state.elapsed = u64::from(position_ms) / 1000;
                if let Some(track) = self.listening_track_for(&uri) {
                    self.skipped = true;
                    self.listening_facts
                        .push_back(ListeningFact::Discontinuity {
                            generation: self.listening_generation,
                            track,
                        });
                }
                vec![ReducerAction::Emit(self.state.clone())]
            }
            NeutralEvent::Unavailable {
                request_id, uri, ..
            } => {
                if !self.accepts(request_id, &uri) {
                    return vec![];
                }
                if uri.starts_with("spotify:") {
                    self.spotify_failures += 1;
                    if self.spotify_failures >= MAX_SPOTIFY_FAILURES {
                        self.stop();
                        return vec![
                            ReducerAction::Emit(self.state.clone()),
                            ReducerAction::Error(MessageCode::SpotifyUnavailable.into()),
                        ];
                    }
                } else {
                    self.spotify_failures = 0;
                }
                let name = self
                    .track(&uri)
                    .map_or_else(|| uri.clone(), |track| track.name.clone());
                vec![
                    ReducerAction::Error(MessageCode::TrackUnavailable { name }.into()),
                    ReducerAction::Advance,
                ]
            }
            NeutralEvent::Stopped {
                request_id, uri, ..
            } => {
                if !self.accepts(request_id, &uri) {
                    return vec![];
                }
                self.state = empty_event(false, self.shuffle);
                self.set_snapshot(None);
                vec![ReducerAction::Emit(self.state.clone())]
            }
            NeutralEvent::EndOfTrack {
                request_id, uri, ..
            } => {
                if self.accepts(request_id, &uri) {
                    self.complete(uri)
                } else {
                    vec![]
                }
            }
            NeutralEvent::ConnectBoundary { uri, .. } => {
                if self
                    .snapshot
                    .as_ref()
                    .is_some_and(|snapshot| snapshot.current().uri == uri)
                {
                    self.complete(uri)
                } else {
                    vec![]
                }
            }
        }
    }

    fn current_intent(&self, request_id: u64, uri: &str) -> Option<LoadIntent> {
        match &self.current {
            Some((id, intent))
                if *id == request_id
                    && Some(intent.id) == self.latest_intent
                    && intent.uri == uri =>
            {
                Some(intent.clone())
            }
            _ => None,
        }
    }

    fn accepts(&self, request_id: u64, uri: &str) -> bool {
        self.current_intent(request_id, uri).is_some()
    }

    fn track(&self, uri: &str) -> Option<&super::SnapshotTrack> {
        let snapshot = self.snapshot.as_ref()?;
        snapshot
            .current()
            .uri
            .eq(uri)
            .then(|| snapshot.current())
            .or_else(|| {
                snapshot
                    .order
                    .iter()
                    .find(|&&index| snapshot.tracks.identity(index).1 == uri)
                    .map(|&index| snapshot.tracks.at(index))
            })
    }

    fn listening_track_for(&self, uri: &str) -> Option<super::SnapshotTrack> {
        self.listening_track
            .as_ref()
            .filter(|track| track.uri == uri)
            .cloned()
    }

    fn session_state(
        &self,
        uri: &str,
        position_ms: u32,
        playing: bool,
        volume_supported: bool,
    ) -> Option<PlayerStateEvent> {
        let snapshot = self.snapshot.as_ref()?;
        let index = snapshot.active_position(uri)?;
        Some(PlayerStateEvent::active(
            index,
            snapshot.len(),
            snapshot.track_at(index),
            u64::from(position_ms) / 1000,
            playing,
            volume_supported,
            self.shuffle,
        ))
    }

    fn emit_track(&mut self, uri: &str, position_ms: u32, playing: bool) -> Vec<ReducerAction> {
        let Some(event) = self.session_state(uri, position_ms, playing, true) else {
            return vec![ReducerAction::Error(
                format!("Playback returned a track outside the active queue: {uri}").into(),
            )];
        };
        self.previous_position_ms = position_ms;
        self.state = event;
        vec![ReducerAction::Emit(self.state.clone())]
    }

    fn track_event(&mut self, uri: &str, position_ms: u32, playing: bool) -> Vec<ReducerAction> {
        let mut actions = self.emit_track(uri, position_ms, playing);
        if !playing {
            return actions;
        }
        self.started = self.play;
        actions.extend(self.start_and_progress(uri, position_ms));
        actions
    }

    fn start_and_progress(&mut self, uri: &str, position_ms: u32) -> Vec<ReducerAction> {
        let Some(track) = self.track(uri).cloned() else {
            return vec![];
        };
        self.start_and_progress_track(track, position_ms)
    }

    fn start_and_progress_track(
        &mut self,
        track: super::SnapshotTrack,
        position_ms: u32,
    ) -> Vec<ReducerAction> {
        let uri = track.uri.clone();
        let actions = Vec::with_capacity(2);
        if self.listening_uri.as_deref() != Some(uri.as_str()) {
            self.reset_listening();
            self.listening_uri = Some(uri.clone());
            self.listening_generation = self.listening_generation.wrapping_add(1);
            self.played_ms = 0;
            self.last_progress_ms = position_ms;
            let generation = self.listening_generation;
            let track = track.clone();
            self.listening_facts.push_back(match self.resumed.take() {
                None => ListeningFact::Started { generation, track },
                Some(Place {
                    played_ms, skipped, ..
                }) => {
                    (self.played_ms, self.skipped) = (played_ms, skipped);
                    ListeningFact::Resumed {
                        generation,
                        track,
                        played_ms,
                        skipped,
                    }
                }
            });
        }
        self.listening_track = Some(track.clone());
        let delta = position_ms.saturating_sub(self.last_progress_ms);
        if position_ms < self.last_progress_ms || delta > 30_000 {
            self.last_progress_ms = position_ms;
            self.skipped = true;
            self.listening_facts
                .push_back(ListeningFact::Discontinuity {
                    generation: self.listening_generation,
                    track,
                });
        } else if delta > 0 {
            self.played_ms = self.played_ms.saturating_add(u64::from(delta));
            self.last_progress_ms = position_ms;
            self.listening_facts.push_back(ListeningFact::Forward {
                generation: self.listening_generation,
                track,
                played_ms: self.played_ms,
            });
        }
        actions
    }

    fn position_changed(
        &mut self,
        request_id: u64,
        uri: &str,
        position_ms: u32,
    ) -> Vec<ReducerAction> {
        if !self.accepts(request_id, uri) {
            return vec![];
        }
        let threshold_ms = self
            .track(uri)
            .map(|track| track.duration_secs * 1000 * u64::from(self.play_threshold_percent) / 100);
        let crossed = self.play_threshold_percent < 100
            && !self.counted
            && threshold_ms.is_some_and(|threshold| {
                u64::from(self.previous_position_ms) < threshold
                    && u64::from(position_ms) >= threshold
            });
        self.previous_position_ms = position_ms;
        self.state.elapsed = u64::from(position_ms) / 1000;
        let mut actions = vec![ReducerAction::Emit(self.state.clone())];
        if crossed {
            self.counted = true;
            actions.push(ReducerAction::TrackCompleted(uri.to_owned()));
        }
        if self.state.is_playing && self.listening_uri.is_some() {
            actions.extend(self.start_and_progress(uri, position_ms));
        }
        actions
    }

    fn complete(&mut self, uri: String) -> Vec<ReducerAction> {
        let mut actions = Vec::with_capacity(3);
        self.finish_listening();
        if !self.counted {
            self.counted = true;
            actions.push(ReducerAction::TrackCompleted(uri));
        }
        actions.push(match self.repeat {
            RepeatMode::Off | RepeatMode::All => ReducerAction::Advance,
            RepeatMode::One => ReducerAction::Reload,
        });
        actions
    }

    fn reset_playthrough(&mut self) {
        self.previous_position_ms = 0;
        self.counted = false;
        self.resumed = None;
        self.reset_listening();
    }

    fn reset_listening(&mut self) {
        self.listening_uri = None;
        self.listening_track = None;
        self.played_ms = 0;
        self.last_progress_ms = 0;
        self.skipped = false;
    }

    fn finish_listening(&mut self) {
        let Some(uri) = self.listening_uri.as_deref() else {
            return;
        };
        let Some(track) = self
            .listening_track
            .as_ref()
            .filter(|track| track.uri == uri)
            .cloned()
        else {
            return;
        };
        self.listening_facts.push_back(ListeningFact::Completed {
            generation: self.listening_generation,
            track,
        });
    }

    fn connect_state(&mut self, state: NeutralState) -> Vec<ReducerAction> {
        let changed_track = self.listening_uri.as_deref() != state.uri.as_deref();
        if changed_track && self.listening_uri.is_some() {
            self.reset_listening();
        }
        if state.external {
            let external_track = state.uri.as_ref().map(|uri| super::SnapshotTrack {
                id: 0,
                uri: uri.clone(),
                name: state.name.clone().unwrap_or_default(),
                art: state.art.clone().unwrap_or_default(),
                alb: state.alb.clone().unwrap_or_default(),
                duration_secs: duration_secs_ceil(state.duration_ms),
            });
            self.previous_position_ms = state.position_ms;
            self.state = PlayerStateEvent {
                queue_index: None,
                queue_length: 0,
                queue_revision: self.queue_revision,
                track_id: None,
                uri: state.uri,
                elapsed: u64::from(state.position_ms) / 1000,
                is_playing: state.is_playing,
                stopped: false,
                external: true,
                name: state.name,
                art: state.art,
                alb: state.alb,
                duration_secs: state.duration_ms.map(|value| u64::from(value) / 1000),
                volume_supported: state.volume_supported,
                shuffle: self.shuffle,
            };
            let mut actions = Vec::with_capacity(2);
            if self.state.is_playing {
                if let Some(track) = external_track {
                    actions.extend(self.start_and_progress_track(track, state.position_ms));
                }
            }
            actions.insert(0, ReducerAction::Emit(self.state.clone()));
            return actions;
        }
        let mut actions = Vec::with_capacity(3);
        let position_ms = state.position_ms;
        self.previous_position_ms = position_ms;
        let missing_uri = state.uri.clone();
        let Some(current) = self.current_state(state) else {
            return vec![ReducerAction::Error(
                format!(
                    "Playback returned a track outside the active queue: {}",
                    missing_uri.unwrap_or_default()
                )
                .into(),
            )];
        };
        self.state = current;
        if let Some(uri) = self.state.uri.clone().filter(|_| self.state.is_playing) {
            self.started = self.play;
            actions.extend(self.start_and_progress(&uri, position_ms));
        }
        actions.insert(0, ReducerAction::Emit(self.state.clone()));
        actions
    }

    fn current_state(&mut self, state: NeutralState) -> Option<PlayerStateEvent> {
        if let Some(uri) = state.uri {
            let event = self.session_state(
                &uri,
                state.position_ms,
                state.is_playing,
                state.volume_supported,
            )?;
            if let (Some(snapshot), Some(index)) = (&mut self.snapshot, event.queue_index) {
                snapshot.index = index;
            }
            Some(event)
        } else {
            Some(empty_event(false, self.shuffle))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::SnapshotTrack;

    fn track(id: u64) -> SnapshotTrack {
        SnapshotTrack {
            id,
            uri: format!("spotify:track:{id}"),
            name: format!("Track {id}"),
            art: "Artist".into(),
            alb: "Album".into(),
            duration_secs: 100,
        }
    }

    fn reducer() -> EventReducer {
        let mut reducer = EventReducer::default();
        reducer.activate(7);
        reducer.set_snapshot(Some(Snapshot::new(vec![track(1), track(2)], 0)));
        reducer
    }

    fn bind(reducer: &mut EventReducer, uri: &str, playing: bool, request_id: u64) {
        reducer.queue_load(uri, playing);
        reducer.handle(NeutralEvent::RequestIdChanged {
            generation: 7,
            request_id,
        });
    }

    fn emitted(actions: Vec<ReducerAction>) -> PlayerStateEvent {
        match actions.as_slice() {
            [ReducerAction::Emit(event)] => event.clone(),
            other => panic!("expected one emitted state, got {other:?}"),
        }
    }

    #[test]
    fn stale_generation_is_discarded() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 1);
        assert!(reducer
            .handle(NeutralEvent::Playing {
                generation: 6,
                request_id: 1,
                uri: "spotify:track:1".into(),
                position_ms: 1000,
            })
            .is_empty());
    }

    #[test]
    fn current_preload_suggestion_is_accepted() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 1);

        assert_eq!(
            reducer.handle(NeutralEvent::PreloadSuggested {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:1".into(),
            }),
            [ReducerAction::PreloadNext]
        );
        assert!(!reducer.accepts_hint("spotify:track:3"));
        reducer.queue_load("spotify:track:2", true);
        assert!(!reducer.accepts_hint("spotify:track:2"));
        assert!(reducer.accepts_hint("spotify:track:3"));
    }

    #[test]
    fn the_next_program_continues_the_same_play() {
        let event = |position_ms: u32| NeutralEvent::PositionChanged {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms,
        };
        let playing = |position_ms: u32| NeutralEvent::Playing {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms,
        };
        let mut first = reducer();
        bind(&mut first, "spotify:track:1", true, 1);
        first.handle(playing(0));
        first.handle(event(12_345));
        let place = first.place();
        let expected = Place {
            position_ms: 12_345,
            played_ms: 12_345,
            ..Place::START
        };
        assert_eq!(place, expected);

        let mut next = reducer();
        next.queue_place("spotify:track:1", place);
        assert_eq!(next.place(), place, "handed over again before it loaded");
        next.handle(NeutralEvent::RequestIdChanged {
            generation: 7,
            request_id: 1,
        });
        next.handle(playing(12_345));
        next.handle(event(13_345));
        assert!(matches!(
            next.take_listening_facts().as_slice(),
            [
                ListeningFact::Resumed {
                    played_ms: 12_345,
                    skipped: false,
                    ..
                },
                ListeningFact::Forward {
                    played_ms: 13_345,
                    ..
                },
            ]
        ));
    }

    #[test]
    fn late_events_do_not_restart_a_stopped_track() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 1);
        let playing = || NeutralEvent::Playing {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 1_234,
        };
        assert!(emitted(reducer.handle(playing())).is_playing);

        reducer.stop();
        let device = NeutralEvent::ConnectState {
            generation: 7,
            state: NeutralState {
                uri: Some("spotify:track:1".into()),
                is_playing: true,
                ..NeutralState::default()
            },
        };
        for late in [playing(), device] {
            assert!(reducer.handle(late).is_empty());
        }
        let published = reducer.handle(NeutralEvent::StateChanged { generation: 7 });
        let published = emitted(published);
        assert!(published.stopped && !published.is_playing);
        assert_eq!((published.track_id, published.elapsed), (Some(1), 0));
        assert_eq!(published.queue_revision, reducer.queue().revision());

        bind(&mut reducer, "spotify:track:1", true, 1);
        assert!(!emitted(reducer.handle(playing())).stopped);
    }

    #[test]
    fn exact_position_is_preserved() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 1);
        reducer.handle(NeutralEvent::Playing {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 1_234,
        });

        reducer.recover(8);

        assert_eq!(reducer.position_ms(), 1_234);
    }

    #[test]
    fn resuming_after_a_counted_play_does_not_count_it_again() {
        let mut reducer = reducer();
        reducer.set_play_threshold_percent(75);
        bind(&mut reducer, "spotify:track:1", true, 1);
        for position_ms in [74_000, 75_000] {
            reducer.handle(NeutralEvent::PositionChanged {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:1".into(),
                position_ms,
            });
        }
        assert!(reducer.counted());

        reducer.recover(8);
        let counted = reducer.counted();
        let position_ms = reducer.position_ms();
        reducer.activate(9);
        reducer.queue_resume("spotify:track:1", true, position_ms, counted);
        reducer.handle(NeutralEvent::RequestIdChanged {
            generation: 9,
            request_id: 2,
        });
        let retry = reducer.queue_session_retry(&NeutralEvent::Unavailable {
            generation: 9,
            request_id: 2,
            uri: "spotify:track:1".into(),
        });
        assert_eq!(retry, Some(("spotify:track:1".into(), true, 75_000)));

        assert_eq!(
            reducer.complete("spotify:track:1".into()),
            [ReducerAction::Advance]
        );
    }

    #[test]
    fn stale_preload_suggestions_are_discarded() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 1);

        for event in [
            NeutralEvent::PreloadSuggested {
                generation: 6,
                request_id: 1,
                uri: "spotify:track:1".into(),
            },
            NeutralEvent::PreloadSuggested {
                generation: 7,
                request_id: 2,
                uri: "spotify:track:1".into(),
            },
            NeutralEvent::PreloadSuggested {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:2".into(),
            },
        ] {
            assert!(reducer.handle(event).is_empty());
        }
    }

    #[test]
    fn stale_completion_events_are_discarded() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 1);

        assert!(reducer
            .handle(NeutralEvent::EndOfTrack {
                generation: 6,
                request_id: 1,
                uri: "spotify:track:1".into(),
            })
            .is_empty());
        assert!(reducer
            .handle(NeutralEvent::ConnectBoundary {
                generation: 6,
                uri: "spotify:track:1".into(),
            })
            .is_empty());
    }

    #[test]
    fn connect_boundary_completion_is_exhaustive_for_repeat_modes() {
        for (repeat, expected) in [
            (RepeatMode::Off, ReducerAction::Advance),
            (RepeatMode::All, ReducerAction::Advance),
            (RepeatMode::One, ReducerAction::Reload),
        ] {
            let mut reducer = reducer();
            reducer.set_repeat(repeat);
            assert_eq!(
                reducer.handle(NeutralEvent::ConnectBoundary {
                    generation: 7,
                    uri: "spotify:track:1".into(),
                }),
                [
                    ReducerAction::TrackCompleted("spotify:track:1".into()),
                    expected
                ]
            );
        }
    }

    #[test]
    fn delayed_connect_boundary_for_previous_track_is_discarded() {
        let mut reducer = reducer();
        reducer.snapshot_mut().unwrap().index = 1;

        assert!(reducer
            .handle(NeutralEvent::ConnectBoundary {
                generation: 7,
                uri: "spotify:track:1".into(),
            })
            .is_empty());
    }

    #[test]
    fn connect_advance_selects_future_duplicate_occurrence() {
        let mut reducer = reducer();
        reducer.set_snapshot(Some(Snapshot::new(vec![track(1), track(2), track(1)], 1)));

        reducer.handle(NeutralEvent::ConnectState {
            generation: 7,
            state: NeutralState {
                uri: Some("spotify:track:1".into()),
                position_ms: 0,
                is_playing: true,
                external: false,
                name: None,
                art: None,
                alb: None,
                duration_ms: None,
                volume_supported: true,
            },
        });

        assert_eq!(reducer.snapshot().unwrap().index, 2);
        assert_eq!(reducer.state().queue_index, Some(2));
        assert_eq!(reducer.state().queue_length, 3);
        assert_eq!(reducer.state().name.as_deref(), Some("Track 1"));
    }

    #[test]
    fn rapid_loads_discard_superseded_end_without_flicker_or_double_advance() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 1);
        reducer.snapshot_mut().unwrap().index = 1;
        reducer.queue_load("spotify:track:2", true);
        assert!(reducer
            .handle(NeutralEvent::EndOfTrack {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:1".into(),
            })
            .is_empty());
        reducer.handle(NeutralEvent::RequestIdChanged {
            generation: 7,
            request_id: 2,
        });
        let state = emitted(reducer.handle(NeutralEvent::Loading {
            generation: 7,
            request_id: 2,
            uri: "spotify:track:2".into(),
            position_ms: 0,
        }));
        assert_eq!(state.track_id, Some(2));
        assert!(reducer
            .handle(NeutralEvent::EndOfTrack {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:1".into(),
            })
            .is_empty());
    }

    #[test]
    fn unavailable_reports_error_then_advances() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 1);
        assert!(matches!(
            reducer
                .handle(NeutralEvent::Unavailable {
                    generation: 7,
                    request_id: 1,
                    uri: "spotify:track:1".into(),
                })
                .as_slice(),
            [ReducerAction::Error(_), ReducerAction::Advance]
        ));
    }

    #[test]
    fn consecutive_spotify_failures_stop_with_queue_intact() {
        let mut reducer = reducer();
        let failure = |request_id| NeutralEvent::Unavailable {
            generation: 7,
            request_id,
            uri: "spotify:track:1".into(),
        };
        for id in 1..=7 {
            bind(&mut reducer, "spotify:track:1", true, id);
            if id == 3 {
                reducer.set_play(2);
            }
            if id == 5 {
                reducer.handle(NeutralEvent::Playing {
                    generation: 7,
                    request_id: id,
                    uri: "spotify:track:1".into(),
                    position_ms: 0,
                });
            }
            assert!(reducer.handle(failure(id - 1)).is_empty());
            let actions = reducer.handle(failure(id));
            if id < 7 {
                assert!(actions.contains(&ReducerAction::Advance));
            } else {
                assert!(
                    matches!(actions.as_slice(), [ReducerAction::Emit(event), ReducerAction::Error(_)] if event.stopped)
                );
                assert_eq!(reducer.snapshot().unwrap().len(), 2);
                assert!(reducer.handle(failure(id)).is_empty());
            }
        }
    }

    #[test]
    fn interrupted_load_retries_same_track_once_and_rejects_stale_events() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", false, 1);
        reducer.handle(NeutralEvent::Loading {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 1250,
        });
        let failure = NeutralEvent::Unavailable {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
        };
        assert_eq!(
            reducer.queue_session_retry(&failure),
            Some(("spotify:track:1".into(), false, 1250))
        );
        assert_eq!(reducer.snapshot().unwrap().index, 0);
        assert!(reducer.queue_session_retry(&failure).is_none());
        assert!(reducer.handle(failure.clone()).is_empty());
        reducer.handle(NeutralEvent::RequestIdChanged {
            generation: 7,
            request_id: 2,
        });
        let second_failure = NeutralEvent::Unavailable {
            generation: 7,
            request_id: 2,
            uri: "spotify:track:1".into(),
        };
        assert!(reducer.queue_session_retry(&second_failure).is_none());
        assert!(matches!(
            reducer.handle(second_failure).as_slice(),
            [ReducerAction::Error(_), ReducerAction::Advance]
        ));

        bind(&mut reducer, "spotify:track:1", true, 3);
        let new_failure = NeutralEvent::Unavailable {
            generation: 7,
            request_id: 3,
            uri: "spotify:track:1".into(),
        };
        assert!(reducer.session_retry(&new_failure).is_some());
        reducer.queue_load("spotify:track:2", true);
        assert!(reducer.queue_session_retry(&new_failure).is_none());
        reducer.activate(8);
        assert!(reducer.queue_session_retry(&failure).is_none());
    }

    #[test]
    fn disconnect_while_playing_invalidates_and_reconnects() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 1);
        reducer.handle(NeutralEvent::Playing {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 1000,
        });
        assert!(matches!(
            reducer
                .handle(NeutralEvent::Disconnected { generation: 7 })
                .as_slice(),
            [ReducerAction::Invalidate, ReducerAction::Reconnect]
        ));
    }

    #[test]
    fn disconnect_while_idle_invalidates_silently() {
        let mut reducer = reducer();
        assert_eq!(
            reducer.handle(NeutralEvent::Disconnected { generation: 7 }),
            [ReducerAction::Invalidate]
        );
    }

    #[test]
    fn stopped_clears_player_state() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 1);
        reducer.handle(NeutralEvent::Playing {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 1000,
        });
        let state = emitted(reducer.handle(NeutralEvent::Stopped {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
        }));
        assert_eq!(state.track_id, None);
        assert!(!state.is_playing);
    }

    #[test]
    fn natural_advance_has_no_intermediate_empty_state() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 1);
        assert_eq!(
            reducer.handle(NeutralEvent::EndOfTrack {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:1".into(),
            }),
            [
                ReducerAction::TrackCompleted("spotify:track:1".into()),
                ReducerAction::Advance
            ]
        );
    }

    #[test]
    fn repeat_one_reloads_same_track_on_end() {
        let mut reducer = reducer();
        reducer.set_repeat(RepeatMode::One);
        bind(&mut reducer, "spotify:track:1", true, 1);
        for request_id in [1, 2] {
            assert_eq!(
                reducer.handle(NeutralEvent::EndOfTrack {
                    generation: 7,
                    request_id,
                    uri: "spotify:track:1".into(),
                }),
                [
                    ReducerAction::TrackCompleted("spotify:track:1".into()),
                    ReducerAction::Reload
                ]
            );
            if request_id == 1 {
                bind(&mut reducer, "spotify:track:1", true, 2);
            }
        }
    }

    #[test]
    fn unavailable_advances_under_repeat_one() {
        let mut reducer = reducer();
        reducer.set_repeat(RepeatMode::One);
        bind(&mut reducer, "spotify:track:1", true, 1);
        assert!(matches!(
            reducer
                .handle(NeutralEvent::Unavailable {
                    generation: 7,
                    request_id: 1,
                    uri: "spotify:track:1".into(),
                })
                .as_slice(),
            [ReducerAction::Error(_), ReducerAction::Advance]
        ));
    }

    #[test]
    fn file_events_bind_load_play_and_advance() {
        let mut reducer = reducer();
        reducer.snapshot_mut().unwrap().explicit_mut()[0].uri = "file:///tmp/song.mp3".into();
        bind(&mut reducer, "file:///tmp/song.mp3", true, 41);

        assert_eq!(
            emitted(reducer.handle(NeutralEvent::Loading {
                generation: 7,
                request_id: 41,
                uri: "file:///tmp/song.mp3".into(),
                position_ms: 0,
            }))
            .track_id,
            Some(1)
        );
        assert!(
            emitted(reducer.handle(NeutralEvent::Playing {
                generation: 7,
                request_id: 41,
                uri: "file:///tmp/song.mp3".into(),
                position_ms: 0,
            }))
            .is_playing
        );
        assert_eq!(
            reducer.handle(NeutralEvent::EndOfTrack {
                generation: 7,
                request_id: 41,
                uri: "file:///tmp/song.mp3".into(),
            }),
            [
                ReducerAction::TrackCompleted("file:///tmp/song.mp3".into()),
                ReducerAction::Advance
            ]
        );
    }

    #[test]
    fn file_end_reloads_under_repeat_one_and_second_request_is_accepted() {
        let mut reducer = reducer();
        reducer.snapshot_mut().unwrap().explicit_mut()[0].uri = "file:///tmp/song.mp3".into();
        reducer.set_repeat(RepeatMode::One);
        bind(&mut reducer, "file:///tmp/song.mp3", true, 42);

        assert_eq!(
            reducer.handle(NeutralEvent::EndOfTrack {
                generation: 7,
                request_id: 42,
                uri: "file:///tmp/song.mp3".into(),
            }),
            [
                ReducerAction::TrackCompleted("file:///tmp/song.mp3".into()),
                ReducerAction::Reload
            ]
        );
        bind(&mut reducer, "file:///tmp/song.mp3", true, 43);
        assert!(
            emitted(reducer.handle(NeutralEvent::Playing {
                generation: 7,
                request_id: 43,
                uri: "file:///tmp/song.mp3".into(),
                position_ms: 0,
            }))
            .is_playing
        );
        assert!(matches!(
            reducer
                .handle(NeutralEvent::Unavailable {
                    generation: 7,
                    request_id: 43,
                    uri: "file:///tmp/song.mp3".into(),
                })
                .as_slice(),
            [ReducerAction::Error(_), ReducerAction::Advance]
        ));
    }

    #[test]
    fn loading_preserves_requested_paused_intent() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", false, 1);
        let state = emitted(reducer.handle(NeutralEvent::Loading {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 2500,
        }));
        assert!(!state.is_playing);
        assert_eq!(state.elapsed, 2);
    }

    #[test]
    fn loading_does_not_emit_listening_facts_before_playback_begins() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 1);

        reducer.handle(NeutralEvent::Loading {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 0,
        });

        assert!(reducer.take_listening_facts().is_empty());
        reducer.handle(NeutralEvent::Playing {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 0,
        });
        assert!(matches!(
            reducer.take_listening_facts().as_slice(),
            [ListeningFact::Started { generation: 1, track }] if track.uri == "spotify:track:1"
        ));
        reducer.handle(NeutralEvent::Playing {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 1000,
        });
        assert!(matches!(
            reducer.take_listening_facts().as_slice(),
            [ListeningFact::Forward {
                generation: 1,
                track,
                played_ms: 1000,
            }] if track.uri == "spotify:track:1"
        ));
    }

    #[test]
    fn external_playback_emits_generation_scoped_listening_facts() {
        let mut reducer = reducer();
        let external = |position_ms| NeutralEvent::ConnectState {
            generation: 7,
            state: NeutralState {
                uri: Some("spotify:track:external".into()),
                position_ms,
                is_playing: true,
                external: true,
                name: Some("External Song".into()),
                art: Some("External Artist".into()),
                alb: Some("External Album".into()),
                duration_ms: Some(120_000),
                volume_supported: false,
            },
        };

        let state = emitted(reducer.handle(external(0)));
        assert!(state.external);
        assert!(matches!(
            reducer.take_listening_facts().as_slice(),
            [ListeningFact::Started { generation: 1, track }]
                if track.id == 0 && track.uri == "spotify:track:external"
        ));

        reducer.handle(external(30_000));
        assert!(matches!(
            reducer.take_listening_facts().as_slice(),
            [ListeningFact::Forward {
                generation: 1,
                played_ms: 30_000,
                ..
            }]
        ));

        reducer.handle(external(60_000));
        assert!(matches!(
            reducer.take_listening_facts().as_slice(),
            [ListeningFact::Forward {
                generation: 1,
                track,
                played_ms: 60_000,
            }] if track.uri == "spotify:track:external"
        ));

        reducer.handle(external(90_000));
        assert!(matches!(
            reducer.take_listening_facts().as_slice(),
            [ListeningFact::Forward {
                played_ms: 90_000,
                ..
            }]
        ));
    }

    #[test]
    fn external_duration_30_001ms_keeps_cumulative_forward_time() {
        let mut reducer = reducer();
        let external = |position_ms| NeutralEvent::ConnectState {
            generation: 7,
            state: NeutralState {
                uri: Some("spotify:track:external-short-edge".into()),
                position_ms,
                is_playing: true,
                external: true,
                name: Some("External Song".into()),
                art: Some("External Artist".into()),
                alb: Some("External Album".into()),
                duration_ms: Some(30_001),
                volume_supported: false,
            },
        };

        reducer.handle(external(0));
        reducer.take_listening_facts();
        reducer.handle(external(15_000));
        assert!(matches!(
            reducer.take_listening_facts().as_slice(),
            [ListeningFact::Forward {
                played_ms: 15_000,
                ..
            }]
        ));
        reducer.handle(external(16_000));
        assert!(matches!(
            reducer.take_listening_facts().as_slice(),
            [ListeningFact::Forward {
                track,
                played_ms: 16_000,
                ..
            }] if track.duration_secs == 31
        ));
    }

    #[test]
    fn switching_tracks_starts_a_new_listening_fact() {
        let mut reducer = reducer();
        reducer.handle(NeutralEvent::ConnectState {
            generation: 7,
            state: NeutralState {
                uri: Some("spotify:track:1".into()),
                position_ms: 0,
                is_playing: true,
                external: false,
                name: None,
                art: None,
                alb: None,
                duration_ms: None,
                volume_supported: true,
            },
        });
        reducer.take_listening_facts();

        reducer.handle(NeutralEvent::ConnectState {
            generation: 7,
            state: NeutralState {
                uri: Some("spotify:track:2".into()),
                position_ms: 0,
                is_playing: true,
                external: false,
                name: None,
                art: None,
                alb: None,
                duration_ms: None,
                volume_supported: true,
            },
        });
        assert!(matches!(
            reducer.take_listening_facts().as_slice(),
            [ListeningFact::Started { generation: 2, track }] if track.uri == "spotify:track:2"
        ));
    }

    #[test]
    fn listening_facts_accumulate_forward_time_once() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 1);
        reducer.handle(NeutralEvent::Playing {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 0,
        });
        assert!(matches!(
            reducer.take_listening_facts().as_slice(),
            [ListeningFact::Started { track, .. }] if track.uri == "spotify:track:1"
        ));

        for position_ms in [10_000, 20_000, 30_000, 40_000, 50_000] {
            reducer.handle(NeutralEvent::PositionChanged {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:1".into(),
                position_ms,
            });
        }
        let facts = reducer.take_listening_facts();
        assert_eq!(facts.len(), 5);
        assert!(matches!(
            facts.last(),
            Some(ListeningFact::Forward {
                track,
                played_ms: 50_000,
                ..
            }) if track.uri == "spotify:track:1"
        ));

        reducer.handle(NeutralEvent::PositionChanged {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 60_000,
        });
        assert!(matches!(
            reducer.take_listening_facts().as_slice(),
            [ListeningFact::Forward {
                played_ms: 60_000,
                ..
            }]
        ));
    }

    #[test]
    fn listening_seek_and_stale_events_are_generation_scoped() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 1);
        reducer.handle(NeutralEvent::Playing {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 0,
        });
        reducer.take_listening_facts();
        assert!(reducer
            .handle(NeutralEvent::PositionChanged {
                generation: 6,
                request_id: 1,
                uri: "spotify:track:1".into(),
                position_ms: 60_000,
            })
            .is_empty());
        assert!(reducer.take_listening_facts().is_empty());

        reducer.handle(NeutralEvent::Seeked {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 80_000,
        });
        reducer.handle(NeutralEvent::EndOfTrack {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
        });
        assert!(matches!(
            reducer.take_listening_facts().as_slice(),
            [
                ListeningFact::Discontinuity { generation: 1, .. },
                ListeningFact::Completed { generation: 1, .. },
            ]
        ));
    }

    #[test]
    fn listening_completion_and_repeat_use_separate_facts() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 1);
        reducer.handle(NeutralEvent::Playing {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 0,
        });
        reducer.take_listening_facts();
        reducer.handle(NeutralEvent::EndOfTrack {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
        });
        assert!(matches!(
            reducer.take_listening_facts().as_slice(),
            [ListeningFact::Completed { generation: 1, track }] if track.uri == "spotify:track:1"
        ));

        bind(&mut reducer, "spotify:track:1", true, 2);
        reducer.handle(NeutralEvent::Playing {
            generation: 7,
            request_id: 2,
            uri: "spotify:track:1".into(),
            position_ms: 0,
        });
        assert!(matches!(
            reducer.take_listening_facts().as_slice(),
            [ListeningFact::Started { generation: 2, track }] if track.uri == "spotify:track:1"
        ));
    }

    #[test]
    fn position_changed_ticks_without_changing_play_state() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 1);
        reducer.handle(NeutralEvent::Playing {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 0,
        });
        let state = emitted(reducer.handle(NeutralEvent::PositionChanged {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 3456,
        }));
        assert!(state.is_playing);
        assert_eq!(state.elapsed, 3);
    }

    #[test]
    fn every_position_event_converts_milliseconds_to_seconds() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 1);
        let events = [
            NeutralEvent::Loading {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:1".into(),
                position_ms: 9876,
            },
            NeutralEvent::Playing {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:1".into(),
                position_ms: 9876,
            },
            NeutralEvent::Paused {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:1".into(),
                position_ms: 9876,
            },
            NeutralEvent::PositionChanged {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:1".into(),
                position_ms: 9876,
            },
            NeutralEvent::Seeked {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:1".into(),
                position_ms: 9876,
            },
            NeutralEvent::PositionCorrection {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:1".into(),
                position_ms: 9876,
            },
        ];
        for event in events {
            assert_eq!(emitted(reducer.handle(event)).elapsed, 9);
        }
    }

    #[test]
    fn an_interruption_pauses_the_same_track_and_says_why() {
        let mut reducer = reducer();
        bind(&mut reducer, "spotify:track:1", true, 2);
        let interrupted = |request_id| NeutralEvent::Interrupted {
            generation: 7,
            request_id,
            uri: "spotify:track:1".into(),
            position_ms: 9_876,
        };

        assert!(reducer.handle(interrupted(1)).is_empty(), "an earlier load");
        let actions = reducer.handle(interrupted(2));
        let [ReducerAction::Emit(state), ReducerAction::Error(_)] = actions.as_slice() else {
            panic!("expected a state and an error, got {actions:?}");
        };
        assert_eq!((state.is_playing, state.elapsed), (false, 9));
        assert_eq!(reducer.snapshot().unwrap().index, 0);
    }

    #[test]
    fn organic_crossing_counts_once_and_completion_does_not_count_again() {
        let mut reducer = reducer();
        reducer.set_play_threshold_percent(75);
        bind(&mut reducer, "spotify:track:1", true, 1);
        reducer.handle(NeutralEvent::Playing {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 74_000,
        });

        assert!(matches!(
            reducer
                .handle(NeutralEvent::PositionChanged {
                    generation: 7,
                    request_id: 1,
                    uri: "spotify:track:1".into(),
                    position_ms: 75_000,
                })
                .as_slice(),
            [ReducerAction::Emit(_), ReducerAction::TrackCompleted(uri)] if uri == "spotify:track:1"
        ));
        assert!(matches!(
            reducer
                .handle(NeutralEvent::PositionChanged {
                    generation: 7,
                    request_id: 1,
                    uri: "spotify:track:1".into(),
                    position_ms: 90_000,
                })
                .as_slice(),
            [ReducerAction::Emit(_)]
        ));
        assert_eq!(
            reducer.handle(NeutralEvent::EndOfTrack {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:1".into(),
            }),
            [ReducerAction::Advance]
        );
    }

    #[test]
    fn connect_boundary_does_not_count_again_after_threshold_crossing() {
        let mut reducer = reducer();
        reducer.set_play_threshold_percent(75);
        bind(&mut reducer, "spotify:track:1", true, 1);
        assert!(matches!(
            reducer
                .handle(NeutralEvent::PositionChanged {
                    generation: 7,
                    request_id: 1,
                    uri: "spotify:track:1".into(),
                    position_ms: 75_000,
                })
                .as_slice(),
            [ReducerAction::Emit(_), ReducerAction::TrackCompleted(_)]
        ));

        assert_eq!(
            reducer.handle(NeutralEvent::ConnectBoundary {
                generation: 7,
                uri: "spotify:track:1".into(),
            }),
            [ReducerAction::Advance]
        );
    }

    #[test]
    fn seeks_and_corrections_do_not_count() {
        let mut reducer = reducer();
        reducer.set_play_threshold_percent(50);
        bind(&mut reducer, "spotify:track:1", true, 1);

        assert!(matches!(
            reducer
                .handle(NeutralEvent::Seeked {
                    generation: 7,
                    request_id: 1,
                    uri: "spotify:track:1".into(),
                    position_ms: 60_000,
                })
                .as_slice(),
            [ReducerAction::Emit(_)]
        ));
        assert!(matches!(
            reducer
                .handle(NeutralEvent::PositionChanged {
                    generation: 7,
                    request_id: 1,
                    uri: "spotify:track:1".into(),
                    position_ms: 61_000,
                })
                .as_slice(),
            [ReducerAction::Emit(_)]
        ));
        assert!(matches!(
            reducer
                .handle(NeutralEvent::PositionCorrection {
                    generation: 7,
                    request_id: 1,
                    uri: "spotify:track:1".into(),
                    position_ms: 40_000,
                })
                .as_slice(),
            [ReducerAction::Emit(_)]
        ));
        assert!(matches!(
            reducer
                .handle(NeutralEvent::PositionChanged {
                    generation: 7,
                    request_id: 1,
                    uri: "spotify:track:1".into(),
                    position_ms: 50_000,
                })
                .as_slice(),
            [ReducerAction::Emit(_), ReducerAction::TrackCompleted(_)]
        ));
        assert!(matches!(
            reducer
                .handle(NeutralEvent::PositionChanged {
                    generation: 7,
                    request_id: 1,
                    uri: "spotify:track:1".into(),
                    position_ms: 51_000,
                })
                .as_slice(),
            [ReducerAction::Emit(_)]
        ));
    }

    #[test]
    fn completion_counts_when_sparse_events_never_observe_threshold_crossing() {
        let mut reducer = reducer();
        reducer.set_play_threshold_percent(50);
        bind(&mut reducer, "spotify:track:1", true, 1);

        assert_eq!(
            reducer.handle(NeutralEvent::EndOfTrack {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:1".into(),
            }),
            [
                ReducerAction::TrackCompleted("spotify:track:1".into()),
                ReducerAction::Advance
            ]
        );
    }

    #[test]
    fn queued_skip_resets_crossing_and_does_not_count_skipped_track() {
        let mut reducer = reducer();
        reducer.set_play_threshold_percent(50);
        bind(&mut reducer, "spotify:track:1", true, 1);
        reducer.handle(NeutralEvent::PositionChanged {
            generation: 7,
            request_id: 1,
            uri: "spotify:track:1".into(),
            position_ms: 49_000,
        });
        reducer.snapshot_mut().unwrap().index = 1;
        bind(&mut reducer, "spotify:track:2", true, 2);

        assert!(reducer
            .handle(NeutralEvent::PositionChanged {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:1".into(),
                position_ms: 51_000,
            })
            .is_empty());
        assert!(matches!(
            reducer
                .handle(NeutralEvent::PositionChanged {
                    generation: 7,
                    request_id: 2,
                    uri: "spotify:track:2".into(),
                    position_ms: 51_000,
                })
                .as_slice(),
            [ReducerAction::Emit(_), ReducerAction::TrackCompleted(uri)] if uri == "spotify:track:2"
        ));
    }

    #[test]
    fn queued_skip_after_crossing_does_not_count_previous_track_again() {
        let mut reducer = reducer();
        reducer.set_play_threshold_percent(50);
        bind(&mut reducer, "spotify:track:1", true, 1);
        assert!(matches!(
            reducer
                .handle(NeutralEvent::PositionChanged {
                    generation: 7,
                    request_id: 1,
                    uri: "spotify:track:1".into(),
                    position_ms: 50_000,
                })
                .as_slice(),
            [ReducerAction::Emit(_), ReducerAction::TrackCompleted(_)]
        ));
        reducer.snapshot_mut().unwrap().index = 1;
        bind(&mut reducer, "spotify:track:2", true, 2);

        assert!(reducer
            .handle(NeutralEvent::PositionChanged {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:1".into(),
                position_ms: 60_000,
            })
            .is_empty());
    }

    #[test]
    fn repeat_one_counts_each_loaded_pass() {
        let mut reducer = reducer();
        reducer.set_play_threshold_percent(90);
        reducer.set_repeat(RepeatMode::One);

        for request_id in [1, 2] {
            bind(&mut reducer, "spotify:track:1", true, request_id);
            assert!(matches!(
                reducer
                    .handle(NeutralEvent::PositionChanged {
                        generation: 7,
                        request_id,
                        uri: "spotify:track:1".into(),
                        position_ms: 90_000,
                    })
                    .as_slice(),
                [ReducerAction::Emit(_), ReducerAction::TrackCompleted(_)]
            ));
            assert_eq!(
                reducer.handle(NeutralEvent::EndOfTrack {
                    generation: 7,
                    request_id,
                    uri: "spotify:track:1".into(),
                }),
                [ReducerAction::Reload]
            );
        }
    }

    #[test]
    fn stale_crossing_is_ignored_and_completion_fallback_remains_at_100_percent() {
        let mut reducer = reducer();
        reducer.set_play_threshold_percent(75);
        bind(&mut reducer, "spotify:track:1", true, 1);
        assert!(reducer
            .handle(NeutralEvent::PositionChanged {
                generation: 6,
                request_id: 1,
                uri: "spotify:track:1".into(),
                position_ms: 80_000,
            })
            .is_empty());

        reducer.set_play_threshold_percent(100);
        assert!(matches!(
            reducer
                .handle(NeutralEvent::PositionChanged {
                    generation: 7,
                    request_id: 1,
                    uri: "spotify:track:1".into(),
                    position_ms: 100_000,
                })
                .as_slice(),
            [ReducerAction::Emit(_)]
        ));
        assert_eq!(
            reducer.handle(NeutralEvent::EndOfTrack {
                generation: 7,
                request_id: 1,
                uri: "spotify:track:1".into(),
            }),
            [
                ReducerAction::TrackCompleted("spotify:track:1".into()),
                ReducerAction::Advance
            ]
        );
    }
}
