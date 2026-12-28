use std::{sync::Arc, time::Duration};

use librespot_audio::AudioFetchParams;
use librespot_core::{
    authentication::Credentials,
    cache::Cache,
    config::SessionConfig,
    error::{Error as LibrespotError, ErrorKind},
    session::Session,
    spotify_uri::SpotifyUri,
};
use librespot_playback::{
    audio_backend::{Sink, SinkError, SinkResult},
    config::{Bitrate, PlayerConfig},
    convert::Converter,
    decoder::AudioPacket,
    mixer::NoOpVolume,
    player::{Player, PlayerEvent},
    NUM_CHANNELS, SAMPLE_RATE,
};
use librespot_protocol::authentication::AuthenticationType;
use tokio::sync::mpsc;

use super::{
    audio_quality::QualityIndex,
    output::{Control, Output},
    AudioSettings, LiveClient, NeutralEvent, PlaybackAuthorizationReason, PlaybackError, Snapshot,
};
use crate::message::{MessageCode, UserMessage};

struct Runtime {
    #[cfg(test)]
    offline: bool,
    session: Session,
    /// What the session connected with, so that a later rejection cannot
    /// clear a newer stored credential.
    credentials: Credentials,
    player: Arc<Player>,
    output: Control,
}

pub(super) struct LocalBackend {
    runtime: Option<Runtime>,
    generation: u64,
    snapshot: Option<Snapshot>,
    playing: bool,
    volume: u8,
}

impl LocalBackend {
    #[cfg(test)]
    pub(super) fn interrupt_session_for_test(&mut self) {
        let runtime = self.runtime.as_mut().unwrap();
        runtime.session.shutdown();
        let disconnected = Session::new(runtime.session.config().clone(), None);
        disconnected.shutdown();
        runtime.player.set_session(disconnected.clone());
        runtime.session = disconnected;
    }

    #[cfg(test)]
    pub(super) fn with_snapshot_for_test(snapshot: Snapshot) -> Self {
        Self {
            runtime: None,
            generation: 1,
            snapshot: Some(snapshot),
            playing: true,
            volume: 62,
        }
    }

    #[cfg(test)]
    pub(super) fn set_volume_for_test(&mut self, volume: u8) {
        self.volume = volume;
    }

    #[cfg(test)]
    pub(super) fn has_snapshot(&self) -> bool {
        self.snapshot.is_some()
    }

    pub(super) async fn activate(
        client: &LiveClient,
        events: mpsc::UnboundedSender<NeutralEvent>,
        generation: u64,
        volume: u8,
        cache: Option<Cache>,
        qualities: Arc<QualityIndex>,
        audio: AudioSettings,
    ) -> Result<Self, PlaybackError> {
        let credentials = stored_credentials(client).await?;
        // Read farther ahead to survive short network stalls.
        let _ = AudioFetchParams::set(AudioFetchParams {
            read_ahead_during_playback: Duration::from_secs(30),
            ..AudioFetchParams::default()
        });
        // Reuse only server-cacheable track metadata within this playback
        // session. Reconnects inherit the policy, never the cached responses.
        let config = SessionConfig {
            track_metadata_ttl: Duration::from_secs(15 * 60),
            ..SessionConfig::default()
        };
        let session = Session::new(config, cache);
        if let Err(error) = session.connect(credentials.clone(), false).await {
            return Err(session_error(client, &credentials, error).await);
        }
        if let Err(error) = session.login5().auth_token().await {
            session.shutdown();
            return Err(session_error(client, &credentials, error).await);
        }

        let output = Control::default();
        output.set_gain(soft_volume(volume));
        let sink = SpotifySink::new(output.clone());
        let player = Player::new(
            PlayerConfig {
                bitrate: bitrate(audio.bitrate),
                gapless: audio.gapless,
                normalisation: audio.normalize,
                position_update_interval: Some(Duration::from_secs(1)),
                ..PlayerConfig::default()
            },
            session.clone(),
            // The output applies volume after its queue, where it is heard at once.
            Box::new(NoOpVolume),
            move || Box::new(sink),
        );
        let receiver = player.get_player_event_channel();
        monitor(receiver, events, generation, qualities, output.clone());
        Ok(Self {
            runtime: Some(Runtime {
                #[cfg(test)]
                offline: false,
                session,
                credentials,
                player,
                output,
            }),
            generation,
            snapshot: None,
            playing: false,
            volume,
        })
    }

