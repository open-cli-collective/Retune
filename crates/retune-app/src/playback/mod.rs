mod audio_cache;
mod audio_quality;
mod connect;
mod effects;
pub use effects::{PlaybackDurableEffect, PlaybackEffects, PlaybackWorker};
mod file;
mod local;
pub(crate) use local::is_refusal;
mod output;
mod pending;
pub use pending::{PendingRetry, PlayRequest, PlaylistRevision, QueueRequest};
mod preferences;
pub use preferences::TransportPreference;
mod preload;
pub use preload::PreloadRequest;
mod queue;
mod requests;
pub use requests::{PlaybackRequests, PlaybackSources};
mod reducer;
mod session;
use crate::message::{MessageCode, UserMessage};
pub use audio_cache::AudioCacheUsage;
pub use queue::{PlayingQueue, QueueTracks};
use retune_core::playback::PlaybackOrder;
pub use retune_core::playback::{SessionState as PlayerStateEvent, SnapshotTrack};
use session::Place;
pub use session::PlaybackSession;

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use connect::ConnectBackend;
use file::FileEngine;
use local::LocalBackend;
use rand::seq::SliceRandom;
use reducer::{EventReducer, ReducerAction};
use retune_spotify::client::{HttpTransport, SpotifyClient};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

type LiveClient = SpotifyClient<HttpTransport>;
type ProviderResolver = dyn Fn() -> Result<Arc<LiveClient>, UserMessage> + Send + Sync;
type EffectSink = dyn Fn(PlaybackEffect) + Send + Sync;

const RECONNECT_DELAYS: &[u64] = &[0, 1, 2, 4, 8, 15, 30];

#[derive(
    Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum PlaybackBackend {
    Connect,
    #[default]
    Local,
}

#[derive(
    Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

