//! Which streaming qualities each cached Spotify file belongs to.
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, OnceLock},
};

use librespot_core::FileId;
use librespot_metadata::audio::{AudioFileFormat, AudioFiles};

use crate::durable_file::{atomic_write, read_limited};

const FILE: &str = "audio-cache-qualities";
const DELTA: &str = "audio-cache-qualities.delta";
const MAX_CHANGES: usize = 128;
const ROW_BYTES: usize = 43;
const HEADER_BYTES: usize = 18;
/// Room for over a million files.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// Bitrate settings, with the formats librespot's player tries for each in
/// order. Keep in step with `load_remote_track` in the pinned librespot.
const QUALITIES: [(u16, [AudioFileFormat; 7]); 3] = {
    use AudioFileFormat::*;
    [
        (
            96,
            [
                OGG_VORBIS_96,
                MP3_96,
                OGG_VORBIS_160,
                MP3_160,
                MP3_256,
                OGG_VORBIS_320,
                MP3_320,
            ],
        ),
        (
            160,
            [
                OGG_VORBIS_160,
                MP3_160,
                OGG_VORBIS_96,
                MP3_96,
                MP3_256,
                OGG_VORBIS_320,
                MP3_320,
            ],
        ),
        (
            320,
            [
                OGG_VORBIS_320,
                MP3_320,
                MP3_256,
                OGG_VORBIS_160,
                MP3_160,
                OGG_VORBIS_96,
                MP3_96,
            ],
        ),
    ]
};

/// One bit per entry in `QUALITIES` whose setting plays the file. A track
/// without every format has files that serve several settings.
type Qualities = u8;
const ALL: Qualities = (1 << QUALITIES.len()) - 1;

pub(super) fn is_supported(bitrate: u16) -> bool {
    QUALITIES.iter().any(|(value, _)| *value == bitrate)
}

#[derive(Clone, Default)]
pub(super) struct KnownFiles(HashMap<FileId, Qualities>);

impl KnownFiles {
    /// Merges, as tracks can share a file that only some of them have a better
    /// alternative to. Returns whether that changed anything.
    fn add(&mut self, file: FileId, qualities: Qualities) -> bool {
        let known = self.0.entry(file).or_default();
        let merged = *known | qualities;
        std::mem::replace(known, merged) != merged
    }

    /// Whether the file is only played at settings other than `bitrate`.
    /// Files that have not been identified are not.
    pub(super) fn is_other_quality(&self, file: FileId, bitrate: u16) -> bool {
        let Some(index) = QUALITIES.iter().position(|(value, _)| *value == bitrate) else {
            return false;
        };
        self.0
            .get(&file)
            .is_some_and(|qualities| qualities & (1 << index) == 0)
    }
}

/// Remembers the files of played tracks beside the cache. librespot names
/// cached files by ID alone, and a track lists the IDs of all its formats.
/// Losing this only leaves files unidentified until they are played again.
pub(super) struct QualityIndex {
    app_data_dir: Option<PathBuf>,
    state: OnceLock<Mutex<State>>,
}

#[derive(Default)]
struct State {
    known: KnownFiles,
    // Only the last few changes are rewritten between full snapshots.
    changes: KnownFiles,
    generation: Option<u64>,
    dirty: bool,
}

impl State {
    fn flush(&mut self, dir: &Path) {
        if !self.dirty {
            return;
        }
        let result = match self.generation {
            Some(generation) if self.changes.0.len() <= MAX_CHANGES => {
                save(dir, DELTA, generation, &self.changes)
            }
            _ => {
                let generation = rand::random();
                save(dir, FILE, generation, &self.known).map(|()| {
                    self.generation = Some(generation);
                    self.changes.0.clear();
                })
            }
        };
        match result {
            Ok(()) => self.dirty = false,
            Err(error) => {
                // A parent sync may have failed after rename. Retry with a full snapshot.
                self.generation = None;
                log::warn!("Could not save cached audio qualities: {error}");
            }
        }
    }
}

impl QualityIndex {
    pub(super) fn new(app_data_dir: Option<PathBuf>) -> Self {
        Self {
            app_data_dir,
            state: OnceLock::new(),
        }
    }

    pub(super) fn known(&self) -> KnownFiles {
        self.load().known.clone()
    }

