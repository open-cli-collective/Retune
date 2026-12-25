//! Audio file probing, decoding, seeking, and metadata without an audio device.

mod convert;
mod import;
mod pcm;

pub use convert::Converter;
pub use import::{
    ImportedFile, MAX_SCAN_FAILURE_DETAILS, ScanFailure, ScanResult, import_file, scan_path,
    scan_paths,
};

use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use lofty::{
    config::ParseOptions,
    file::{AudioFile, TaggedFileExt},
    tag::Accessor,
};
use symphonia::core::{
    audio::Channels,
    codecs::{
        CODEC_TYPE_AAC, CODEC_TYPE_ALAC, CODEC_TYPE_FLAC, CODEC_TYPE_MP3, CODEC_TYPE_NULL,
        CODEC_TYPE_OPUS, CODEC_TYPE_VORBIS, CodecRegistry, CodecType, Decoder, DecoderOptions,
    },
    errors::Error as SymphoniaError,
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo},
    io::MediaSourceStream,
    meta::MetadataOptions,
    probe::{Hint, Probe},
};
use symphonia_adapter_libopus::OpusDecoder;
use thiserror::Error;

use url::Url;

/// Encode a canonical, absolute file path for the library and player.
pub fn file_uri(canonical_path: &Path) -> String {
    Url::from_file_path(canonical_path)
        .expect("canonical file paths are absolute")
        .to_string()
}

/// Resolve a local file URI using platform path conventions.
pub fn path_from_file_uri(uri: &str) -> Result<PathBuf, String> {
    Url::parse(uri)
        .map_err(|error| error.to_string())?
        .to_file_path()
        .map_err(|()| format!("invalid file URI: {uri}"))
}

/// An error while reading an audio file.
#[derive(Debug, Error)]
pub enum AudioError {
    /// The file or its codec is not supported.
    #[error("unsupported audio: {0}")]
    Unsupported(String),
    /// The file could not be identified as audio.
    #[error("audio probe failed: {0}")]
    ProbeFailed(String),
    /// An audio packet could not be decoded.
    #[error("audio decode failed: {0}")]
    Decode(String),
    /// File access failed.
    #[error("audio I/O failed: {0}")]
    Io(#[from] std::io::Error),
}

/// Basic stream properties available before playback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AudioInfo {
    /// Codec declared by the selected audio stream.
    pub codec: CodecType,
    /// Samples per channel per second.
    pub sample_rate: u32,
    /// Interleaved channel count.
    pub channels: u16,
    /// Container duration, when declared by the format.
    pub duration: Option<Duration>,
}

/// Embedded artwork bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Artwork {
    /// Declared image MIME type, when present.
    pub mime: Option<String>,
    /// Encoded image bytes.
    pub bytes: Vec<u8>,
}

/// Common read-only audio tags.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FileTags {
    /// Track title.
    pub title: Option<String>,
    /// Track artist.
    pub artist: Option<String>,
    /// Album title.
    pub album: Option<String>,
    /// Genre.
    pub genre: Option<String>,
    /// Track number.
    pub track_no: Option<u32>,
    /// A year, or a day like `1998-04-20`.
    pub release_date: Option<String>,
    /// Disc number.
    pub disc_no: Option<u32>,
    /// Audio duration reported by Lofty.
    pub duration: Duration,
    /// First embedded picture.
    pub artwork: Option<Artwork>,
}

/// A synchronous decoded PCM stream, read a packet at a time.
pub struct FileSource {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    info: AudioInfo,
    samples: Vec<f32>,
    sample_offset: usize,
    finished: bool,
    status: FileSourceStatus,
}

/// Shared terminal failure state for a [`FileSource`].
#[derive(Clone, Debug, Default)]
pub struct FileSourceStatus(Arc<Mutex<Option<String>>>);

impl FileSourceStatus {
    /// Takes the fatal demux or decode error that ended the source, if any.
    pub fn take_failure(&self) -> Option<String> {
        self.0.lock().expect("file source status poisoned").take()
    }