    /// The live session's cache, whose clones share eviction state.
    pub(super) fn audio_cache(&self) -> Option<Cache> {
        let runtime = self.runtime.as_ref()?;
        runtime.session.cache().map(|cache| cache.as_ref().clone())
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    pub(super) fn volume(&self) -> u8 {
        self.volume
    }

    pub(super) fn player_is_invalid(&self) -> bool {
        self.runtime
            .as_ref()
            .is_none_or(|runtime| runtime.player.is_invalid())
    }

    pub(super) fn session_is_invalid(&self) -> bool {
        self.runtime
            .as_ref()
            .is_none_or(|runtime| runtime.session.is_invalid())
    }

    pub(super) async fn refresh_session(
        &mut self,
        client: &LiveClient,
    ) -> Result<(), PlaybackError> {
        let credentials = stored_credentials(client).await?;
        let (config, cache) = {
            let runtime = self
                .runtime
                .as_ref()
                .ok_or_else(|| PlaybackError::from(MessageCode::BuiltInPlaybackUnavailable))?;
            (
                runtime.session.config().clone(),
                runtime.session.cache().map(|cache| cache.as_ref().clone()),
            )
        };
        let session = Session::new(config, cache);
        if let Err(error) = session.connect(credentials.clone(), false).await {
            return Err(session_error(client, &credentials, error).await);
        }
        if let Err(error) = session.login5().auth_token().await {
            session.shutdown();
            return Err(session_error(client, &credentials, error).await);
        }
        let runtime = self
            .runtime
            .as_mut()
            .ok_or_else(|| PlaybackError::from(MessageCode::BuiltInPlaybackUnavailable))?;
        if runtime.player.is_invalid() {
            session.shutdown();
            return Err(MessageCode::BuiltInPlaybackUnavailable
                .saying("Local playback stopped while reconnecting to Spotify")
                .into());
        }
        runtime.player.set_session(session.clone());
        runtime.session = session;
        runtime.credentials = credentials;
        Ok(())
    }

    pub(super) async fn preflight(&self, client: &LiveClient) -> Result<(), PlaybackError> {
        let runtime = self
            .runtime
            .as_ref()
            .ok_or_else(|| PlaybackError::from(MessageCode::BuiltInPlaybackUnavailable))?;
        #[cfg(test)]
        if runtime.offline {
            return Ok(());
        }
        match runtime.session.login5().auth_token().await {
            Ok(_) => Ok(()),
            Err(error) => {
                let error = session_error(client, &runtime.credentials, error).await;
                if matches!(error, PlaybackError::Message(ref message) if message.reason == MessageCode::PlaybackReauthorized)
                {
                    // The next attempt reconnects with the new credential.
                    runtime.session.shutdown();
                }
                Err(error)
            }
        }
    }

    pub(super) fn play(
        &mut self,
        snapshot: Snapshot,
        start_playing: bool,
        position_ms: u32,
        cause: super::LoadCause,
    ) -> Result<(), UserMessage> {
        let uri = snapshot.current().uri.clone();
        self.snapshot = Some(snapshot);
        self.load(&uri, start_playing, position_ms, cause)
    }

    pub(super) fn load(
        &mut self,
        uri: &str,
        start_playing: bool,
        position_ms: u32,
        cause: super::LoadCause,
    ) -> Result<(), UserMessage> {
        let uri = SpotifyUri::from_uri(uri).map_err(|error| error.to_string())?;
        let runtime = self
            .runtime
            .as_ref()
            .ok_or(MessageCode::BuiltInPlaybackUnavailable)?;
        // Only resume may release held samples on the caller thread.
        // A new selection starts the sink after the player applies its cut.
        match cause {
            super::LoadCause::Manual => {
                runtime
                    .player
                    .load_replacing(uri, start_playing, position_ms)
            }
            super::LoadCause::Automatic => runtime.player.load(uri, start_playing, position_ms),
        }
        self.playing = start_playing;
        Ok(())
    }

    pub(super) fn preload(&self, uri: &str) -> Result<bool, UserMessage> {
        let uri = SpotifyUri::from_uri(uri).map_err(|error| error.to_string())?;
        if !uri.is_playable() {
            return Ok(false);
        }
        let runtime = self
            .runtime
            .as_ref()
            .ok_or(MessageCode::BuiltInPlaybackUnavailable)?;
        runtime.player.preload(uri);
        Ok(true)
    }

    pub(super) fn toggle(&mut self) -> Result<(), UserMessage> {
        self.set_playing(!self.is_playing())
    }

    /// Losing every audio device pauses playback without a command.
    fn is_playing(&self) -> bool {
        let interrupted = |runtime: &Runtime| runtime.output.is_interrupted();
        self.playing && !self.runtime.as_ref().is_some_and(interrupted)
    }

    pub(super) fn set_playing(&mut self, playing: bool) -> Result<(), UserMessage> {
        if self.is_playing() == playing {
            return Ok(());
        }
        let runtime = self.runtime.as_ref().ok_or(MessageCode::NothingPlaying)?;
        if self.snapshot.is_none() {
            return Err(MessageCode::NothingPlaying.into());
        }
        self.playing = playing;
        if self.playing {
            runtime.output.release();
            runtime.player.play();
        } else {
            runtime.output.hold();
            runtime.player.pause();
        }
        Ok(())
    }

    pub(super) fn seek(&self, seconds: u64) -> Result<(), UserMessage> {
        let runtime = self.runtime.as_ref().ok_or(MessageCode::NothingPlaying)?;
        let duration = self
            .snapshot
            .as_ref()
            .ok_or(MessageCode::NothingPlaying)?
            .current()
            .duration_secs;
        let position_ms = u32::try_from(seconds.min(duration).saturating_mul(1000))
            .map_err(|_| "seek position out of range".to_string())?;
        runtime.player.seek_latest(position_ms);
        Ok(())
    }

    pub(super) fn set_volume(&mut self, volume: u8) -> Result<(), UserMessage> {
        let runtime = self
            .runtime
            .as_ref()
            .ok_or(MessageCode::BuiltInPlaybackUnavailable)?;
        runtime.output.set_gain(soft_volume(volume));
        self.volume = volume;
        Ok(())
    }

    pub(super) fn stop(&mut self, cause: super::LoadCause) {
        if let Some(runtime) = &self.runtime {
            match cause {
                super::LoadCause::Manual => runtime.player.stop_replacing(),
                super::LoadCause::Automatic => runtime.player.stop(),
            }
        }
        self.snapshot = None;
        self.playing = false;
    }

    pub(super) fn teardown(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.player.stop_replacing();
            runtime.session.shutdown();
        }
        self.playing = false;
    }
}

