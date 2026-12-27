//! The audio device, for the local-file engine and for librespot's decoder.
//!
//! The playing thread decodes, converts and queues. The device's own thread
//! only copies queued samples and applies volume, so slow storage or decoding
//! is absorbed by the queue. Neither side waits for the other.
use std::{
    cell::Cell,
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    task::Waker,
    time::{Duration, Instant},
};

use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    BufferSize, ErrorKind, FromSample, SampleFormat, SizedSample, StreamConfig,
    SupportedBufferSize, SupportedStreamConfig,
};
use retune_audio::Converter;
use rtrb::{Consumer, Producer, RingBuffer};

/// A running device that takes no samples for this long is reopened.
const STALLED: Duration = Duration::from_secs(3);
/// How long to look for a replacement when a device goes away.
const REOPEN: Duration = Duration::from_secs(1);

/// The state both threads and the player's controls share. Positions count
/// samples since the output was created.
#[derive(Default)]
struct Shared {
    playing: AtomicBool,
    held: AtomicBool,
    lost: AtomicBool,
    interrupted: AtomicBool,
    unreported: AtomicBool,
    gain: AtomicU32,
    // One stable player waker per Spotify output. Local playback leaves it
    // empty. Only the producer installs it, never the audio callback.
    refill: OnceLock<Waker>,
    refill_at: AtomicU64,
    written: AtomicU64,
    read: AtomicU64,
    discard_to: AtomicU64,
    discards: AtomicU64,
    #[cfg(test)]
    no_devices: AtomicBool,
}

impl Shared {
    fn notify_refill(&self, read: u64) {
        let target = self.refill_at.load(Ordering::SeqCst);
        if target != 0
            && read >= target
            && self
                .refill_at
                .compare_exchange(target, 0, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            if let Some(waker) = self.refill.get() {
                waker.wake_by_ref();
            }
        }
    }

    fn device_lost(&self) {
        self.lost.store(true, Ordering::SeqCst);
        self.notify_refill(u64::MAX);
    }

    /// Everything up to here has been played or dropped.
    fn done(&self) -> u64 {
        let read = self.read.load(Ordering::Acquire);
        read.max(self.discard_to.load(Ordering::Acquire))
    }
}

/// Controls that take effect at the device, ahead of anything queued.
#[derive(Clone, Default)]
pub(super) struct Control(Arc<Shared>);

impl Control {
    /// Sets the linear gain.
    pub(super) fn set_gain(&self, gain: f32) {
        self.0.gain.store(gain.to_bits(), Ordering::Relaxed);
    }

    /// Goes silent now and keeps what is queued for [`Self::release`].
    pub(super) fn hold(&self) {
        self.0.held.store(true, Ordering::Release);
        self.0.playing.store(false, Ordering::Release);
    }

    pub(super) fn release(&self) {
        self.0.held.store(false, Ordering::Release);
        self.0.playing.store(true, Ordering::Release);
    }

    fn is_held(&self) -> bool {
        self.0.held.load(Ordering::Acquire)
    }

    /// Drops what is queued.
    pub(super) fn discard(&self) {
        let written = self.0.written.load(Ordering::Acquire);
        self.0.discard_to.fetch_max(written, Ordering::SeqCst);
        self.0.discards.fetch_add(1, Ordering::AcqRel);
        self.0.notify_refill(u64::MAX);
    }

    /// Whether playback stopped because no device could be used.
    pub(super) fn is_interrupted(&self) -> bool {
        self.0.interrupted.load(Ordering::Acquire)
    }

    /// The same, but true only once for each time it stopped.
    pub(super) fn take_interruption(&self) -> bool {
        self.0.unreported.swap(false, Ordering::AcqRel)
    }

    #[cfg(test)]
    pub(super) fn interrupt_for_test(&self) {
        self.0.interrupted.store(true, Ordering::Release);
        self.0.unreported.store(true, Ordering::Release);
    }

    #[cfg(test)]
    pub(super) fn remove_devices_for_test(&self) {
        self.0.no_devices.store(true, Ordering::Release);
    }

    #[cfg(test)]
    pub(super) fn lose_device_for_test(&self) {
        self.0.device_lost();
    }