    fn fail(&self, error: &SymphoniaError) {
        *self.0.lock().expect("file source status poisoned") = Some(error.to_string());
    }

    fn reset(&self) {
        *self.0.lock().expect("file source status poisoned") = None;
    }
}

type Opened = (
    Box<dyn FormatReader>,
    Box<dyn Decoder>,
    u32,
    AudioInfo,
    Vec<f32>,
);

impl std::fmt::Debug for FileSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FileSource")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

impl FileSource {
    /// Opens an audio file and prepares its decoder.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AudioError> {
        Self::open_at(path, Duration::ZERO)
    }

    /// Open for playback or resume with the same coarse seeking semantics as a live source.
    pub fn open_at(path: impl AsRef<Path>, position: Duration) -> Result<Self, AudioError> {
        let first = if position.is_zero() {
            FirstPacket::Keep
        } else {
            FirstPacket::Resume
        };
        let (format, decoder, track_id, info, samples) = open(path.as_ref(), first)?;
        let mut source = Self {
            format,
            decoder,
            track_id,
            info,
            samples,
            sample_offset: 0,
            finished: false,
            status: FileSourceStatus::default(),
        };
        if !position.is_zero() {
            source.seek(position)?;
        }
        Ok(source)
    }

    /// Continues from the packet at or before `position`.
    pub fn seek(&mut self, position: Duration) -> Result<(), AudioError> {
        self.format
            .seek(
                SeekMode::Coarse,
                SeekTo::Time {
                    time: position.into(),
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|error| AudioError::Decode(error.to_string()))?;
        self.decoder.reset();
        self.samples.clear();
        self.sample_offset = 0;
        self.finished = false;
        self.status.reset();
        Ok(())
    }

    /// Returns a handle to the source's terminal failure state.
    pub fn status(&self) -> FileSourceStatus {
        self.status.clone()
    }

    /// Returns the interleaved channel count.
    pub fn channels(&self) -> u16 {
        self.info.channels
    }

    /// Returns samples per channel per second.
    pub fn sample_rate(&self) -> u32 {
        self.info.sample_rate
    }

    /// Returns the container duration, when declared.
    pub fn duration(&self) -> Option<Duration> {
        self.info.duration
    }

    /// Returns the rest of the current packet, or the next one. `None` is the
    /// end of the audio, or a failure held by [`Self::status`].
    pub fn read(&mut self) -> Option<&[f32]> {
        if self.sample_offset >= self.samples.len() && (self.finished || !self.decode_packet()) {
            return None;
        }
        let start = std::mem::replace(&mut self.sample_offset, self.samples.len());
        Some(&self.samples[start..])
    }

    fn decode_packet(&mut self) -> bool {
        loop {
            let packet = match self.format.next_packet() {
                Ok(packet) => packet,
                Err(error) => {
                    if !handle_demux_error(&self.status, &error) {
                        log::warn!("audio decode stopped: {error}");
                    }
                    self.finished = true;
                    return false;
                }
            };
            if packet.track_id() != self.track_id {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    pcm::convert(decoded, &mut self.samples);
                    self.sample_offset = 0;
                    if !self.samples.is_empty() {
                        return true;
                    }
                }
                Err(error) if handle_decoder_error(&self.status, &error) => {
                    log::warn!("skipping undecodable audio packet: {error}");
                }
                Err(error) => {
                    log::warn!("audio decode stopped: {error}");
                    self.status.fail(&error);
                    self.finished = true;
                    return false;
                }
            }
        }
    }
}

impl Iterator for FileSource {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if let Some(&sample) = self.samples.get(self.sample_offset) {
            self.sample_offset += 1;
            return Some(sample);
        }
        if self.finished || !self.decode_packet() {
            return None;
        }
        self.sample_offset = 1;
        Some(self.samples[0])
    }
}

/// Probes an audio file without opening an audio device.
pub fn probe(path: impl AsRef<Path>) -> Result<AudioInfo, AudioError> {
    open(path.as_ref(), FirstPacket::Inspect).map(|(_, _, _, info, _)| info)
}

