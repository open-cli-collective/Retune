use std::{
    sync::mpsc::{self, RecvTimeoutError},
    time::{Duration, Instant},
};

use retune_audio::FileSource;
use tokio::sync::mpsc as tokio_mpsc;

use super::{
    output::{Control, Output, Queued},
    NeutralEvent,
};
use crate::message::{MessageCode, UserMessage};

/// Decoded audio kept ready, so that slow storage cannot interrupt playback.
const QUEUED: Duration = Duration::from_secs(2);
/// How often the queue is topped up. This leaves 1.5 seconds in reserve.
const CHECK: Duration = Duration::from_millis(500);

enum Command {
    Load {
        generation: u64,
        request_id: u64,
        uri: String,
        position_ms: u32,
        playing: bool,
    },
    Play,
    Pause,
    Seek(u64),
    Stop(Option<Stopped>),
}

struct Stopped {
    generation: u64,
    request_id: u64,
    uri: String,
}

struct Active {
    source: FileSource,
    /// The source has no more samples. They may still be playing.
    decoded: bool,
    paused: bool,
    /// The position at `mark` in the output.
    start: Duration,
    mark: u64,
    generation: u64,
    request_id: u64,
    uri: String,
    last_tick: Instant,
}

pub(super) struct FileEngine {
    commands: Result<mpsc::Sender<Command>, UserMessage>,
    events: tokio_mpsc::UnboundedSender<NeutralEvent>,
    control: Control,
    generation: u64,
    request_id: u64,
    uri: Option<String>,
    playing: bool,
    volume: u8,
}

impl FileEngine {
    pub(super) fn new(
        events: tokio_mpsc::UnboundedSender<NeutralEvent>,
        generation: u64,
        volume: u8,
    ) -> Self {
        Self::with_spawner(events, generation, volume, |worker| {
            std::thread::Builder::new()
                .name("retune-file-playback".into())
                .spawn(worker)
                .map(|_| ())
        })
    }

    fn with_spawner(
        events: tokio_mpsc::UnboundedSender<NeutralEvent>,
        generation: u64,
        volume: u8,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
    ) -> Self {
        let (commands, receiver) = mpsc::channel();
        let worker_events = events.clone();
        let control = Control::default();
        control.set_gain(sink_volume(volume));
        let worker_control = control.clone();
        let commands = spawn(Box::new(move || {
            run(receiver, worker_events, worker_control)
        }))
        .map(|_| commands)
        .map_err(|error| {
            MessageCode::FilePlaybackUnavailable
                .saying(format!("File playback is unavailable: {error}"))
        });
        Self {
            commands,
            events,
            control,
            generation,
            request_id: 0,
            uri: None,
            playing: false,
            volume,
        }
    }

    pub(super) fn set_generation(&mut self, generation: u64) {
        self.stop_silently();
        self.generation = generation;
    }

    pub(super) fn is_active(&self) -> bool {
        self.uri.is_some()
    }

    #[cfg(test)]
    pub(super) fn volume(&self) -> u8 {
        self.volume
    }

    #[cfg(test)]
    pub(super) fn request_id(&self) -> u64 {
        self.request_id
    }

    pub(super) fn load(
        &mut self,
        uri: &str,
        start_playing: bool,
        position_ms: u32,
    ) -> Result<(), UserMessage> {
        self.available()?;
        self.request_id = self.request_id.wrapping_add(1);
        self.uri = Some(uri.to_owned());
        self.playing = start_playing;
        self.send_event(NeutralEvent::RequestIdChanged {
            generation: self.generation,
            request_id: self.request_id,
        });
        self.send_event(NeutralEvent::Loading {
            generation: self.generation,
            request_id: self.request_id,
            uri: uri.to_owned(),
            position_ms,
        });
        self.send(Command::Load {
            generation: self.generation,
            request_id: self.request_id,
            uri: uri.to_owned(),
            position_ms,
            playing: start_playing,
        })
    }

    pub(super) fn toggle(&mut self) -> Result<(), UserMessage> {
        self.set_playing(!self.is_playing())
    }