    #[cfg(test)]
    pub(super) fn samples_played_for_test(&self) -> u64 {
        self.0.read.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(super) fn samples_written_for_test(&self) -> u64 {
        self.0.written.load(Ordering::Acquire)
    }
}

struct Queue {
    channels: u16,
    rate: u32,
    producer: Producer<f32>,
    consumer: Arc<Mutex<Consumer<f32>>>,
}

impl Queue {
    fn new(channels: u16, rate: u32, limit: Duration) -> Self {
        let frames = (limit.as_secs_f64() * f64::from(rate) * 2.0) as usize;
        let (producer, consumer) = RingBuffer::new(frames * usize::from(channels));
        let consumer = Arc::new(Mutex::new(consumer));
        // Some platforms allocate the native mutex lazily on first use.
        // Do that here, before giving the device callback access.
        drop(consumer.try_lock());
        Self {
            channels,
            rate,
            producer,
            consumer,
        }
    }
}

/// What reopening did to the samples that were queued.
#[derive(Debug, PartialEq)]
pub(super) enum Queued {
    Kept,
    /// The new device runs in another format.
    Dropped,
}

enum Stream {
    Device(cpal::Stream),
    /// Ends when it is dropped.
    Silent(#[allow(dead_code)] Arc<()>),
}

impl Stream {
    fn play(&self) -> Result<(), cpal::Error> {
        match self {
            Self::Device(stream) => stream.play(),
            Self::Silent(_) => Ok(()),
        }
    }