fn bitrate(value: u16) -> Bitrate {
    match value {
        96 => Bitrate::Bitrate96,
        160 => Bitrate::Bitrate160,
        _ => Bitrate::Bitrate320,
    }
}

/// Fails before any cache work when there is nothing to connect with.
/// `activate` reads the credential again, in case it changes while waiting.
pub(super) async fn require_credentials(client: &LiveClient) -> Result<(), PlaybackError> {
    stored_credentials(client).await.map(drop)
}

async fn stored_credentials(client: &LiveClient) -> Result<Credentials, PlaybackError> {
    let tokens = client.load_tokens().await.map_err(UserMessage::from)?;
    let credentials = tokens
        .and_then(|tokens| tokens.playback_credentials)
        .filter(|credentials| !credentials.username.is_empty() && !credentials.auth_data.is_empty())
        .ok_or_else(|| PlaybackError::authorization(PlaybackAuthorizationReason::Missing))?;
    Ok(Credentials {
        username: Some(credentials.username),
        auth_type: AuthenticationType::AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS,
        auth_data: credentials.auth_data,
    })
}

/// Whether Spotify said no, and not only that it could not be asked.
pub(crate) fn is_refusal(error: &LibrespotError) -> bool {
    matches!(
        error.kind,
        ErrorKind::PermissionDenied | ErrorKind::Unauthenticated | ErrorKind::FailedPrecondition
    )
}

async fn session_error(
    client: &LiveClient,
    attempted: &Credentials,
    error: LibrespotError,
) -> PlaybackError {
    if !is_refusal(&error) {
        return MessageCode::SpotifyUnreachable
            .saying(error.to_string())
            .into();
    }
    log::warn!(
        "Spotify playback authorization rejected during session verification (kind={:?}, error={error:?})",
        error.kind
    );
    match client.load_tokens().await {
        // Authorized again while this session was starting.
        Ok(Some(current))
            if current.playback_credentials.as_ref().is_some_and(|stored| {
                Some(&stored.username) != attempted.username.as_ref()
                    || stored.auth_data != attempted.auth_data
            }) =>
        {
            MessageCode::PlaybackReauthorized.into()
        }
        Ok(Some(current)) => {
            let mut cleared = current.clone();
            if let Some(credentials) = cleared.playback_credentials.as_mut() {
                credentials.auth_data.clear();
            }
            match client
                .replace_tokens_if_current(&current, &cleared)
                .await
            {
                Ok(_) => PlaybackError::authorization(PlaybackAuthorizationReason::Rejected),
                Err(clear_error) => MessageCode::PlaybackRejected.saying(format!("Spotify playback authorization was rejected and could not be cleared: {clear_error}")).into(),
            }
        }
        Ok(None) => PlaybackError::authorization(PlaybackAuthorizationReason::Rejected),
        Err(load_error) => MessageCode::PlaybackRejected.saying(format!("Spotify playback authorization was rejected and could not be cleared: {load_error}")).into(),
    }
}

impl Drop for LocalBackend {
    fn drop(&mut self) {
        self.teardown();
    }
}

pub(super) fn soft_volume(volume: u8) -> f32 {
    f32::from(volume.min(100)) / 100.0
}

/// Plays what librespot decodes through Retune's own output.
struct SpotifySink {
    output: Output,
    samples: Vec<f32>,
    /// Why the output could not start, for the next write to report.
    failure: Option<String>,
}

impl SpotifySink {
    fn new(control: Control) -> Self {
        Self {
            // Short, because librespot reports positions as it decodes.
            output: Output::new(control, Duration::from_millis(500)),
            samples: Vec::new(),
            failure: None,
        }
    }
}

impl Sink for SpotifySink {
    fn arm_drain(&mut self, waker: &std::task::Waker, remaining: Option<Duration>) -> Duration {
        self.output
            .arm_refill(waker, remaining)
            .unwrap_or_else(|| self.drain_interval())
    }

    fn drain_interval(&self) -> Duration {
        // Fallback for outputs without a registered device callback.
        Duration::from_millis(50)
    }

    fn is_full(&self) -> bool {
        self.output.is_full()
    }

    fn discard_pending(&mut self) {
        self.output.discard();
    }

    /// librespot's player panics if its sink fails to start, but pauses if a
    /// write fails.
    fn start(&mut self) -> SinkResult<()> {
        self.failure = self.output.play().err();
        Ok(())
    }

    // A rapid resume can already have released the hold by the time the
    // player processes the pause. Only natural completion should drain.
    fn pause(&mut self) -> SinkResult<()> {
        self.output.pause();
        Ok(())
    }

    fn stop(&mut self) -> SinkResult<()> {
        self.output.drain();
        Ok(())
    }

    fn write(&mut self, packet: AudioPacket, converter: &mut Converter) -> SinkResult<()> {
        self.write_reusable(packet, converter).map(drop)
    }