    /// Blocks on file access.
    pub(super) fn record(&self, files: &AudioFiles) {
        let Some(dir) = &self.app_data_dir else {
            return;
        };
        let mut state = self.load();
        for (file, mask) in qualities(files) {
            let previous = state.known.0.get(&file).copied().unwrap_or_default();
            if state.known.add(file, mask) {
                if previous != 0 && !state.changes.0.contains_key(&file) {
                    // A missing delta must never make a shared file look safe to delete.
                    state.generation = None;
                }
                state.changes.0.insert(file, previous | mask);
                state.dirty = true;
            }
        }
        state.flush(dir);
    }

    /// Removing a file requires a new generation so a stale delta cannot restore it.
    pub(super) fn prune(&self, cached: &HashSet<FileId>) {
        let Some(dir) = &self.app_data_dir else {
            return;
        };
        let mut state = self.load();
        let before = state.known.0.len();
        state.known.0.retain(|file, _| cached.contains(file));
        if state.known.0.len() != before {
            state.generation = None;
            state.dirty = true;
        }
        state.flush(dir);
    }

    fn load(&self) -> MutexGuard<'_, State> {
        self.state
            .get_or_init(|| Mutex::new(self.app_data_dir.as_deref().map(read).unwrap_or_default()))
            .lock()
            .expect("audio quality mutex poisoned")
    }
}

fn qualities(files: &AudioFiles) -> HashMap<FileId, Qualities> {
    let mut result = HashMap::new();
    for (index, (_, formats)) in QUALITIES.iter().enumerate() {
        if let Some(file) = formats.iter().find_map(|format| files.get(format)) {
            *result.entry(*file).or_default() |= 1 << index;
        }
    }
    result
}

fn read(dir: &Path) -> State {
    let (mut known, generation) = read_file(&dir.join(FILE), MAX_BYTES);
    let mut changes = KnownFiles::default();
    if generation.is_some() {
        let limit = (MAX_CHANGES * ROW_BYTES + HEADER_BYTES) as u64;
        let (delta, parent) = read_file(&dir.join(DELTA), limit);
        if parent == generation {
            for (&id, &mask) in &delta.0 {
                known.add(id, mask);
            }
            changes = delta;
        }
    }
    State {
        known,
        changes,
        generation,
        dirty: false,
    }
}

