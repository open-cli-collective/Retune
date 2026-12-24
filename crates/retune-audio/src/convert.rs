//! Decoded PCM to the channels and sample rate an output device runs at.
//!
//! The FFT behind the resampler picks AVX, SSE4.1 or NEON when it starts and
//! runs portable Rust when the processor has none of them. See
//! `docs/hardware-acceleration.md`.
use rubato::{Fft, FixedSync, Resampler, audioadapter_buffers::direct::InterleavedSlice};

/// Frames handed to the resampler at a time, about 23 ms at 44.1 kHz.
const CHUNK: usize = 1024;

/// Converts one continuous stream of interleaved samples.
///
/// Mono plays on the first two channels, other sources keep their channel
/// order, and channels only one side has are silent or dropped.
pub struct Converter {
    from: (u16, u32),
    to: (u16, u32),
    /// Channels both sides have. Only these are resampled.
    shared: usize,
    rate: Option<Rate>,
}

struct Rate {
    resampler: Fft<f32>,
    input: Vec<f32>,
    output: Vec<f32>,
    /// Leading output frames that only hold the resampler's own delay.
    skip: usize,
    frames_in: u64,
    frames_out: u64,
}

impl Converter {
    /// `from` and `to` are channel counts and samples per second.
    pub fn new(from: (u16, u32), to: (u16, u32)) -> Result<Self, String> {
        if from.0 == 0 || to.0 == 0 || from.1 == 0 || to.1 == 0 {
            return Err(format!("cannot convert {from:?} audio to {to:?}"));
        }
        let shared = usize::from(from.0.min(to.0));
        let rate = if from.1 == to.1 {
            None
        } else {
            let resampler = Fft::new(
                from.1 as usize,
                to.1 as usize,
                CHUNK,
                shared,
                FixedSync::Input,
            )
            .map_err(|error| error.to_string())?;
            Some(Rate {
                input: Vec::with_capacity(resampler.input_frames_max() * shared),
                output: vec![0.0; resampler.output_frames_max() * shared],
                skip: resampler.output_delay(),
                resampler,
                frames_in: 0,
                frames_out: 0,
            })
        };
        Ok(Self {
            from,
            to,
            shared,
            rate,
        })
    }

    /// Whether this converts the given source.
    pub fn accepts(&self, from: (u16, u32)) -> bool {
        self.from == from
    }

    /// Appends the converted samples to `out`. Up to one chunk stays behind
    /// until more samples or [`Self::finish`] complete it.
    pub fn push(&mut self, samples: &[f32], out: &mut Vec<f32>) -> Result<(), String> {
        let from = usize::from(self.from.0);
        let Some(rate) = &mut self.rate else {
            spread(samples, from, self.to.0, out);
            return Ok(());
        };
        rate.frames_in += (samples.len() / from) as u64;
        for frame in samples.chunks_exact(from) {
            rate.input.extend_from_slice(&frame[..self.shared]);
            if rate.input.len() == rate.resampler.input_frames_next() * self.shared {
                rate.process(self.shared, self.to.0, None, out)?;
            }
        }
        Ok(())
    }

    /// Appends the end of the stream, then starts a new one.
    pub fn finish(&mut self, out: &mut Vec<f32>) -> Result<(), String> {
        if let Some(rate) = &mut self.rate {
            let end = (rate.frames_in * u64::from(self.to.1)).div_ceil(u64::from(self.from.1));
            while rate.frames_out < end {
                rate.input
                    .resize(rate.resampler.input_frames_next() * self.shared, 0.0);
                rate.process(self.shared, self.to.0, Some(end), out)?;
            }
        }
        self.reset();
        Ok(())
    }

    /// Forgets the current stream.
    pub fn reset(&mut self) {
        if let Some(rate) = &mut self.rate {
            rate.resampler.reset();
            rate.input.clear();
            rate.skip = rate.resampler.output_delay();
            rate.frames_in = 0;
            rate.frames_out = 0;
        }
    }
}

impl Rate {
    fn process(
        &mut self,
        channels: usize,
        to: u16,
        end: Option<u64>,
        out: &mut Vec<f32>,
    ) -> Result<(), String> {
        let capacity = self.output.len() / channels;
        let input = InterleavedSlice::new(&self.input, channels, self.input.len() / channels)
            .map_err(|error| error.to_string())?;
        let mut output = InterleavedSlice::new_mut(&mut self.output, channels, capacity)
            .map_err(|error| error.to_string())?;
        let (_, frames) = self
            .resampler
            .process_into_buffer(&input, &mut output, None)
            .map_err(|error| error.to_string())?;
        self.input.clear();
        let skipped = self.skip.min(frames);
        self.skip -= skipped;
        let mut kept = frames - skipped;
        if let Some(end) = end {
            kept = kept.min((end - self.frames_out) as usize);
        }
        self.frames_out += kept as u64;
        let samples = &self.output[skipped * channels..(skipped + kept) * channels];
        spread(samples, channels, to, out);
        Ok(())
    }
}