/// Returns the iTunes-style kind for a codec/path pair.
///
/// The codec disambiguates containers such as M4A and Ogg; the extension
/// keeps legacy-library backfill cheap when probing is unavailable.
pub fn audio_kind(codec: Option<CodecType>, path: impl AsRef<Path>) -> Option<&'static str> {
    let extension = path
        .as_ref()
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    match (codec, extension.as_deref()) {
        (_, Some("webm")) => Some("WebM audio file"),
        (_, Some("wav")) => Some("WAV audio file"),
        (_, Some("aif" | "aiff")) => Some("AIFF audio file"),
        (Some(CODEC_TYPE_ALAC), _) => Some("Apple Lossless audio file"),
        (Some(CODEC_TYPE_AAC), _) | (None, Some("aac" | "m4a" | "mp4")) => Some("AAC audio file"),
        (Some(CODEC_TYPE_MP3), _) | (None, Some("mp3")) => Some("MPEG audio file"),
        (Some(CODEC_TYPE_FLAC), _) | (None, Some("flac")) => Some("FLAC audio file"),
        (Some(CODEC_TYPE_OPUS), _) | (None, Some("opus")) => Some("Opus audio file"),
        (Some(CODEC_TYPE_VORBIS), _) | (None, Some("oga" | "ogg")) => Some("Ogg Vorbis audio file"),
        _ => None,
    }
}

/// Reads common tags and the first embedded artwork image.
pub fn read_tags(path: impl AsRef<Path>) -> Result<FileTags, AudioError> {
    read_tags_with_artwork(path.as_ref(), true)
}

/// Reads the first embedded artwork image.
pub fn read_artwork(path: impl AsRef<Path>) -> Result<Option<Artwork>, AudioError> {
    Ok(read_tags(path)?.artwork)
}

/// Reads common tags without loading embedded artwork.
pub fn read_basic_tags(path: impl AsRef<Path>) -> Result<FileTags, AudioError> {
    read_tags_with_artwork(path.as_ref(), false)
}

fn read_tags_with_artwork(path: &Path, artwork: bool) -> Result<FileTags, AudioError> {
    // The default 16 MiB cap on one item fails the whole read for a large cover.
    // No item can be larger than its file. The option applies to this thread.
    let length = std::fs::metadata(path)?.len();
    lofty::config::apply_global_options(
        lofty::config::GlobalOptions::new()
            .allocation_limit(usize::try_from(length).unwrap_or(usize::MAX)),
    );
    let tagged = lofty::probe::Probe::open(path)
        .map_err(|error| AudioError::ProbeFailed(error.to_string()))?
        .guess_file_type()
        .map_err(|error| AudioError::ProbeFailed(error.to_string()))?
        .options(ParseOptions::new().read_cover_art(artwork))
        .read()
        .map_err(|error| AudioError::ProbeFailed(error.to_string()))?;
    let duration = tagged.properties().duration();
    let mut tags = FileTags {
        duration,
        ..Default::default()
    };
    if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
        tags.title = tag.title().map(|value| value.into_owned());
        tags.artist = tag.artist().map(|value| value.into_owned());
        tags.album = tag.album().map(|value| value.into_owned());
        tags.genre = tag.genre().map(|value| value.into_owned());
        tags.track_no = tag.track();
        // The time of day, if any, comes after a `T`.
        let date = tag.date().map(|date| date.to_string());
        tags.release_date = date.map(|date| date.chars().take_while(|&at| at != 'T').collect());
        tags.disc_no = tag.disk();
        if artwork {
            tags.artwork = tag.pictures().first().map(|picture| Artwork {
                mime: picture.mime_type().map(|mime| mime.as_str().to_owned()),
                bytes: picture.data().to_vec(),
            });
        }
    }
    Ok(tags)
}

enum FirstPacket {
    Keep,
    Resume,
    Inspect,
}