fn read_file(path: &Path, limit: u64) -> (KnownFiles, Option<u64>) {
    let mut known = KnownFiles::default();
    let mut generation = None;
    // Opening a pipe, for example, could block forever.
    let read = match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() => Err(io::Error::other("it is not a regular file")),
        Ok(_) => read_limited(path, limit),
        Err(error) => Err(error),
    };
    match read {
        Ok(bytes) => {
            // Legacy snapshots have only rows. The header is outside the row grammar.
            generation = bytes
                .get(..HEADER_BYTES)
                .and_then(|b| std::str::from_utf8(b).ok())
                .and_then(|h| h.strip_prefix('#')?.strip_suffix('\n'))
                .and_then(|hex| u64::from_str_radix(hex, 16).ok());
            // Bound the initial reservation in case the file contains junk.
            known.0.reserve((bytes.len() / ROW_BYTES).min(65_536));
            // Parse each row independently. A damaged byte must not require
            // a second, lossy UTF-8 copy of the entire file.
            for (file, qualities) in bytes.split_inclusive(|&b| b == b'\n').filter_map(parse) {
                known.add(file, qualities);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => log::warn!("Could not read cached audio qualities: {error}"),
    }
    (known, generation)
}

/// Replaces the file, so a link in its place is never written through.
fn save(dir: &Path, name: &str, generation: u64, known: &KnownFiles) -> io::Result<()> {
    let mut lines = Vec::with_capacity(HEADER_BYTES + known.0.len() * ROW_BYTES);
    lines.extend_from_slice(format!("#{generation:016x}\n").as_bytes());
    for (&file, &qualities) in &known.0 {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for byte in file.0 {
            lines.push(HEX[usize::from(byte >> 4)]);
            lines.push(HEX[usize::from(byte & 15)]);
        }
        lines.extend_from_slice(&[b' ', b'0' + qualities, b'\n']);
    }
    atomic_write(&dir.join(name), &lines, None)
}

fn parse(line: &[u8]) -> Option<(FileId, Qualities)> {
    let (id, rest) = line.split_at_checked(40)?;
    let mask = rest.strip_prefix(b" ")?;
    // Match str::lines, including a final row without a terminator.
    let mask = match mask.strip_suffix(b"\n") {
        Some(row) => row.strip_suffix(b"\r").unwrap_or(row),
        None => mask,
    };
    let qualities = match mask {
        [digit @ b'1'..=b'9'] => digit - b'0',
        // Legacy rows can have leading zeroes.
        _ => std::str::from_utf8(mask).ok()?.parse().ok()?,
    };
    if !(1..=ALL).contains(&qualities) {
        return None;
    }
    Some((parse_id(id)?, qualities))
}

/// The quality file and cache paths both use 40 ASCII hex digits.
pub(super) fn parse_id(hex: &[u8]) -> Option<FileId> {
    const NIBBLE: [u8; 256] = {
        let mut table = [u8::MAX; 256];
        let mut i = 0;
        while i < 16 {
            table[b"0123456789abcdef"[i] as usize] = i as u8;
            table[b"0123456789ABCDEF"[i] as usize] = i as u8;
            i += 1;
        }
        table
    };
    if hex.len() != 40 {
        return None;
    }
    let mut id = [0; 20];
    for (byte, pair) in id.iter_mut().zip(hex.as_chunks::<2>().0) {
        let hi = NIBBLE[usize::from(pair[0])];
        let lo = NIBBLE[usize::from(pair[1])];
        if hi | lo > 15 {
            return None;
        }
        *byte = (hi << 4) | lo;
    }
    Some(FileId(id))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::playback) fn files(formats: &[(AudioFileFormat, u8)]) -> AudioFiles {
        AudioFiles(
            formats
                .iter()
                .map(|(format, id)| (*format, FileId([*id; 20])))
                .collect(),
        )
    }

    #[test]
    fn identifies_every_format_of_a_played_track() {
        let dir = tempfile::tempdir().unwrap();
        let index = QualityIndex::new(Some(dir.path().to_owned()));
        index.record(&files(&[
            (AudioFileFormat::OGG_VORBIS_96, 1),
            (AudioFileFormat::OGG_VORBIS_160, 2),
            (AudioFileFormat::OGG_VORBIS_320, 3),
        ]));
        // Only exists at 160, so every setting plays it.
        index.record(&files(&[(AudioFileFormat::OGG_VORBIS_160, 4)]));

        let known = index.known();
        for (bitrate, used) in [(96, 1), (160, 2), (320, 3)] {
            for id in 1..=3 {
                assert_eq!(
                    known.is_other_quality(FileId([id; 20]), bitrate),
                    id != used
                );
            }
            assert!(!known.is_other_quality(FileId([4; 20]), bitrate));
            assert!(!known.is_other_quality(FileId([9; 20]), bitrate), "unknown");
        }
    }

    #[test]
    fn file_ids_decode_both_cases_and_reject_non_hex_in_either_nibble() {
        for value in 0..=u8::MAX {
            let id = FileId([value; 20]);
            let hex = id.to_base16().unwrap();
            assert_eq!(parse_id(hex.as_bytes()), Some(id));
            assert_eq!(parse_id(hex.to_ascii_uppercase().as_bytes()), Some(id));
        }
        let mut damaged = [b'0'; 40];
        for index in 0..40 {
            damaged[index] = 0xff;
            assert_eq!(parse_id(&damaged), None);
            damaged[index] = b'0';
        }
    }

    #[test]
    fn damaged_bytes_do_not_hide_adjacent_legacy_quality_rows() {
        let dir = tempfile::tempdir().unwrap();
        let mut data = format!("{} 01\r\n", "0a".repeat(20)).into_bytes();
        assert!(parse(format!("{} 1\r", "00".repeat(20)).as_bytes()).is_none());
        data.extend_from_slice(b"\xff\n");
        data.extend_from_slice(format!("{} 2", "FF".repeat(20)).as_bytes());
        fs::write(dir.path().join(FILE), data).unwrap();
        let state = read(dir.path());
        assert_eq!(state.generation, None);
        assert_eq!(state.known.0.len(), 2);
        assert_eq!(state.known.0[&FileId([10; 20])], 1);
        assert_eq!(state.known.0[&FileId([255; 20])], 2);
    }

    #[test]
    fn survives_restarts_and_damaged_lines_and_forgets_removed_files() {
        let dir = tempfile::tempdir().unwrap();
        let open = || QualityIndex::new(Some(dir.path().to_owned()));
        let track = files(&[
            (AudioFileFormat::OGG_VORBIS_160, 2),
            (AudioFileFormat::OGG_VORBIS_320, 3),
        ]);
        let index = open();
        index.record(&track);
        let saved = fs::read(dir.path().join(FILE)).unwrap();
        index.record(&track);
        assert_eq!(fs::read(dir.path().join(FILE)).unwrap(), saved);
        let mut damaged = saved;
        // A line cut short, then impossible qualities.
        for (id, rest) in [("05", ""), ("06", " 0"), ("07", " 8")] {
            damaged.extend(format!("{}{rest}\n", id.repeat(20)).bytes());
        }
        damaged.extend(b"\xff0303");
        fs::write(dir.path().join(FILE), damaged).unwrap();

        open().record(&files(&[
            (AudioFileFormat::OGG_VORBIS_160, 8),
            (AudioFileFormat::OGG_VORBIS_320, 9),
        ]));
        let index = open();
        let known = index.known();
        for (id, bitrate) in [(2, 320), (8, 320), (9, 160)] {
            assert!(known.is_other_quality(FileId([id; 20]), bitrate));
        }
        for id in 5..=7 {
            assert!(!known.is_other_quality(FileId([id; 20]), 320));
        }
        index.prune(&HashSet::from([FileId([3; 20])]));

        let known = open().known();
        assert!(!known.is_other_quality(FileId([2; 20]), 320));
        assert!(known.is_other_quality(FileId([3; 20]), 160));
    }

    #[test]
    fn keeps_a_shared_file_that_another_track_falls_back_to() {
        let dir = tempfile::tempdir().unwrap();
        let open = || QualityIndex::new(Some(dir.path().to_owned()));
        let index = open();
        index.record(&files(&[(AudioFileFormat::OGG_VORBIS_160, 1)]));
        index.record(&files(&[
            (AudioFileFormat::OGG_VORBIS_160, 1),
            (AudioFileFormat::OGG_VORBIS_320, 2),
        ]));

        for index in [index, open()] {
            assert!(!index.known().is_other_quality(FileId([1; 20]), 320));
        }
    }

    #[test]
    fn rewrites_only_changes_until_compaction_and_ignores_stale_deltas() {
        let dir = tempfile::tempdir().unwrap();
        let open = || QualityIndex::new(Some(dir.path().to_owned()));
        let base = dir.path().join(FILE);
        let delta = dir.path().join(DELTA);
        let index = open();
        let track = |id| files(&[(AudioFileFormat::OGG_VORBIS_160, id)]);
        index.record(&track(0));
        let initial = fs::read(&base).unwrap();
        let mut changes = KnownFiles::default();
        for id in 1..MAX_CHANGES as u8 {
            changes.add(FileId([id; 20]), ALL);
        }
        save(
            dir.path(),
            DELTA,
            index.load().generation.unwrap(),
            &changes,
        )
        .unwrap();
        let index = open();
        index.record(&track(MAX_CHANGES as u8));
        assert_eq!(fs::read(&base).unwrap(), initial);
        assert_eq!(
            fs::metadata(&delta).unwrap().len() as usize,
            HEADER_BYTES + MAX_CHANGES * ROW_BYTES
        );
        assert_eq!(open().known().0.len(), MAX_CHANGES + 1);
        let stale = fs::read(&delta).unwrap();
        index.record(&track(200));
        assert_ne!(fs::read(&base).unwrap(), initial);
        assert_eq!(open().known().0.len(), MAX_CHANGES + 2);
        index.prune(&HashSet::from([FileId([200; 20])]));
        fs::write(delta, stale).unwrap();
        assert_eq!(open().known().0.len(), 1);
    }

    #[test]
    fn a_failed_delta_retries_and_a_shared_file_survives_delta_loss() {
        use crate::durable_file::{fail_next_atomic_write, FailureStage};
        let dir = tempfile::tempdir().unwrap();
        let open = || QualityIndex::new(Some(dir.path().to_owned()));
        let index = open();
        let delta = dir.path().join(DELTA);
        index.record(&files(&[
            (AudioFileFormat::OGG_VORBIS_160, 1),
            (AudioFileFormat::OGG_VORBIS_320, 2),
        ]));
        let track = files(&[(AudioFileFormat::OGG_VORBIS_160, 3)]);
        fail_next_atomic_write(&delta, FailureStage::Rename);
        index.record(&track);
        assert_eq!(open().known().0.len(), 2);
        index.record(&track);
        assert_eq!(open().known().0.len(), 3);
        assert!(open().known().is_other_quality(FileId([1; 20]), 320));
        index.record(&files(&[(AudioFileFormat::OGG_VORBIS_160, 1)]));
        fs::write(delta, b"damaged").unwrap();
        assert!(!open().known().is_other_quality(FileId([1; 20]), 320));
    }

    #[test]
    fn retries_delta_and_prune_at_each_atomic_write_failure_stage() {
        use crate::durable_file::{fail_next_atomic_write, FailureStage::*};

        for stage in [Create, Write, Sync, Rename, ParentSync] {
            let dir = tempfile::tempdir().unwrap();
            let open = || QualityIndex::new(Some(dir.path().to_owned()));
            let index = open();
            let track = |id| files(&[(AudioFileFormat::OGG_VORBIS_160, id)]);
            index.record(&track(1));
            fail_next_atomic_write(&dir.path().join(DELTA), stage);
            index.record(&track(2));
            let n = open().known().0.len();
            assert_eq!(n, if matches!(stage, ParentSync) { 2 } else { 1 });
            index.record(&track(2));
            assert_eq!(open().known().0.len(), 2);
            index.record(&track(3));
            fail_next_atomic_write(&dir.path().join(FILE), stage);
            let keep = HashSet::from([FileId([1; 20])]);
            index.prune(&keep);
            let n = open().known().0.len();
            assert_eq!(n, if matches!(stage, ParentSync) { 1 } else { 3 });
            index.prune(&keep);
            assert_eq!(open().known().0.len(), 1);
        }
    }

    #[test]
    fn replaces_an_oversized_file() {
        let dir = tempfile::tempdir().unwrap();
        let open = || QualityIndex::new(Some(dir.path().to_owned()));
        let path = dir.path().join(FILE);
        fs::File::create(&path)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();

        open().record(&files(&[
            (AudioFileFormat::OGG_VORBIS_160, 1),
            (AudioFileFormat::OGG_VORBIS_320, 2),
        ]));

        assert!(open().known().is_other_quality(FileId([1; 20]), 320));
        assert!(fs::metadata(path).unwrap().len() < 1000);
    }

    #[cfg(unix)]
    #[test]
    fn does_not_wait_for_a_pipe() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("pipe");
        assert!(std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success());
        std::os::unix::fs::symlink(&pipe, dir.path().join(FILE)).unwrap();
        for linked in [true, false] {
            if !linked {
                fs::rename(&pipe, dir.path().join(FILE)).unwrap();
            }
            let index = QualityIndex::new(Some(dir.path().to_owned()));
            let (done, finished) = std::sync::mpsc::channel();
            std::thread::spawn(move || done.send(index.known().0.len()));
            assert_eq!(
                finished.recv_timeout(std::time::Duration::from_secs(5)),
                Ok(0)
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn never_writes_through_a_link() {
        let links: [fn(&Path, &Path) -> io::Result<()>; 2] = [
            |from, to| std::os::unix::fs::symlink(from, to),
            |from, to| fs::hard_link(from, to),
        ];
        for link in links {
            let dir = tempfile::tempdir().unwrap();
            let linked = dir.path().join("tokens.enc");
            fs::write(&linked, b"credential").unwrap();
            link(&linked, &dir.path().join(FILE)).unwrap();
            let index = QualityIndex::new(Some(dir.path().to_owned()));

            index.record(&files(&[(AudioFileFormat::OGG_VORBIS_160, 2)]));
            index.prune(&HashSet::new());

            assert_eq!(fs::read(linked).unwrap(), b"credential");
        }
    }
}

#[test]
#[ignore = "release filesystem benchmark, isolated cache"]
fn measure_audio_quality_updates() {
    use std::time::Instant;
    for count in [100usize, 10_000, 50_000] {
        let dir = tempfile::tempdir().unwrap();
        let id = |n: usize| {
            let mut bytes = [0; 20];
            bytes[..8].copy_from_slice(&(n as u64).to_le_bytes());
            FileId(bytes)
        };
        let seed: String = (0..count).map(|n| format!("{} 1\n", id(n))).collect();
        fs::write(dir.path().join(FILE), seed).unwrap();
        let index = QualityIndex::new(Some(dir.path().to_owned()));
        assert_eq!(index.known().0.len(), count);
        let mut times = Vec::new();
        for i in 0..21 {
            let track = AudioFiles(
                [(AudioFileFormat::OGG_VORBIS_160, id(count + i))]
                    .into_iter()
                    .collect(),
            );
            let now = Instant::now();
            index.record(&track);
            times.push(now.elapsed().as_micros());
        }
        times.sort_unstable();
        assert_eq!(read(dir.path()).known.0.len(), count + 21);
        eprintln!(
            "quality {count} median_us={} p95_us={}",
            times[10], times[19]
        );
    }
}
