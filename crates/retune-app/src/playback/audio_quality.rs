//! Which streaming qualities each cached Spotify file belongs to.
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

use librespot_core::FileId;
use librespot_metadata::audio::{AudioFileFormat, AudioFiles};

use crate::durable_file::{atomic_write, read_limited};

const FILE: &str = "audio-cache-qualities";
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
    known: Mutex<Option<KnownFiles>>,
}

impl QualityIndex {
    pub(super) fn new(app_data_dir: Option<PathBuf>) -> Self {
        Self {
            app_data_dir,
            known: Mutex::default(),
        }
    }

    pub(super) fn known(&self) -> KnownFiles {
        self.load().clone().unwrap_or_default()
    }

    /// Blocks on file access.
    pub(super) fn record(&self, files: &AudioFiles) {
        let Some(dir) = &self.app_data_dir else {
            return;
        };
        let mut known = self.load();
        let known = known.get_or_insert_default();
        let mut changed = false;
        for (file, qualities) in qualities(files) {
            changed |= known.add(file, qualities);
        }
        if changed {
            save(dir, known);
        }
    }

    /// Forgets files that are not in `cached`.
    pub(super) fn prune(&self, cached: &HashSet<FileId>) {
        let Some(dir) = &self.app_data_dir else {
            return;
        };
        let mut known = self.load();
        let known = known.get_or_insert_default();
        let before = known.0.len();
        known.0.retain(|file, _| cached.contains(file));
        if known.0.len() != before {
            save(dir, known);
        }
    }

    fn load(&self) -> MutexGuard<'_, Option<KnownFiles>> {
        let mut known = self.known.lock().expect("audio quality mutex poisoned");
        if known.is_none() {
            *known = Some(self.app_data_dir.as_deref().map(read).unwrap_or_default());
        }
        known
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

fn read(dir: &Path) -> KnownFiles {
    let mut known = KnownFiles::default();
    let path = dir.join(FILE);
    // Opening a pipe, for example, could block forever.
    let read = match fs::symlink_metadata(&path) {
        Ok(metadata) if !metadata.is_file() => Err(io::Error::other("it is not a regular file")),
        Ok(_) => read_limited(&path, MAX_BYTES),
        Err(error) => Err(error),
    };
    match read {
        Ok(bytes) => {
            // Damaged lines are skipped.
            for (file, qualities) in String::from_utf8_lossy(&bytes).lines().filter_map(parse) {
                known.add(file, qualities);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => log::warn!("Could not read cached audio qualities: {error}"),
    }
    known
}

/// Replaces the file, so a link in its place is never written through.
fn save(dir: &Path, known: &KnownFiles) {
    let mut lines = Vec::with_capacity(known.0.len() * 43);
    for (&file, &qualities) in &known.0 {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for byte in file.0 {
            lines.push(HEX[usize::from(byte >> 4)]);
            lines.push(HEX[usize::from(byte & 15)]);
        }
        lines.extend_from_slice(&[b' ', b'0' + qualities, b'\n']);
    }
    if let Err(error) = atomic_write(&dir.join(FILE), &lines, None) {
        log::warn!("Could not save cached audio qualities: {error}");
    }
}

fn parse(line: &str) -> Option<(FileId, Qualities)> {
    let (id, qualities) = line.split_once(' ')?;
    let qualities = qualities.parse().ok()?;
    (1..=ALL)
        .contains(&qualities)
        .then_some((parse_id(id)?, qualities))
}

pub(super) fn parse_id(hex: &str) -> Option<FileId> {
    if hex.len() != 40 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut id = [0; 20];
    for (index, byte) in id.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).ok()?;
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
        assert_eq!(read(dir.path()).0.len(), count + 21);
        eprintln!(
            "quality {count} median_us={} p95_us={}",
            times[10], times[19]
        );
    }
}