    fn pause(&self) -> Result<(), cpal::Error> {
        match self {
            Self::Device(stream) => stream.pause(),
            Self::Silent(_) => Ok(()),
        }
    }
}

pub(super) struct Output {
    control: Control,
    limit: Duration,
    stream: Option<Stream>,
    /// The stream was told to run. A paused stream takes no samples.
    running: bool,
    queue: Option<Queue>,
    converter: Option<((u16, u32), Converter)>,
    /// Converted samples that did not fit in the queue yet.
    pending: Vec<f32>,
    discards: u64,
    progress: Cell<(u64, Instant)>,
    /// Where the device stood when it was last reopened for standing still.
    stalled_at: Option<u64>,
}

impl Output {
    /// `limit` is how much audio to keep queued. No device is opened yet.
    pub(super) fn new(control: Control, limit: Duration) -> Self {
        Self {
            control,
            limit,
            stream: None,
            running: false,
            queue: None,
            converter: None,
            pending: Vec::new(),
            discards: 0,
            progress: Cell::new((0, Instant::now())),
            stalled_at: None,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.stream.is_some()
    }

    /// Opens a device if there is none and lets it play what is queued.
    pub(super) fn play(&mut self) -> Result<Queued, String> {
        let mut queued = Queued::Kept;
        if self.stream.is_none() || self.shared().lost.load(Ordering::Acquire) {
            queued = self.reopen()?;
        }
        if self.start().is_err() {
            // The device went away while it was paused.
            self.shared().lost.store(true, Ordering::Release);
            if self.reopen()? == Queued::Dropped {
                queued = Queued::Dropped;
            }
            self.start().map_err(|error| self.interrupt(error))?;
        }
        self.shared().interrupted.store(false, Ordering::Release);
        self.shared().unreported.store(false, Ordering::Release);
        self.control.release();
        Ok(queued)
    }

    fn start(&mut self) -> Result<(), String> {
        if let Some(stream) = &self.stream {
            stream.play().map_err(|error| error.to_string())?;
        }
        self.running = true;
        self.progress.set((self.shared().done(), Instant::now()));
        Ok(())
    }

    /// Goes silent, keeps what is queued and lets the device rest.
    pub(super) fn pause(&mut self) {
        self.shared().playing.store(false, Ordering::Release);
        self.running = false;
        if let Some(stream) = &self.stream {
            // Some ALSA devices cannot pause. They play silence instead.
            if let Err(error) = stream.pause() {
                log::debug!("Audio output keeps running while paused: {error}");
            }
        }
    }

    /// Plays what is queued to its end, then pauses. A held output pauses at
    /// once and keeps its queue.
    pub(super) fn drain(&mut self) {
        if self.control.is_held() {
            return self.pause();
        }
        self.finish();
        let deadline = Instant::now() + self.queued() + Duration::from_millis(500);
        while self.is_healthy()
            && !self.control.is_held()
            && Instant::now() < deadline
            && !self.queued().is_zero()
        {
            self.pump();
            std::thread::sleep(Duration::from_millis(10));
        }
        if self.is_healthy() && !self.control.is_held() {
            // The device still has to play the last samples it took.
            std::thread::sleep(Duration::from_millis(100));
        }
        self.pause();
    }

    /// Drops what is queued.
    pub(super) fn discard(&mut self) {
        self.control.discard();
        self.sync_discards();
    }

    /// Releases the device.
    pub(super) fn close(&mut self) {
        self.running = false;
        self.stream = None;
    }

    /// Whether enough audio is queued. A device that needs attention is never
    /// full, so that the caller comes back to [`Self::recover`].
    pub(super) fn is_full(&self) -> bool {
        self.is_healthy() && self.queued() >= self.limit
    }

    /// Wake the producer once a batch has drained. Leave most of the
    /// queue available for decoding, resampling and scheduling jitter.
    pub(super) fn arm_refill(
        &mut self,
        waker: &Waker,
        remaining: Option<Duration>,
    ) -> Option<Duration> {
        // The ring may still contain discarded audio. Move any staged
        // replacement into the space freed since the last write.
        if !self.pending.is_empty() {
            self.sync_discards();
            self.pump();
        }
        let queue = self.queue.as_ref()?;
        let shared = self.shared();
        if !shared.refill.get_or_init(|| waker.clone()).will_wake(waker) {
            return None;
        }
        // Decode the tail in smaller batches. EndOfTrack is only reported
        // after decoding, and the controller needs time to queue the next track.
        let reserve = if remaining.is_some_and(|time| time <= self.limit) {
            self.limit.mul_f64(0.95)
        } else {
            self.limit.mul_f64(0.7)
        };
        let samples =
            (reserve.as_secs_f64() * f64::from(queue.rate)) as u64 * u64::from(queue.channels);
        let target = shared
            .written
            .load(Ordering::Acquire)
            .saturating_sub(samples)
            .max(1);
        shared.refill_at.store(target, Ordering::SeqCst);
        let read = shared.read.load(Ordering::SeqCst);
        // Until staged samples fit, only a physical read can free space.
        let done = if self.pending.is_empty() {
            read.max(shared.discard_to.load(Ordering::SeqCst))
        } else {
            read
        };
        if shared.lost.load(Ordering::SeqCst) {
            shared.notify_refill(u64::MAX);
        } else {
            shared.notify_refill(done);
        }
        // A stalled or disconnected device may never call back.
        Some(self.limit / 2)
    }

    /// Whether a working device needs more audio. Nothing is worth queueing
    /// for a lost one, and there is no limit to how much that would be.
    pub(super) fn wants_audio(&self) -> bool {
        self.is_healthy() && self.queued() < self.limit
    }

    /// Reopens the output if its device was lost or stands still.
    pub(super) fn recover(&mut self) -> Result<Queued, String> {
        if !self.running || self.is_healthy() {
            return Ok(Queued::Kept);
        }
        let done = self.shared().done();
        if !self.shared().lost.load(Ordering::Acquire) {
            if self.stalled_at.replace(done) == Some(done) {
                return Err(self.interrupt("the audio device takes no samples".into()));
            }
            log::warn!("Audio output stopped taking samples; reopening it");
        }
        let queued = self.reopen()?;
        self.start().map_err(|error| self.interrupt(error))?;
        Ok(queued)
    }

    /// Queues samples, converted to what the device plays.
    pub(super) fn write(&mut self, samples: &[f32], from: (u16, u32)) -> Result<(), String> {
        self.sync_discards();
        let queue = self.queue.as_ref().ok_or("the audio output is closed")?;
        let to = (queue.channels, queue.rate);
        if !matches!(&self.converter, Some((format, converter)) if *format == to && converter.accepts(from))
        {
            self.finish();
            self.converter = Some((to, Converter::new(from, to)?));
        }
        if let Some((_, converter)) = &mut self.converter {
            converter.push(samples, &mut self.pending)?;
        }
        self.pump();
        Ok(())
    }

    /// Queues the last samples of a stream that nothing follows directly.
    pub(super) fn finish(&mut self) {
        self.sync_discards();
        if let Some((_, converter)) = &mut self.converter {
            if let Err(error) = converter.finish(&mut self.pending) {
                log::warn!("Could not convert the end of a track: {error}");
            }
        }
        self.pump();
    }

    /// Moves converted samples into the queue as space allows.
    pub(super) fn pump(&mut self) {
        let Some(queue) = &mut self.queue else {
            return;
        };
        let channels = usize::from(queue.channels);
        let count = self.pending.len().min(queue.producer.slots()) / channels * channels;
        if count == 0 {
            return;
        }
        if let Ok(chunk) = queue.producer.write_chunk_uninit(count) {
            chunk.fill_from_iter(self.pending.drain(..count));
            let shared = &self.control.0;
            shared.written.fetch_add(count as u64, Ordering::AcqRel);
        }
    }

    /// How long the queued audio plays.
    pub(super) fn queued(&self) -> Duration {
        let shared = self.shared();
        let queued = shared
            .written
            .load(Ordering::Acquire)
            .saturating_sub(shared.done());
        self.duration(queued + self.pending.len() as u64)
    }

    /// The point the next written sample will have, for [`Self::played_since`].
    pub(super) fn mark(&self) -> u64 {
        self.shared().written.load(Ordering::Acquire) + self.pending.len() as u64
    }

    /// How much audio the device has taken since `mark`.
    pub(super) fn played_since(&self, mark: u64) -> Duration {
        self.duration(self.shared().done().saturating_sub(mark))
    }

    fn duration(&self, samples: u64) -> Duration {
        self.queue.as_ref().map_or(Duration::ZERO, |queue| {
            let per_second = f64::from(queue.rate) * f64::from(queue.channels);
            Duration::from_secs_f64(samples as f64 / per_second)
        })
    }

    fn shared(&self) -> &Shared {
        &self.control.0
    }

    fn is_healthy(&self) -> bool {
        if !self.running || self.shared().lost.load(Ordering::Acquire) {
            return false;
        }
        let done = self.shared().done();
        let (last, since) = self.progress.get();
        if done != last || self.queued().is_zero() || !self.shared().playing.load(Ordering::Acquire)
        {
            self.progress.set((done, Instant::now()));
            return true;
        }
        since.elapsed() < STALLED
    }

    /// Follows a discard, which the controls can also ask for.
    fn sync_discards(&mut self) {
        let discards = self.shared().discards.load(Ordering::Acquire);
        if discards != self.discards {
            self.discards = discards;
            self.pending.clear();
            if let Some((_, converter)) = &mut self.converter {
                converter.reset();
            }
        }
    }

    fn interrupt(&mut self, error: String) -> String {
        self.close();
        self.shared().playing.store(false, Ordering::Release);
        self.shared().interrupted.store(true, Ordering::Release);
        self.shared().unreported.store(true, Ordering::Release);
        error
    }

    fn reopen(&mut self) -> Result<Queued, String> {
        // Only a device that was there can be about to have a replacement.
        let lost = self.shared().lost.load(Ordering::Acquire);
        let deadline = Instant::now() + if lost { REOPEN } else { Duration::ZERO };
        self.close();
        let before = self.queue.as_ref().map(|queue| Arc::clone(&queue.consumer));
        loop {
            self.shared().lost.store(false, Ordering::Release);
            match self.open() {
                Ok(()) => {
                    let after = self.queue.as_ref().map(|queue| &queue.consumer);
                    let same = match (&before, after) {
                        (Some(before), Some(after)) => Arc::ptr_eq(before, after),
                        // Nothing was ever queued.
                        _ => true,
                    };
                    return Ok(if same { Queued::Kept } else { Queued::Dropped });
                }
                Err(error) if Instant::now() >= deadline => return Err(self.interrupt(error)),
                Err(_) => std::thread::sleep(Duration::from_millis(200)),
            }
        }
    }

    fn open(&mut self) -> Result<(), String> {
        #[cfg(test)]
        if self.shared().no_devices.load(Ordering::Acquire) {
            return Err("no devices in this test".into());
        }
        if cfg!(feature = "silent-output") {
            return self.open_silent();
        }
        let host = cpal::default_host();
        let default = host.default_output_device();
        let mut failure = "no audio output device is available".to_owned();
        if let Some(device) = &default {
            match self.open_device(device) {
                Ok(()) => return Ok(()),
                Err(error) => failure = error,
            }
        }
        for device in host.output_devices().into_iter().flatten() {
            // ALSA lists a "null" device that accepts and drops everything.
            let discards = device
                .description()
                .map_or(true, |about| about.driver() == Some("null"));
            if !discards && self.open_device(&device).is_ok() {
                return Ok(());
            }
        }
        Err(failure)
    }

    /// Takes samples as fast as a device would.
    fn open_silent(&mut self) -> Result<(), String> {
        const FORMAT: (u16, u32) = (2, 48_000);
        let consumer = self.queue_for(FORMAT.0, FORMAT.1);
        let shared = Arc::clone(&self.control.0);
        let stream = Arc::new(());
        let open = Arc::downgrade(&stream);
        let play = move || {
            let (start, mut done, mut gain) = (Instant::now(), 0, None);
            while open.strong_count() > 0 {
                std::thread::sleep(Duration::from_millis(10));
                let due = (start.elapsed().as_secs_f64() * f64::from(FORMAT.1)) as usize;
                let channels = usize::from(FORMAT.0);
                let mut out = vec![0.0f32; (due - done) * channels];
                done = due;
                if let Ok(mut queue) = consumer.try_lock() {
                    render(&shared, &mut queue, &mut gain, channels, &mut out);
                }
            }
        };
        std::thread::Builder::new()
            .name("retune-silent-output".into())
            .spawn(play)
            .map_err(|error| error.to_string())?;
        self.stream = Some(Stream::Silent(stream));
        Ok(())
    }

    /// Tries the format the device already runs at, then any other.
    fn open_device(&mut self, device: &cpal::Device) -> Result<(), String> {
        let mut failure = "the audio device has no usable format".to_owned();
        let default = device.default_output_config().ok();
        let others = device
            .supported_output_configs()
            .into_iter()
            .flatten()
            .map(|range| {
                range
                    .try_with_sample_rate(48_000)
                    .or_else(|| range.try_with_sample_rate(44_100))
                    .unwrap_or_else(|| range.with_max_sample_rate())
            });
        for config in default.into_iter().chain(others) {
            for size in [buffer_size(&config), BufferSize::Default] {
                match self.open_config(device, &config, size) {
                    Ok(()) => {
                        log::info!(
                            "Audio output: {} Hz, {} channels, {}",
                            config.sample_rate(),
                            config.channels(),
                            config.sample_format()
                        );
                        return Ok(());
                    }
                    Err(error) => failure = error,
                }
            }
        }
        Err(failure)
    }

    fn open_config(
        &mut self,
        device: &cpal::Device,
        config: &SupportedStreamConfig,
        buffer_size: BufferSize,
    ) -> Result<(), String> {
        let (channels, rate) = (config.channels(), config.sample_rate());
        let consumer = self.queue_for(channels, rate);
        let stream_config = StreamConfig {
            channels,
            sample_rate: rate,
            buffer_size,
        };
        let shared = Arc::clone(&self.control.0);
        let build = match config.sample_format() {
            SampleFormat::F32 => stream::<f32>,
            SampleFormat::F64 => stream::<f64>,
            SampleFormat::I16 => stream::<i16>,
            SampleFormat::I24 => stream::<cpal::I24>,
            SampleFormat::I32 => stream::<i32>,
            SampleFormat::U8 => stream::<u8>,
            SampleFormat::U16 => stream::<u16>,
            other => return Err(format!("unsupported sample format {other}")),
        };
        let stream = build(device, stream_config, shared, consumer);
        self.stream = Some(Stream::Device(stream.map_err(|error| error.to_string())?));
        Ok(())
    }

    /// Keeps the queue if the format is the same, and starts a new one if not.
    fn queue_for(&mut self, channels: u16, rate: u32) -> Arc<Mutex<Consumer<f32>>> {
        let reused = self
            .queue
            .take()
            .filter(|queue| (queue.channels, queue.rate) == (channels, rate));
        let queue = reused.unwrap_or_else(|| {
            self.discard();
            let written = self.shared().written.load(Ordering::Acquire);
            self.shared().read.store(written, Ordering::Release);
            Queue::new(channels, rate, self.limit)
        });
        let consumer = Arc::clone(&queue.consumer);
        self.queue = Some(queue);
        consumer
    }
}

/// About 40 ms, so that the device wakes the process 23 times a second and
/// not 94. The queue means that this does not delay pause, seek or volume by
/// more than one such buffer.
fn buffer_size(config: &SupportedStreamConfig) -> BufferSize {
    let frames = (config.sample_rate() / 32).next_power_of_two();
    match *config.buffer_size() {
        SupportedBufferSize::Range { min, max } if min <= max => {
            BufferSize::Fixed(frames.clamp(min, max))
        }
        _ => BufferSize::Default,
    }
}

fn stream<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: StreamConfig,
    shared: Arc<Shared>,
    consumer: Arc<Mutex<Consumer<f32>>>,
) -> Result<cpal::Stream, cpal::Error> {
    let channels = usize::from(config.channels);
    let errors = Arc::clone(&shared);
    let mut gain = None;
    device.build_output_stream(
        config,
        move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
            // Only a stream that is being replaced can hold this lock.
            match consumer.try_lock() {
                Ok(mut queue) => render(&shared, &mut queue, &mut gain, channels, out),
                Err(_) => out.fill(T::EQUILIBRIUM),
            }
        },
        move |error| match error.kind() {
            ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated => {
                log::info!("Audio output was lost: {error}");
                errors.device_lost();
            }
            ErrorKind::DeviceChanged => log::info!("Audio output moved to another device"),
            ErrorKind::Xrun => log::debug!("Audio output missed a deadline"),
            _ => log::warn!("Audio output error: {error}"),
        },
        None,
    )
}

/// Fills one device buffer. Runs on the device's thread, so it must not wait,
/// allocate or log.
fn render<T: SizedSample + FromSample<f32>>(
    shared: &Shared,
    queue: &mut Consumer<f32>,
    gain: &mut Option<f32>,
    channels: usize,
    out: &mut [T],
) {
    let target = f32::from_bits(shared.gain.load(Ordering::Relaxed));
    let mut filled = 0;
    if shared.playing.load(Ordering::Acquire) {
        let mut read = shared.read.load(Ordering::Relaxed);
        let discard = shared.discard_to.load(Ordering::Acquire);
        let skip = queue.slots().min(discard.saturating_sub(read) as usize);
        if let Ok(chunk) = queue.read_chunk(skip) {
            chunk.commit_all();
            read += skip as u64;
        }
        let frames = queue.slots().min(out.len()) / channels;
        if let Ok(chunk) = queue.read_chunk(frames * channels) {
            filled = frames * channels;
            let (first, second) = chunk.as_slices();
            let mut level = gain.unwrap_or(target);
            if level == target {
                // Keep both contiguous halves vectorizable on a ring wrap.
                let (head, tail) = out[..filled].split_at_mut(first.len());
                for (dst, src) in [(head, first), (tail, second)] {
                    for (out, &sample) in dst.iter_mut().zip(src) {
                        *out = T::from_sample(sample * target);
                    }
                }
            } else {
                // Reach a new volume over this buffer, which avoids a click.
                let step = (target - level) / frames.max(1) as f32;
                for (index, (out, sample)) in
                    out.iter_mut().zip(first.iter().chain(second)).enumerate()
                {
                    if index % channels == 0 {
                        level += step;
                    }
                    *out = T::from_sample(sample * level);
                }
            }
            read += filled as u64;
            chunk.commit_all();
        }
        // Pair with the producer's register-then-recheck sequence. Either
        // it observes this read or this callback observes the new target.
        shared.read.store(read, Ordering::SeqCst);
        shared.notify_refill(read);
    }
    out[filled..].fill(T::EQUILIBRIUM);
    *gain = Some(target);
}

#[cfg(test)]
impl Output {
    /// A running output in the given format, with [`Self::take_for_test`] in
    /// place of a device.
    pub(super) fn for_test(control: Control, limit: Duration, format: (u16, u32)) -> Self {
        control.set_gain(1.0);
        let mut output = Self::new(control, limit);
        output.queue_for(format.0, format.1);
        output.running = true;
        output.control.release();
        output
    }