impl RepeatMode {
    fn wraps(self) -> bool {
        match self {
            Self::Off | Self::One => false,
            Self::All => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PlaybackAuthorizationReason {
    Missing,
    Rejected,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackAuthorizationPrompt {
    reason: PlaybackAuthorizationReason,
    message: String,
    target_track_id: u64,
    target_track_uri: String,
    #[serde(skip)]
    intent: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PlayOutcome {
    Connect,
    Started,
    PlaybackAuthorizationRequired(PlaybackAuthorizationPrompt),
}

#[derive(Clone, Debug)]
pub enum PlaybackEffect {
    PlayerState {
        state: PlayerStateEvent,
        /// The last play intent whose music was heard.
        started: u64,
    },
    OperationError {
        message: UserMessage,
        /// The play intent that chose what is loaded.
        play: u64,
    },
    OperationRecovered,
    ConnectionRefresh,
    AuthorizationRequired(PlaybackAuthorizationPrompt),
    Persist(PlaybackDurableEffect),
}

#[derive(Debug)]
pub(super) enum PlaybackError {
    AuthorizationRequired {
        reason: PlaybackAuthorizationReason,
        target_track_id: Option<u64>,
        target_track_uri: Option<String>,
    },
    Message(UserMessage),
}

impl PlaybackError {
    fn authorization(reason: PlaybackAuthorizationReason) -> Self {
        Self::AuthorizationRequired {
            reason,
            target_track_id: None,
            target_track_uri: None,
        }
    }

    fn with_target(self, target_track_id: u64, target_track_uri: &str) -> Self {
        match self {
            Self::AuthorizationRequired { reason, .. } => Self::AuthorizationRequired {
                reason,
                target_track_id: Some(target_track_id),
                target_track_uri: Some(target_track_uri.into()),
            },
            error => error,
        }
    }

    fn into_prompt(
        self,
        fallback_target_track_id: u64,
        fallback_target_track_uri: &str,
        intent: u64,
    ) -> Option<PlaybackAuthorizationPrompt> {
        match self {
            Self::AuthorizationRequired {
                reason,
                target_track_id,
                target_track_uri,
            } => Some(PlaybackAuthorizationPrompt {
                reason,
                message: UserMessage::from(reason).message,
                target_track_id: target_track_id.unwrap_or(fallback_target_track_id),
                target_track_uri: target_track_uri
                    .or_else(|| {
                        (!fallback_target_track_uri.is_empty())
                            .then(|| fallback_target_track_uri.into())
                    })
                    .expect("authorization prompts carry a target URI"),
                intent,
            }),
            Self::Message(_) => None,
        }
    }
}

impl std::fmt::Display for PlaybackError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AuthorizationRequired { reason, .. } => UserMessage::from(*reason).fmt(formatter),
            Self::Message(message) => message.fmt(formatter),
        }
    }
}

impl From<PlaybackAuthorizationReason> for UserMessage {
    fn from(reason: PlaybackAuthorizationReason) -> Self {
        match reason {
            PlaybackAuthorizationReason::Missing => MessageCode::PlaybackNotAuthorized,
            PlaybackAuthorizationReason::Rejected => MessageCode::PlaybackRejected,
        }
        .into()
    }
}

impl From<UserMessage> for PlaybackError {
    fn from(message: UserMessage) -> Self {
        Self::Message(message)
    }
}

impl From<MessageCode> for PlaybackError {
    fn from(code: MessageCode) -> Self {
        Self::Message(code.into())
    }
}

impl From<PlaybackError> for UserMessage {
    fn from(error: PlaybackError) -> Self {
        match error {
            PlaybackError::AuthorizationRequired { reason, .. } => reason.into(),
            PlaybackError::Message(message) => message,
        }
    }
}

#[derive(Clone, Copy)]
pub struct AudioSettings {
    pub bitrate: u16,
    pub normalize: bool,
    pub gapless: bool,
    /// Size limit of the built-in player's audio cache.
    pub cache_gb: u16,
}

#[derive(Clone, Debug)]
pub enum ListeningFact {
    Started {
        generation: u64,
        track: SnapshotTrack,
    },
    /// Another program played the beginning.
    Resumed {
        generation: u64,
        track: SnapshotTrack,
        played_ms: u64,
        skipped: bool,
    },
    Forward {
        generation: u64,
        track: SnapshotTrack,
        played_ms: u64,
    },
    Discontinuity {
        generation: u64,
        track: SnapshotTrack,
    },
    Completed {
        generation: u64,
        track: SnapshotTrack,
    },
}

#[derive(Clone, Debug)]
pub(super) struct Snapshot {
    tracks: Arc<QueueTracks>,
    order: PlaybackOrder,
    index: usize,
}

impl Snapshot {
    #[cfg(test)]
    fn explicit_mut(&mut self) -> &mut Vec<SnapshotTrack> {
        Arc::get_mut(&mut self.tracks).unwrap().explicit_mut()
    }

    #[cfg(test)]
    fn new(tracks: Vec<SnapshotTrack>, index: usize) -> Self {
        Self::from_queue(tracks.into(), index)
    }

    fn from_queue(tracks: QueueTracks, index: usize) -> Self {
        Self {
            order: PlaybackOrder::canonical(tracks.len()),
            tracks: Arc::new(tracks),
            index,
        }
    }

    fn new_with(
        tracks: impl Into<QueueTracks>,
        index: Option<usize>,
        shuffle: bool,
        permute: impl FnOnce(&mut [usize]),
    ) -> Self {
        let mut snapshot = Self::from_queue(tracks.into(), index.unwrap_or(0));
        if shuffle && index.is_none() {
            snapshot.order.permute_from(0, permute);
        } else if shuffle {
            snapshot.set_shuffle_with(true, permute);
        }
        snapshot
    }

    fn current(&self) -> &SnapshotTrack {
        self.track_at(self.index)
    }

    fn identity_at(&self, index: usize) -> (u64, &str) {
        self.tracks.identity(self.order[index])
    }

    fn track_at(&self, index: usize) -> &SnapshotTrack {
        self.tracks.at(self.order[index])
    }

    fn len(&self) -> usize {
        self.order.len()
    }

    fn uri_at(&self, index: usize) -> &str {
        self.tracks.identity(self.order[index]).1
    }

    fn into_segment(mut self, range: std::ops::Range<usize>) -> Self {
        debug_assert!(range.contains(&self.index));
        self.order.restrict(range.clone());
        self.index -= range.start;
        self
    }

    #[cfg(test)]
    fn active_tracks(&self) -> Vec<SnapshotTrack> {
        self.order
            .iter()
            .map(|&index| self.tracks.at(index).clone())
            .collect()
    }

    fn active_position(&self, uri: &str) -> Option<usize> {
        if self.current().uri == uri {
            return Some(self.index);
        }
        self.order[self.index + 1..]
            .iter()
            .position(|&index| self.tracks.identity(index).1 == uri)
            .map(|offset| self.index + 1 + offset)
            .or_else(|| {
                self.order[..self.index]
                    .iter()
                    .position(|&index| self.tracks.identity(index).1 == uri)
            })
    }

    fn set_shuffle_with(&mut self, shuffle: bool, permute: impl FnOnce(&mut [usize])) {
        if shuffle {
            self.order.permute_from(self.index + 1, permute);
        } else {
            self.index = self.order.restore(self.index, self.tracks.len());
        }
    }

    fn add(&mut self, tracks: Vec<SnapshotTrack>) {
        let start = self.tracks.len();
        self.tracks = Arc::new(self.tracks.extended(tracks));
        self.order.extend(start..self.tracks.len());
    }

    fn has_next(&self) -> bool {
        self.index + 1 < self.len()
    }

    #[cfg(test)]
    fn exclude(&mut self, id: u64) -> bool {
        self.exclude_matching(&|candidate| candidate == id)
    }

    fn exclude_matching(&mut self, excluded: &impl Fn(u64) -> bool) -> bool {
        let current = self.order[self.index];
        if !self
            .order
            .remove_matching(|index| index != current && excluded(self.tracks.identity(index).0))
        {
            return false;
        }
        self.index = self
            .order
            .iter()
            .position(|&index| index == current)
            .expect("current track is retained");
        true
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct NeutralState {
    uri: Option<String>,
    position_ms: u32,
    is_playing: bool,
    external: bool,
    name: Option<String>,
    art: Option<String>,
    alb: Option<String>,
    duration_ms: Option<u32>,
    volume_supported: bool,
}

#[derive(Clone, Debug)]
pub(super) enum NeutralEvent {
    /// Publishes the current state, in order with transport events.
    StateChanged {
        generation: u64,
    },
    ConnectState {
        generation: u64,
        state: NeutralState,
    },
    RequestIdChanged {
        generation: u64,
        request_id: u64,
    },
    Loading {
        generation: u64,
        request_id: u64,
        uri: String,
        position_ms: u32,
    },
    Playing {
        generation: u64,
        request_id: u64,
        uri: String,
        position_ms: u32,
    },
    Paused {
        generation: u64,
        request_id: u64,
        uri: String,
        position_ms: u32,
    },
    /// Playback paused by itself because no audio device can be used.
    Interrupted {
        generation: u64,
        request_id: u64,
        uri: String,
        position_ms: u32,
    },
    PositionChanged {
        generation: u64,
        request_id: u64,
        uri: String,
        position_ms: u32,
    },
    Seeked {
        generation: u64,
        request_id: u64,
        uri: String,
        position_ms: u32,
    },
    PositionCorrection {
        generation: u64,
        request_id: u64,
        uri: String,
        position_ms: u32,
    },
    Unavailable {
        generation: u64,
        request_id: u64,
        uri: String,
    },
    Stopped {
        generation: u64,
        request_id: u64,
        uri: String,
    },
    PreloadSuggested {
        generation: u64,
        request_id: u64,
        uri: String,
    },
    EndOfTrack {
        generation: u64,
        request_id: u64,
        uri: String,
    },
    ConnectBoundary {
        generation: u64,
        uri: String,
    },
    Error {
        generation: u64,
        message: UserMessage,
    },
    /// Nothing was loaded for this play intent. What plays goes on.
    Refused {
        generation: u64,
        play: u64,
        message: UserMessage,
    },
    Disconnected {
        generation: u64,
    },
}

impl NeutralEvent {
    fn generation(&self) -> u64 {
        match self {
            Self::StateChanged { generation }
            | Self::ConnectState { generation, .. }
            | Self::RequestIdChanged { generation, .. }
            | Self::Loading { generation, .. }
            | Self::Playing { generation, .. }
            | Self::Paused { generation, .. }
            | Self::Interrupted { generation, .. }
            | Self::PositionChanged { generation, .. }
            | Self::Seeked { generation, .. }
            | Self::PositionCorrection { generation, .. }
            | Self::Unavailable { generation, .. }
            | Self::Stopped { generation, .. }
            | Self::PreloadSuggested { generation, .. }
            | Self::EndOfTrack { generation, .. }
            | Self::ConnectBoundary { generation, .. }
            | Self::Error { generation, .. }
            | Self::Refused { generation, .. }
            | Self::Disconnected { generation } => *generation,
        }
    }
}

#[derive(Clone, Copy)]
enum LoadCause {
    Manual,
    Automatic,
}

enum PreloadHint<'a> {
    Track(&'a str),
    Step { current_id: u64, direction: i8 },
}

impl<'a> PreloadHint<'a> {
    fn target(self, reducer: &'a EventReducer) -> Option<&'a str> {
        match self {
            Self::Track(uri) => Some(uri),
            Self::Step {
                current_id,
                direction,
            } => {
                let snapshot = reducer.snapshot()?;
                if snapshot.identity_at(snapshot.index).0 != current_id {
                    return None;
                }
                let next = step_index(
                    snapshot.index,
                    snapshot.len(),
                    direction,
                    direction > 0 && reducer.repeat().wraps(),
                )?;
                Some(snapshot.identity_at(next).1)
            }
        }
    }
}

enum PlayerBackend {
    Connect(ConnectBackend),
    Local(LocalBackend),
}

impl PlayerBackend {
    fn is_local(&self) -> bool {
        matches!(self, Self::Local(_))
    }

    async fn play(
        &mut self,
        client: Arc<LiveClient>,
        snapshot: Snapshot,
        repeat: RepeatMode,
        cause: LoadCause,
        place: Place,
    ) -> Result<(), UserMessage> {
        match self {
            Self::Connect(backend) => {
                backend.play(Arc::clone(&client), snapshot, repeat).await?;
                match place.position_ms / 1000 {
                    0 => Ok(()),
                    seconds => backend.seek(&client, seconds.into()).await,
                }
            }
            Self::Local(backend) => backend.play(snapshot, place.playing, place.position_ms, cause),
        }
    }

    fn preload(&self, uri: &str) -> Result<bool, UserMessage> {
        match self {
            Self::Connect(_) => Ok(false),
            Self::Local(backend) => backend.preload(uri),
        }
    }

    async fn toggle(&mut self, client: &LiveClient) -> Result<(), UserMessage> {
        match self {
            Self::Connect(backend) => backend.toggle(client).await,
            Self::Local(backend) => backend.toggle(),
        }
    }

    async fn set_playing(&mut self, client: &LiveClient, playing: bool) -> Result<(), UserMessage> {
        match self {
            Self::Connect(backend) => backend.set_playing(client, playing).await,
            Self::Local(backend) => backend.set_playing(playing),
        }
    }

    async fn step(&mut self, client: &LiveClient, direction: i8) -> Result<(), UserMessage> {
        match self {
            Self::Connect(backend) => backend.step(client, direction).await,
            Self::Local(backend) => {
                backend.stop(LoadCause::Manual);
                Ok(())
            }
        }
    }

    async fn seek(&mut self, client: &LiveClient, seconds: u64) -> Result<(), UserMessage> {
        match self {
            Self::Connect(backend) => backend.seek(client, seconds).await,
            Self::Local(backend) => backend.seek(seconds),
        }
    }

    async fn set_volume(&mut self, client: &LiveClient, volume: u8) -> Result<(), UserMessage> {
        match self {
            Self::Connect(backend) => backend.set_volume(client, volume).await,
            Self::Local(backend) => backend.set_volume(volume),
        }
    }

    async fn set_repeat(
        &mut self,
        client: Option<&LiveClient>,
        repeat: RepeatMode,
    ) -> Result<(), UserMessage> {
        match (self, client) {
            (Self::Connect(backend), Some(client)) => {
                backend.set_repeat_state(client, repeat).await
            }
            _ => Ok(()),
        }
    }

    async fn set_shuffle_snapshot(&mut self, snapshot: Option<Snapshot>, repeat: RepeatMode) {
        if let (Self::Connect(backend), Some(snapshot)) = (self, snapshot) {
            backend.update_snapshot(snapshot, repeat).await;
        }
    }

    async fn stop(
        &mut self,
        client: Option<&LiveClient>,
        cause: LoadCause,
    ) -> Result<(), UserMessage> {
        match self {
            Self::Connect(backend) => backend.stop(client).await,
            Self::Local(backend) => {
                backend.stop(cause);
                Ok(())
            }
        }
    }
}

struct ControllerState {
    file: FileEngine,
    generation: u64,
    reducer: EventReducer,
    volume: u8,
    load_intent: u64,
}

impl ControllerState {
    fn begin_load(&mut self, cause: LoadCause, intent: u64) {
        self.load_intent = intent;
        // A queue that advances may do so while a newer play is prepared.
        if matches!(cause, LoadCause::Manual) {
            self.reducer.set_play(intent);
        }
    }

    /// Whether transport commands have a track to act on.
    fn is_loaded(&self) -> bool {
        self.reducer.snapshot().is_some() && !self.reducer.state().stopped
    }

    /// What a recreated Spotify player should continue with. Files play in
    /// their own engine, so the next command loads its track instead.
    fn spotify_resume_point(&self) -> Option<(Snapshot, bool, u32, bool)> {
        let snapshot = self.reducer.snapshot()?;
        if self.reducer.state().stopped || is_file_uri(&snapshot.current().uri) {
            return None;
        }
        Some((
            snapshot.clone(),
            self.reducer.state().is_playing,
            self.reducer.position_ms(),
            self.reducer.counted(),
        ))
    }
}

tokio::task_local! {
    static TICKET: PlayTicket;
}

/// Learns which play intent the work of a request begins.
#[derive(Clone, Debug, Default)]
pub(crate) struct PlayTicket(Arc<AtomicU64>);

impl PlayTicket {
    pub(crate) async fn follow<T>(&self, work: impl std::future::Future<Output = T>) -> T {
        TICKET.scope(self.clone(), work).await
    }

    /// None until the work has got that far.
    pub(crate) fn intent(&self) -> Option<u64> {
        match self.0.load(Ordering::Acquire) {
            0 => None,
            intent => Some(intent),
        }
    }

    fn begin(&self, intent: u64) {
        self.0.store(intent, Ordering::Release);
    }
}

#[cfg(test)]
pub(crate) fn test_play_intent(intent: u64) {
    TICKET.with(|ticket| ticket.begin(intent));
}

pub struct Playback {
    state: tokio::sync::Mutex<ControllerState>,
    backend: tokio::sync::Mutex<PlayerBackend>,
    events: mpsc::UnboundedSender<NeutralEvent>,
    receiver: Mutex<Option<mpsc::UnboundedReceiver<NeutralEvent>>>,
    audio_cache: audio_cache::AudioCacheStore,
    audio: Mutex<AudioSettings>,
    /// Bumped under the backend lock when a session still being prepared
    /// without that lock would hold old settings or a cleared cache.
    audio_revision: AtomicU64,
    local_requested: AtomicBool,
    local_active: AtomicBool,
    backend_intent: AtomicU64,
    play_intent: AtomicU64,
    pending: Mutex<Option<pending::Pending>>,
    /// What another frontend left, until it is loaded or something newer plays.
    /// Only changes with `pending` locked.
    incoming: Mutex<Option<session::Incoming>>,
}

impl Default for Playback {
    fn default() -> Self {
        Self::new(
            RepeatMode::Off,
            false,
            62,
            100,
            AudioSettings {
                bitrate: 320,
                normalize: false,
                gapless: true,
                cache_gb: 2,
            },
            None,
        )
    }
}

impl Playback {
    async fn commit_if_generation<T>(
        &self,
        generation: u64,
        commit: impl FnOnce(&mut ControllerState) -> T,
    ) -> Option<T> {
        let mut state = self.state.lock().await;
        (state.generation == generation).then(|| commit(&mut state))
    }

    pub fn new(
        repeat: RepeatMode,
        shuffle: bool,
        volume: u8,
        play_threshold_percent: u8,
        audio: AudioSettings,
        cache_dir: Option<PathBuf>,
    ) -> Self {
        let (events, receiver) = mpsc::unbounded_channel();
        let generation = 1;
        let mut reducer = EventReducer::default();
        reducer.activate(generation);
        reducer.set_repeat(repeat);
        reducer.set_shuffle_with(shuffle, |suffix| suffix.shuffle(&mut rand::rng()));
        reducer.set_play_threshold_percent(play_threshold_percent);
        Self {
            state: tokio::sync::Mutex::new(ControllerState {
                file: FileEngine::new(events.clone(), generation, volume),
                generation,
                reducer,
                volume,
                load_intent: 0,
            }),
            backend: tokio::sync::Mutex::new(PlayerBackend::Connect(ConnectBackend::new(
                events.clone(),
                generation,
            ))),
            events,
            receiver: Mutex::new(Some(receiver)),
            audio_cache: audio_cache::AudioCacheStore::new(cache_dir),
            audio: Mutex::new(audio),
            audio_revision: AtomicU64::new(0),
            local_requested: AtomicBool::new(false),
            local_active: AtomicBool::new(false),
            backend_intent: AtomicU64::new(0),
            play_intent: AtomicU64::new(0),
            pending: Mutex::default(),
            incoming: Mutex::default(),
        }
    }

    pub fn set_requested_backend(&self, backend: PlaybackBackend) -> u64 {
        // What another frontend left can play on either.
        self.next_play_intent(&mut self.pending.lock().unwrap());
        let local = match backend {
            PlaybackBackend::Connect => false,
            PlaybackBackend::Local => true,
        };
        self.local_requested.store(local, Ordering::Relaxed);
        self.backend_intent
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1)
    }

    pub fn begin_play_intent(&self) -> u64 {
        let mut pending = self.pending.lock().unwrap();
        let left = self.incoming.lock().unwrap().take();
        let intent = self.next_play_intent(&mut pending);
        let _ = TICKET.try_with(|ticket| ticket.begin(intent));
        drop(pending);
        drop(left);
        intent
    }

    fn next_play_intent(&self, pending: &mut Option<pending::Pending>) -> u64 {
        *pending = None;
        self.play_intent
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1)
    }

    fn current_play_intent(&self) -> u64 {
        self.play_intent.load(Ordering::Acquire)
    }

    fn is_current_play_intent(&self, intent: u64) -> bool {
        self.current_play_intent() == intent
    }

    fn local_requested(&self) -> bool {
        self.local_requested.load(Ordering::Relaxed)
    }

    /// Waits for a command that is starting a session with the old settings, so
    /// the caller sees it as active. Returns whether the cache limit went down.
    pub async fn set_audio(&self, audio: AudioSettings) -> bool {
        let _backend = self.backend.lock().await;
        let mut current = self.audio.lock().expect("audio settings mutex poisoned");
        let lowered = audio.cache_gb < current.cache_gb;
        *current = audio;
        self.audio_revision.fetch_add(1, Ordering::AcqRel);
        lowered
    }

    /// `bitrate` is the streaming quality that other qualities are told from.
    pub async fn audio_cache_usage(&self, bitrate: u16) -> Result<AudioCacheUsage, UserMessage> {
        if !audio_quality::is_supported(bitrate) {
            return Err("Unsupported streaming quality".into());
        }
        self.audio_cache.usage(bitrate).await.map_err(|error| {
            MessageCode::AudioCacheNotMeasured
                .saying(format!("Could not measure the audio cache: {error}"))
        })
    }

    /// Clears the cache, or only files not played at `bitrate`, without
    /// interrupting playback. Returns what remains. `saved_bitrate` is read once
    /// earlier work is done, to refuse deleting files for a quality chosen since.
    pub async fn clear_audio_cache(
        &self,
        bitrate: u16,
        only_other_qualities: bool,
        saved_bitrate: impl Fn() -> u16,
    ) -> Result<AudioCacheUsage, UserMessage> {
        let (live, turn) = {
            let backend = self.backend.lock().await;
            let live = match &*backend {
                PlayerBackend::Local(local) => local.audio_cache(),
                PlayerBackend::Connect(_) => None,
            };
            // Reserved before the backend is released, so that a session starting
            // next opens the cache after it has been cleared.
            let turn = self.audio_cache.reserve_turn().await;
            self.audio_revision.fetch_add(1, Ordering::AcqRel);
            (live, turn)
        };
        let turn = turn.await;
        if only_other_qualities && saved_bitrate() != bitrate {
            return Err(MessageCode::StreamingQualityChanged.into());
        }
        let qualities = self.audio_cache.qualities();
        turn.run(move |dir| {
            let known = qualities.known();
            let is_other = |file| known.is_other_quality(file, bitrate);
            audio_cache::clear(dir, live.as_ref(), |file| {
                !only_other_qualities || file.is_some_and(is_other)
            })?;
            audio_cache::usage(dir, is_other)
        })
        .await
        .map(Option::unwrap_or_default)
        .map_err(|error| {
            MessageCode::AudioCacheNotCleared
                .saying(format!("Could not clear the audio cache: {error}"))
        })
    }

    /// Applies a lowered limit when no session has already done so by opening
    /// the cache. A second limiter would desynchronize the live session's.
    pub async fn trim_audio_cache(&self) {
        let backend = self.backend.lock().await;
        if matches!(&*backend, PlayerBackend::Local(local) if local.audio_cache().is_some()) {
            return;
        }
        let turn = self.audio_cache.reserve_turn().await;
        drop(backend);
        let turn = turn.await;
        let limit_gb = self
            .audio
            .lock()
            .expect("audio settings mutex poisoned")
            .cache_gb;
        let qualities = self.audio_cache.qualities();
        if let Err(error) = turn
            .run(move |dir| {
                // Dropped here, as freeing a large index is slow.
                drop(audio_cache::open(dir, limit_gb, &qualities));
                Ok(())
            })
            .await
        {
            log::warn!("Could not trim the audio cache: {error}");
        }
    }

    pub async fn set_play_threshold_percent(&self, percent: u8) {
        self.state
            .lock()
            .await
            .reducer
            .set_play_threshold_percent(percent);
    }

    #[cfg(test)]
    pub(crate) async fn set_test_queue(&self, tracks: QueueTracks) {
        self.state
            .lock()
            .await
            .reducer
            .set_snapshot(Some(Snapshot::from_queue(tracks, 0)));
    }

    #[cfg(test)]
    pub(crate) async fn test_queue_ids(&self) -> Vec<u64> {
        self.state
            .lock()
            .await
            .reducer
            .snapshot()
            .unwrap()
            .active_tracks()
            .into_iter()
            .map(|t| t.id)
            .collect()
    }

    pub async fn exclude_track(&self, id: u64) {
        self.exclude_tracks(&[id]).await;
    }

    pub async fn exclude_tracks(&self, ids: &[u64]) {
        if ids.is_empty() {
            return;
        }
        let excluded = excluded_ids(ids);
        let mut backend = self.backend.lock().await;
        let mut state = self.state.lock().await;
        if let Some(snapshot) = self
            .pending
            .lock()
            .unwrap()
            .as_mut()
            .and_then(pending::Pending::snapshot_mut)
        {
            snapshot.exclude_matching(&excluded);
        }
        self.edit_incoming(|left| {
            left.snapshot.exclude_matching(&excluded);
        });
        if !state.reducer.exclude_matching(&excluded) {
            return;
        }
        // Serialize publication with pending transport events. Read the latest
        // session when the event is handled so a queued tick cannot rewind it.
        let _ = self.events.send(NeutralEvent::StateChanged {
            generation: state.generation,
        });
        let snapshot = state.reducer.snapshot().cloned();
        let repeat = state.reducer.repeat();
        drop(state);
        backend.set_shuffle_snapshot(snapshot, repeat).await;
    }

    /// Adds tracks to the end of the queue, also with shuffle on. Without a
    /// queue they become one that waits at its first track.
    pub async fn add_tracks(&self, tracks: Vec<SnapshotTrack>) {
        if tracks.is_empty() {
            return;
        }
        let mut backend = self.backend.lock().await;
        let mut state = self.state.lock().await;
        let waiting = {
            let mut pending = self.pending.lock().unwrap();
            let snapshot = pending.as_mut().and_then(pending::Pending::snapshot_mut);
            snapshot
                .map(|snapshot| snapshot.add(tracks.clone()))
                .is_some()
        };
        if self.edit_incoming(|left| left.snapshot.add(tracks.clone())) {
            return;
        }
        // The request that waits brings its own queue.
        if waiting && state.reducer.snapshot().is_none() {
            return;
        }
        state
            .reducer
            .add(tracks, |rows| rows.shuffle(&mut rand::rng()));
        let _ = self.events.send(NeutralEvent::StateChanged {
            generation: state.generation,
        });
        let snapshot = state.reducer.snapshot().cloned();
        let repeat = state.reducer.repeat();
        drop(state);
        backend.set_shuffle_snapshot(snapshot, repeat).await;
    }

    /// Take the single event receiver synchronously. The host chooses the
    /// executor and owns the task handle, even during synchronous startup.
    pub fn listen(
        self: &Arc<Self>,
        resolve_provider: impl Fn() -> Result<Arc<LiveClient>, UserMessage> + Send + Sync + 'static,
        on_effect: impl Fn(PlaybackEffect) + Send + Sync + 'static,
    ) -> impl std::future::Future<Output = ()> + Send + 'static {
        let mut receiver = self
            .receiver
            .lock()
            .expect("playback receiver mutex poisoned")
            .take()
            .expect("playback event loop starts once");
        let playback = Arc::clone(self);
        let resolve_provider: Arc<ProviderResolver> = Arc::new(resolve_provider);
        let on_effect: Arc<EffectSink> = Arc::new(on_effect);
        async move {
            while let Some(event) = receiver.recv().await {
                playback
                    .handle_event(event, &resolve_provider, &on_effect)
                    .await;
            }
        }
    }

    #[cfg(test)]
    pub async fn play(
        &self,
        client: Option<Arc<LiveClient>>,
        tracks: Vec<SnapshotTrack>,
        index: usize,
    ) -> Result<PlayOutcome, UserMessage> {
        let intent = self.begin_play_intent();
        self.play_for_intent(client, tracks, Some(index), intent)
            .await
    }

    pub async fn play_for_intent(
        &self,
        client: Option<Arc<LiveClient>>,
        tracks: impl Into<QueueTracks>,
        index: Option<usize>,
        intent: u64,
    ) -> Result<PlayOutcome, UserMessage> {
        let tracks = tracks.into();
        let i = index.unwrap_or(0);
        let (target_track_id, target_track_uri) = if i < tracks.len() {
            let (id, uri) = tracks.identity(i);
            (id, uri.to_owned())
        } else {
            (0, String::new())
        };
        match self
            .play_with(client, tracks, index, intent, |suffix| {
                suffix.shuffle(&mut rand::rng())
            })
            .await
        {
            Ok(outcome) => Ok(outcome),
            Err(error @ PlaybackError::AuthorizationRequired { .. }) => {
                Ok(PlayOutcome::PlaybackAuthorizationRequired(
                    error
                        .into_prompt(target_track_id, &target_track_uri, intent)
                        .expect("authorization errors produce prompts"),
                ))
            }
            Err(error) => Err(error.into()),
        }
    }

    async fn play_with(
        &self,
        client: Option<Arc<LiveClient>>,
        tracks: impl Into<QueueTracks>,
        index: Option<usize>,
        intent: u64,
        permute: impl FnOnce(&mut [usize]),
    ) -> Result<PlayOutcome, PlaybackError> {
        let tracks = tracks.into();
        if index.unwrap_or(0) >= tracks.len() {
            return Err(MessageCode::NoTrackChosen.into());
        }
        if !self.is_current_play_intent(intent) {
            return Ok(PlayOutcome::Started);
        }
        let mut backend = self.backend.lock().await;
        let shuffle = self.state.lock().await.reducer.shuffle();
        let snapshot = Snapshot::new_with(tracks, index, shuffle, permute);
        self.play_snapshot_locked(&mut backend, client, snapshot, intent)
            .await
    }

    async fn play_snapshot_locked(
        &self,
        backend: &mut PlayerBackend,
        client: Option<Arc<LiveClient>>,
        snapshot: Snapshot,
        intent: u64,
    ) -> Result<PlayOutcome, PlaybackError> {
        if !self.is_current_play_intent(intent) {
            return Ok(PlayOutcome::Started);
        }
        if reject_chapter(&snapshot.current().uri) {
            let _ = self.events.send(NeutralEvent::Refused {
                generation: self.state.lock().await.generation,
                play: intent,
                message: MessageCode::AudiobooksUnsupported.into(),
            });
            return Ok(PlayOutcome::Started);
        }
        if self.local_requested() && !is_file_uri(&snapshot.current().uri) {
            let client = require_spotify(client.as_deref())?;
            if let Err(error) = self.ensure_local_backend(backend, client).await {
                if matches!(&error, PlaybackError::AuthorizationRequired { .. }) {
                    self.stage_retry(intent, snapshot.clone());
                }
                log_authorization_required("load", &snapshot.current().uri, &error);
                return Err(error.with_target(snapshot.current().id, &snapshot.current().uri));
            }
        }
        if !self.is_current_play_intent(intent) {
            return Ok(PlayOutcome::Started);
        }
        self.state.lock().await.reducer.set_snapshot(Some(snapshot));
        self.load_current_locked(backend, client, LoadCause::Manual, intent)
            .await
            .map(|_| PlayOutcome::Started)
    }

    pub async fn toggle(&self, client: Option<&LiveClient>) -> Result<(), UserMessage> {
        if self.edit_incoming(|left| left.set_playing(None)) {
            return Ok(());
        }
        let mut backend = self.backend.lock().await;
        let mut state = self.state.lock().await;
        if state.file.is_active() {
            return state.file.toggle();
        }
        if !state.is_loaded() {
            return Ok(());
        }
        let client = require_spotify(client)?;
        drop(state);
        self.ensure_player(&mut backend, client).await?;
        backend.toggle(client).await
    }

    pub async fn set_playing(
        &self,
        client: Option<&LiveClient>,
        playing: bool,
    ) -> Result<(), UserMessage> {
        if self.edit_incoming(|left| left.set_playing(Some(playing))) {
            return Ok(());
        }
        let mut backend = self.backend.lock().await;
        self.set_playing_locked(&mut backend, client, playing).await
    }

    async fn set_playing_locked(
        &self,
        backend: &mut PlayerBackend,
        client: Option<&LiveClient>,
        playing: bool,
    ) -> Result<(), UserMessage> {
        let mut state = self.state.lock().await;
        if state.file.is_active() {
            return state.file.set_playing(playing);
        }
        if !state.is_loaded() {
            return Ok(());
        }
        let client = require_spotify(client)?;
        drop(state);
        self.ensure_player(backend, client).await?;
        backend.set_playing(client, playing).await
    }

    pub async fn next(&self, client: Option<Arc<LiveClient>>) -> Result<PlayOutcome, UserMessage> {
        self.step_by_hand(client, 1).await
    }

    pub async fn prev(&self, client: Option<Arc<LiveClient>>) -> Result<PlayOutcome, UserMessage> {
        self.step_by_hand(client, -1).await
    }

    async fn step_by_hand(
        &self,
        client: Option<Arc<LiveClient>>,
        direction: i8,
    ) -> Result<PlayOutcome, UserMessage> {
        let wrap = direction > 0 && self.state.lock().await.reducer.repeat().wraps();
        if self.edit_incoming(|left| left.step(direction, wrap)) {
            return Ok(PlayOutcome::Started);
        }
        let intent = self.begin_play_intent();
        self.step_for_intent(client, direction, LoadCause::Manual, intent)
            .await
            .map(|_| PlayOutcome::Started)
            .or_else(|error| play_outcome_from_error(error, intent))
    }

    #[cfg(test)]
    async fn step(
        &self,
        client: Option<Arc<LiveClient>>,
        direction: i8,
    ) -> Result<(), PlaybackError> {
        let intent = self.begin_play_intent();
        self.step_for_intent(client, direction, LoadCause::Manual, intent)
            .await
    }

    async fn step_for_intent(
        &self,
        client: Option<Arc<LiveClient>>,
        direction: i8,
        cause: LoadCause,
        intent: u64,
    ) -> Result<(), PlaybackError> {
        let mut backend = self.backend.lock().await;
        self.step_locked(&mut backend, client, direction, cause, intent)
            .await
    }

    pub async fn seek(&self, client: Option<&LiveClient>, seconds: u64) -> Result<(), UserMessage> {
        let mut backend = self.backend.lock().await;
        let state = self.state.lock().await;
        if state.file.is_active() {
            return state.file.seek(seconds);
        }
        if !state.is_loaded() {
            return Ok(());
        }
        let client = require_spotify(client)?;
        drop(state);
        self.ensure_player(&mut backend, client).await?;
        backend.seek(client, seconds).await
    }

    pub async fn set_volume(
        &self,
        client: Option<&LiveClient>,
        volume: u8,
    ) -> Result<(), UserMessage> {
        if volume > 100 {
            return Err("volume must be between 0 and 100".into());
        }
        let mut backend = self.backend.lock().await;
        let mut state = self.state.lock().await;
        if state.file.is_active() {
            state.file.set_volume(volume);
            state.volume = volume;
            return Ok(());
        }
        let Some(client) = client else {
            // Without Spotify only files can play. The next one uses this.
            state.volume = volume;
            return Ok(());
        };
        let generation = state.generation;
        drop(state);
        self.ensure_player(&mut backend, client).await?;
        backend.set_volume(client, volume).await?;
        self.commit_if_generation(generation, |state| state.volume = volume)
            .await;
        Ok(())
    }

    pub async fn set_repeat(
        &self,
        client: Option<&LiveClient>,
        repeat: RepeatMode,
    ) -> Result<(), UserMessage> {
        let mut backend = self.backend.lock().await;
        let generation = self.state.lock().await.generation;
        backend.set_repeat(client, repeat).await?;
        self.commit_if_generation(generation, |state| state.reducer.set_repeat(repeat))
            .await;
        Ok(())
    }

    pub async fn set_shuffle(&self, shuffle: bool) -> PlayerStateEvent {
        self.set_shuffle_with(shuffle, |suffix| suffix.shuffle(&mut rand::rng()))
            .await
    }

    async fn set_shuffle_with(
        &self,
        shuffle: bool,
        permute: impl FnOnce(&mut [usize]),
    ) -> PlayerStateEvent {
        let mut backend = self.backend.lock().await;
        let mut state = self.state.lock().await;
        if state.reducer.shuffle() != shuffle {
            if let Some(snapshot) = self
                .pending
                .lock()
                .unwrap()
                .as_mut()
                .and_then(pending::Pending::snapshot_mut)
            {
                snapshot.set_shuffle_with(shuffle, |suffix| suffix.shuffle(&mut rand::rng()));
            }
            self.edit_incoming(|left| {
                left.snapshot
                    .set_shuffle_with(shuffle, |suffix| suffix.shuffle(&mut rand::rng()));
            });
        }
        state.reducer.set_shuffle_with(shuffle, permute);
        let snapshot = state.reducer.snapshot().cloned();
        let repeat = state.reducer.repeat();
        let event = state.reducer.state().clone();
        drop(state);
        backend.set_shuffle_snapshot(snapshot, repeat).await;
        event
    }

    /// Stops at the current track. The queue stays, and `restart` plays on.
    /// Returns the intent that ends the plays before it.
    pub async fn stop(&self, client: Option<&LiveClient>) -> Result<u64, UserMessage> {
        if self.stop_incoming() {
            return Ok(self.current_play_intent());
        }
        let intent = self.begin_play_intent();
        let mut backend = self.backend.lock().await;
        self.stop_locked(&mut backend, client).await?;
        Ok(intent)
    }

    async fn stop_locked(
        &self,
        backend: &mut PlayerBackend,
        client: Option<&LiveClient>,
    ) -> Result<(), UserMessage> {
        self.silence(backend, client).await?;
        let mut state = self.state.lock().await;
        state.reducer.stop();
        let _ = self.events.send(NeutralEvent::StateChanged {
            generation: state.generation,
        });
        Ok(())
    }

    /// Stops and forgets the queue. Returns the state to publish, and the
    /// intent that ends the plays before it.
    pub async fn clear(
        &self,
        client: Option<&LiveClient>,
    ) -> Result<(PlayerStateEvent, u64), UserMessage> {
        let intent = self.begin_play_intent();
        let mut backend = self.backend.lock().await;
        self.silence(&mut backend, client).await?;
        Ok((self.state.lock().await.reducer.clear(), intent))
    }

    async fn silence(
        &self,
        backend: &mut PlayerBackend,
        client: Option<&LiveClient>,
    ) -> Result<(), UserMessage> {
        self.state.lock().await.file.stop_silently();
        backend.stop(client, LoadCause::Manual).await
    }

    /// Plays the current track from its beginning if it was stopped.
    pub async fn restart(
        &self,
        client: Option<Arc<LiveClient>>,
    ) -> Result<Option<PlayOutcome>, UserMessage> {
        if !self.state.lock().await.reducer.state().stopped {
            return Ok(None);
        }
        let intent = self.begin_play_intent();
        let mut backend = self.backend.lock().await;
        let index = match self.state.lock().await.reducer.snapshot() {
            Some(snapshot) => snapshot.index,
            None => return Ok(None),
        };
        self.go_to_locked(&mut backend, client, index, LoadCause::Manual, intent)
            .await
            .map(|()| PlayOutcome::Started)
            .or_else(|error| play_outcome_from_error(error, intent))
            .map(Some)
    }

    /// What is playing, in the order it plays.
    pub async fn queue(&self) -> PlayingQueue {
        self.state.lock().await.reducer.queue()
    }

    /// Plays the track at a position of the queue with this revision.
    pub async fn play_queued(
        &self,
        client: Option<Arc<LiveClient>>,
        revision: u64,
        index: usize,
    ) -> Result<PlayOutcome, UserMessage> {
        // Nobody can have seen the queue that is still to be loaded.
        if self.edit_incoming(|_| ()) {
            return Err(MessageCode::QueueChanged.into());
        }
        let intent = self.begin_play_intent();
        let mut backend = self.backend.lock().await;
        let queue = self.queue().await;
        if queue.revision() != revision {
            return Err(MessageCode::QueueChanged.into());
        }
        if index >= queue.len() {
            return Err(MessageCode::NoTrackChosen.into());
        }
        self.go_to_locked(&mut backend, client, index, LoadCause::Manual, intent)
            .await
            .map(|()| PlayOutcome::Started)
            .or_else(|error| play_outcome_from_error(error, intent))
    }

    /// Handle a synchronous command outcome using the same sink as the
    /// event loop. Resolve the current provider only for an auth failure.
    pub async fn publish_outcome(
        &self,
        outcome: &PlayOutcome,
        session: &crate::spotify_session::SpotifySession,
        mut emit: impl FnMut(PlaybackEffect),
    ) {
        if let PlayOutcome::PlaybackAuthorizationRequired(prompt) = outcome {
            let client = session.provider().ok();
            for effect in self
                .stop_for_authorization(client.as_deref(), prompt.clone())
                .await
            {
                emit(effect);
            }
        }
    }

    pub async fn stop_for_authorization(
        &self,
        client: Option<&LiveClient>,
        prompt: PlaybackAuthorizationPrompt,
    ) -> Vec<PlaybackEffect> {
        let mut backend = self.backend.lock().await;
        self.authorization_effects(&mut backend, client, prompt)
            .await
    }

    pub async fn switch_to_local(
        &self,
        client: &LiveClient,
        volume: u8,
    ) -> Result<(), UserMessage> {
        let intent = self.set_requested_backend(PlaybackBackend::Local);
        // Also applies if a later command creates the player instead.
        self.state.lock().await.volume = volume;
        self.switch_to_local_with(Some(client), intent, |audio, turn| async move {
            local::require_credentials(client)
                .await
                .map_err(UserMessage::from)?;
            let cache = turn.open(audio.cache_gb).await;
            let generation = self.state.lock().await.generation.wrapping_add(1);
            LocalBackend::activate(
                client,
                self.events.clone(),
                generation,
                volume,
                cache,
                self.audio_cache.qualities(),
                audio,
            )
            .await
            .map_err(UserMessage::from)
        })
        .await
    }

    async fn switch_to_local_with<F, Fut>(
        &self,
        client: Option<&LiveClient>,
        intent: u64,
        mut prepare: F,
    ) -> Result<(), UserMessage>
    where
        F: FnMut(AudioSettings, audio_cache::Turn) -> Fut,
        Fut: std::future::Future<Output = Result<LocalBackend, UserMessage>>,
    {
        // Prepared without the backend lock to keep other playback responsive.
        let (mut local, mut backend) = loop {
            let (revision, audio, turn) = {
                let backend = self.backend.lock().await;
                if backend.is_local()
                    || self.backend_intent.load(Ordering::Acquire) != intent
                    || self.state.lock().await.file.is_active()
                {
                    return Ok(());
                }
                let revision = self.audio_revision.load(Ordering::Acquire);
                let audio = *self.audio.lock().expect("audio settings mutex poisoned");
                // Reserved with the settings it will use, so an outdated limit
                // never evicts files from a newer session's cache.
                (revision, audio, self.audio_cache.reserve_turn().await)
            };
            let mut local = prepare(audio, turn.await).await?;
            let backend = self.backend.lock().await;
            if backend.is_local() || self.state.lock().await.file.is_active() {
                // A play command started its own session or a file in the
                // meantime. After a file, the next Spotify track activates.
                local.teardown();
                return Ok(());
            }
            if self.audio_revision.load(Ordering::Acquire) == revision {
                break (local, backend);
            }
            drop(backend);
            local.teardown();
        };
        let volume = local.volume();
        let state = self.state.lock().await;
        if self.backend_intent.load(Ordering::Acquire) != intent {
            local.teardown();
            return Ok(());
        }
        drop(state);
        if let PlayerBackend::Connect(connect) = &mut *backend {
            connect.stop(client).await?;
        }
        let mut state = self.state.lock().await;
        if self.backend_intent.load(Ordering::Acquire) != intent {
            local.teardown();
            return Ok(());
        }
        state.generation = local.generation();
        let generation = state.generation;
        state.file.set_generation(generation);
        state.reducer.activate(generation);
        *backend = PlayerBackend::Local(local);
        self.local_active.store(true, Ordering::Release);
        state.volume = volume;
        Ok(())
    }

    pub async fn switch_to_connect(&self) {
        self.set_requested_backend(PlaybackBackend::Connect);
        let generation = {
            let mut state = self.state.lock().await;
            state.generation = state.generation.wrapping_add(1);
            let generation = state.generation;
            state.file.set_generation(generation);
            state.reducer.activate(generation);
            generation
        };
        let mut backend = self.backend.lock().await;
        if let PlayerBackend::Local(local) = &mut *backend {
            local.teardown();
        }
        *backend = PlayerBackend::Connect(ConnectBackend::new(self.events.clone(), generation));
        self.local_active.store(false, Ordering::Release);
    }

    pub async fn invalidate_local(&self) {
        if self.local_active.load(Ordering::Acquire) {
            let mut state = self.state.lock().await;
            // A playing file does not use the Spotify player, so it goes on.
            if !state.file.is_active() {
                state.generation = state.generation.wrapping_add(1);
                let generation = state.generation;
                state.file.set_generation(generation);
                // Keep the position for whichever command recreates the player.
                state.reducer.recover(generation);
            }
            drop(state);
            let mut backend = self.backend.lock().await;
            if let PlayerBackend::Local(local) = &mut *backend {
                local.teardown();
            }
        }
    }

    fn hint(&self, hint: PreloadHint<'_>) {
        // Drop a late hint instead of waiting behind a real playback command.
        let Ok(backend) = self.backend.try_lock() else {
            return;
        };
        let PlayerBackend::Local(local) = &*backend else {
            return;
        };
        let Ok(state) = self.state.try_lock() else {
            return;
        };
        let Some(uri) = hint.target(&state.reducer) else {
            return;
        };
        if uri.starts_with("spotify:track:")
            && self.local_requested()
            && !local.session_is_invalid()
            && !local.player_is_invalid()
            && state.reducer.accepts_hint(uri)
        {
            let _ = local.preload(uri);
        }
    }

    /// Whether the LOCAL backend is what commands currently dispatch to —
    /// can differ from the persisted setting when activation failed and
    /// playback fell back to Connect.
    pub async fn is_local_active(&self) -> bool {
        self.local_active.load(Ordering::Acquire)
    }

    /// Recreate an invalidated local player now rather than lazily on the
    /// next command, so playback resumes on its own after a config change.
    pub async fn revalidate(&self, client: &LiveClient) -> Result<(), UserMessage> {
        let mut backend = self.backend.lock().await;
        if !backend.is_local() {
            return Ok(());
        }
        let state = self.state.lock().await;
        if state.file.is_active() || state.reducer.snapshot().is_none() {
            return Ok(());
        }
        drop(state);
        self.ensure_player(&mut backend, client)
            .await
            .map_err(UserMessage::from)
    }

    async fn ensure_local_backend(
        &self,
        backend: &mut PlayerBackend,
        client: &LiveClient,
    ) -> Result<(), PlaybackError> {
        if backend.is_local() {
            self.ensure_session(backend, client).await?;
            return Ok(());
        }

        let (previous_generation, generation, volume) = {
            let state = self.state.lock().await;
            (
                state.generation,
                state.generation.wrapping_add(1),
                state.volume,
            )
        };
        local::require_credentials(client).await?;
        let audio = *self.audio.lock().expect("audio settings mutex poisoned");
        let cache = self.audio_cache.open(audio.cache_gb).await;
        let local = LocalBackend::activate(
            client,
            self.events.clone(),
            generation,
            volume,
            cache,
            self.audio_cache.qualities(),
            audio,
        )
        .await?;
        if let PlayerBackend::Connect(connect) = backend {
            connect.stop(Some(client)).await?;
        }
        let mut state = self.state.lock().await;
        if state.generation != previous_generation || !self.local_requested() {
            return Ok(());
        }
        state.generation = generation;
        state.file.set_generation(generation);
        state.reducer.activate(generation);
        state.volume = local.volume();
        *backend = PlayerBackend::Local(local);
        self.local_active.store(true, Ordering::Release);
        Ok(())
    }

    async fn ensure_player(
        &self,
        backend: &mut PlayerBackend,
        client: &LiveClient,
    ) -> Result<(), PlaybackError> {
        let invalid = matches!(backend, PlayerBackend::Local(local) if local.player_is_invalid());
        if !invalid {
            return Ok(());
        }
        log::info!("Recreating local playback player");
        let (previous_generation, generation, volume, restore) = {
            let state = self.state.lock().await;
            let restore = state.spotify_resume_point();
            (
                state.generation,
                state.generation.wrapping_add(1),
                state.volume,
                restore,
            )
        };
        local::require_credentials(client).await?;
        let audio = *self.audio.lock().expect("audio settings mutex poisoned");
        let cache = self.audio_cache.open(audio.cache_gb).await;
        let mut local = LocalBackend::activate(
            client,
            self.events.clone(),
            generation,
            volume,
            cache,
            self.audio_cache.qualities(),
            audio,
        )
        .await?;
        let mut state = self.state.lock().await;
        if state.generation != previous_generation {
            local.teardown();
            return Ok(());
        }
        state.generation = generation;
        state.file.set_generation(generation);
        state.reducer.activate(generation);
        if let Some((snapshot, playing, position_ms, counted)) = restore {
            state
                .reducer
                .queue_resume(&snapshot.current().uri, playing, position_ms, counted);
            local.play(snapshot, playing, position_ms, LoadCause::Automatic)?;
        }
        *backend = PlayerBackend::Local(local);
        self.local_active.store(true, Ordering::Release);
        Ok(())
    }

    async fn ensure_session(
        &self,
        backend: &mut PlayerBackend,
        client: &LiveClient,
    ) -> Result<(), PlaybackError> {
        self.ensure_player(backend, client).await?;
        let invalid = matches!(backend, PlayerBackend::Local(local) if local.session_is_invalid());
        if !invalid {
            if let PlayerBackend::Local(local) = backend {
                local.preflight(client).await?;
            }
            return Ok(());
        }
        log::info!(
            "Refreshing Spotify control session; active player preserved generation={}",
            self.state.lock().await.generation
        );
        if let PlayerBackend::Local(local) = backend {
            local.refresh_session(client).await?;
        }
        log::info!(
            "Spotify control session replaced; active player preserved generation={}",
            self.state.lock().await.generation
        );
        if let PlayerBackend::Local(local) = backend {
            local.preflight(client).await?;
        }
        Ok(())
    }

    /// Outcome of one reconnect attempt. Superseded means a newer
    /// generation exists or there is nothing to resume — stop retrying.
    async fn try_reconnect(
        &self,
        client: &LiveClient,
        generation: u64,
    ) -> Result<bool, PlaybackError> {
        let mut backend = self.backend.lock().await;
        let state = self.state.lock().await;
        if state.generation != generation
            || !backend.is_local()
            || state.reducer.snapshot().is_none()
        {
            return Ok(false);
        }
        let target = state.reducer.snapshot().unwrap().current();
        let target_track_id = target.id;
        let target_track_uri = target.uri.clone();
        drop(state);
        self.ensure_player(&mut backend, client)
            .await
            .map_err(|error| error.with_target(target_track_id, &target_track_uri))?;
        Ok(true)
    }

    async fn step_locked(
        &self,
        backend: &mut PlayerBackend,
        client: Option<Arc<LiveClient>>,
        direction: i8,
        cause: LoadCause,
        intent: u64,
    ) -> Result<(), PlaybackError> {
        if !self.is_current_play_intent(intent) {
            return Ok(());
        }
        let mut state = self.state.lock().await;
        let wrap = direction > 0 && state.reducer.repeat().wraps();
        let Some(snapshot) = state.reducer.snapshot() else {
            return Ok(());
        };
        let current_track_id = snapshot.current().id;
        let current_uri = snapshot.current().uri.clone();
        let Some(next) = step_index(snapshot.index, snapshot.len(), direction, wrap) else {
            if state.file.is_active() {
                state.file.stop();
                return Ok(());
            }
            if self.local_requested() {
                drop(state);
                return Ok(backend.stop(client.as_deref(), cause).await?);
            }
            let client = require_spotify(client.as_deref())?;
            drop(state);
            self.ensure_player(backend, client)
                .await
                .map_err(|error| error.with_target(current_track_id, &current_uri))?;
            return backend
                .step(client, direction)
                .await
                .map_err(PlaybackError::from)
                .map_err(|error| error.with_target(current_track_id, &current_uri));
        };
        drop(state);
        self.go_to_locked(backend, client, next, cause, intent)
            .await
    }

    /// Moves to a position of the queue and plays it.
    async fn go_to_locked(
        &self,
        backend: &mut PlayerBackend,
        client: Option<Arc<LiveClient>>,
        next: usize,
        cause: LoadCause,
        intent: u64,
    ) -> Result<(), PlaybackError> {
        let mut state = self.state.lock().await;
        let Some(snapshot) = state
            .reducer
            .snapshot()
            .filter(|snapshot| next < snapshot.len())
        else {
            return Ok(());
        };
        if reject_chapter(&snapshot.track_at(next).uri) {
            return Err(MessageCode::AudiobooksUnsupported.into());
        }
        let next_track_id = snapshot.track_at(next).id;
        let next_uri = snapshot.track_at(next).uri.clone();
        if self.local_requested() && !is_file_uri(&next_uri) {
            let client = require_spotify(client.as_deref())?;
            let mut target = snapshot.clone();
            drop(state);
            if let Err(error) = self.ensure_local_backend(backend, client).await {
                if matches!(&error, PlaybackError::AuthorizationRequired { .. }) {
                    target.index = next;
                    self.stage_retry(intent, target);
                }
                log_authorization_required("advance", &next_uri, &error);
                return Err(error.with_target(next_track_id, &next_uri));
            }
            state = self.state.lock().await;
        }
        if !self.is_current_play_intent(intent) {
            return Ok(());
        }
        state.reducer.snapshot_mut().unwrap().index = next;
        drop(state);
        self.load_current_locked(backend, client, cause, intent)
            .await
    }

    async fn load_current_locked(
        &self,
        backend: &mut PlayerBackend,
        client: Option<Arc<LiveClient>>,
        cause: LoadCause,
        intent: u64,
    ) -> Result<(), PlaybackError> {
        self.load_current_at(backend, client, cause, intent, Place::START)
            .await
    }

    async fn load_current_at(
        &self,
        backend: &mut PlayerBackend,
        client: Option<Arc<LiveClient>>,
        cause: LoadCause,
        intent: u64,
        place: Place,
    ) -> Result<(), PlaybackError> {
        if !self.is_current_play_intent(intent) {
            return Ok(());
        }
        let state = self.state.lock().await;
        let snapshot = state
            .reducer
            .snapshot()
            .ok_or(MessageCode::NothingPlaying)?;
        let uri = snapshot.current().uri.clone();
        let target_track_id = snapshot.current().id;
        let generation = state.generation;
        if is_file_uri(&uri) {
            // FileEngine only takes the URI. The controller retains the
            // canonical queue and validates the intent again after stop.
            drop(state);
            backend.stop(client.as_deref(), cause).await?;
            let mut state = self.state.lock().await;
            if state.generation != generation
                || !self.is_current_play_intent(intent)
                || state
                    .reducer
                    .snapshot()
                    .is_none_or(|snapshot| snapshot.current().uri != uri)
            {
                return Ok(());
            }
            state.reducer.queue_place(&uri, place);
            state.begin_load(cause, intent);
            // Volume may have changed while Spotify was playing.
            let volume = state.volume;
            state.file.set_volume(volume);
            return Ok(state.file.load(&uri, place.playing, place.position_ms)?);
        }

        let snapshot = snapshot.clone();
        drop(state);
        self.state.lock().await.file.stop_silently();
        let client = client.ok_or_else(missing_spotify)?;
        if self.local_requested() {
            if let Err(error) = self.ensure_local_backend(backend, client.as_ref()).await {
                log_authorization_required("load", &uri, &error);
                return Err(error.with_target(target_track_id, &uri));
            }
        } else {
            self.ensure_session(backend, client.as_ref())
                .await
                .map_err(|error| error.with_target(target_track_id, &uri))?;
        }
        let mut state = self.state.lock().await;
        if state.generation != generation
            || !self.is_current_play_intent(intent)
            || state
                .reducer
                .snapshot()
                .is_none_or(|snapshot| snapshot.current().uri != uri)
        {
            return Ok(());
        }
        state.reducer.queue_place(&uri, place);
        state.begin_load(cause, intent);
        let repeat = state.reducer.repeat();
        drop(state);
        backend
            .play(client, snapshot, repeat, cause, place)
            .await
            .map_err(PlaybackError::from)
            .map_err(|error| error.with_target(target_track_id, &uri))
    }

    async fn authorization_effects(
        &self,
        backend: &mut PlayerBackend,
        client: Option<&LiveClient>,
        prompt: PlaybackAuthorizationPrompt,
    ) -> Vec<PlaybackEffect> {
        if !self.is_current_play_intent(prompt.intent) {
            return Vec::new();
        }
        let mut state = self.state.lock().await;
        if state.file.is_active() {
            state.file.stop();
        }
        let generation = state.generation;
        drop(state);
        if let Err(error) = backend.stop(client, LoadCause::Manual).await {
            log::warn!("Could not stop playback after authorization rejection: {error}");
        }
        let mut state = self.state.lock().await;
        if state.generation != generation || !self.is_current_play_intent(prompt.intent) {
            return Vec::new();
        }
        self.confirm_retry(&prompt, state.reducer.snapshot());
        vec![
            PlaybackEffect::PlayerState {
                state: state.reducer.clear(),
                started: state.reducer.started(),
            },
            PlaybackEffect::ConnectionRefresh,
            PlaybackEffect::AuthorizationRequired(prompt),
        ]
    }

    async fn retry_interrupted_load(
        &self,
        event: &NeutralEvent,
        resolve_provider: &Arc<ProviderResolver>,
    ) -> bool {
        if !matches!(event, NeutralEvent::Unavailable { uri, .. } if uri.starts_with("spotify:")) {
            return false;
        }
        let intent = self.current_play_intent();
        let mut backend = self.backend.lock().await;
        let PlayerBackend::Local(local) = &mut *backend else {
            return false;
        };
        if local.player_is_invalid() || !local.session_is_invalid() {
            return false;
        }
        {
            let state = self.state.lock().await;
            if state.load_intent != intent {
                return true;
            }
            if state.reducer.session_retry(event).is_none() {
                return false;
            }
        }
        let Ok(client) = resolve_provider() else {
            return false;
        };
        // A lost audio-key connection is recoverable; do not skip its track.
        if let Err(error) = local.refresh_session(&client).await {
            log::warn!("Unable to reconnect for interrupted Spotify load: {error}");
            return false;
        }
        if !self.is_current_play_intent(intent) {
            return true;
        }
        let mut state = self.state.lock().await;
        let Some((uri, playing, position_ms)) = state.reducer.queue_session_retry(event) else {
            return true;
        };
        log::info!("Retrying interrupted Spotify load after session refresh: uri={uri}");
        if let Err(error) = local.load(&uri, playing, position_ms, LoadCause::Automatic) {
            log::warn!("Unable to retry interrupted Spotify load: {error}");
            let _ = self.events.send(NeutralEvent::Error {
                generation: state.generation,
                message: error,
            });
        }
        true
    }

    async fn handle_event(
        self: &Arc<Self>,
        event: NeutralEvent,
        resolve_provider: &Arc<ProviderResolver>,
        on_effect: &Arc<EffectSink>,
    ) {
        if self.retry_interrupted_load(&event, resolve_provider).await {
            return;
        }
        let refused = match event {
            NeutralEvent::Refused { play, .. } => Some(play),
            _ => None,
        };
        let (actions, facts, started, play) = {
            let mut state = self.state.lock().await;
            if matches!(event, NeutralEvent::Disconnected { .. }) && state.file.is_active() {
                log::info!(
                    "Spotify player stopped during file playback; will recreate on next use"
                );
                return;
            }
            let actions = state.reducer.handle(event);
            let facts = state.reducer.take_listening_facts();
            let reducer = &state.reducer;
            let play = refused.unwrap_or(reducer.play());
            (actions, facts, reducer.started(), play)
        };
        for fact in facts {
            on_effect(PlaybackEffect::Persist(PlaybackDurableEffect::Listening(
                fact,
            )));
        }
        for action in actions {
            let action = match immediate_effect(action, started, play) {
                ImmediateAction::Effect(effect) => {
                    on_effect(effect);
                    continue;
                }
                ImmediateAction::Deferred(action) => action,
            };
            match action {
                ReducerAction::PreloadNext => {
                    let (candidate, generation) = {
                        let state = self.state.lock().await;
                        let repeat = state.reducer.repeat();
                        (
                            state.reducer.snapshot().and_then(|snapshot| {
                                preload_uri(snapshot, repeat).map(|uri| {
                                    (
                                        snapshot.identity_at(snapshot.index).1.to_owned(),
                                        uri.to_owned(),
                                    )
                                })
                            }),
                            state.generation,
                        )
                    };
                    let Some((current, uri)) = candidate else {
                        continue;
                    };
                    if is_file_uri(&uri) || reject_chapter(&uri) {
                        continue;
                    }
                    log::info!("Preload suggested: current={current} next={uri}");
                    let client = resolve_provider().ok();
                    let mut backend = self.backend.lock().await;
                    let result = async {
                        let client = require_spotify(client.as_deref())?;
                        if self.local_requested() {
                            self.ensure_local_backend(&mut backend, client).await?;
                        } else {
                            self.ensure_session(&mut backend, client).await?;
                        }
                        if self.state.lock().await.generation != generation {
                            return Ok(false);
                        }
                        Ok(backend.preload(&uri)?)
                    }
                    .await;
                    match result {
                        Ok(true) => log::info!("Preload requested: {uri}"),
                        Ok(false) => log::debug!("Preload ignored: {uri}"),
                        Err(error @ PlaybackError::AuthorizationRequired { .. }) => {
                            log::warn!(
                                "Spotify playback authorization failed during speculative preload; current track continues: {error}"
                            );
                            on_effect(PlaybackEffect::ConnectionRefresh);
                        }
                        Err(error) => log::warn!("Unable to preload {uri}: {error}"),
                    }
                }
                ReducerAction::Advance => {
                    let client = resolve_provider().ok();
                    let intent = self.current_play_intent();
                    if let Err(error) = self
                        .step_for_intent(client, 1, LoadCause::Automatic, intent)
                        .await
                    {
                        match error {
                            error @ PlaybackError::AuthorizationRequired { .. } => {
                                let prompt = error
                                    .into_prompt(0, "", intent)
                                    .expect("authorization errors produce prompts");
                                let client = resolve_provider().ok();
                                let mut backend = self.backend.lock().await;
                                for effect in self
                                    .authorization_effects(&mut backend, client.as_deref(), prompt)
                                    .await
                                {
                                    on_effect(effect);
                                }
                            }
                            error => {
                                on_effect(PlaybackEffect::OperationError {
                                    message: error.into(),
                                    play,
                                });
                            }
                        }
                    }
                }
                ReducerAction::Reload => {
                    let client = resolve_provider().ok();
                    let intent = self.current_play_intent();
                    let mut backend = self.backend.lock().await;
                    let result = self
                        .load_current_locked(&mut backend, client, LoadCause::Automatic, intent)
                        .await;
                    if let Err(error) = result {
                        match error {
                            error @ PlaybackError::AuthorizationRequired { .. } => {
                                let prompt = error
                                    .into_prompt(0, "", intent)
                                    .expect("authorization errors produce prompts");
                                let client = resolve_provider().ok();
                                for effect in self
                                    .authorization_effects(&mut backend, client.as_deref(), prompt)
                                    .await
                                {
                                    on_effect(effect);
                                }
                            }
                            error => {
                                on_effect(PlaybackEffect::OperationError {
                                    message: error.into(),
                                    play,
                                });
                            }
                        }
                    }
                }
                ReducerAction::Invalidate => {
                    log::info!("Local playback player stopped; will recreate on next use");
                    let mut backend = self.backend.lock().await;
                    let mut state = self.state.lock().await;
                    state.generation = state.generation.wrapping_add(1);
                    let generation = state.generation;
                    state.file.set_generation(generation);
                    state.reducer.recover(generation);
                    if let PlayerBackend::Local(local) = &mut *backend {
                        local.teardown();
                    }
                }
                ReducerAction::Reconnect => {
                    let generation = self.state.lock().await.generation;
                    let playback = Arc::clone(self);
                    let resolve_provider = Arc::clone(resolve_provider);
                    let on_effect = Arc::clone(on_effect);
                    tokio::spawn(async move {
                        for (attempt, delay) in RECONNECT_DELAYS.iter().enumerate() {
                            if *delay > 0 {
                                tokio::time::sleep(Duration::from_secs(*delay)).await;
                            }
                            let client = match resolve_provider() {
                                Ok(client) => client,
                                Err(error) => {
                                    log::info!("Stopping playback reconnect: {error}");
                                    return;
                                }
                            };
                            match playback.try_reconnect(client.as_ref(), generation).await {
                                Ok(true) => {
                                    on_effect(PlaybackEffect::OperationRecovered);
                                    log::info!("Local playback session reconnected");
                                    return;
                                }
                                Ok(false) => {
                                    // A user action took over (play, stop, backend
                                    // switch) — the reconnect banner no longer
                                    // describes reality, so clear it.
                                    on_effect(PlaybackEffect::OperationRecovered);
                                    log::debug!("Playback reconnect superseded");
                                    return;
                                }
                                Err(error @ PlaybackError::AuthorizationRequired { .. }) => {
                                    let prompt = error
                                        .into_prompt(0, "", playback.current_play_intent())
                                        .expect("authorization errors produce prompts");
                                    let client = resolve_provider().ok();
                                    let mut backend = playback.backend.lock().await;
                                    for effect in playback
                                        .authorization_effects(
                                            &mut backend,
                                            client.as_deref(),
                                            prompt,
                                        )
                                        .await
                                    {
                                        on_effect(effect);
                                    }
                                    return;
                                }
                                Err(error) => {
                                    log::info!(
                                        "Playback reconnect attempt {} failed: {error}",
                                        attempt + 1
                                    );
                                    if attempt == 0 {
                                        on_effect(PlaybackEffect::OperationError {
                                            message: MessageCode::BuiltInPlaybackRestarting.into(),
                                            play,
                                        });
                                    }
                                }
                            }
                        }
                        on_effect(PlaybackEffect::OperationError {
                            message: MessageCode::BuiltInPlaybackStopped.into(),
                            play,
                        });
                    });
                }
                ReducerAction::Emit(_)
                | ReducerAction::Error(_)
                | ReducerAction::TrackCompleted(_) => {
                    unreachable!("immediate effects are consumed")
                }
            }
        }
    }
}

enum ImmediateAction {
    Effect(PlaybackEffect),
    Deferred(ReducerAction),
}

fn immediate_effect(action: ReducerAction, started: u64, play: u64) -> ImmediateAction {
    match action {
        ReducerAction::Emit(state) => {
            ImmediateAction::Effect(PlaybackEffect::PlayerState { state, started })
        }
        ReducerAction::Error(message) => {
            ImmediateAction::Effect(PlaybackEffect::OperationError { message, play })
        }
        ReducerAction::TrackCompleted(uri) => ImmediateAction::Effect(PlaybackEffect::Persist(
            PlaybackDurableEffect::RecordPlay(uri),
        )),
        action => ImmediateAction::Deferred(action),
    }
}

fn play_outcome_from_error(error: PlaybackError, intent: u64) -> Result<PlayOutcome, UserMessage> {
    match error {
        error @ PlaybackError::AuthorizationRequired { .. } => {
            Ok(PlayOutcome::PlaybackAuthorizationRequired(
                error
                    .into_prompt(0, "", intent)
                    .expect("authorization errors produce prompts"),
            ))
        }
        error => Err(error.into()),
    }
}

fn log_authorization_required(operation: &str, uri: &str, error: &PlaybackError) {
    if let PlaybackError::AuthorizationRequired { reason, .. } = error {
        log::warn!(
            "Spotify playback authorization required operation={operation} uri={uri} reason={reason:?}"
        );
    }
}

fn step_index(index: usize, len: usize, direction: i8, wrap: bool) -> Option<usize> {
    if direction < 0 {
        Some(index.saturating_sub(1))
    } else if index + 1 < len {
        Some(index + 1)
    } else {
        wrap.then_some(0)
    }
}

fn excluded_ids(ids: &[u64]) -> impl Fn(u64) -> bool + '_ {
    let set = (ids.len() > 8).then(|| {
        ids.iter()
            .copied()
            .collect::<std::collections::HashSet<_>>()
    });
    move |id| match &set {
        Some(set) => set.contains(&id),
        None => ids.contains(&id),
    }
}

fn preload_uri(snapshot: &Snapshot, repeat: RepeatMode) -> Option<&str> {
    let wrap = match repeat {
        RepeatMode::Off => false,
        RepeatMode::All => true,
        RepeatMode::One => return None,
    };
    let next = step_index(snapshot.index, snapshot.len(), 1, wrap)?;
    Some(snapshot.identity_at(next).1)
}

fn reject_chapter(uri: &str) -> bool {
    uri.starts_with("spotify:chapter:")
}

fn is_file_uri(uri: &str) -> bool {
    uri.starts_with("file:")
}

fn require_spotify(client: Option<&LiveClient>) -> Result<&LiveClient, UserMessage> {
    client.ok_or_else(missing_spotify)
}

fn missing_spotify() -> UserMessage {
    MessageCode::SpotifyClientIdMissing.into()
}

pub fn empty_event(external: bool, shuffle: bool) -> PlayerStateEvent {
    PlayerStateEvent {
        external,
        shuffle,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retune_spotify::tokens::{CachedTokenStore, InMemoryTokenStore, TokenStore};

    async fn delayed_backend_effect(
        playback: Arc<Playback>,
        id: u8,
        entered: mpsc::UnboundedSender<u8>,
        release: Arc<tokio::sync::Notify>,
        generation: u64,
        volume: u8,
    ) {
        let _backend = playback.backend.lock().await;
        entered.send(id).unwrap();
        release.notified().await;
        playback
            .commit_if_generation(generation, |state| state.volume = volume)
            .await;
    }

    #[tokio::test]
    async fn delayed_backend_effects_are_ordered_without_blocking_controller_state() {
        let playback = Arc::new(Playback::default());
        let generation = playback.state.lock().await.generation;
        let (entered, mut entries) = mpsc::unbounded_channel();
        let first_release = Arc::new(tokio::sync::Notify::new());
        let second_release = Arc::new(tokio::sync::Notify::new());
        let first = tokio::spawn(delayed_backend_effect(
            Arc::clone(&playback),
            1,
            entered.clone(),
            Arc::clone(&first_release),
            generation,
            25,
        ));
        assert_eq!(entries.recv().await, Some(1));
        let second = tokio::spawn(delayed_backend_effect(
            Arc::clone(&playback),
            2,
            entered,
            Arc::clone(&second_release),
            generation,
            50,
        ));

        let _ = tokio::time::timeout(Duration::from_millis(50), playback.state.lock())
            .await
            .expect("controller reads must not wait for a remote effect");
        assert!(
            entries.try_recv().is_err(),
            "remote effects must stay ordered"
        );

        playback.state.lock().await.generation = generation.wrapping_add(1);
        first_release.notify_one();
        assert_eq!(entries.recv().await, Some(2));
        second_release.notify_one();
        first.await.unwrap();
        second.await.unwrap();

        let state = playback.state.lock().await;
        assert_eq!(state.volume, 62, "stale effects must not commit");
    }

    #[test]
    fn immediate_reducer_actions_map_to_tauri_free_effects() {
        let event = empty_event(false, true);

        assert!(matches!(
            immediate_effect(ReducerAction::Emit(event.clone()), 1, 2),
            ImmediateAction::Effect(PlaybackEffect::PlayerState { state, started: 1 }) if state == event
        ));
        assert!(matches!(
            immediate_effect(ReducerAction::Error("offline".into()), 1, 2),
            ImmediateAction::Effect(PlaybackEffect::OperationError { message, play: 2 }) if message.message == "offline"
        ));
        assert!(matches!(
            immediate_effect(ReducerAction::TrackCompleted("spotify:track:one".into()), 1, 2),
            ImmediateAction::Effect(PlaybackEffect::Persist(PlaybackDurableEffect::RecordPlay(uri))) if uri == "spotify:track:one"
        ));
        assert!(matches!(
            immediate_effect(ReducerAction::Advance, 1, 2),
            ImmediateAction::Deferred(ReducerAction::Advance)
        ));
    }

    #[test]
    fn playback_setting_enums_use_exact_lowercase_wire_values() {
        for (backend, wire) in [
            (PlaybackBackend::Connect, "connect"),
            (PlaybackBackend::Local, "local"),
        ] {
            assert_eq!(
                serde_json::to_string(&backend).unwrap(),
                format!("\"{wire}\"")
            );
            assert_eq!(
                serde_json::from_str::<PlaybackBackend>(&format!("\"{wire}\"")).unwrap(),
                backend
            );
        }
        for (repeat, wire) in [
            (RepeatMode::Off, "off"),
            (RepeatMode::All, "all"),
            (RepeatMode::One, "one"),
        ] {
            assert_eq!(
                serde_json::to_string(&repeat).unwrap(),
                format!("\"{wire}\"")
            );
            assert_eq!(
                serde_json::from_str::<RepeatMode>(&format!("\"{wire}\"")).unwrap(),
                repeat
            );
        }
        assert!(!RepeatMode::Off.wraps());
        assert!(RepeatMode::All.wraps());
        assert!(!RepeatMode::One.wraps());
    }

    fn mixed_tracks() -> Vec<SnapshotTrack> {
        vec![
            SnapshotTrack {
                id: 1,
                uri: "file:///definitely/missing/one.mp3".into(),
                name: "File".into(),
                art: "Artist".into(),
                alb: "Album".into(),
                duration_secs: 60,
            },
            SnapshotTrack {
                id: 2,
                uri: "spotify:track:two".into(),
                name: "Spotify".into(),
                art: "Artist".into(),
                alb: "Album".into(),
                duration_secs: 60,
            },
        ]
    }

    #[test]
    #[ignore = "release queue edit timings"]
    fn audit_track_edit_queue() {
        let original = Snapshot::new(file_tracks(50000), 25000);
        let ids = (1..=500).collect::<Vec<_>>();
        let mut times = vec![];
        for _ in 0..11 {
            let mut snapshot = original.clone();
            let start = std::time::Instant::now();
            assert!(snapshot.exclude_matching(&excluded_ids(&ids)));
            times.push(start.elapsed());
            assert_eq!(snapshot.order.len(), 49500);
        }
        times.sort();
        eprintln!("EDIT queue {:?}", times[5]);
    }

    fn file_tracks(count: u64) -> Vec<SnapshotTrack> {
        (1..=count)
            .map(|id| SnapshotTrack {
                id,
                uri: format!("file:///definitely/missing/{id}.mp3"),
                name: id.to_string(),
                art: String::new(),
                alb: String::new(),
                duration_secs: 60,
            })
            .collect()
    }

    pub(super) fn client_without_playback_credentials() -> Arc<LiveClient> {
        let tokens: Box<dyn TokenStore> = Box::new(InMemoryTokenStore::new(None));
        Arc::new(SpotifyClient::new(
            "test",
            HttpTransport::new(),
            Arc::new(CachedTokenStore::new(tokens)),
        ))
    }

    #[tokio::test]
    async fn file_failures_do_not_attempt_spotify_session_recovery() {
        let playback = Playback::default();
        let resolver: Arc<ProviderResolver> =
            Arc::new(|| panic!("file failure must not connect to Spotify"));
        let event = NeutralEvent::Unavailable {
            generation: 1,
            request_id: 1,
            uri: "file:///missing.mp3".into(),
        };
        assert!(!playback.retry_interrupted_load(&event, &resolver).await);
    }

    #[tokio::test]
    #[ignore = "requires Spotify playback credentials, network, and an audio device"]
    async fn live_interrupted_load_recovers_same_track() {
        let path = std::env::var("RETUNE_PLAYBACK_PROBE_TOKENS").expect("dev token path");
        let tokens = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let store: Box<dyn TokenStore> = Box::new(InMemoryTokenStore::new(Some(tokens)));
        let client = Arc::new(SpotifyClient::new(
            "test",
            HttpTransport::new(),
            Arc::new(CachedTokenStore::new(store)),
        ));
        let playback = Arc::new(Playback::default());
        playback.set_requested_backend(PlaybackBackend::Local);
        let intent = playback.begin_play_intent();
        let cache = tempfile::tempdir().unwrap();
        let audio = *playback.audio.lock().unwrap();
        let mut local = LocalBackend::activate(
            &client,
            playback.events.clone(),
            1,
            0,
            audio_cache::AudioCacheStore::new(Some(cache.path().to_owned()))
                .open(audio.cache_gb)
                .await,
            Arc::new(audio_quality::QualityIndex::new(None)),
            audio,
        )
        .await
        .unwrap();
        let uri = "spotify:track:4YAEQfowheSnPLKJKD6alk";
        let snapshot = Snapshot::new(
            vec![
                SnapshotTrack {
                    id: 1,
                    uri: uri.into(),
                    name: "Follow You".into(),
                    art: "First to Eleven".into(),
                    alb: String::new(),
                    duration_secs: 235,
                },
                SnapshotTrack {
                    id: 2,
                    uri: "spotify:track:4SaYK1xomZ5jAIOnqClQsV".into(),
                    name: "Next track".into(),
                    art: String::new(),
                    alb: String::new(),
                    duration_secs: 295,
                },
            ],
            0,
        );
        {
            let mut state = playback.state.lock().await;
            state.reducer.set_snapshot(Some(snapshot.clone()));
            state.reducer.queue_load(uri, true);
            state.load_intent = intent;
        }
        local.interrupt_session_for_test();
        local.play(snapshot, true, 0, LoadCause::Manual).unwrap();
        *playback.backend.lock().await = PlayerBackend::Local(local);
        let mut receiver = playback.receiver.lock().unwrap().take().unwrap();
        let resolver: Arc<ProviderResolver> = Arc::new(move || Ok(client.clone()));
        let effects: Arc<EffectSink> = Arc::new(|effect| {
            assert!(
                !matches!(effect, PlaybackEffect::OperationError { .. }),
                "{effect:?}"
            );
        });
        tokio::time::timeout(Duration::from_secs(60), async {
            let mut failed = false;
            loop {
                let event = receiver.recv().await.unwrap();
                if matches!(&event, NeutralEvent::Unavailable { uri: failed_uri, .. } if failed_uri == uri) {
                    assert!(!failed, "retry also failed");
                    failed = true;
                }
                let recovered = matches!(&event, NeutralEvent::PositionChanged { uri: playing_uri, position_ms, .. } if playing_uri == uri && *position_ms >= 1000);
                playback.handle_event(event, &resolver, &effects).await;
                assert_eq!(playback.state.lock().await.reducer.snapshot().unwrap().index, 0);
                if recovered {
                    assert!(failed, "test must exercise a failed load before recovery");
                    break;
                }
            }
        }).await.expect("same track should recover and decode after reconnection");
        playback
            .backend
            .lock()
            .await
            .stop(None, LoadCause::Manual)
            .await
            .unwrap();
    }

    #[test]
    fn shuffle_only_permutes_future_and_restores_duplicate_occurrence() {
        let duplicate = SnapshotTrack {
            id: 1,
            uri: "file:///duplicate.mp3".into(),
            name: "Duplicate".into(),
            art: "Artist".into(),
            alb: "Album".into(),
            duration_secs: 60,
        };
        let mut snapshot = Snapshot::new(
            vec![
                duplicate.clone(),
                SnapshotTrack {
                    id: 2,
                    ..duplicate.clone()
                },
                duplicate.clone(),
                SnapshotTrack { id: 3, ..duplicate },
            ],
            0,
        );

        snapshot.set_shuffle_with(true, |suffix| suffix.reverse());
        assert_eq!(&*snapshot.order, [0, 3, 2, 1]);
        snapshot.index = 2;
        assert_eq!(snapshot.current().id, 1);

        snapshot.set_shuffle_with(false, |_| unreachable!());
        assert_eq!(&*snapshot.order, [0, 1, 2, 3]);
        assert_eq!(snapshot.index, 2);
        assert_eq!(snapshot.current().id, 1);
    }

    #[test]
    fn deterministic_shuffle_preserves_history_current_and_multiset() {
        let tracks = (1..=5)
            .map(|id| SnapshotTrack {
                id,
                uri: format!("file:///{id}.mp3"),
                name: id.to_string(),
                art: String::new(),
                alb: String::new(),
                duration_secs: 60,
            })
            .collect();
        let mut snapshot = Snapshot::new(tracks, 1);

        snapshot.set_shuffle_with(true, |suffix| suffix.reverse());

        assert_eq!(&*snapshot.order, [0, 1, 4, 3, 2]);
        assert_eq!(snapshot.index, 1);
        assert_eq!(snapshot.current().id, 2);
        let mut ids = snapshot
            .active_tracks()
            .into_iter()
            .map(|track| track.id)
            .collect::<Vec<_>>();
        ids.sort_unstable();
        assert_eq!(ids, [1, 2, 3, 4, 5]);
    }

    #[test]
    fn batch_exclusion_matches_individual_edits_with_duplicates_and_shuffle() {
        let mut tracks = file_tracks(32);
        tracks.extend(file_tracks(15));
        let mut batch = Snapshot::new(tracks, 5);
        batch.set_shuffle_with(true, |suffix| suffix.reverse());
        let mut singles = batch.clone();
        let ids = [1, 3, 4, 5, 6, 7, 9, 10, 11, 12, 12, 99];
        for id in ids {
            singles.exclude(id);
        }
        assert!(batch.exclude_matching(&excluded_ids(&ids)));
        assert_eq!(&*singles.order, &*batch.order);
        assert_eq!(batch.index, singles.index);
        assert_eq!(batch.current().id, 6);
        assert!(!batch.exclude_matching(&excluded_ids(&ids)));
    }

    #[test]
    fn excluding_a_track_keeps_the_current_instance_and_removes_the_rest() {
        let mut tracks = file_tracks(3);
        tracks.push(tracks[1].clone());
        let mut snapshot = Snapshot::new(tracks, 1);

        assert!(snapshot.exclude(2));
        assert_eq!(snapshot.current().id, 2);
        assert_eq!(
            snapshot
                .active_tracks()
                .into_iter()
                .map(|track| track.id)
                .collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert!(snapshot.exclude(1));
        assert_eq!(snapshot.current().id, 2);
        assert_eq!(snapshot.index, 0);
    }

    #[test]
    fn restoring_order_preserves_exclusions_and_the_current_duplicate() {
        let mut tracks = file_tracks(4);
        tracks.push(tracks[1].clone());
        let mut snapshot = Snapshot::new(tracks, 0);
        snapshot.set_shuffle_with(true, |suffix| suffix.reverse());
        snapshot.index = 1; // second occurrence of track 2
        let before = snapshot.clone();
        assert!(snapshot.exclude(1));
        assert!(snapshot.exclude(2)); // remove only the other occurrence
        let shuffled = snapshot.clone();
        snapshot.set_shuffle_with(false, |_| unreachable!());
        assert_eq!(&*snapshot.order, [2, 3, 4]);
        assert_eq!(snapshot.index, 2);
        assert_eq!(snapshot.current().id, 2);
        assert_eq!(&*shuffled.order, [4, 3, 2]);
        assert_eq!(&*before.order, [0, 4, 3, 2, 1]);
    }

    #[tokio::test]
    async fn exclusion_publishes_the_paused_position_without_a_transport_tick() {
        let playback = Arc::new(Playback::default());
        let tracks = file_tracks(3);
        let uri = tracks[1].uri.clone();
        {
            let mut state = playback.state.lock().await;
            let generation = state.generation;
            state.reducer.set_snapshot(Some(Snapshot::new(tracks, 1)));
            state.reducer.handle(NeutralEvent::ConnectState {
                generation,
                state: NeutralState {
                    uri: Some(uri),
                    position_ms: 17000,
                    ..Default::default()
                },
            });
            assert_eq!(state.reducer.state().queue_index, Some(1));
        }
        let mut receiver = playback.receiver.lock().unwrap().take().unwrap();
        let resolver: Arc<ProviderResolver> = Arc::new(|| Err("offline".into()));
        let (send, mut updates) = mpsc::unbounded_channel();
        let effects: Arc<EffectSink> = Arc::new(move |effect| send.send(effect).unwrap());
        playback.exclude_track(1).await;
        playback
            .handle_event(receiver.try_recv().unwrap(), &resolver, &effects)
            .await;
        let PlaybackEffect::PlayerState { state: player, .. } = updates.try_recv().unwrap() else {
            panic!("expected a session update");
        };
        assert_eq!((player.queue_index, player.queue_length), (Some(0), 2));
        assert_eq!(
            (player.track_id, player.elapsed, player.is_playing),
            (Some(2), 17, false)
        );
        assert!(updates.try_recv().is_err());
    }

    #[tokio::test]
    async fn toggling_shuffle_mid_song_does_not_load() {
        let playback = Playback::default();
        let mut tracks = mixed_tracks();
        tracks[1].uri = "file:///definitely/missing/two.mp3".into();
        playback.play(None, tracks, 0).await.unwrap();
        let before = playback.state.lock().await.file.request_id();

        playback
            .set_shuffle_with(true, |suffix| suffix.reverse())
            .await;

        let state = playback.state.lock().await;
        assert_eq!(state.file.request_id(), before);
        assert!(state.reducer.state().shuffle);
    }

    #[test]
    fn collection_start_shuffles_every_track_and_retains_canonical_order() {
        let mut shuffled = Snapshot::new_with(file_tracks(5), None, true, |order| order.reverse());
        assert_eq!(&*shuffled.order, [4, 3, 2, 1, 0]);
        assert_eq!(shuffled.index, 0);
        assert_eq!(shuffled.current().id, 5);
        shuffled.set_shuffle_with(false, |_| unreachable!());
        assert_eq!(&*shuffled.order, [0, 1, 2, 3, 4]);
        assert_eq!(shuffled.current().id, 5);
        let ordered = Snapshot::new_with(file_tracks(5), None, false, |_| unreachable!());
        assert_eq!(&*ordered.order, [0, 1, 2, 3, 4]);
        assert_eq!(ordered.current().id, 1);
    }

    #[tokio::test]
    async fn enabled_shuffle_constructs_exact_queue_then_event_advance_and_prev_follow_it() {
        let playback = Playback::default();
        playback.set_shuffle_with(true, |_| unreachable!()).await;
        let intent = playback.begin_play_intent();
        playback
            .play_with(None, file_tracks(5), Some(1), intent, |suffix| {
                suffix.reverse()
            })
            .await
            .unwrap();
        let mut state = playback.state.lock().await;
        let snapshot = state.reducer.snapshot().unwrap();
        assert_eq!(&*snapshot.order, [0, 1, 4, 3, 2]);
        assert_eq!(snapshot.index, 1);
        assert_eq!(snapshot.current().id, 2);
        let generation = state.generation;
        assert!(state
            .reducer
            .handle(NeutralEvent::RequestIdChanged {
                generation,
                request_id: 99,
            })
            .is_empty());
        let actions = state.reducer.handle(NeutralEvent::EndOfTrack {
            generation,
            request_id: 99,
            uri: "file:///definitely/missing/2.mp3".into(),
        });
        assert!(matches!(
            actions.as_slice(),
            [ReducerAction::TrackCompleted(_), ReducerAction::Advance]
        ));

        drop(state);
        playback.step(None, 1).await.unwrap();
        assert_eq!(
            playback
                .state
                .lock()
                .await
                .reducer
                .snapshot()
                .unwrap()
                .current()
                .id,
            5
        );
        playback.step(None, -1).await.unwrap();
        assert_eq!(
            playback
                .state
                .lock()
                .await
                .reducer
                .snapshot()
                .unwrap()
                .current()
                .id,
            2
        );
    }

    #[tokio::test]
    async fn advance_follows_shuffle_and_disable_restores_canonical_current() {
        let playback = Playback::default();
        let tracks = (1..=4)
            .map(|id| SnapshotTrack {
                id,
                uri: format!("file:///definitely/missing/{id}.mp3"),
                name: id.to_string(),
                art: String::new(),
                alb: String::new(),
                duration_secs: 60,
            })
            .collect();
        playback.play(None, tracks, 1).await.unwrap();
        playback
            .set_shuffle_with(true, |suffix| suffix.reverse())
            .await;

        playback.next(None).await.unwrap();
        {
            let state = playback.state.lock().await;
            let snapshot = state.reducer.snapshot().unwrap();
            assert_eq!(snapshot.current().id, 4);
            assert_eq!(&*snapshot.order, [0, 1, 3, 2]);
        }

        playback.set_shuffle_with(false, |_| unreachable!()).await;
        let state = playback.state.lock().await;
        let snapshot = state.reducer.snapshot().unwrap();
        assert_eq!(snapshot.current().id, 4);
        assert_eq!(snapshot.index, 3);
        assert_eq!(&*snapshot.order, [0, 1, 2, 3]);
    }

    #[tokio::test]
    async fn repeat_all_wraps_shuffled_active_order_while_shuffle_stays_on() {
        let playback = Playback::default();
        let tracks = (1..=4)
            .map(|id| SnapshotTrack {
                id,
                uri: format!("file:///definitely/missing/{id}.mp3"),
                name: id.to_string(),
                art: String::new(),
                alb: String::new(),
                duration_secs: 60,
            })
            .collect();
        playback.play(None, tracks, 1).await.unwrap();
        playback
            .set_shuffle_with(true, |suffix| suffix.reverse())
            .await;
        playback.set_repeat(None, RepeatMode::All).await.unwrap();

        playback.next(None).await.unwrap();
        playback.next(None).await.unwrap();
        playback.next(None).await.unwrap();

        let state = playback.state.lock().await;
        let snapshot = state.reducer.snapshot().unwrap();
        assert!(state.reducer.state().shuffle);
        assert_eq!(&*snapshot.order, [0, 1, 3, 2]);
        assert_eq!(snapshot.index, 0);
        assert_eq!(snapshot.current().id, 1);
    }

    #[test]
    fn file_volume_uses_squared_percent_curve() {
        assert_eq!(file::sink_volume(0), 0.0);
        assert_eq!(file::sink_volume(50), 0.25);
        assert_eq!(file::sink_volume(100), 1.0);
        assert_eq!(file::sink_volume(200), 1.0);
    }

    #[tokio::test]
    async fn all_file_queue_controls_work_without_spotify() {
        let playback = Playback::default();
        let tracks = vec![
            SnapshotTrack {
                id: 1,
                uri: "file:///definitely/missing/one.mp3".into(),
                name: "One".into(),
                art: "Artist".into(),
                alb: "Album".into(),
                duration_secs: 60,
            },
            SnapshotTrack {
                id: 2,
                uri: "file:///definitely/missing/two.mp3".into(),
                name: "Two".into(),
                art: "Artist".into(),
                alb: "Album".into(),
                duration_secs: 60,
            },
        ];

        playback.play(None, tracks, 0).await.unwrap();
        playback.toggle(None).await.unwrap();
        playback.seek(None, 10).await.unwrap();
        playback.set_volume(None, 25).await.unwrap();
        playback.next(None).await.unwrap();
        assert_eq!(
            playback
                .state
                .lock()
                .await
                .reducer
                .snapshot()
                .unwrap()
                .index,
            1
        );
        playback.prev(None).await.unwrap();
        assert_eq!(
            playback
                .state
                .lock()
                .await
                .reducer
                .snapshot()
                .unwrap()
                .index,
            0
        );
        playback.clear(None).await.unwrap();
        let state = playback.state.lock().await;
        assert!(!state.file.is_active());
        assert!(state.reducer.snapshot().is_none());
    }

    #[tokio::test]
    async fn stop_keeps_the_queue_until_playing_starts_the_track_again() {
        let playback = Playback::default();
        playback.play(None, file_tracks(3), 1).await.unwrap();
        let playing = playback.queue().await;
        assert!(playback.restart(None).await.unwrap().is_none());

        playback.stop(None).await.unwrap();
        // These act on a loaded track, and must not ask for Spotify instead.
        playback.toggle(None).await.unwrap();
        playback.set_playing(None, false).await.unwrap();
        playback.seek(None, 10).await.unwrap();
        {
            let state = playback.state.lock().await;
            assert!(!state.file.is_active());
            let stopped = state.reducer.state();
            assert_eq!((stopped.track_id, stopped.elapsed), (Some(2), 0));
            assert!(stopped.stopped && !stopped.is_playing);
        }
        let stopped = playback.queue().await;
        assert_eq!(stopped.revision(), playing.revision());
        assert_eq!((stopped.index(), stopped.len()), (Some(1), 3));

        let started = playback.restart(None).await.unwrap();
        assert_eq!(started, Some(PlayOutcome::Started));
        let state = playback.state.lock().await;
        assert!(state.file.is_active() && !state.reducer.state().stopped);
        assert_eq!(state.reducer.snapshot().unwrap().index, 1);
    }

    #[tokio::test]
    async fn a_read_queue_plays_from_any_position_until_it_changes() {
        let playback = Playback::default();
        assert_eq!(playback.queue().await.index(), None);
        playback.play(None, file_tracks(5), 0).await.unwrap();
        let queue = playback.queue().await;
        assert_eq!(queue.duration_secs(), 300);
        let jump = |queue: &PlayingQueue, index| {
            let revision = queue.revision();
            playback.play_queued(None, revision, index)
        };
        jump(&queue, 3).await.unwrap();
        assert_eq!(playback.queue().await.index(), Some(3));
        assert!(jump(&queue, 5).await.is_err());

        // Playing on does not change the queue. Everything here does.
        playback.next(None).await.unwrap();
        assert_eq!(playback.queue().await.revision(), queue.revision());
        jump(&queue, 0).await.unwrap();
        playback.set_shuffle_with(true, |rest| rest.reverse()).await;
        let shuffled = playback.queue().await;
        let ids = |queue: &PlayingQueue| {
            let track = |index| queue.get(index).unwrap().id;
            (0..queue.len()).map(track).collect::<Vec<_>>()
        };
        assert_eq!(ids(&shuffled), [1, 5, 4, 3, 2]);
        assert_eq!(ids(&queue), [1, 2, 3, 4, 5]);
        assert!(jump(&queue, 1).await.is_err());
        jump(&shuffled, 1).await.unwrap();
        assert_eq!(playback.queue().await.index(), Some(1));

        playback.exclude_track(4).await;
        let shorter = playback.queue().await;
        assert_eq!(ids(&shorter), [1, 5, 3, 2]);
        assert_ne!(shorter.revision(), shuffled.revision());
        let (cleared, _) = playback.clear(None).await.unwrap();
        assert_ne!(cleared.queue_revision, shorter.revision());
        assert_eq!(cleared.queue_revision, playback.queue().await.revision());
    }

    #[tokio::test]
    async fn added_tracks_play_last_and_do_not_disturb_what_plays() {
        let playback = Playback::default();
        let ids = |queue: &PlayingQueue| {
            let track = |index| queue.get(index).unwrap().id;
            (0..queue.len()).map(track).collect::<Vec<_>>()
        };
        let track = |id| file_tracks(id).pop().unwrap();

        // Nothing plays yet, so they wait.
        playback.add_tracks(file_tracks(2)).await;
        assert_eq!(ids(&playback.queue().await), [1, 2]);
        let waiting = playback.state.lock().await.reducer.state().clone();
        assert!(waiting.stopped && !waiting.is_playing);
        assert_eq!((waiting.track_id, waiting.queue_length), (Some(1), 2));

        playback.play(None, file_tracks(3), 1).await.unwrap();
        let before = playback.queue().await;
        playback.set_shuffle_with(true, |rest| rest.reverse()).await;
        playback.add_tracks(vec![track(5), track(4)]).await;
        let after = playback.queue().await;
        assert_eq!(ids(&after), [1, 2, 3, 5, 4]);
        assert_eq!(after.index(), Some(1));
        assert_eq!(after.duration_secs(), 5 * 60);
        assert_eq!(ids(&before), [1, 2, 3], "a queue that was read stays");
        assert_ne!(before.revision(), after.revision());

        // Outside the library, each still has an ID of its own.
        let outside = |id| SnapshotTrack {
            id: crate::playback_resources::OUTSIDE_LIBRARY,
            ..track(id)
        };
        playback.add_tracks(vec![outside(6)]).await;
        playback.add_tracks(vec![outside(7)]).await;
        let queue = playback.queue().await;
        assert_ne!(queue.get(5).unwrap().id, queue.get(6).unwrap().id);

        // Also after another frontend has taken the queue over.
        let left = playback.hand_over(None).await.unwrap();
        let next = Playback::default();
        next.expect_session(left.unwrap()).unwrap();
        // The files are missing, so playing them fails.
        let _ = next.take_over(None).await;
        next.add_tracks(vec![outside(8)]).await;
        let queue = next.queue().await;
        let rows: std::collections::HashSet<_> = ids(&queue).into_iter().collect();
        assert_eq!(rows.len(), 8);

        // The other one could not start, so this one goes on.
        playback.keep();
        let _ = playback.take_over(None).await;

        // Shuffle treats them like the others, and they stay when it ends.
        playback.set_shuffle_with(false, |_| unreachable!()).await;
        assert_eq!(ids(&playback.queue().await)[..5], [1, 2, 3, 5, 4]);
        for _ in 0..4 {
            playback.next(None).await.unwrap();
        }
        assert_eq!(playback.queue().await.index(), Some(5));
    }

    #[tokio::test]
    async fn a_queue_that_advances_is_not_the_play_that_is_prepared() {
        let playback = Playback::default();
        playback.play(None, file_tracks(3), 0).await.unwrap();
        let playing = playback.state.lock().await.reducer.play();
        let newer = playback.begin_play_intent();
        playback
            .step_for_intent(None, 1, LoadCause::Automatic, newer)
            .await
            .unwrap();
        assert_eq!(playback.queue().await.index(), Some(1));
        assert_eq!(playback.state.lock().await.reducer.play(), playing);
        playback.next(None).await.unwrap();
        let chosen = playback.state.lock().await.reducer.play();
        assert_eq!(chosen, playback.current_play_intent());
    }

    #[tokio::test]
    async fn a_refused_track_fails_its_own_play_and_not_what_plays() {
        let playback = Arc::new(Playback::default());
        playback.play(None, file_tracks(1), 0).await.unwrap();
        let mut receiver = playback.receiver.lock().unwrap().take().unwrap();
        let mut chapter = file_tracks(1);
        chapter[0].uri = "spotify:chapter:one".into();
        playback.play(None, chapter, 0).await.unwrap();
        let refused = loop {
            let event = receiver.recv().await.unwrap();
            if matches!(event, NeutralEvent::Refused { .. }) {
                break event;
            }
        };
        let resolver: Arc<ProviderResolver> = Arc::new(|| Err("offline".into()));
        let (send, mut effects) = mpsc::unbounded_channel();
        let sink: Arc<EffectSink> = Arc::new(move |effect| send.send(effect).unwrap());
        playback.handle_event(refused, &resolver, &sink).await;
        let PlaybackEffect::OperationError { message, play } = effects.try_recv().unwrap() else {
            panic!("expected an error");
        };
        assert_eq!(message.reason, MessageCode::AudiobooksUnsupported);
        assert_eq!(play, playback.current_play_intent());
        assert_ne!(play, playback.state.lock().await.reducer.play());
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_else_plays_during_a_handover() {
        let playback = Playback::default();
        playback.play(None, file_tracks(3), 1).await.unwrap();
        {
            // Its pause is never reported, so the handover waits for that.
            let mut state = playback.state.lock().await;
            let generation = state.generation;
            let uri = state.reducer.snapshot().unwrap().current().uri.clone();
            state.reducer.handle(NeutralEvent::RequestIdChanged {
                generation,
                request_id: 7,
            });
            state.reducer.handle(NeutralEvent::Playing {
                generation,
                request_id: 7,
                uri,
                position_ms: 9_000,
            });
            assert!(state.reducer.state().is_playing);
        }
        let (left, late) = tokio::join!(
            playback.hand_over(None),
            playback.play(None, file_tracks(1), 0)
        );
        late.unwrap();
        let left = serde_json::to_value(left.unwrap().unwrap()).unwrap();
        assert_eq!(
            (&left["index"], left["tracks"].as_array().unwrap().len()),
            (&1.into(), 3)
        );
        assert_eq!(left["place"]["playing"], true);
        assert_eq!(left["place"]["position_ms"], 9_000);
        assert_eq!(playback.queue().await.len(), 3);
        assert!(playback.state.lock().await.reducer.state().stopped);
    }

    #[tokio::test]
    async fn local_files_start_at_the_saved_or_last_chosen_volume() {
        let playback = Playback::new(
            RepeatMode::Off,
            false,
            17,
            100,
            *Playback::default().audio.lock().unwrap(),
            None,
        );
        let file = || SnapshotTrack {
            id: 1,
            uri: "file:///definitely/missing/one.mp3".into(),
            name: "One".into(),
            art: "Artist".into(),
            alb: "Album".into(),
            duration_secs: 60,
        };
        playback.play(None, vec![file()], 0).await.unwrap();
        assert_eq!(playback.state.lock().await.file.volume(), 17);
        playback.stop(None).await.unwrap();

        // Nothing is playing and Spotify is not set up.
        playback.set_volume(None, 25).await.unwrap();
        playback.play(None, vec![file()], 0).await.unwrap();
        assert_eq!(playback.state.lock().await.file.volume(), 25);
    }

    #[tokio::test]
    async fn missing_playback_authorization_does_not_commit_a_spotify_queue() {
        let playback = Playback::default();
        playback.set_requested_backend(PlaybackBackend::Local);
        let track = mixed_tracks().pop().unwrap();
        let outcome = playback
            .play(Some(client_without_playback_credentials()), vec![track], 0)
            .await
            .unwrap();

        assert!(matches!(
            outcome,
            PlayOutcome::PlaybackAuthorizationRequired(PlaybackAuthorizationPrompt {
                reason: PlaybackAuthorizationReason::Missing,
                target_track_id: 2,
                ref target_track_uri,
                ..
            }) if target_track_uri == "spotify:track:two"
        ));
        assert!(playback.state.lock().await.reducer.snapshot().is_none());
    }

    #[test]
    fn play_outcome_wire_shape_matches_the_shared_frontend_fixture() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/play-outcomes.json")).unwrap();
        assert_eq!(
            serde_json::to_value(PlayOutcome::Started).unwrap(),
            fixture["started"]
        );
        assert_eq!(
            serde_json::to_value(PlayOutcome::PlaybackAuthorizationRequired(
                PlaybackAuthorizationPrompt {
                    reason: PlaybackAuthorizationReason::Missing,
                    message: "Authorize playback.".into(),
                    target_track_id: 2,
                    target_track_uri: "spotify:track:two".into(),
                    intent: 1,
                }
            ))
            .unwrap(),
            fixture["playbackAuthorizationRequired"]
        );
    }

    #[tokio::test]
    async fn local_files_remain_playable_without_playback_authorization() {
        let playback = Playback::default();
        playback.set_requested_backend(PlaybackBackend::Local);

        assert_eq!(
            playback.play(None, file_tracks(1), 0).await.unwrap(),
            PlayOutcome::Started
        );
        assert!(playback.state.lock().await.file.is_active());
    }

    #[tokio::test]
    async fn playback_auth_failure_does_not_advance_from_a_local_file() {
        let playback = Playback::default();
        playback.set_requested_backend(PlaybackBackend::Local);
        playback.play(None, mixed_tracks(), 0).await.unwrap();

        assert!(matches!(
            playback
                .next(Some(client_without_playback_credentials()))
                .await
                .unwrap(),
            PlayOutcome::PlaybackAuthorizationRequired(PlaybackAuthorizationPrompt {
                reason: PlaybackAuthorizationReason::Missing,
                target_track_id: 2,
                ref target_track_uri,
                ..
            }) if target_track_uri == "spotify:track:two"
        ));
        let state = playback.state.lock().await;
        assert_eq!(state.reducer.snapshot().unwrap().index, 0);
        assert!(state.file.is_active());
    }

    #[tokio::test]
    async fn manual_next_and_prev_do_not_complete_tracks() {
        let playback = Playback::default();
        let mut receiver = playback
            .receiver
            .lock()
            .expect("playback receiver mutex poisoned")
            .take()
            .unwrap();
        let mut tracks = mixed_tracks();
        tracks[1].uri = "file:///definitely/missing/two.mp3".into();
        playback
            .state
            .lock()
            .await
            .reducer
            .set_snapshot(Some(Snapshot::new(tracks, 0)));

        for (step, expected_uri) in [(1, "two.mp3"), (-1, "one.mp3")] {
            if step == 1 {
                playback.next(None).await.unwrap();
            } else {
                playback.prev(None).await.unwrap();
            }
            let mut state = playback.state.lock().await;
            loop {
                let event = receiver.recv().await.unwrap();
                let loaded_destination = matches!(&event, NeutralEvent::Loading { uri, .. } if uri.ends_with(expected_uri));
                assert!(!state
                    .reducer
                    .handle(event)
                    .iter()
                    .any(|action| matches!(action, ReducerAction::TrackCompleted(_))));
                if loaded_destination {
                    break;
                }
            }
        }
    }

    #[tokio::test]
    async fn mixed_boundaries_route_by_destination_without_spotify() {
        let playback = Playback::default();
        playback.play(None, mixed_tracks(), 0).await.unwrap();

        assert_eq!(playback.next(None).await.unwrap_err(), missing_spotify());
        {
            let state = playback.state.lock().await;
            assert_eq!(state.reducer.snapshot().unwrap().index, 1);
            assert!(!state.file.is_active());
        }

        playback.prev(None).await.unwrap();
        let state = playback.state.lock().await;
        assert_eq!(state.reducer.snapshot().unwrap().index, 0);
        assert!(state.file.is_active());
    }

    #[tokio::test]
    async fn clientless_spotify_failure_keeps_queue_for_later_file_selection() {
        let playback = Playback::default();

        assert_eq!(
            playback.play(None, mixed_tracks(), 1).await.unwrap_err(),
            missing_spotify()
        );
        {
            let state = playback.state.lock().await;
            assert_eq!(state.reducer.snapshot().unwrap().index, 1);
            assert!(!state.file.is_active());
        }

        playback.prev(None).await.unwrap();
        let state = playback.state.lock().await;
        assert_eq!(state.reducer.snapshot().unwrap().index, 0);
        assert!(state.file.is_active());
    }

    #[tokio::test]
    async fn file_boundary_loading_identifies_destination() {
        let playback = Playback::default();
        let mut receiver = playback
            .receiver
            .lock()
            .expect("playback receiver mutex poisoned")
            .take()
            .unwrap();

        assert_eq!(
            playback.play(None, mixed_tracks(), 1).await.unwrap_err(),
            missing_spotify()
        );
        playback.prev(None).await.unwrap();

        let request = receiver.recv().await.unwrap();
        let loading = receiver.recv().await.unwrap();
        let mut state = playback.state.lock().await;
        assert!(state.reducer.handle(request).is_empty());
        let actions = state.reducer.handle(loading);
        let [ReducerAction::Emit(event)] = actions.as_slice() else {
            panic!("file load should emit destination state");
        };
        assert_eq!(
            event.uri.as_deref(),
            Some("file:///definitely/missing/one.mp3")
        );
        assert_eq!(event.track_id, Some(1));
    }

    #[tokio::test]
    async fn repeat_all_wraps_from_spotify_to_file_without_spotify() {
        let playback = Playback::default();
        assert_eq!(
            playback.play(None, mixed_tracks(), 1).await.unwrap_err(),
            missing_spotify()
        );
        playback.set_repeat(None, RepeatMode::All).await.unwrap();

        playback.next(None).await.unwrap();
        let state = playback.state.lock().await;
        assert_eq!(state.reducer.snapshot().unwrap().index, 0);
        assert!(state.file.is_active());
    }

    #[tokio::test]
    async fn repeat_all_wraps_last_file_to_first_file() {
        let playback = Playback::default();
        let mut tracks = mixed_tracks();
        tracks[1].uri = "file:///definitely/missing/two.mp3".into();
        playback.set_repeat(None, RepeatMode::All).await.unwrap();
        playback.play(None, tracks, 1).await.unwrap();

        playback.next(None).await.unwrap();
        let state = playback.state.lock().await;
        assert_eq!(state.reducer.snapshot().unwrap().index, 0);
        assert!(state.file.is_active());
    }

    #[tokio::test]
    async fn repeat_off_stops_after_the_remaining_tracks() {
        let playback = Playback::default();
        playback.play(None, file_tracks(5), 2).await.unwrap();

        playback.next(None).await.unwrap();
        playback.next(None).await.unwrap();

        {
            let state = playback.state.lock().await;
            let snapshot = state.reducer.snapshot().unwrap();
            assert_eq!(&*snapshot.order, [0, 1, 2, 3, 4]);
            assert_eq!(snapshot.index, 4);
            assert_eq!(snapshot.current().id, 5);
        }

        playback.next(None).await.unwrap();
        let state = playback.state.lock().await;
        let snapshot = state.reducer.snapshot().unwrap();
        assert_eq!(&*snapshot.order, [0, 1, 2, 3, 4]);
        assert_eq!(snapshot.index, 4);
        assert_eq!(snapshot.current().id, 5);
        assert!(!state.file.is_active());
    }

    #[tokio::test]
    async fn repeat_one_completion_reloads_shuffled_active_current() {
        let playback = Playback::default();
        let mut receiver = playback
            .receiver
            .lock()
            .expect("playback receiver mutex poisoned")
            .take()
            .unwrap();
        playback.set_shuffle_with(true, |_| unreachable!()).await;
        let intent = playback.begin_play_intent();
        playback
            .play_with(None, file_tracks(4), Some(1), intent, |suffix| {
                suffix.reverse()
            })
            .await
            .unwrap();
        let request = receiver.recv().await.unwrap();
        let mut state = playback.state.lock().await;
        assert!(state.reducer.handle(request).is_empty());
        state.reducer.set_repeat(RepeatMode::One);
        let generation = state.generation;
        assert!(matches!(
            state
                .reducer
                .handle(NeutralEvent::EndOfTrack {
                    generation,
                    request_id: 1,
                    uri: "file:///definitely/missing/2.mp3".into(),
                })
                .as_slice(),
            [ReducerAction::TrackCompleted(_), ReducerAction::Reload]
        ));
        let before = state.file.request_id();
        drop(state);
        let mut backend = playback.backend.lock().await;
        playback
            .load_current_locked(&mut backend, None, LoadCause::Automatic, intent)
            .await
            .unwrap();
        drop(backend);
        let state = playback.state.lock().await;
        let snapshot = state.reducer.snapshot().unwrap();
        assert_eq!(&*snapshot.order, [0, 1, 3, 2]);
        assert_eq!(snapshot.index, 1);
        assert_eq!(snapshot.current().id, 2);
        assert_eq!(state.file.request_id(), before + 1);
        assert!(state.file.is_active());
    }

    #[tokio::test]
    async fn missing_file_advance_routes_into_spotify_destination() {
        let playback = Playback::default();
        let mut receiver = playback
            .receiver
            .lock()
            .expect("playback receiver mutex poisoned")
            .take()
            .unwrap();
        playback.play(None, mixed_tracks(), 0).await.unwrap();

        let mut state = playback.state.lock().await;
        assert!(state
            .reducer
            .handle(receiver.recv().await.unwrap())
            .is_empty());
        assert!(matches!(
            state
                .reducer
                .handle(receiver.recv().await.unwrap())
                .as_slice(),
            [ReducerAction::Emit(_)]
        ));
        assert!(matches!(
            state
                .reducer
                .handle(receiver.recv().await.unwrap())
                .as_slice(),
            [ReducerAction::Error(_), ReducerAction::Advance]
        ));

        drop(state);
        assert_eq!(
            UserMessage::from(playback.step(None, 1).await.unwrap_err()),
            missing_spotify()
        );
        let state = playback.state.lock().await;
        assert_eq!(state.reducer.snapshot().unwrap().index, 1);
        assert!(!state.file.is_active());
    }

    #[tokio::test]
    async fn active_local_backend_stops_before_file_load_without_client() {
        let playback = Playback::default();
        let tracks = mixed_tracks();
        let mut backend = playback.backend.lock().await;
        let mut state = playback.state.lock().await;
        *backend = PlayerBackend::Local(LocalBackend::with_snapshot_for_test(Snapshot::new(
            tracks.clone(),
            1,
        )));
        state.reducer.set_snapshot(Some(Snapshot::new(tracks, 0)));
        drop(state);
        let intent = playback.current_play_intent();

        playback
            .load_current_locked(&mut backend, None, LoadCause::Automatic, intent)
            .await
            .unwrap();

        let PlayerBackend::Local(local) = &*backend else {
            panic!("local backend should remain selected");
        };
        assert!(!local.has_snapshot());
        assert!(playback.state.lock().await.file.is_active());
    }

    #[tokio::test]
    async fn audio_settings_wait_for_a_session_that_is_starting() {
        let playback = Playback::default();
        let audio = AudioSettings {
            cache_gb: 1,
            ..*playback.audio.lock().unwrap()
        };
        // Activation holds the backend from reading settings to installing.
        let starting = playback.backend.lock().await;
        let mut change = Box::pin(playback.set_audio(audio));
        assert!(tokio::time::timeout(Duration::from_millis(50), &mut change)
            .await
            .is_err());
        assert_eq!(playback.audio.lock().unwrap().cache_gb, 2);
        playback.local_active.store(true, Ordering::Release);
        drop(starting);

        assert!(change.await);

        assert!(playback.is_local_active().await);
        assert!(!playback.set_audio(audio).await);
    }

    #[tokio::test]
    async fn clears_only_files_of_other_qualities() {
        use librespot_metadata::audio::AudioFileFormat;
        let dir = tempfile::tempdir().unwrap();
        let playback = Playback {
            audio_cache: audio_cache::AudioCacheStore::new(Some(dir.path().to_owned())),
            ..Playback::default()
        };
        let cache = playback.audio_cache.open(1).await.unwrap();
        for (id, bytes) in [(1, 100), (2, 200), (3, 400)] {
            let file = librespot_core::FileId([id; 20]);
            cache
                .save_file(file, &mut vec![0_u8; bytes].as_slice())
                .unwrap();
        }
        // File 3 was never identified, so it is only cleared with the rest.
        playback
            .audio_cache
            .qualities()
            .record(&audio_quality::tests::files(&[
                (AudioFileFormat::OGG_VORBIS_160, 1),
                (AudioFileFormat::OGG_VORBIS_320, 2),
            ]));
        let usage = |bytes, other_quality_bytes| AudioCacheUsage {
            bytes,
            other_quality_bytes,
        };
        for (bitrate, other) in [(160, 200), (320, 100)] {
            assert_eq!(
                playback.audio_cache_usage(bitrate).await,
                Ok(usage(700, other))
            );
        }
        assert!(playback.audio_cache_usage(128).await.is_err());
        // Saved after the request was made.
        assert!(playback.clear_audio_cache(320, true, || 160).await.is_err());
        assert_eq!(playback.audio_cache_usage(320).await, Ok(usage(700, 100)));

        assert_eq!(
            playback.clear_audio_cache(320, true, || 320).await,
            Ok(usage(600, 0))
        );
        assert_eq!(
            playback.clear_audio_cache(320, true, || 320).await,
            Ok(usage(600, 0))
        );
        assert_eq!(
            playback.clear_audio_cache(320, false, || 320).await,
            Ok(usage(0, 0))
        );
    }

    #[tokio::test]
    async fn a_session_starting_during_a_clear_opens_the_cache_afterwards() {
        let dir = tempfile::tempdir().unwrap();
        let playback = Playback {
            audio_cache: audio_cache::AudioCacheStore::new(Some(dir.path().to_owned())),
            ..Playback::default()
        };
        let earlier = playback.audio_cache.turn().await;
        let mut clear = Box::pin(playback.clear_audio_cache(320, false, || 320));
        assert!(tokio::time::timeout(Duration::from_millis(50), &mut clear)
            .await
            .is_err());

        // Playback controls stay available while the clear waits.
        assert!(playback.backend.try_lock().is_ok());
        let mut open = Box::pin(playback.audio_cache.open(1));
        assert!(tokio::time::timeout(Duration::from_millis(50), &mut open)
            .await
            .is_err());
        drop(earlier);
        // The next turn belongs to the clear, which is not being polled.
        assert!(tokio::time::timeout(Duration::from_millis(50), &mut open)
            .await
            .is_err());

        assert_eq!(clear.await, Ok(AudioCacheUsage::default()));
        assert!(open.await.is_some());
    }

    #[tokio::test]
    async fn audio_changes_leave_a_playing_file_alone() {
        let playback = Arc::new(Playback::default());
        let tracks = file_tracks(1);
        let uri = tracks[0].uri.clone();
        *playback.backend.lock().await = PlayerBackend::Local(
            LocalBackend::with_snapshot_for_test(Snapshot::new(tracks.clone(), 0)),
        );
        playback.local_active.store(true, Ordering::Release);
        let (generation, request_id) = {
            let mut state = playback.state.lock().await;
            state.reducer.set_snapshot(Some(Snapshot::new(tracks, 0)));
            state.reducer.queue_load(&uri, true);
            state.file.load(&uri, true, 0).unwrap();
            let (generation, request_id) = (state.generation, state.file.request_id());
            state.reducer.handle(NeutralEvent::RequestIdChanged {
                generation,
                request_id,
            });
            (generation, request_id)
        };

        playback.invalidate_local().await;
        // Needs no Spotify credential, because nothing is recreated.
        playback
            .revalidate(&client_without_playback_credentials())
            .await
            .unwrap();
        let provider: Arc<ProviderResolver> = Arc::new(|| Err("no provider".into()));
        let effects: Arc<EffectSink> = Arc::new(|_| {});
        playback
            .handle_event(
                NeutralEvent::Disconnected { generation },
                &provider,
                &effects,
            )
            .await;

        let mut state = playback.state.lock().await;
        assert!(state.file.is_active());
        assert_eq!(state.generation, generation);
        assert!(state.spotify_resume_point().is_none());
        assert!(state
            .reducer
            .handle(NeutralEvent::EndOfTrack {
                generation,
                request_id,
                uri,
            })
            .contains(&ReducerAction::Advance));
    }

    #[tokio::test]
    async fn invalidating_the_local_player_keeps_the_position() {
        let playback = Playback::default();
        let tracks = file_tracks(1);
        let uri = tracks[0].uri.clone();
        *playback.backend.lock().await = PlayerBackend::Local(
            LocalBackend::with_snapshot_for_test(Snapshot::new(tracks.clone(), 0)),
        );
        playback.local_active.store(true, Ordering::Release);
        {
            let mut state = playback.state.lock().await;
            let generation = state.generation;
            state.reducer.set_snapshot(Some(Snapshot::new(tracks, 0)));
            state.reducer.queue_load(&uri, true);
            state.reducer.handle(NeutralEvent::RequestIdChanged {
                generation,
                request_id: 1,
            });
            state.reducer.handle(NeutralEvent::Playing {
                generation,
                request_id: 1,
                uri,
                position_ms: 1_234,
            });
        }

        playback.invalidate_local().await;

        let state = playback.state.lock().await;
        assert_eq!(state.reducer.position_ms(), 1_234);
        assert!(state.reducer.state().is_playing);
    }

    #[tokio::test]
    async fn connect_boundary_returns_to_controller_for_file_load() {
        let playback = Playback::default();
        let mut receiver = playback
            .receiver
            .lock()
            .expect("playback receiver mutex poisoned")
            .take()
            .unwrap();
        let mut tracks = mixed_tracks();
        tracks.reverse();
        let mut state = playback.state.lock().await;
        state.reducer.set_snapshot(Some(Snapshot::new(tracks, 0)));
        let generation = state.generation;

        assert_eq!(
            state.reducer.handle(NeutralEvent::ConnectBoundary {
                generation,
                uri: "spotify:track:two".into(),
            }),
            [
                ReducerAction::TrackCompleted("spotify:track:two".into()),
                ReducerAction::Advance
            ]
        );
        drop(state);
        playback.step(None, 1).await.unwrap();
        let mut state = playback.state.lock().await;
        assert_eq!(state.reducer.snapshot().unwrap().index, 1);
        assert!(state.file.is_active());

        assert!(state
            .reducer
            .handle(receiver.recv().await.unwrap())
            .is_empty());
        let actions = state.reducer.handle(receiver.recv().await.unwrap());
        let [ReducerAction::Emit(event)] = actions.as_slice() else {
            panic!("file load should emit destination state");
        };
        assert_eq!(
            event.uri.as_deref(),
            Some("file:///definitely/missing/one.mp3")
        );
        assert_eq!(event.track_id, Some(1));
    }

    #[tokio::test]
    async fn failed_switch_keeps_connect_backend() {
        let playback = Playback::default();
        let intent = playback.set_requested_backend(PlaybackBackend::Local);
        let result = playback
            .switch_to_local_with(None, intent, |_, _| async {
                Err("preflight failed".into())
            })
            .await;
        assert_eq!(result.unwrap_err().message, "preflight failed");
        assert!(!playback.is_local_active().await);
    }

    #[tokio::test]
    async fn stale_local_activation_cannot_replace_newer_connect_intent() {
        let playback = Arc::new(Playback::default());
        let prepared = Arc::new(tokio::sync::Barrier::new(2));
        let release = Arc::new(tokio::sync::Barrier::new(2));
        let intent = playback.set_requested_backend(PlaybackBackend::Local);
        let activation = tokio::spawn({
            let playback = Arc::clone(&playback);
            let prepared = Arc::clone(&prepared);
            let release = Arc::clone(&release);
            async move {
                playback
                    .switch_to_local_with(None, intent, |_, _| async {
                        prepared.wait().await;
                        release.wait().await;
                        Ok(LocalBackend::with_snapshot_for_test(Snapshot::new(
                            file_tracks(1),
                            0,
                        )))
                    })
                    .await
            }
        });

        prepared.wait().await;
        playback.switch_to_connect().await;
        let connect_generation = playback.state.lock().await.generation;
        release.wait().await;
        activation.await.unwrap().unwrap();

        assert!(matches!(
            *playback.backend.lock().await,
            PlayerBackend::Connect(_)
        ));
        assert_eq!(playback.state.lock().await.generation, connect_generation);
    }

    #[tokio::test]
    async fn startup_keeps_a_session_that_a_play_command_installed() {
        let playback = Playback::default();
        let intent = playback.set_requested_backend(PlaybackBackend::Local);
        let mut attempts = 0;

        playback
            .switch_to_local_with(None, intent, |_, _| {
                attempts += 1;
                let first = attempts == 1;
                let playback = &playback;
                async move {
                    if first {
                        let mut playing =
                            LocalBackend::with_snapshot_for_test(Snapshot::new(file_tracks(2), 1));
                        playing.set_volume_for_test(17);
                        *playback.backend.lock().await = PlayerBackend::Local(playing);
                        playback.local_active.store(true, Ordering::Release);
                        playback
                            .clear_audio_cache(320, false, || 320)
                            .await
                            .unwrap();
                    }
                    Ok(LocalBackend::with_snapshot_for_test(Snapshot::new(
                        file_tracks(1),
                        0,
                    )))
                }
            })
            .await
            .unwrap();

        assert_eq!(attempts, 1);
        let backend = playback.backend.lock().await;
        assert!(matches!(&*backend, PlayerBackend::Local(local) if local.volume() == 17));
    }

    #[tokio::test]
    async fn startup_prepares_again_after_an_audio_change_or_clear() {
        for clear in [false, true] {
            let playback = Playback::default();
            let intent = playback.set_requested_backend(PlaybackBackend::Local);
            let changed = AudioSettings {
                cache_gb: 1,
                ..*playback.audio.lock().unwrap()
            };
            let prepared = Mutex::new(Vec::new());

            playback
                .switch_to_local_with(None, intent, |audio: AudioSettings, _| {
                    let (playback, prepared) = (&playback, &prepared);
                    async move {
                        let cache_gb = audio.cache_gb;
                        prepared.lock().unwrap().push(cache_gb);
                        if prepared.lock().unwrap().len() == 1 {
                            // Arrives after this attempt has read its settings.
                            if clear {
                                playback
                                    .clear_audio_cache(320, false, || 320)
                                    .await
                                    .unwrap();
                            } else {
                                playback.set_audio(changed).await;
                            }
                        }
                        Ok(LocalBackend::with_snapshot_for_test(Snapshot::new(
                            file_tracks(1),
                            0,
                        )))
                    }
                })
                .await
                .unwrap();

            let expected = if clear { [2, 2] } else { [2, 1] };
            assert_eq!(*prepared.lock().unwrap(), expected);
            assert!(playback.is_local_active().await);
        }
    }

    #[tokio::test]
    async fn startup_leaves_a_file_started_during_preparation_alone() {
        let playback = Playback::default();
        let intent = playback.set_requested_backend(PlaybackBackend::Local);
        let tracks = file_tracks(1);
        let uri = tracks[0].uri.clone();

        playback
            .switch_to_local_with(None, intent, |_, _| {
                let (playback, tracks) = (&playback, tracks.clone());
                async move {
                    playback.play(None, tracks.clone(), 0).await.unwrap();
                    let mut state = playback.state.lock().await;
                    let (generation, request_id) = (state.generation, state.file.request_id());
                    state.reducer.handle(NeutralEvent::RequestIdChanged {
                        generation,
                        request_id,
                    });
                    Ok(LocalBackend::with_snapshot_for_test(Snapshot::new(
                        tracks, 0,
                    )))
                }
            })
            .await
            .unwrap();

        assert!(!playback.is_local_active().await);
        let mut state = playback.state.lock().await;
        assert!(state.file.is_active());
        let (generation, request_id) = (state.generation, state.file.request_id());
        assert!(state
            .reducer
            .handle(NeutralEvent::EndOfTrack {
                generation,
                request_id,
                uri,
            })
            .contains(&ReducerAction::Advance));
    }

    #[tokio::test]
    async fn missing_credentials_are_reported_without_waiting_for_the_cache() {
        for recreate in [false, true] {
            let playback = Playback::default();
            playback.set_requested_backend(PlaybackBackend::Local);
            if recreate {
                *playback.backend.lock().await = PlayerBackend::Local(
                    LocalBackend::with_snapshot_for_test(Snapshot::new(file_tracks(1), 0)),
                );
            }
            let _busy = playback.audio_cache.turn().await;
            let mut track = file_tracks(1);
            track[0].uri = "spotify:track:1".into();

            let outcome = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                playback.play(Some(client_without_playback_credentials()), track, 0),
            )
            .await
            .expect("must not wait for the cache")
            .unwrap();

            assert!(matches!(
                outcome,
                PlayOutcome::PlaybackAuthorizationRequired(_)
            ));
        }
    }

    #[tokio::test]
    async fn older_prepared_play_cannot_replace_a_newer_play_intent() {
        let playback = Arc::new(Playback::default());
        let older = playback.begin_play_intent();
        let release = Arc::new(tokio::sync::Notify::new());
        let delayed = tokio::spawn({
            let playback = Arc::clone(&playback);
            let release = Arc::clone(&release);
            async move {
                release.notified().await;
                let mut stale = file_tracks(1);
                stale[0].id = 99;
                playback
                    .play_for_intent(None, stale, Some(0), older)
                    .await
                    .unwrap();
            }
        });
        let newer = playback.begin_play_intent();

        playback
            .play_for_intent(None, file_tracks(1), Some(0), newer)
            .await
            .unwrap();
        release.notify_one();
        delayed.await.unwrap();

        assert_eq!(
            playback
                .state
                .lock()
                .await
                .reducer
                .snapshot()
                .unwrap()
                .current()
                .id,
            1
        );
    }

    #[tokio::test]
    async fn stale_authorization_cleanup_cannot_stop_a_newer_play() {
        let playback = Playback::default();
        let stale_intent = playback.begin_play_intent();
        let prompt = PlaybackAuthorizationPrompt {
            reason: PlaybackAuthorizationReason::Missing,
            message: "Authorize playback.".into(),
            target_track_id: 99,
            target_track_uri: "spotify:track:stale".into(),
            intent: stale_intent,
        };
        playback.play(None, file_tracks(1), 0).await.unwrap();

        assert!(playback
            .stop_for_authorization(None, prompt)
            .await
            .is_empty());
        let state = playback.state.lock().await;
        assert!(state.file.is_active());
        assert_eq!(state.reducer.snapshot().unwrap().current().id, 1);
    }

    #[tokio::test]
    async fn stop_and_backend_switch_invalidate_a_pending_play() {
        let playback = Playback::default();
        let stopped = playback.begin_play_intent();
        playback.stop(None).await.unwrap();
        playback
            .play_for_intent(None, file_tracks(1), Some(0), stopped)
            .await
            .unwrap();
        assert!(playback.state.lock().await.reducer.snapshot().is_none());

        let switched = playback.begin_play_intent();
        playback.set_requested_backend(PlaybackBackend::Connect);
        playback
            .play_for_intent(None, file_tracks(1), Some(0), switched)
            .await
            .unwrap();
        assert!(playback.state.lock().await.reducer.snapshot().is_none());
    }

    #[tokio::test]
    async fn idle_transport_commands_are_noops() {
        let playback = Playback::default();

        playback.toggle(None).await.unwrap();
        playback.next(None).await.unwrap();
        playback.prev(None).await.unwrap();
        playback.seek(None, 42).await.unwrap();
    }

    #[tokio::test]
    async fn reconnect_stops_when_generation_is_superseded() {
        let tokens: Box<dyn TokenStore> = Box::new(InMemoryTokenStore::new(None));
        let client = SpotifyClient::new(
            "test",
            HttpTransport::new(),
            Arc::new(CachedTokenStore::new(tokens)),
        );
        assert!(!Playback::default().try_reconnect(&client, 0).await.unwrap());
    }

    #[test]
    fn volume_mapping_endpoints_are_exact() {
        assert_eq!(local::soft_volume(0), 0.0);
        assert_eq!(local::soft_volume(50), 0.5);
        assert_eq!(local::soft_volume(100), 1.0);
        assert_eq!(local::soft_volume(200), 1.0);
    }

    #[test]
    fn repeat_all_wraps_and_off_stops_at_queue_end() {
        assert_eq!(step_index(1, 2, 1, true), Some(0));
        assert_eq!(step_index(1, 2, 1, false), None);
    }

    #[test]
    fn manual_step_hint_matches_active_order_and_checks_origin() {
        let mut reducer = EventReducer::default();
        let mut snapshot = Snapshot::new(file_tracks(3), 0);
        snapshot.set_shuffle_with(true, |suffix| suffix.reverse());
        reducer.set_snapshot(Some(snapshot));
        let target = |r: &EventReducer, current_id, direction| {
            PreloadHint::Step {
                current_id,
                direction,
            }
            .target(r)
            .map(str::to_owned)
        };
        assert_eq!(target(&reducer, 1, 1), Some(file_tracks(3)[2].uri.clone()));
        assert_eq!(target(&reducer, 2, 1), None);
        reducer.snapshot_mut().unwrap().index = 2;
        assert_eq!(target(&reducer, 2, -1), Some(file_tracks(3)[2].uri.clone()));
        assert_eq!(target(&reducer, 2, 1), None);
        reducer.set_repeat(RepeatMode::All);
        assert_eq!(target(&reducer, 2, 1), Some(file_tracks(3)[0].uri.clone()));
    }

    #[test]
    fn predictive_and_gapless_targets_do_not_materialize_indexed_rows() {
        let mut library = retune_core::Library::new();
        let ids = ["a", "b"].map(|key| {
            library.add(retune_core::model::NewTrack {
                uri: format!("spotify:track:{key}"),
                ..Default::default()
            })
        });
        let tracks = QueueTracks::indexed(Arc::new(library), vec![0, 1]).unwrap();
        let mut reducer = EventReducer::default();
        reducer.set_snapshot(Some(Snapshot::from_queue(tracks, 0)));
        let snapshot = reducer.snapshot().unwrap();
        let next = PreloadHint::Step {
            current_id: ids[0].0,
            direction: 1,
        }
        .target(&reducer);
        assert_eq!(next, Some("spotify:track:b"));
        assert_eq!(preload_uri(snapshot, RepeatMode::Off), next);
        assert!(reducer.accepts_hint(next.unwrap()));
        assert_eq!(snapshot.tracks.loaded_count(), 0);
    }

    #[test]
    fn preload_follows_active_order_and_repeat_policy() {
        let mut snapshot = Snapshot::new(file_tracks(3), 0);
        assert_eq!(
            preload_uri(&snapshot, RepeatMode::Off).unwrap(),
            file_tracks(3)[1].uri
        );

        snapshot.set_shuffle_with(true, |suffix| suffix.reverse());
        assert_eq!(
            preload_uri(&snapshot, RepeatMode::Off).unwrap(),
            file_tracks(3)[2].uri
        );

        snapshot.index = 2;
        assert!(preload_uri(&snapshot, RepeatMode::Off).is_none());
        assert_eq!(
            preload_uri(&snapshot, RepeatMode::All).unwrap(),
            file_tracks(3)[0].uri
        );
        assert!(preload_uri(&snapshot, RepeatMode::One).is_none());
    }
}