    pub(super) fn set_playing(&mut self, playing: bool) -> Result<(), UserMessage> {
        if self.is_playing() == playing {
            return Ok(());
        }
        if playing {
            self.resume()
        } else {
            self.pause()
        }
    }

    /// Losing every audio device pauses playback without a command.
    fn is_playing(&self) -> bool {
        self.playing && !self.control.is_interrupted()
    }

    pub(super) fn pause(&mut self) -> Result<(), UserMessage> {
        if self.uri.is_none() {
            return Err(MessageCode::NothingPlaying.into());
        }
        self.playing = false;
        self.send(Command::Pause)
    }

    pub(super) fn resume(&mut self) -> Result<(), UserMessage> {
        if self.uri.is_none() {
            return Err(MessageCode::NothingPlaying.into());
        }
        self.playing = true;
        self.send(Command::Play)
    }

    pub(super) fn seek(&self, seconds: u64) -> Result<(), UserMessage> {
        if self.uri.is_none() {
            return Err(MessageCode::NothingPlaying.into());
        }
        self.send(Command::Seek(seconds))
    }

    pub(super) fn set_volume(&mut self, volume: u8) {
        self.volume = volume;
        self.control.set_gain(sink_volume(volume));
    }

    pub(super) fn stop(&mut self) {
        let uri = self.uri.take();
        self.playing = false;
        if let Some(uri) = uri {
            let _ = self.send(Command::Stop(Some(Stopped {
                generation: self.generation,
                request_id: self.request_id,
                uri,
            })));
        }
    }

    pub(super) fn stop_silently(&mut self) {
        self.uri = None;
        self.playing = false;
        let _ = self.send(Command::Stop(None));
    }

    fn send(&self, command: Command) -> Result<(), UserMessage> {
        self.commands
            .as_ref()
            .map_err(Clone::clone)?
            .send(command)
            .map_err(|_| MessageCode::FilePlaybackUnavailable.into())
    }

    fn available(&self) -> Result<(), UserMessage> {
        self.commands.as_ref().map(|_| ()).map_err(Clone::clone)
    }

    fn send_event(&self, event: NeutralEvent) {
        let _ = self.events.send(event);
    }
}

pub(super) fn sink_volume(volume: u8) -> f32 {
    (f32::from(volume.min(100)) / 100.0).powi(2)
}

#[derive(Debug, PartialEq)]
enum WorkerWait {
    Park,
    Timed(Duration),
    Retire,
}

// `active` holds when a playing track needs attention, or `None` if it is paused.
// Unrelated commands must not extend the grace period.
fn worker_wait(
    active: Option<Option<Duration>>,
    has_output: bool,
    deadline: &mut Option<Instant>,
    now: Instant,
) -> WorkerWait {
    if active.is_none() && has_output {
        let end = *deadline.get_or_insert_with(|| now + Duration::from_secs(3));
        return if now >= end {
            WorkerWait::Retire
        } else {
            WorkerWait::Timed(end - now)
        };
    }
    *deadline = None;
    active.flatten().map_or(WorkerWait::Park, WorkerWait::Timed)
}