    /// What the device plays when it asks for `samples`.
    pub(super) fn take_for_test(&self, samples: usize) -> Vec<f32> {
        self.take(&mut None, samples)
    }

    fn take(&self, gain: &mut Option<f32>, samples: usize) -> Vec<f32> {
        let queue = self.queue.as_ref().unwrap();
        let mut out = vec![9.0; samples];
        let mut consumer = queue.consumer.lock().unwrap();
        let channels = usize::from(queue.channels);
        render(self.shared(), &mut consumer, gain, channels, &mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMAT: (u16, u32) = (2, 1_000);

    fn output() -> Output {
        Output::for_test(Control::default(), Duration::from_millis(100), FORMAT)
    }

    fn ramp(samples: std::ops::Range<u16>) -> Vec<f32> {
        samples.map(|sample| f32::from(sample) / 1024.0).collect()
    }

    #[derive(Default)]
    struct WakeCount(AtomicU64);

    impl std::task::Wake for WakeCount {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn refill_signals_once_per_batch_and_catches_progress_before_registration() {
        let mut output = output();
        let wakes = Arc::new(WakeCount::default());
        let waker = Waker::from(wakes.clone());
        output.write(&ramp(0..200), FORMAT).unwrap();
        assert_eq!(
            output.arm_refill(&waker, None),
            Some(Duration::from_millis(50))
        );
        assert_eq!(output.take_for_test(58), ramp(0..58));
        assert_eq!(wakes.0.load(Ordering::Relaxed), 0);
        assert_eq!(output.take_for_test(2), ramp(58..60));
        assert_eq!(output.take_for_test(2), ramp(60..62));
        assert_eq!(wakes.0.load(Ordering::Relaxed), 1);
        output.write(&ramp(200..262), FORMAT).unwrap();
        assert!(output.is_full());
        output.take_for_test(60);
        output.arm_refill(&waker, None);
        assert_eq!(wakes.0.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn final_batch_keeps_more_audio_for_the_gapless_handoff() {
        let mut output = output();
        let wakes = Arc::new(WakeCount::default());
        let waker = Waker::from(wakes.clone());
        output.write(&ramp(0..200), FORMAT).unwrap();
        output.arm_refill(&waker, Some(Duration::from_millis(100)));
        output.take_for_test(8);
        assert_eq!(wakes.0.load(Ordering::Relaxed), 0);
        output.take_for_test(2);
        assert_eq!(wakes.0.load(Ordering::Relaxed), 1);
        assert_eq!(output.queued(), Duration::from_millis(95));
    }

    #[test]
    fn staged_replacement_waits_for_space_without_spinning() {
        let mut output = output();
        let wakes = Arc::new(WakeCount::default());
        let waker = Waker::from(wakes.clone());
        output.write(&[0.25; 400], FORMAT).unwrap();
        output.discard();
        output.write(&[0.5; 600], FORMAT).unwrap();
        for _ in 0..2 {
            assert!(output.is_full());
            output.arm_refill(&waker, None);
        }
        assert_eq!(wakes.0.load(Ordering::Relaxed), 0);
        assert_eq!(output.take_for_test(20), [0.0; 20]);
        assert_eq!(wakes.0.load(Ordering::Relaxed), 1);
        assert!(output.is_full());
        output.arm_refill(&waker, None);
        assert_eq!(output.take_for_test(300), [0.5; 300]);
        assert_eq!(wakes.0.load(Ordering::Relaxed), 2);
        output.arm_refill(&waker, None);
        assert_eq!(output.take_for_test(300), [0.5; 300]);
        assert!(!output.is_full());
    }

    #[test]
    fn discard_and_device_loss_wake_a_full_queue_without_another_callback() {
        let mut output = output();
        let wakes = Arc::new(WakeCount::default());
        let waker = Waker::from(wakes.clone());
        output.write(&[0.25; 200], FORMAT).unwrap();
        output.arm_refill(&waker, None);
        output.control.discard();
        assert_eq!(wakes.0.load(Ordering::Relaxed), 1);
        output.write(&[0.5; 200], FORMAT).unwrap();
        output.arm_refill(&waker, None);
        output.control.lose_device_for_test();
        assert_eq!(wakes.0.load(Ordering::Relaxed), 2);
        assert!(!output.is_full());
        output.arm_refill(&waker, None);
        assert_eq!(wakes.0.load(Ordering::Relaxed), 3);
        assert!(output.arm_refill(Waker::noop(), None).is_none());
    }

    #[test]
    fn queued_audio_plays_unchanged_and_running_out_is_silence() {
        let mut output = output();
        let mark = output.mark();
        output.write(&ramp(0..6), FORMAT).unwrap();
        assert_eq!(output.queued(), Duration::from_millis(3));
        assert_eq!(output.take_for_test(4), ramp(0..4));
        assert_eq!(output.played_since(mark), Duration::from_millis(2));
        let rest = output.take_for_test(4);
        assert_eq!(rest, [ramp(4..6), vec![0.0; 2]].concat());
        // Silence is not a position in the track.
        assert_eq!(output.played_since(mark), Duration::from_millis(3));
    }

    #[test]
    fn constant_gain_preserves_both_sides_of_a_ring_wrap_and_silences_the_tail() {
        let mut output = output();
        output.write(&[0.0; 396], FORMAT).unwrap();
        output.take_for_test(396);
        output.control.set_gain(0.5);
        output.write(&ramp(0..12), FORMAT).unwrap();
        let expected: Vec<_> = ramp(0..12).iter().map(|s| s * 0.5).collect();
        assert_eq!(output.take_for_test(14), [expected, vec![0.0; 2]].concat());
    }

    #[test]
    fn a_new_volume_is_reached_within_one_device_buffer() {
        let mut output = output();
        let mut gain = None;
        output.write(&[1.0; 16], FORMAT).unwrap();
        assert_eq!(output.take(&mut gain, 4), [1.0; 4]);
        output.control.set_gain(0.0);
        let faded = [0.75, 0.75, 0.5, 0.5, 0.25, 0.25, 0.0, 0.0];
        assert_eq!(output.take(&mut gain, 8), faded);
        assert_eq!(output.take(&mut gain, 4), [0.0; 4]);
    }

    #[test]
    fn hold_keeps_the_queue_and_discard_drops_only_earlier_audio() {
        let mut output = output();
        output.write(&ramp(0..8), FORMAT).unwrap();
        output.control.hold();
        assert_eq!(output.take_for_test(4), [0.0; 4]);
        output.control.release();
        assert_eq!(output.take_for_test(4), ramp(0..4));

        output.control.discard();
        assert_eq!(output.queued(), Duration::ZERO);
        output.write(&ramp(20..24), FORMAT).unwrap();
        assert_eq!(output.take_for_test(4), ramp(20..24));
    }

    #[test]
    fn more_audio_than_fits_waits_in_order_and_a_discard_drops_it_too() {
        let mut output = output();
        // The queue has room for 400 samples.
        output.write(&ramp(0..1_000), FORMAT).unwrap();
        assert!(output.is_full());
        assert_eq!(output.queued(), Duration::from_millis(500));
        let mut played = Vec::new();
        while !output.queued().is_zero() {
            played.extend(output.take_for_test(100));
            output.pump();
        }
        assert_eq!(played, ramp(0..1_000));

        output.write(&ramp(0..1_000), FORMAT).unwrap();
        output.control.discard();
        output.write(&ramp(7..9), FORMAT).unwrap();
        assert_eq!(output.take_for_test(2), [0.0; 2], "still behind old audio");
        output.pump();
        assert_eq!(output.take_for_test(2), ramp(7..9));
    }

    #[test]
    fn a_new_device_keeps_the_queue_unless_its_format_differs() {
        let mut output = output();
        output.write(&ramp(0..8), FORMAT).unwrap();
        output.queue_for(FORMAT.0, FORMAT.1);
        assert_eq!(output.take_for_test(2), ramp(0..2));

        output.queue_for(1, 2_000);
        assert_eq!(output.queued(), Duration::ZERO);
        let mark = output.mark();
        output.write(&[0.5; 200], FORMAT).unwrap();
        output.finish();
        assert_eq!(output.queued(), Duration::from_millis(100));
        output.take_for_test(100);
        assert_eq!(output.played_since(mark), Duration::from_millis(50));
    }

    #[test]
    fn a_lost_or_stalled_device_is_not_full_so_that_it_gets_reopened() {
        let mut output = output();
        output.write(&[0.0; 200], FORMAT).unwrap();
        assert!(output.is_full());
        output.shared().lost.store(true, Ordering::Release);
        assert!(!output.is_full());
        output.shared().lost.store(false, Ordering::Release);
        assert!(output.is_full());

        let Some(earlier) = Instant::now().checked_sub(STALLED) else {
            return;
        };
        output.progress.set((0, earlier));
        assert!(!output.is_full());
        output.progress.set((0, earlier));
        output.take_for_test(2);
        assert!(output.is_healthy(), "it took samples again");

        output.progress.set((output.shared().done(), earlier));
        output.control.hold();
        assert!(output.is_healthy(), "a held output is meant to stand still");
    }

    #[test]
    fn draining_plays_the_last_samples_and_holding_ends_it() {
        let mut output = output();
        output.write(&ramp(0..100), FORMAT).unwrap();
        let queue = output.queue.as_ref().unwrap();
        let (consumer, shared) = (Arc::clone(&queue.consumer), Arc::clone(&output.control.0));
        let device = std::thread::spawn(move || {
            let mut played = Vec::new();
            while played.len() < 100 {
                let mut out = vec![0.0; 20];
                render(
                    &shared,
                    &mut consumer.lock().unwrap(),
                    &mut None,
                    2,
                    &mut out,
                );
                played.extend(out);
                std::thread::sleep(Duration::from_millis(5));
            }
            played
        });
        output.drain();
        assert_eq!(device.join().unwrap(), ramp(0..100));
        assert!(!output.running);

        output.running = true;
        output.control.release();
        output.write(&ramp(0..100), FORMAT).unwrap();
        output.control.hold();
        output.drain();
        assert_eq!(output.queued(), Duration::from_millis(50));
    }

    #[test]
    #[ignore = "requires a real audio output device"]
    fn a_lost_real_device_is_reopened_without_losing_audio() {
        let format = (2, 44_100);
        let mut output = Output::new(Control::default(), Duration::from_secs(2));
        output.play().unwrap();
        let mark = output.mark();
        let start = Instant::now();
        output.write(&vec![0.0; 88_200 * 3 / 2], format).unwrap();
        output.finish();
        let total = output.queued();
        assert!((total.as_secs_f64() - 1.5).abs() < 0.001, "{total:?}");
        std::thread::sleep(Duration::from_millis(500));

        output.shared().lost.store(true, Ordering::Release);
        assert_eq!(output.recover(), Ok(Queued::Kept));
        while !output.queued().is_zero() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        eprintln!("1.5 s with one reopen took {:?}", start.elapsed());
        assert_eq!(output.played_since(mark), total);

        // A paused device takes nothing, and resumes.
        output.write(&[0.0; 8_820], format).unwrap();
        output.finish();
        output.pause();
        std::thread::sleep(Duration::from_millis(200));
        assert!(!output.queued().is_zero());
        assert_eq!(output.play(), Ok(Queued::Kept));
        output.drain();
        assert!(output.queued().is_zero());
    }

    #[test]
    fn device_buffers_stay_within_what_the_device_allows() {
        let config = |rate, buffer| SupportedStreamConfig::new(2, rate, buffer, SampleFormat::F32);
        let range = |min, max| SupportedBufferSize::Range { min, max };
        let size = |rate, buffer| buffer_size(&config(rate, buffer));
        assert_eq!(size(48_000, range(15, 4_096)), BufferSize::Fixed(2_048));
        assert_eq!(size(96_000, range(15, 4_096)), BufferSize::Fixed(4_096));
        assert_eq!(size(48_000, range(15, 512)), BufferSize::Fixed(512));
        assert_eq!(
            size(48_000, SupportedBufferSize::Unknown),
            BufferSize::Default
        );
    }
}