    fn write_reusable(
        &mut self,
        packet: AudioPacket,
        _: &mut Converter,
    ) -> SinkResult<Option<Vec<f64>>> {
        if let Some(error) = self.failure.take() {
            return Err(SinkError::NotConnected(error));
        }
        let samples = packet
            .samples()
            .map_err(|error| SinkError::OnWrite(error.to_string()))?;
        self.samples.clear();
        self.samples
            .extend(samples.iter().map(|sample| *sample as f32));
        self.output.recover().map_err(SinkError::NotConnected)?;
        self.output
            .write(&self.samples, (NUM_CHANNELS.into(), SAMPLE_RATE))
            .map_err(SinkError::OnWrite)?;
        Ok(match packet {
            AudioPacket::Samples(data) => Some(data),
            AudioPacket::Raw(_) => None,
        })
    }
}

fn monitor(
    mut receiver: mpsc::UnboundedReceiver<PlayerEvent>,
    events: mpsc::UnboundedSender<NeutralEvent>,
    generation: u64,
    qualities: Arc<QualityIndex>,
    output: Control,
) {
    tokio::spawn(async move {
        while let Some(event) = receiver.recv().await {
            if let PlayerEvent::TrackChanged { audio_item } = &event {
                let qualities = Arc::clone(&qualities);
                let files = audio_item.files.clone();
                tokio::task::spawn_blocking(move || qualities.record(&files));
            }
            if let PlayerEvent::Preloading { track_id } = &event {
                if let Ok(uri) = track_id.to_uri() {
                    log::info!(
                        "Spotify playback operation=preload ready: generation={generation} uri={uri}"
                    );
                }
            }
            if let PlayerEvent::Unavailable {
                play_request_id,
                track_id,
            } = &event
            {
                match track_id.to_uri() {
                    Ok(uri) => log::warn!(
                        "Spotify playback operation=load unavailable: generation={generation} request_id={play_request_id} uri={uri}"
                    ),
                    Err(_) => log::warn!(
                        "Spotify playback operation=load unavailable: generation={generation} request_id={play_request_id}"
                    ),
                }
            }
            if let Some(mut event) = neutral_event(event, generation) {
                // The player pauses when the output fails, but not why.
                if let NeutralEvent::Paused {
                    generation,
                    request_id,
                    ref mut uri,
                    position_ms,
                } = event
                {
                    if output.take_interruption() {
                        event = NeutralEvent::Interrupted {
                            generation,
                            request_id,
                            uri: std::mem::take(uri),
                            position_ms,
                        };
                    }
                }
                let _ = events.send(event);
            }
        }
        let _ = events.send(NeutralEvent::Disconnected { generation });
    });
}

