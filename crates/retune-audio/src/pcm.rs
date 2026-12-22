//! Planar decoder output to interleaved f32, with one reusable destination.
//! Keep Symphonia's sample conversion rules for every input representation.
use symphonia::core::{
    audio::{AudioBuffer, AudioBufferRef, Signal},
    conv::IntoSample,
    sample::Sample,
};

pub(super) fn convert(input: AudioBufferRef<'_>, out: &mut Vec<f32>) {
    match input {
        AudioBufferRef::U8(src) => interleave(&src, out),
        AudioBufferRef::U16(src) => interleave(&src, out),
        AudioBufferRef::U24(src) => interleave(&src, out),
        AudioBufferRef::U32(src) => interleave(&src, out),
        AudioBufferRef::S8(src) => interleave(&src, out),
        AudioBufferRef::S16(src) => interleave(&src, out),
        AudioBufferRef::S24(src) => interleave(&src, out),
        AudioBufferRef::S32(src) => interleave(&src, out),
        AudioBufferRef::F32(src) => interleave(&src, out),
        AudioBufferRef::F64(src) => interleave(&src, out),
    }
}

fn interleave<T: Sample + IntoSample<f32>>(src: &AudioBuffer<T>, out: &mut Vec<f32>) {
    let channels = src.spec().channels.count();
    out.resize(src.frames() * channels, 0.0);
    match channels {
        0 => {}
        1 => {
            for (dst, &value) in out.iter_mut().zip(src.chan(0)) {
                *dst = value.into_sample();
            }
        }
        2 => {
            // Fixed-width, adjacent stores let LLVM vectorize both channels.
            for (dst, (&l, &r)) in out
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .zip(src.chan(0).iter().zip(src.chan(1)))
            {
                *dst = [l.into_sample(), r.into_sample()];
            }
        }
        n => {
            for channel in 0..n {
                for (frame, &value) in out.chunks_exact_mut(n).zip(src.chan(channel)) {
                    frame[channel] = value.into_sample();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use symphonia::core::{
        audio::{AsAudioBufferRef, Channels, SampleBuffer, SignalSpec},
        conv::FromSample,
        sample::{i24, u24},
    };

    fn compare<T: Sample + FromSample<i16>>()
    where
        AudioBuffer<T>: AsAudioBufferRef,
    {
        let mut out = Vec::new();
        for n in [1, 2, 6] {
            let spec = SignalSpec::new(48000, Channels::from_bits_truncate((1 << n) - 1));
            let mut input = AudioBuffer::<T>::new(256, spec);
            let mut reference = SampleBuffer::<f32>::new(256, spec);
            for frames in [1, 256, 17, 0, 127, 255] {
                input.clear();
                input.render_reserved(Some(frames));
                for c in 0..n {
                    for (i, x) in input.chan_mut(c).iter_mut().enumerate() {
                        *x = T::from_sample(
                            [i16::MIN, -17003, -1, 0, 1, 17003, i16::MAX][(i + c) % 7],
                        );
                    }
                }
                reference.copy_interleaved_ref(input.as_audio_buffer_ref());
                let ptr = out.as_ptr();
                let fits = reference.len() <= out.capacity();
                convert(input.as_audio_buffer_ref(), &mut out);
                assert_eq!(out.len(), reference.len());
                assert!(
                    out.iter()
                        .zip(reference.samples())
                        .all(|(a, b)| a.to_bits() == b.to_bits())
                );
                if fits {
                    assert_eq!(ptr, out.as_ptr());
                }
            }
        }
    }
    #[test]
    fn all_sample_types_match_symphonia_and_reuse_across_short_packets() {
        compare::<u8>();
        compare::<u16>();
        compare::<u24>();
        compare::<u32>();
        compare::<i8>();
        compare::<i16>();
        compare::<i24>();
        compare::<i32>();
        compare::<f32>();
        compare::<f64>();
    }

    #[test]
    #[ignore = "isolated release timings for 1,024 stereo frames"]
    fn audit_conversion() {
        use std::{hint::black_box, time::Instant};
        fn run<T: Sample + FromSample<i16>>()
        where
            AudioBuffer<T>: AsAudioBufferRef,
        {
            let spec = SignalSpec::new(48000, Channels::FRONT_LEFT | Channels::FRONT_RIGHT);
            let mut input = AudioBuffer::<T>::new(1024, spec);
            input.render_reserved(None);
            for c in 0..2 {
                for (i, x) in input.chan_mut(c).iter_mut().enumerate() {
                    *x = T::from_sample(((i * 37 + c * 991) as i16).wrapping_sub(12345));
                }
            }
            let mut reused = SampleBuffer::<f32>::new(1024, spec);
            let mut out = Vec::new();
            let mut timings = [Vec::new(), Vec::new(), Vec::new()];
            const N: u128 = 2000;
            for pass in 0..22 {
                for k in 0..3 {
                    let variant = (pass + k) % 3;
                    let start = Instant::now();
                    for _ in 0..N {
                        let src = black_box(input.as_audio_buffer_ref());
                        match variant {
                            0 => {
                                let mut temp = SampleBuffer::<f32>::new(1024, spec);
                                temp.copy_interleaved_ref(src);
                                out.clear();
                                out.extend_from_slice(temp.samples());
                                black_box(out.as_slice());
                            }
                            1 => {
                                reused.copy_interleaved_ref(src);
                                black_box(reused.samples());
                            }
                            _ => {
                                convert(src, &mut out);
                                black_box(out.as_slice());
                            }
                        }
                    }
                    if pass != 0 {
                        timings[variant].push(start.elapsed().as_nanos());
                    }
                }
            }
            let medians = timings.map(|mut times| {
                times.sort_unstable();
                times[10] as f64 / N as f64
            });
            eprintln!(
                "CONVERT {} {:.2} {:.2} {:.2}",
                std::any::type_name::<T>(),
                medians[0],
                medians[1],
                medians[2]
            );
        }
        run::<i16>();
        run::<i32>();
        run::<f32>();
    }
}
