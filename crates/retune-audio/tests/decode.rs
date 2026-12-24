use std::{path::PathBuf, time::Duration};

use retune_audio::{AudioError, Converter, FileSource, probe};

const FORMATS: &[&str] = &[
    "cc0-audio.mp3",
    "cc0-audio.flac",
    "cc0-audio-vorbis.ogg",
    "cc0-audio-aac-lc.aac",
    "cc0-audio-aac-lc.m4a",
    "cc0-audio-alac.m4a",
    "cc0-audio.wav",
    "cc0-audio.aiff",
    "cc0-audio-opus.ogg",
    "cc0-audio-opus.webm",
];

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn all_supported_formats_probe_and_decode_to_eof() {
    for name in FORMATS {
        let info = probe(fixture(name)).unwrap_or_else(|error| panic!("{name}: {error}"));
        let mut source =
            FileSource::open(fixture(name)).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(source.sample_rate(), info.sample_rate, "{name}");
        assert_eq!(source.channels(), info.channels, "{name}");

        let samples = source.by_ref().count();
        let decoded_seconds = samples as f64 / (info.sample_rate as f64 * info.channels as f64);
        assert!(
            (decoded_seconds - 2.4).abs() <= 0.5,
            "{name}: {decoded_seconds}s"
        );

        // Raw ADTS has no container duration and may therefore report None.
        if let Some(duration) = info.duration {
            assert!(
                (duration.as_secs_f64() - 2.4).abs() <= 0.5,
                "{name}: {duration:?}"
            );
        } else {
            assert!(name.ends_with(".aac"), "{name}: missing duration");
        }
    }
}

#[test]
fn wav_reports_48_khz() {
    let source = FileSource::open(fixture("cc0-audio.wav")).unwrap();
    assert_eq!(source.sample_rate(), 48_000);
    assert_eq!(source.channels(), 2);
    assert!((source.duration().unwrap().as_secs_f64() - 2.4).abs() <= 0.5);
}

#[test]
fn seek_reduces_remaining_audio_for_containers() {
    for name in FORMATS.iter().filter(|name| !name.ends_with(".aac")) {
        let mut source =
            FileSource::open(fixture(name)).unwrap_or_else(|error| panic!("{name}: {error}"));
        let prefix_samples = source.sample_rate() as usize * source.channels() as usize / 2;
        assert_eq!(source.by_ref().take(prefix_samples).count(), prefix_samples);
        source
            .seek(Duration::from_secs(1))
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        let rate = source.sample_rate() as f64;
        let channels = source.channels() as f64;
        let actual_prefix: Vec<_> = source.by_ref().take(4096).collect();
        if *name == "cc0-audio.mp3" {
            let mut reference =
                FileSource::open(fixture(name)).unwrap_or_else(|error| panic!("{name}: {error}"));
            reference
                .seek(Duration::from_secs(1))
                .unwrap_or_else(|error| panic!("{name}: reference seek: {error}"));
            let expected_prefix: Vec<_> = reference.by_ref().take(4096).collect();
            assert!(
                actual_prefix == expected_prefix,
                "{name}: decoder was not reset"
            );
        }
        let samples = actual_prefix.len() + source.count();
        let seconds = samples as f64 / (rate * channels);
        assert!(
            (seconds - 1.4).abs() <= 0.5,
            "{name}: {seconds}s after seek"
        );
    }
}

#[test]
fn packets_hold_the_same_samples_as_the_iterator() {
    for name in FORMATS {
        let mut source = FileSource::open(fixture(name)).unwrap();
        // Take part of a packet first, so that a read must return its rest.
        let mut samples: Vec<f32> = source.by_ref().take(10).collect();
        while let Some(packet) = source.read() {
            assert!(!packet.is_empty(), "{name}");
            samples.extend_from_slice(packet);
        }
        assert!(source.read().is_none(), "{name}");
        let expected = FileSource::open(fixture(name)).unwrap();
        assert!(expected.eq(samples), "{name}");
    }
}

#[test]
fn malformed_input_fails_cleanly() {
    for error in [
        probe(fixture("not-audio.mp3")).unwrap_err(),
        FileSource::open(fixture("not-audio.mp3")).unwrap_err(),
    ] {
        assert!(matches!(
            error,
            AudioError::Unsupported(_) | AudioError::ProbeFailed(_)
        ));
    }
}

#[test]
#[ignore = "release CPU timings with no audio device"]
fn audit_local_pcm() {
    use std::{hint::black_box, time::Instant};
    fn median(mut operation: impl FnMut()) -> u128 {
        operation();
        let mut runs = [0; 11];
        for run in &mut runs {
            let start = Instant::now();
            operation();
            *run = start.elapsed().as_nanos();
        }
        runs.sort_unstable();
        runs[5]
    }
    for name in FORMATS {
        let path = fixture(name);
        let open = || FileSource::open(&path).unwrap();
        let mut source = open();
        let output: Vec<_> = source.by_ref().collect();
        assert!(!output.is_empty() && source.status().take_failure().is_none());
        if let Some(dir) = std::env::var_os("RETUNE_PCM_DUMP") {
            let bytes: Vec<_> = output.iter().flat_map(|s| s.to_le_bytes()).collect();
            std::fs::write(PathBuf::from(dir).join(format!("{name}.pcm")), bytes).unwrap();
        }
        let probe_ns = median(|| {
            black_box(probe(&path).unwrap());
        });
        let first = median(|| {
            black_box(open().next().unwrap());
        });
        let resume = if name.ends_with(".aac") {
            0
        } else {
            median(|| {
                let mut source = FileSource::open_at(&path, Duration::from_secs(1)).unwrap();
                black_box(source.next().unwrap());
            })
        };
        let decode = median(|| {
            let mut source = open();
            let mut n = 0;
            for s in &mut source {
                black_box(s);
                n += 1;
            }
            assert_eq!(n, output.len());
        });
        let mixed = median(|| {
            let mut source = open();
            let from = (source.channels(), source.sample_rate());
            let to = if from.1 == 48_000 { 44_100 } else { 48_000 };
            let mut converter = Converter::new(from, (2, to)).unwrap();
            let mut out = Vec::new();
            while let Some(samples) = source.read() {
                out.clear();
                converter.push(samples, &mut out).unwrap();
                black_box(&out);
            }
        });
        eprintln!("PCM {name} {probe_ns} {first} {resume} {decode} {mixed}");
    }
}

#[test]
fn resume_matches_an_explicit_seek_including_the_first_frame() {
    for name in FORMATS.iter().filter(|name| !name.ends_with(".aac")) {
        let path = fixture(name);
        for position in [Duration::ZERO, Duration::from_millis(917)] {
            let mut reference = FileSource::open(&path).unwrap();
            if !position.is_zero() {
                reference.seek(position).unwrap();
            }
            let resumed = FileSource::open_at(&path, position).unwrap();
            assert!(
                reference.map(f32::to_bits).eq(resumed.map(f32::to_bits)),
                "{name} at {position:?}"
            );
        }
    }
}