fn neutral_event(event: PlayerEvent, generation: u64) -> Option<NeutralEvent> {
    let uri = |track_id: SpotifyUri| track_id.to_uri().ok();
    match event {
        PlayerEvent::PlayRequestIdChanged { play_request_id } => {
            Some(NeutralEvent::RequestIdChanged {
                generation,
                request_id: play_request_id,
            })
        }
        PlayerEvent::Loading {
            play_request_id,
            track_id,
            position_ms,
        } => Some(NeutralEvent::Loading {
            generation,
            request_id: play_request_id,
            uri: uri(track_id)?,
            position_ms,
        }),
        PlayerEvent::Playing {
            play_request_id,
            track_id,
            position_ms,
        } => Some(NeutralEvent::Playing {
            generation,
            request_id: play_request_id,
            uri: uri(track_id)?,
            position_ms,
        }),
        PlayerEvent::Paused {
            play_request_id,
            track_id,
            position_ms,
        } => Some(NeutralEvent::Paused {
            generation,
            request_id: play_request_id,
            uri: uri(track_id)?,
            position_ms,
        }),
        PlayerEvent::PositionChanged {
            play_request_id,
            track_id,
            position_ms,
        } => Some(NeutralEvent::PositionChanged {
            generation,
            request_id: play_request_id,
            uri: uri(track_id)?,
            position_ms,
        }),
        PlayerEvent::Seeked {
            play_request_id,
            track_id,
            position_ms,
        } => Some(NeutralEvent::Seeked {
            generation,
            request_id: play_request_id,
            uri: uri(track_id)?,
            position_ms,
        }),
        PlayerEvent::PositionCorrection {
            play_request_id,
            track_id,
            position_ms,
        } => Some(NeutralEvent::PositionCorrection {
            generation,
            request_id: play_request_id,
            uri: uri(track_id)?,
            position_ms,
        }),
        PlayerEvent::Unavailable {
            play_request_id,
            track_id,
        } => Some(NeutralEvent::Unavailable {
            generation,
            request_id: play_request_id,
            uri: uri(track_id)?,
        }),
        PlayerEvent::Stopped {
            play_request_id,
            track_id,
        } => Some(NeutralEvent::Stopped {
            generation,
            request_id: play_request_id,
            uri: uri(track_id)?,
        }),
        PlayerEvent::TimeToPreloadNextTrack {
            play_request_id,
            track_id,
        } => Some(NeutralEvent::PreloadSuggested {
            generation,
            request_id: play_request_id,
            uri: uri(track_id)?,
        }),
        PlayerEvent::EndOfTrack {
            play_request_id,
            track_id,
        } => Some(NeutralEvent::EndOfTrack {
            generation,
            request_id: play_request_id,
            uri: uri(track_id)?,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retune_spotify::{
        client::{HttpTransport, SpotifyClient},
        tokens::{CachedTokenStore, InMemoryTokenStore, PlaybackCredentials, TokenStore, Tokens},
    };
    use std::sync::Mutex;

    fn attempted(username: &str, auth_data: &[u8]) -> Credentials {
        Credentials {
            username: Some(username.into()),
            auth_type: AuthenticationType::AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS,
            auth_data: auth_data.to_vec(),
        }
    }

    #[tokio::test]
    async fn rejecting_an_old_credential_keeps_its_replacement() {
        let stored = Tokens {
            access: "access".into(),
            refresh: "refresh".into(),
            expires_at: 0,
            scopes: "user-library-read".into(),
            playback_credentials: Some(PlaybackCredentials {
                username: "user".into(),
                auth_data: vec![2],
            }),
        };
        let tokens: Box<dyn TokenStore> = Box::new(InMemoryTokenStore::new(Some(stored.clone())));
        let store = Arc::new(CachedTokenStore::new(tokens));
        let client = SpotifyClient::new("test", HttpTransport::new(), Arc::clone(&store));
        let error = LibrespotError::new(
            ErrorKind::PermissionDenied,
            std::io::Error::other("rejected"),
        );

        session_error(&client, &attempted("user", &[1]), error).await;

        assert_eq!(store.load().unwrap(), Some(stored));
    }

    #[test]
    fn spotify_returns_the_decoder_allocation_after_copying_to_output() {
        let mut sink = SpotifySink {
            output: Output::for_test(Control::default(), Duration::from_millis(500), (2, 44_100)),
            samples: Vec::new(),
            failure: None,
        };
        let mut converter = Converter::new(None);
        let samples = vec![0.25, -0.5, 0.75, 0.0];
        let ptr = samples.as_ptr();
        let mut returned = sink
            .write_reusable(AudioPacket::Samples(samples), &mut converter)
            .unwrap()
            .unwrap();
        assert_eq!(returned.as_ptr(), ptr);
        returned.fill(0.0);
        assert_eq!(sink.output.take_for_test(4), [0.25, -0.5, 0.75, 0.0]);
        assert!(sink
            .write_reusable(AudioPacket::Raw(vec![1]), &mut converter)
            .is_err());
    }

    #[test]
    fn spotify_output_keeps_its_queue_for_a_pause_and_accepts_the_next_start() {
        let control = Control::default();
        let mut sink = SpotifySink {
            output: Output::for_test(control.clone(), Duration::from_millis(500), (2, 44_100)),
            samples: Vec::new(),
            failure: None,
        };
        let mut converter = Converter::new(None);
        let mut packets = 0;
        while !sink.is_full() {
            let packet = AudioPacket::Samples(vec![0.25; 1_628]);
            sink.write(packet, &mut converter).unwrap();
            packets += 1;
        }
        assert_eq!(packets, 28);
        assert!(sink.drain_interval() <= sink.output.queued() / 10);

        control.hold();
        control.release(); // Resume was requested before pause reached the sink.
        let start = std::time::Instant::now();
        sink.pause().unwrap();
        assert!(start.elapsed() < Duration::from_millis(100));
        assert!(sink.output.queued() >= Duration::from_millis(500));
        // The player starts its sink only once the sink has room.
        assert!(!sink.is_full());

        sink.discard_pending();
        assert_eq!(sink.output.queued(), Duration::ZERO);
    }

    /// librespot's player on a tagged file, which needs no Spotify account.
    fn player_for_fixture(
        sink: impl Sink + Send + 'static,
    ) -> (
        tempfile::TempDir,
        Arc<Player>,
        mpsc::UnboundedReceiver<PlayerEvent>,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../retune-audio/tests/fixtures/cc0-audio-tagged.mp3");
        std::fs::copy(fixture, directory.path().join("song.mp3")).unwrap();
        let player = Player::new(
            PlayerConfig {
                local_file_directories: vec![directory.path().to_owned()],
                ..PlayerConfig::default()
            },
            Session::new(SessionConfig::default(), None),
            Box::new(NoOpVolume),
            move || Box::new(sink),
        );
        let events = player.get_player_event_channel();
        let uri = SpotifyUri::from_uri("spotify:local:Fixture+Artist:Fixture+Album:Fixture+Song:2")
            .unwrap();
        player.load(uri, true, 0);
        (directory, player, events)
    }

    async fn wait_for(
        events: &mut mpsc::UnboundedReceiver<PlayerEvent>,
        wanted: impl Fn(&PlayerEvent) -> bool,
    ) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !wanted(&events.recv().await.expect("the player is running")) {}
        })
        .await
        .expect("the player reported the event");
    }

    #[tokio::test]
    async fn full_sink_keeps_a_pause_and_discards_before_reporting_a_seek() {
        struct FullSink(mpsc::UnboundedSender<&'static str>);

        impl Sink for FullSink {
            fn is_full(&self) -> bool {
                true
            }

            fn drain_interval(&self) -> Duration {
                Duration::from_secs(30)
            }

            fn pause(&mut self) -> SinkResult<()> {
                let _ = self.0.send("pause");
                Ok(())
            }

            fn stop(&mut self) -> SinkResult<()> {
                let _ = self.0.send("drain");
                Ok(())
            }

            fn discard_pending(&mut self) {
                let _ = self.0.send("discard");
            }

            fn write(&mut self, _: AudioPacket, _: &mut Converter) -> SinkResult<()> {
                panic!("a full sink cannot accept audio");
            }
        }

        let (tx, mut rx) = mpsc::unbounded_channel();
        let (_directory, player, mut events) = player_for_fixture(FullSink(tx));
        wait_for(&mut events, |e| matches!(e, PlayerEvent::Playing { .. })).await;
        player.pause();
        wait_for(&mut events, |e| matches!(e, PlayerEvent::Paused { .. })).await;
        assert_eq!(rx.try_recv().unwrap(), "pause");
        player.seek_latest(250);
        wait_for(&mut events, |e| matches!(e, PlayerEvent::Seeked { .. })).await;
        assert_eq!(rx.try_recv().unwrap(), "discard");
        player.play();
        wait_for(&mut events, |e| matches!(e, PlayerEvent::Playing { .. })).await;
        player.seek_latest(500);
        wait_for(&mut events, |e| matches!(e, PlayerEvent::Seeked { .. })).await;
        assert_eq!(rx.try_recv().unwrap(), "discard");
        player.stop_replacing();
        wait_for(&mut events, |e| matches!(e, PlayerEvent::Stopped { .. })).await;
        assert_eq!(rx.try_recv().unwrap(), "discard");
        assert_eq!(rx.try_recv().unwrap(), "pause");
        assert!(rx.try_recv().is_err());

        // A gapless device can still be running while the next track
        // is opening. Even a failed open must honor a subsequent pause.
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (_directory, player, mut events) = player_for_fixture(FullSink(tx));
        wait_for(&mut events, |e| matches!(e, PlayerEvent::Playing { .. })).await;
        let missing = SpotifyUri::from_uri("spotify:local:::missing:60").unwrap();
        player.load_replacing(missing, true, 0);
        wait_for(&mut events, |e| {
            matches!(e, PlayerEvent::Unavailable { .. })
        })
        .await;
        player.pause();
        player.stop();
        wait_for(&mut events, |e| matches!(e, PlayerEvent::Stopped { .. })).await;
        assert_eq!(rx.try_recv().unwrap(), "discard");
        assert_eq!(rx.try_recv().unwrap(), "pause");
        assert!(rx.try_recv().is_err());

        // The ordinary stop used at natural completion still drains.
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (_directory, player, mut events) = player_for_fixture(FullSink(tx));
        wait_for(&mut events, |e| matches!(e, PlayerEvent::Playing { .. })).await;
        player.stop();
        wait_for(&mut events, |e| matches!(e, PlayerEvent::Stopped { .. })).await;
        assert_eq!(rx.try_recv().unwrap(), "drain");
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn spotify_playback_pauses_and_the_player_survives_without_an_audio_device() {
        let control = Control::default();
        control.remove_devices_for_test();
        let (_directory, player, mut events) =
            player_for_fixture(SpotifySink::new(control.clone()));
        wait_for(&mut events, |e| matches!(e, PlayerEvent::Paused { .. })).await;
        assert!(control.is_interrupted());

        // The same player tries again when asked to.
        player.play();
        wait_for(&mut events, |e| matches!(e, PlayerEvent::Playing { .. })).await;
        wait_for(&mut events, |e| matches!(e, PlayerEvent::Paused { .. })).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!player.is_invalid());
    }

    #[tokio::test]
    #[ignore = "requires a real audio output device"]
    async fn spotify_playback_pauses_at_once_and_plays_every_sample_on_a_real_device() {
        let control = Control::default();
        let (_directory, player, mut events) =
            player_for_fixture(SpotifySink::new(control.clone()));
        wait_for(&mut events, |e| matches!(e, PlayerEvent::Playing { .. })).await;
        tokio::time::sleep(Duration::from_millis(700)).await;

        let pause = std::time::Instant::now();
        control.hold();
        player.pause();
        wait_for(&mut events, |e| matches!(e, PlayerEvent::Paused { .. })).await;
        eprintln!("paused in {:?}", pause.elapsed());
        assert!(pause.elapsed() < Duration::from_millis(250));
        let held = control.samples_played_for_test();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(control.samples_played_for_test(), held);

        control.release();
        player.play();
        wait_for(&mut events, |e| matches!(e, PlayerEvent::EndOfTrack { .. })).await;
        player.stop();
        wait_for(&mut events, |e| matches!(e, PlayerEvent::Stopped { .. })).await;
        let (played, written) = (
            control.samples_played_for_test(),
            control.samples_written_for_test(),
        );
        eprintln!("played {played} of {written} samples, {held} before the pause");
        assert!(held > 0 && played == written);
    }

    #[tokio::test]
    async fn manual_loads_discard_output_but_advance_and_repeat_keep_it() {
        use super::super::{
            EffectSink, Playback, PlaybackBackend, PlayerBackend, ProviderResolver, RepeatMode,
            SnapshotTrack,
        };
        use librespot_playback::{
            audio_backend::{Sink, SinkResult},
            convert::Converter,
            decoder::AudioPacket,
            mixer::NoOpVolume,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Recorder(Arc<AtomicUsize>);
        impl Sink for Recorder {
            fn discard_pending(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
            fn write(&mut self, _: AudioPacket, _: &mut Converter) -> SinkResult<()> {
                unreachable!("no audio files are opened")
            }
        }

        // Drive the real command loop with nonexistent local URIs. Only the
        // request IDs are forwarded, so we can simulate completion ourselves.
        let discards = Arc::new(AtomicUsize::new(0));
        let sink = Recorder(discards.clone());
        let session = Session::new(SessionConfig::default(), None);
        let player = Player::new(
            PlayerConfig::default(),
            session.clone(),
            Box::new(NoOpVolume),
            move || Box::new(sink),
        );
        let mut events = player.get_player_event_channel();
        let control = Control::default();
        let mut held = Output::for_test(control.clone(), Duration::from_millis(500), (2, 44_100));
        held.write(&[0.5; 64], (2, 44_100)).unwrap();
        control.hold();
        let playback = Arc::new(Playback::default());
        playback.set_requested_backend(PlaybackBackend::Local);
        *playback.backend.lock().await = PlayerBackend::Local(LocalBackend {
            runtime: Some(Runtime {
                player,
                session,
                credentials: attempted("test", &[]),
                output: control,
                offline: true,
            }),
            generation: 1,
            snapshot: None,
            playing: false,
            volume: 50,
        });
        let client = super::super::tests::client_without_playback_credentials();
        let provider: Arc<ProviderResolver> = Arc::new({
            let client = client.clone();
            move || Ok(client.clone())
        });
        let effects: Arc<EffectSink> = Arc::new(|_| {});
        let tracks: Vec<_> = (1..=2)
            .map(|id| SnapshotTrack {
                id,
                uri: format!("spotify:local:::song{id}:60"),
                duration_secs: 60,
                name: String::new(),
                art: String::new(),
                alb: String::new(),
            })
            .collect();
        playback
            .play(Some(client.clone()), tracks.clone(), 0)
            .await
            .unwrap();
        // A new selection must not unmute the tail of the previous track
        // from the caller thread while the decoder processes the command.
        assert_eq!(held.take_for_test(4), [0.0; 4]);
        for (i, expected) in [1, 2, 3, 3, 3].into_iter().enumerate() {
            let request_id = tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    if let PlayerEvent::PlayRequestIdChanged { play_request_id } =
                        events.recv().await.unwrap()
                    {
                        break play_request_id;
                    }
                }
            })
            .await
            .unwrap();
            assert_eq!(discards.load(Ordering::SeqCst), expected, "load {i}");
            playback
                .handle_event(
                    NeutralEvent::RequestIdChanged {
                        generation: 1,
                        request_id,
                    },
                    &provider,
                    &effects,
                )
                .await;
            match i {
                0 => {
                    playback.next(Some(client.clone())).await.unwrap();
                }
                1 => {
                    playback.prev(Some(client.clone())).await.unwrap();
                }
                2 | 3 => {
                    if i == 3 {
                        playback
                            .state
                            .lock()
                            .await
                            .reducer
                            .set_repeat(RepeatMode::One);
                    }
                    playback
                        .handle_event(
                            NeutralEvent::EndOfTrack {
                                generation: 1,
                                request_id,
                                uri: tracks[i - 2].uri.clone(),
                            },
                            &provider,
                            &effects,
                        )
                        .await;
                }
                _ => {}
            }
        }
    }

    struct ReplaceDuringLoadStore {
        current: Mutex<Option<Tokens>>,
        replacement: Tokens,
    }

    impl TokenStore for ReplaceDuringLoadStore {
        fn load(&self) -> retune_spotify::Result<Option<Tokens>> {
            let mut current = self.current.lock().unwrap();
            let loaded = current.clone();
            if loaded.as_ref() != Some(&self.replacement) {
                *current = Some(self.replacement.clone());
            }
            Ok(loaded)
        }

        fn save(&self, tokens: &Tokens) -> retune_spotify::Result<()> {
            *self.current.lock().unwrap() = Some(tokens.clone());
            Ok(())
        }

        fn clear(&self) -> retune_spotify::Result<()> {
            *self.current.lock().unwrap() = None;
            Ok(())
        }

        fn replace_if_current(
            &self,
            expected: &Tokens,
            tokens: &Tokens,
        ) -> retune_spotify::Result<bool> {
            let mut current = self.current.lock().unwrap();
            if current.as_ref() != Some(expected) {
                return Ok(false);
            }
            *current = Some(tokens.clone());
            Ok(true)
        }
    }

    #[tokio::test]
    async fn monitor_reports_a_failed_output_once() {
        let (player_events, receiver) = mpsc::unbounded_channel();
        let (events, mut reported) = mpsc::unbounded_channel();
        let output = Control::default();
        let qualities = Arc::new(QualityIndex::new(None));
        monitor(receiver, events, 7, qualities, output.clone());
        let pause = || {
            let paused = PlayerEvent::Paused {
                play_request_id: 1,
                track_id: SpotifyUri::from_uri("spotify:track:4uLU6hMCjMI75M1A2tKUQC").unwrap(),
                position_ms: 1_250,
            };
            player_events.send(paused).unwrap();
        };

        output.interrupt_for_test();
        pause();
        assert!(matches!(
            reported.recv().await,
            Some(NeutralEvent::Interrupted {
                position_ms: 1_250,
                ..
            })
        ));
        // A later pause of a track that never needed a device is not a failure.
        pause();
        assert!(matches!(
            reported.recv().await,
            Some(NeutralEvent::Paused { .. })
        ));
    }

    #[tokio::test]
    async fn monitor_reports_only_player_event_channel_closure() {
        let (player_events, receiver) = mpsc::unbounded_channel();
        let (events, mut event_receiver) = mpsc::unbounded_channel();
        monitor(
            receiver,
            events,
            7,
            Arc::new(QualityIndex::new(None)),
            Control::default(),
        );

        tokio::task::yield_now().await;
        assert!(event_receiver.try_recv().is_err());
        drop(player_events);

        assert!(matches!(
            event_receiver.recv().await,
            Some(NeutralEvent::Disconnected { generation: 7 })
        ));
    }

    #[test]
    fn maps_preload_suggestion() {
        let track_id = SpotifyUri::from_uri("spotify:track:5sWHDYs0csV6RS48xBl0tH").unwrap();
        assert!(matches!(
            neutral_event(
                PlayerEvent::TimeToPreloadNextTrack {
                    play_request_id: 42,
                    track_id,
                },
                7,
            ),
            Some(NeutralEvent::PreloadSuggested {
                generation: 7,
                request_id: 42,
                ref uri,
            }) if uri == "spotify:track:5sWHDYs0csV6RS48xBl0tH"
        ));
    }

    #[test]
    fn maps_streaming_bitrate() {
        assert_eq!(bitrate(96), Bitrate::Bitrate96);
        assert_eq!(bitrate(160), Bitrate::Bitrate160);
        assert_eq!(bitrate(320), Bitrate::Bitrate320);
        assert_eq!(bitrate(0), Bitrate::Bitrate320);
    }

    #[tokio::test]
    async fn semantic_playback_rejection_retains_verified_username() {
        let tokens: Box<dyn TokenStore> = Box::new(InMemoryTokenStore::new(Some(Tokens {
            access: "web-access".into(),
            refresh: "web-refresh".into(),
            expires_at: 0,
            scopes: "user-library-read".into(),
            playback_credentials: Some(PlaybackCredentials {
                username: "user".into(),
                auth_data: vec![1, 2, 3],
            }),
        })));
        let store = Arc::new(CachedTokenStore::new(tokens));
        let client = SpotifyClient::new("test", HttpTransport::new(), Arc::clone(&store));
        let error = LibrespotError::new(
            ErrorKind::PermissionDenied,
            std::io::Error::other("rejected"),
        );

        assert!(matches!(
            session_error(&client, &attempted("user", &[1, 2, 3]), error).await,
            PlaybackError::AuthorizationRequired {
                reason: PlaybackAuthorizationReason::Rejected,
                ..
            }
        ));
        let saved = store.load().unwrap().unwrap();
        assert_eq!(saved.access, "web-access");
        assert_eq!(saved.refresh, "web-refresh");
        let playback = saved.playback_credentials.unwrap();
        assert_eq!(playback.username, "user");
        assert!(playback.auth_data.is_empty());
    }

    #[tokio::test]
    async fn transient_session_error_keeps_playback_credentials() {
        let tokens: Box<dyn TokenStore> = Box::new(InMemoryTokenStore::new(Some(Tokens {
            access: "web-access".into(),
            refresh: "web-refresh".into(),
            expires_at: 0,
            scopes: "user-library-read".into(),
            playback_credentials: Some(PlaybackCredentials {
                username: "user".into(),
                auth_data: vec![1, 2, 3],
            }),
        })));
        let store = Arc::new(CachedTokenStore::new(tokens));
        let client = SpotifyClient::new("test", HttpTransport::new(), Arc::clone(&store));
        let error = LibrespotError::new(
            ErrorKind::Unavailable,
            std::io::Error::other("network unavailable"),
        );

        assert!(matches!(
            session_error(&client, &attempted("user", &[1, 2, 3]), error).await,
            PlaybackError::Message(_)
        ));
        assert!(store
            .load()
            .unwrap()
            .unwrap()
            .playback_credentials
            .is_some());
    }

    #[tokio::test]
    async fn semantic_rejection_does_not_overwrite_concurrently_refreshed_tokens() {
        let old = Tokens {
            access: "old-access".into(),
            refresh: "old-refresh".into(),
            expires_at: 0,
            scopes: "user-library-read".into(),
            playback_credentials: Some(PlaybackCredentials {
                username: "old-user".into(),
                auth_data: vec![1],
            }),
        };
        let replacement = Tokens {
            access: "new-access".into(),
            refresh: "new-refresh".into(),
            expires_at: 1,
            scopes: "user-library-read".into(),
            playback_credentials: Some(PlaybackCredentials {
                username: "new-user".into(),
                auth_data: vec![2],
            }),
        };
        let inner = Arc::new(ReplaceDuringLoadStore {
            current: Mutex::new(Some(old)),
            replacement: replacement.clone(),
        });
        let tokens: Box<dyn TokenStore> = Box::new(Arc::clone(&inner));
        let store = Arc::new(CachedTokenStore::new(tokens));
        let client = SpotifyClient::new("test", HttpTransport::new(), Arc::clone(&store));

        let error = LibrespotError::new(
            ErrorKind::PermissionDenied,
            std::io::Error::other("rejected"),
        );
        assert!(matches!(
            session_error(&client, &attempted("old-user", &[1]), error).await,
            PlaybackError::AuthorizationRequired { .. }
        ));
        assert_eq!(store.load().unwrap(), Some(replacement));
    }
}