fn run(
    commands: mpsc::Receiver<Command>,
    events: tokio_mpsc::UnboundedSender<NeutralEvent>,
    control: Control,
) {
    let mut output = Output::new(control, QUEUED);
    let mut runtime: Option<Active> = None;
    let mut deadline = None;
    loop {
        let command = match worker_wait(
            runtime.as_ref().map(|active| active.next_check(&output)),
            output.is_open(),
            &mut deadline,
            Instant::now(),
        ) {
            WorkerWait::Park => commands.recv().map_err(|_| RecvTimeoutError::Disconnected),
            WorkerWait::Timed(duration) => commands.recv_timeout(duration),
            WorkerWait::Retire => {
                output.close();
                continue;
            }
        };
        match command {
            Ok(Command::Load {
                generation,
                request_id,
                uri,
                position_ms,
                playing,
            }) => {
                runtime = None;
                output.discard();
                match load(
                    &mut output,
                    generation,
                    request_id,
                    uri.clone(),
                    position_ms,
                    playing,
                ) {
                    Ok((loaded, None)) => {
                        loaded.report_playing(&events, &output);
                        runtime = Some(loaded);
                    }
                    // The file is fine. Play tries the devices again.
                    Ok((mut loaded, Some(error))) => {
                        loaded.interrupted(&error, &events, &output);
                        runtime = Some(loaded);
                    }
                    Err(error) => {
                        log::warn!("File playback unavailable for {uri}: {error}");
                        let _ = events.send(NeutralEvent::Unavailable {
                            generation,
                            request_id,
                            uri,
                        });
                    }
                }
            }
            Ok(Command::Play) => {
                if let Some(current) = &mut runtime {
                    let position = current.position(&output);
                    match output.play() {
                        Ok(queued) => {
                            current.paused = false;
                            if queued == Queued::Dropped {
                                current.seek(&mut output, position);
                            }
                            current.report_playing(&events, &output);
                        }
                        Err(error) => {
                            current.seek(&mut output, position);
                            current.interrupted(&error, &events, &output);
                        }
                    }
                }
            }
            Ok(Command::Pause) => {
                if let Some(current) = &mut runtime {
                    output.pause();
                    current.paused = true;
                    current.report_playing(&events, &output);
                }
            }
            Ok(Command::Seek(seconds)) => {
                if let Some(current) = &mut runtime {
                    let position = Duration::from_secs(seconds);
                    if current.seek(&mut output, position) {
                        let _ = events.send(NeutralEvent::Seeked {
                            generation: current.generation,
                            request_id: current.request_id,
                            uri: current.uri.clone(),
                            position_ms: duration_ms(position),
                        });
                    }
                }
            }
            Ok(Command::Stop(stopped)) => {
                runtime = None;
                output.discard();
                if let Some(stopped) = stopped {
                    let _ = events.send(NeutralEvent::Stopped {
                        generation: stopped.generation,
                        request_id: stopped.request_id,
                        uri: stopped.uri,
                    });
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }

        let Some(current) = &mut runtime else {
            continue;
        };
        if current.paused {
            continue;
        }
        if let Err(error) = current.feed(&mut output) {
            current.interrupted(&error, &events, &output);
        } else if current.decoded && output.queued().is_zero() {
            let event = terminal_event(
                current.generation,
                current.request_id,
                &current.uri,
                current.source.status().take_failure(),
            );
            let _ = events.send(event);
            runtime = None;
        } else if current.last_tick.elapsed() >= Duration::from_secs(1) {
            current.last_tick = Instant::now();
            let _ = events.send(NeutralEvent::PositionChanged {
                generation: current.generation,
                request_id: current.request_id,
                uri: current.uri.clone(),
                position_ms: duration_ms(current.position(&output)),
            });
        }
    }
}

impl Active {
    /// Where the listener is: what the device has taken since the last seek.
    fn position(&self, output: &Output) -> Duration {
        self.start + output.played_since(self.mark)
    }

    fn seek(&mut self, output: &mut Output, position: Duration) -> bool {
        if let Err(error) = self.source.seek(position) {
            log::warn!("File seek failed: {error}");
            return false;
        }
        output.discard();
        self.start = position;
        self.mark = output.mark();
        self.decoded = false;
        true
    }

    /// Keeps the output supplied, and continues on a new device at the same
    /// position if the old one went away.
    fn feed(&mut self, output: &mut Output) -> Result<(), String> {
        let position = self.position(output);
        match output.recover() {
            Ok(Queued::Kept) => {}
            Ok(Queued::Dropped) => {
                self.seek(output, position);
            }
            Err(error) => {
                // Continue from here once there is a device again.
                self.seek(output, position);
                return Err(error);
            }
        }
        output.pump();
        if !self.decoded {
            self.decoded = fill(&mut self.source, output)?;
        }
        Ok(())
    }

    /// When to look at the output again, or `None` while paused.
    fn next_check(&self, output: &Output) -> Option<Duration> {
        let next = if self.decoded {
            output.queued().min(CHECK)
        } else {
            CHECK
        };
        (!self.paused).then_some(next.max(Duration::from_millis(10)))
    }

    /// Pauses because no device can play, which nobody asked for.
    fn interrupted(
        &mut self,
        error: &str,
        events: &tokio_mpsc::UnboundedSender<NeutralEvent>,
        output: &Output,
    ) {
        log::warn!("File playback paused at {}: {error}", self.uri);
        self.paused = true;
        let _ = events.send(NeutralEvent::Interrupted {
            generation: self.generation,
            request_id: self.request_id,
            uri: self.uri.clone(),
            position_ms: duration_ms(self.position(output)),
        });
    }

    fn report_playing(&self, events: &tokio_mpsc::UnboundedSender<NeutralEvent>, output: &Output) {
        let (generation, request_id, uri) = (self.generation, self.request_id, self.uri.clone());
        let position_ms = duration_ms(self.position(output));
        let _ = events.send(if self.paused {
            NeutralEvent::Paused {
                generation,
                request_id,
                uri,
                position_ms,
            }
        } else {
            NeutralEvent::Playing {
                generation,
                request_id,
                uri,
                position_ms,
            }
        });
    }
}

/// Decodes until the output has enough. Returns whether the file ended.
fn fill(source: &mut FileSource, output: &mut Output) -> Result<bool, String> {
    let format = (source.channels(), source.sample_rate());
    while output.wants_audio() {
        let Some(samples) = source.read() else {
            output.finish();
            return Ok(true);
        };
        output.write(samples, format)?;
    }
    Ok(false)
}

fn terminal_event(
    generation: u64,
    request_id: u64,
    uri: &str,
    failure: Option<String>,
) -> NeutralEvent {
    if let Some(error) = failure {
        log::warn!("File playback failed for {uri}: {error}");
        NeutralEvent::Unavailable {
            generation,
            request_id,
            uri: uri.to_owned(),
        }
    } else {
        NeutralEvent::EndOfTrack {
            generation,
            request_id,
            uri: uri.to_owned(),
        }
    }
}

/// Opens the file, and tells why it is paused if no device can play it.
fn load(
    output: &mut Output,
    generation: u64,
    request_id: u64,
    uri: String,
    position_ms: u32,
    playing: bool,
) -> Result<(Active, Option<String>), String> {
    let path = retune_audio::path_from_file_uri(&uri)?;
    let start = Duration::from_millis(u64::from(position_ms));
    let source = FileSource::open_at(path, start).map_err(|error| error.to_string())?;
    let failure = if playing {
        output.play().err()
    } else {
        output.pause();
        None
    };
    let active = Active {
        source,
        decoded: false,
        paused: !playing || failure.is_some(),
        start,
        mark: output.mark(),
        generation,
        request_id,
        uri,
        last_tick: Instant::now(),
    };
    Ok((active, failure))
}

fn duration_ms(duration: Duration) -> u32 {
    u32::try_from(duration.as_millis()).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recv_until(
        receiver: &mut tokio_mpsc::UnboundedReceiver<NeutralEvent>,
        timeout: Duration,
        matches: impl Fn(&NeutralEvent) -> bool,
    ) -> NeutralEvent {
        let deadline = Instant::now() + timeout;
        loop {
            if let Ok(event) = receiver.try_recv() {
                if matches(&event) {
                    return event;
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for playback event"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn output_deadline_survives_idle_commands_and_cancels_on_play_or_pause() {
        use WorkerWait::*;
        let start = Instant::now();
        let mut deadline = None;
        let mut wait = |paused, output, seconds| {
            worker_wait(
                paused,
                output,
                &mut deadline,
                start + Duration::from_secs(seconds),
            )
        };
        assert_eq!(wait(None, false, 0), Park);
        assert_eq!(wait(None, true, 1), Timed(Duration::from_secs(3)));
        assert_eq!(wait(None, true, 3), Timed(Duration::from_secs(1)));
        assert_eq!(wait(None, true, 4), Retire);
        assert_eq!(wait(None, false, 4), Park);
        assert_eq!(wait(None, true, 5), Timed(Duration::from_secs(3)));
        assert_eq!(wait(Some(None), true, 6), Park);
        assert_eq!(wait(Some(None), true, 20), Park);
        assert_eq!(wait(None, true, 21), Timed(Duration::from_secs(3)));
        assert_eq!(wait(Some(Some(CHECK)), true, 22), Timed(CHECK));
        assert_eq!(wait(None, true, 25), Timed(Duration::from_secs(3)));
    }

    #[test]
    fn idle_worker_wakes_for_commands_and_exits_on_disconnect() {
        let (events, mut updates) = tokio_mpsc::unbounded_channel();
        let (commands, receiver) = mpsc::channel();
        let worker = std::thread::spawn(move || run(receiver, events, Control::default()));
        commands
            .send(Command::Stop(Some(Stopped {
                generation: 7,
                request_id: 3,
                uri: "file:///idle.wav".into(),
            })))
            .unwrap();
        assert!(matches!(
            recv_until(&mut updates, Duration::from_secs(2), |event| {
                matches!(event, NeutralEvent::Stopped { .. })
            }),
            NeutralEvent::Stopped {
                generation: 7,
                request_id: 3,
                ..
            }
        ));
        drop(commands);
        worker.join().unwrap();
    }

    #[test]
    fn play_works_after_a_lost_device_paused_playback() {
        let (events, _receiver) = tokio_mpsc::unbounded_channel();
        let (commands, receiver) = mpsc::channel();
        let mut engine =
            FileEngine::with_spawner(events, 7, 50, |_| Err(std::io::Error::other("unused")));
        engine.commands = Ok(commands);
        engine.uri = Some("file:///song.wav".into());
        engine.playing = true;

        engine.set_playing(true).unwrap();
        assert!(receiver.try_recv().is_err(), "it is already playing");

        engine.control.interrupt_for_test();
        engine.toggle().unwrap();
        assert!(matches!(receiver.try_recv(), Ok(Command::Play)));
    }

    #[test]
    fn losing_every_device_pauses_a_file_where_it_was() {
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../retune-audio/tests/fixtures/cc0-audio.wav");
        let control = Control::default();
        let mut output = Output::for_test(control.clone(), QUEUED, (2, 48_000));
        let mut active = Active {
            source: FileSource::open(fixture).unwrap(),
            decoded: false,
            paused: false,
            start: Duration::ZERO,
            mark: output.mark(),
            generation: 1,
            request_id: 1,
            uri: String::new(),
            last_tick: Instant::now(),
        };
        active.feed(&mut output).unwrap();
        output.take_for_test(48_000);

        control.remove_devices_for_test();
        control.lose_device_for_test();
        assert!(active.feed(&mut output).is_err());
        assert!(control.is_interrupted());
        assert_eq!(active.position(&output), Duration::from_millis(500));
    }

    #[test]
    fn losing_the_device_while_feeding_does_not_queue_the_rest_of_the_file() {
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../retune-audio/tests/fixtures/cc0-audio.wav");
        let control = Control::default();
        let mut output = Output::for_test(control.clone(), QUEUED, (2, 48_000));
        let mut source = FileSource::open(fixture).unwrap();
        control.lose_device_for_test();

        assert!(!output.wants_audio());
        assert!(!fill(&mut source, &mut output).unwrap(), "more to decode");
        assert_eq!(output.queued(), Duration::ZERO);
    }

    #[test]
    fn a_file_waits_for_a_device_instead_of_being_unavailable() {
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../retune-audio/tests/fixtures/cc0-audio.wav");
        let (events, mut receiver) = tokio_mpsc::unbounded_channel();
        let mut engine = FileEngine::new(events, 7, 50);
        engine.control.remove_devices_for_test();
        let interrupted = |event: &NeutralEvent| {
            assert!(!matches!(event, NeutralEvent::Unavailable { .. }));
            matches!(
                event,
                NeutralEvent::Interrupted {
                    position_ms: 500,
                    ..
                }
            )
        };

        engine
            .load(&retune_audio::file_uri(&fixture), true, 500)
            .unwrap();
        recv_until(&mut receiver, Duration::from_secs(5), interrupted);
        assert!(!engine.is_playing());

        engine.toggle().unwrap();
        recv_until(&mut receiver, Duration::from_secs(5), interrupted);
    }

    #[test]
    fn feeding_decodes_ahead_and_seeking_replaces_what_is_queued() {
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../retune-audio/tests/fixtures/cc0-audio.wav");
        let mut output = Output::for_test(Control::default(), QUEUED, (2, 44_100));
        let mut active = Active {
            source: FileSource::open(fixture).unwrap(),
            decoded: false,
            paused: false,
            start: Duration::ZERO,
            mark: output.mark(),
            generation: 1,
            request_id: 1,
            uri: String::new(),
            last_tick: Instant::now(),
        };
        let near = |a: Duration, b: f64| (a.as_secs_f64() - b).abs() < 0.05;

        active.feed(&mut output).unwrap();
        assert!(near(output.queued(), 2.0), "{:?}", output.queued());
        assert!(!active.decoded);
        assert_eq!(active.next_check(&output), Some(CHECK));

        output.take_for_test(44_100);
        assert!(near(active.position(&output), 0.5));
        assert!(active.seek(&mut output, Duration::from_secs(1)));
        assert_eq!(output.queued(), Duration::ZERO);
        assert_eq!(active.position(&output), Duration::from_secs(1));

        active.feed(&mut output).unwrap();
        assert!(active.decoded);
        assert!(near(output.queued(), 1.4), "{:?}", output.queued());
        while !output.queued().is_zero() {
            output.take_for_test(8_820);
        }
        assert!(near(active.position(&output), 2.4));
    }

    #[test]
    fn missing_file_emits_unavailable() {
        let (events, mut receiver) = tokio_mpsc::unbounded_channel();
        let mut engine = FileEngine::new(events, 7, 50);
        engine
            .load("file:///definitely/missing/song.mp3", true, 0)
            .unwrap();
        assert!(matches!(
            receiver.blocking_recv(),
            Some(NeutralEvent::RequestIdChanged {
                generation: 7,
                request_id: 1,
            })
        ));
        assert!(matches!(
            receiver.blocking_recv(),
            Some(NeutralEvent::Loading {
                generation: 7,
                request_id: 1,
                ref uri,
                position_ms: 0,
            }) if uri == "file:///definitely/missing/song.mp3"
        ));
        assert!(matches!(
            receiver.blocking_recv(),
            Some(NeutralEvent::Unavailable {
                generation: 7,
                request_id: 1,
                ref uri,
            }) if uri == "file:///definitely/missing/song.mp3"
        ));
    }

    #[test]
    fn worker_spawn_failure_disables_file_playback_without_panicking() {
        let (events, mut receiver) = tokio_mpsc::unbounded_channel();
        let mut engine = FileEngine::with_spawner(events, 7, 50, |_| {
            Err(std::io::Error::other("thread limit"))
        });

        assert_eq!(
            engine
                .load("file:///definitely/missing/song.mp3", true, 0)
                .unwrap_err(),
            MessageCode::FilePlaybackUnavailable
                .saying("File playback is unavailable: thread limit")
        );
        assert!(!engine.is_active());
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn terminal_decode_failure_is_unavailable_not_end_of_track() {
        let failed = terminal_event(
            7,
            3,
            "file:///damaged.aac",
            Some("fatal decode error".into()),
        );
        assert!(matches!(
            failed,
            NeutralEvent::Unavailable {
                generation: 7,
                request_id: 3,
                ref uri,
            } if uri == "file:///damaged.aac"
        ));

        let clean = terminal_event(7, 3, "file:///clean.wav", None);
        assert!(matches!(
            clean,
            NeutralEvent::EndOfTrack {
                generation: 7,
                request_id: 3,
                ref uri,
            } if uri == "file:///clean.wav"
        ));
    }

    #[test]
    fn queued_load_and_stop_have_one_ordered_event_producer() {
        let (events, mut event_receiver) = tokio_mpsc::unbounded_channel();
        let (commands, command_receiver) = mpsc::channel();
        let mut engine = FileEngine {
            commands: Ok(commands),
            events,
            control: Control::default(),
            generation: 7,
            request_id: 0,
            uri: None,
            playing: false,
            volume: 50,
        };

        engine
            .load("file:///definitely/missing/song.mp3", true, 0)
            .unwrap();
        engine.stop();

        assert!(matches!(
            event_receiver.try_recv(),
            Ok(NeutralEvent::RequestIdChanged { .. })
        ));
        assert!(matches!(
            event_receiver.try_recv(),
            Ok(NeutralEvent::Loading { .. })
        ));
        assert!(event_receiver.try_recv().is_err());
        assert!(matches!(
            command_receiver.recv().unwrap(),
            Command::Load { .. }
        ));
        assert!(matches!(
            command_receiver.recv().unwrap(),
            Command::Stop(Some(Stopped {
                generation: 7,
                request_id: 1,
                ..
            }))
        ));
    }

    #[test]
    #[ignore = "requires a real audio output device"]
    fn plays_wav_on_real_device_for_200ms() {
        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../retune-audio/tests/fixtures/cc0-audio.wav");
        let (events, mut receiver) = tokio_mpsc::unbounded_channel();
        let mut engine = FileEngine::new(events, 7, 50);
        let uri = retune_audio::file_uri(&fixture);
        engine.load(&uri, true, 0).unwrap();
        assert!(matches!(
            receiver.blocking_recv(),
            Some(NeutralEvent::RequestIdChanged {
                generation: 7,
                request_id: 1,
            })
        ));
        assert!(matches!(
            receiver.blocking_recv(),
            Some(NeutralEvent::Loading {
                generation: 7,
                request_id: 1,
                uri: ref event_uri,
                position_ms: 0,
            }) if event_uri == &uri
        ));
        assert!(matches!(
            receiver.blocking_recv(),
            Some(NeutralEvent::Playing {
                generation: 7,
                request_id: 1,
                uri: ref event_uri,
                position_ms: 0,
            }) if event_uri == &uri
        ));
        std::thread::sleep(Duration::from_millis(200));

        engine.pause().unwrap();
        let paused = recv_until(&mut receiver, Duration::from_secs(1), |event| {
            matches!(
                event,
                NeutralEvent::Paused {
                    generation: 7,
                    request_id: 1,
                    uri: event_uri,
                    ..
                } if event_uri == &uri
            )
        });
        assert!(matches!(paused, NeutralEvent::Paused { .. }));

        engine.resume().unwrap();
        let resumed = recv_until(&mut receiver, Duration::from_secs(1), |event| {
            matches!(
                event,
                NeutralEvent::Playing {
                    generation: 7,
                    request_id: 1,
                    uri: event_uri,
                    ..
                } if event_uri == &uri
            )
        });
        assert!(matches!(resumed, NeutralEvent::Playing { .. }));

        engine.seek(1).unwrap();
        let seeked = recv_until(&mut receiver, Duration::from_secs(1), |event| {
            matches!(
                event,
                NeutralEvent::Seeked {
                    generation: 7,
                    request_id: 1,
                    uri: event_uri,
                    position_ms: 1000,
                } if event_uri == &uri
            )
        });
        assert!(matches!(seeked, NeutralEvent::Seeked { .. }));
        engine.set_volume(25);

        let position = recv_until(&mut receiver, Duration::from_secs(2), |event| {
            matches!(
                event,
                NeutralEvent::PositionChanged {
                    generation: 7,
                    request_id: 1,
                    uri: event_uri,
                    position_ms,
                } if event_uri == &uri && *position_ms > 0
            )
        });
        assert!(matches!(position, NeutralEvent::PositionChanged { .. }));
        let ended = recv_until(&mut receiver, Duration::from_secs(5), |event| {
            matches!(
                event,
                NeutralEvent::EndOfTrack {
                    generation: 7,
                    request_id: 1,
                    uri: event_uri,
                } if event_uri == &uri
            )
        });
        assert!(matches!(ended, NeutralEvent::EndOfTrack { .. }));
    }
}
