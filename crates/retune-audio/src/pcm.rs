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