fn open(path: &Path, first: FirstPacket) -> Result<Opened, AudioError> {
    let file = File::open(path)?;
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|extension| extension.to_str()) {
        hint.with_extension(extension);
    }
    let format_options = FormatOptions {
        enable_gapless: true,
        ..Default::default()
    };
    let probed = probes()
        .format(&hint, stream, &format_options, &MetadataOptions::default())
        .map_err(map_probe_error)?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|track| track.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| AudioError::Unsupported("no audio track".to_owned()))?;
    let track_id = track.id;
    let mut params = std::borrow::Cow::Borrowed(&track.codec_params);
    if params.codec == CODEC_TYPE_OPUS && params.channels.is_none() {
        params.to_mut().channels = params.extra_data.as_deref().and_then(opus_channels);
    }
    let codec = params.codec;
    let duration = params
        .time_base
        .zip(params.n_frames)
        .map(|(base, frames)| base.calc_time(frames).into());
    let mut decoder = codecs()
        .make(&params, &DecoderOptions::default())
        .map_err(map_decode_error)?;
    drop(params);
    let (sample_rate, channels, samples) = loop {
        let packet = format.next_packet().map_err(map_probe_error)?;
        if packet.track_id() != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                let sample_rate = decoded.spec().rate;
                let channels = decoded.spec().channels.count() as u16;
                let mut buffer = Vec::new();
                match first {
                    FirstPacket::Keep => pcm::convert(decoded, &mut buffer),
                    FirstPacket::Resume => {
                        buffer.reserve(decoded.capacity() * usize::from(channels))
                    }
                    FirstPacket::Inspect => {}
                }
                break (sample_rate, channels, buffer);
            }
            Err(error) if decoder_error_is_recoverable(&error) => {
                log::warn!("skipping undecodable audio packet: {error}");
            }
            Err(error) => return Err(map_decode_error(error)),
        }
    };
    Ok((
        format,
        decoder,
        track_id,
        AudioInfo {
            codec,
            sample_rate,
            channels,
            duration,
        },
        samples,
    ))
}

fn opus_channels(extra_data: &[u8]) -> Option<Channels> {
    if extra_data.len() < 19 || !extra_data.starts_with(b"OpusHead") || extra_data[8] > 0x0f {
        return None;
    }
    match extra_data[9] {
        1 => Some(Channels::FRONT_CENTRE),
        2 => Some(Channels::FRONT_LEFT | Channels::FRONT_RIGHT),
        _ => None,
    }
}

fn decoder_error_is_recoverable(error: &SymphoniaError) -> bool {
    matches!(
        error,
        SymphoniaError::DecodeError(_) | SymphoniaError::IoError(_)
    )
}

fn handle_decoder_error(status: &FileSourceStatus, error: &SymphoniaError) -> bool {
    let recoverable = decoder_error_is_recoverable(error);
    if !recoverable {
        status.fail(error);
    }
    recoverable
}

fn handle_demux_error(status: &FileSourceStatus, error: &SymphoniaError) -> bool {
    let clean_eof = matches!(
        error,
        SymphoniaError::IoError(error)
            if error.kind() == std::io::ErrorKind::UnexpectedEof
    );
    if !clean_eof {
        status.fail(error);
    }
    clean_eof
}

fn codecs() -> &'static CodecRegistry {
    static CODECS: OnceLock<CodecRegistry> = OnceLock::new();
    CODECS.get_or_init(|| {
        let mut codecs = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut codecs);
        codecs.register_all::<OpusDecoder>();
        codecs
    })
}

fn probes() -> &'static Probe {
    static PROBES: OnceLock<Probe> = OnceLock::new();
    PROBES.get_or_init(|| {
        let mut probes = Probe::default();
        symphonia::default::register_enabled_formats(&mut probes);
        probes
    })
}

fn map_probe_error(error: SymphoniaError) -> AudioError {
    match error {
        SymphoniaError::Unsupported(message) => AudioError::Unsupported(message.to_owned()),
        error => AudioError::ProbeFailed(error.to_string()),
    }
}