fn spread(samples: &[f32], from: usize, to: u16, out: &mut Vec<f32>) {
    let to = usize::from(to);
    if from == to {
        out.extend_from_slice(samples);
        return;
    }
    out.reserve(samples.len() / from * to);
    for frame in samples.chunks_exact(from) {
        for channel in 0..to {
            out.push(match frame.get(channel) {
                Some(&sample) => sample,
                None if from == 1 && channel == 1 => frame[0],
                None => 0.0,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    fn tone(hz: f64, rate: u32, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let value = ((TAU * hz * i as f64 / f64::from(rate)).sin() * 0.5) as f32;
                [value, -value]
            })
            .collect()
    }

    fn convert(from: (u16, u32), to: (u16, u32), samples: &[f32], packet: usize) -> Vec<f32> {
        let mut converter = Converter::new(from, to).unwrap();
        let mut out = Vec::new();
        for packet in samples.chunks(packet) {
            converter.push(packet, &mut out).unwrap();
        }
        converter.finish(&mut out).unwrap();
        out
    }

    /// Largest difference from the ideal tone, away from both ends.
    fn error(out: &[f32], hz: f64, rate: u32) -> f32 {
        let ideal = tone(hz, rate, out.len() / 2);
        out.iter()
            .zip(&ideal)
            .skip(4_000)
            .take(out.len() - 8_000)
            .fold(0.0, |worst, (a, b)| worst.max((a - b).abs()))
    }

    #[test]
    fn matching_audio_is_passed_through_unchanged() {
        let input = tone(440.0, 48_000, 5_000);
        assert_eq!(convert((2, 48_000), (2, 48_000), &input, 1_234), input);
    }

    #[test]
    fn resampling_keeps_length_timing_and_high_tones() {
        for (from, to) in [(44_100, 48_000), (48_000, 44_100), (96_000, 48_000)] {
            let input = tone(10_000.0, from, from as usize);
            let out = convert((2, from), (2, to), &input, 1_628);
            assert_eq!(out.len(), to as usize * 2, "{from} to {to}");
            // 16-bit audio itself is only accurate to about 0.000015.
            let error = error(&out, 10_000.0, to);
            assert!(error < 0.000_01, "{from} to {to}: {error}");
        }
    }

    #[test]
    fn tones_the_output_cannot_carry_are_removed_instead_of_folded_back() {
        let out = convert(
            (2, 96_000),
            (2, 48_000),
            &tone(30_000.0, 96_000, 96_000),
            4_096,
        );
        let peak = out[8_000..out.len() - 8_000]
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        assert!(peak < 0.000_01, "{peak}");
    }

    #[test]
    fn channels_are_mapped_with_and_without_resampling() {
        let frames = |from, to, input: &[f32]| convert((from, 48_000), (to, 48_000), input, 6);
        assert_eq!(frames(1, 2, &[0.1, 0.2]), [0.1, 0.1, 0.2, 0.2]);
        assert_eq!(frames(2, 4, &[0.1, 0.2]), [0.1, 0.2, 0.0, 0.0]);
        assert_eq!(frames(3, 2, &[0.1, 0.2, 0.3]), [0.1, 0.2]);
        assert_eq!(frames(2, 1, &[0.1, 0.2]), [0.1]);

        let mono: Vec<_> = tone(1_000.0, 44_100, 44_100)
            .into_iter()
            .step_by(2)
            .collect();
        let out = convert((1, 44_100), (4, 48_000), &mono, 777);
        assert_eq!(out.len(), 48_000 * 4);
        assert!(
            out.as_chunks::<4>()
                .0
                .iter()
                .all(|f| f[0] == f[1] && f[2..] == [0.0; 2])
        );
        assert!(out.iter().any(|sample| *sample > 0.49));
    }

    #[test]
    fn a_reset_stream_does_not_carry_earlier_audio() {
        let input = tone(1_000.0, 44_100, 5_000);
        let mut converter = Converter::new((2, 44_100), (2, 48_000)).unwrap();
        let (mut first, mut second) = (Vec::new(), Vec::new());
        converter
            .push(&tone(3_000.0, 44_100, 3_000), &mut first)
            .unwrap();
        converter.reset();
        converter.push(&input, &mut second).unwrap();
        converter.finish(&mut second).unwrap();
        assert_eq!(second, convert((2, 44_100), (2, 48_000), &input, 10_000));
    }

    #[test]
    fn impossible_formats_are_errors() {
        assert!(Converter::new((0, 44_100), (2, 48_000)).is_err());
        assert!(Converter::new((2, 44_100), (2, 0)).is_err());
    }
}