fn map_decode_error(error: SymphoniaError) -> AudioError {
    match error {
        SymphoniaError::Unsupported(message) => AudioError::Unsupported(message.to_owned()),
        error => AudioError::Decode(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    #[test]
    fn file_uri_round_trips_spaces_and_unicode() {
        let path = std::env::temp_dir().join("Rétune song.mp3");
        let uri = file_uri(&path);
        assert_eq!(path_from_file_uri(&uri).unwrap(), path);
        assert!(uri.contains("%20"));
        assert!(uri.contains("%C3%A9"));
    }

    #[test]
    fn recoverable_packet_error_keeps_later_pcm() {
        let mut bytes = include_bytes!("../tests/fixtures/cc0-audio-aac-lc.aac").to_vec();
        let corrupt_at = bytes.len() / 4;
        bytes[corrupt_at..corrupt_at + 64].fill(0);
        let mut file = tempfile::Builder::new().suffix(".aac").tempfile().unwrap();
        file.write_all(&bytes).unwrap();
        file.flush().unwrap();

        let mut source = FileSource::open(file.path()).unwrap();
        let status = source.status();
        let samples = source.by_ref().count();
        let clean_samples = FileSource::open(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cc0-audio-aac-lc.aac"),
        )
        .unwrap()
        .count();

        assert!(samples > clean_samples / 2);
        assert_eq!(status.take_failure(), None);
    }

    #[test]
    fn clean_eof_has_no_failure() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cc0-audio.wav");
        let mut source = FileSource::open(path).unwrap();
        let status = source.status();

        assert!(source.by_ref().count() > 0);
        assert_eq!(status.take_failure(), None);
    }

    #[test]
    fn only_packet_local_decoder_errors_are_recoverable() {
        let status = FileSourceStatus::default();
        assert!(handle_decoder_error(
            &status,
            &SymphoniaError::DecodeError("damaged packet")
        ));
        assert!(handle_decoder_error(
            &status,
            &SymphoniaError::IoError(std::io::Error::other("packet read"))
        ));
        assert_eq!(status.take_failure(), None);

        assert!(!handle_decoder_error(
            &status,
            &SymphoniaError::Unsupported("codec changed")
        ));
        assert_eq!(
            status.take_failure().as_deref(),
            Some("unsupported feature: codec changed")
        );
        assert_eq!(status.take_failure(), None);
    }

    #[test]
    fn only_unexpected_eof_is_a_clean_demux_terminal() {
        let status = FileSourceStatus::default();
        assert!(handle_demux_error(
            &status,
            &SymphoniaError::IoError(std::io::Error::from(std::io::ErrorKind::UnexpectedEof))
        ));
        assert_eq!(status.take_failure(), None);

        assert!(!handle_demux_error(&status, &SymphoniaError::ResetRequired));
        assert_eq!(
            status.take_failure().as_deref(),
            Some("decoder needs to be reset")
        );
    }

    #[test]
    fn opus_head_requires_valid_fixed_header() {
        let mut header = [0; 19];
        header[..8].copy_from_slice(b"OpusHead");
        header[8] = 1;

        header[9] = 1;
        assert_eq!(opus_channels(&header), Some(Channels::FRONT_CENTRE));
        header[9] = 2;
        assert_eq!(
            opus_channels(&header),
            Some(Channels::FRONT_LEFT | Channels::FRONT_RIGHT)
        );

        assert_eq!(opus_channels(&header[..18]), None);
        let mut prefixed = [0; 20];
        prefixed[1..9].copy_from_slice(b"OpusHead");
        prefixed[9] = 1;
        prefixed[10] = 2;
        assert_eq!(opus_channels(&prefixed), None);

        header[8] = 0x10;
        assert_eq!(opus_channels(&header), None);
        header[8] = 1;
        for channels in [0, 3] {
            header[9] = channels;
            assert_eq!(opus_channels(&header), None);
        }
    }
}
