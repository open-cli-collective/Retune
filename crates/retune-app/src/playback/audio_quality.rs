//! Which streaming qualities each cached Spotify file belongs to.
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read as _, Write as _},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

use librespot_core::FileId;
use librespot_metadata::audio::{AudioFileFormat, AudioFiles};

const FILE: &str = "audio-cache-qualities";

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

#[derive(Clone, Default)]
pub(super) struct KnownFiles(HashMap<FileId, Qualities>);

impl KnownFiles {
    /// Returns the file's merged qualities if they changed. Tracks can share a
    /// file that only some of them have a better alternative to.
    fn add(&mut self, file: FileId, qualities: Qualities) -> Option<Qualities> {
        let known = self.0.entry(file).or_default();
        let merged = *known | qualities;
        (std::mem::replace(known, merged) != merged).then_some(merged)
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
        let added: String = qualities(files)
            .into_iter()
            .filter_map(|(file, qualities)| Some(line(file, known.add(file, qualities)?)))
            .collect();
        if added.is_empty() {
            return;
        }
        // Starts on a new line, as a crash may have cut the last one short.
        let saved = open_plain(dir, fs::File::options().create(true).append(true))
            .and_then(|mut file| file.write_all(format!("\n{added}").as_bytes()));
        if let Err(error) = saved {
            log::warn!("Could not save cached audio qualities: {error}");
        }
    }

    /// Forgets files that are not in `cached`.
    pub(super) fn prune(&self, cached: &HashSet<FileId>) {
        let Some(dir) = &self.app_data_dir else {
            return;
        };
        let mut known = self.load();
        let known = &mut known.get_or_insert_default().0;
        let before = known.len();
        known.retain(|file, _| cached.contains(file));
        if known.len() == before {
            return;
        }
        let lines: String = known
            .iter()
            .map(|(file, qualities)| line(*file, *qualities))
            .collect();
        if let Err(error) =
            crate::durable_file::atomic_write(&dir.join(FILE), lines.as_bytes(), None)
        {
            log::warn!("Could not save cached audio qualities: {error}");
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
    let mut bytes = Vec::new();
    let read = open_plain(dir, fs::File::options().read(true))
        .and_then(|mut file| file.read_to_end(&mut bytes));
    match read {
        Ok(_) => {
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

/// Refuses a symlink, whose target may be another file such as a credential.
fn open_plain(dir: &Path, options: &fs::OpenOptions) -> io::Result<fs::File> {
    let path = dir.join(FILE);
    if fs::symlink_metadata(&path).is_ok_and(|metadata| !metadata.is_file()) {
        return Err(io::Error::other("it is not a regular file"));
    }
    options.open(path)
}

fn line(file: FileId, qualities: Qualities) -> String {
    let id: String = file.0.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{id} {qualities}\n")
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
        let index = QualityIndex::new(Some(tempfile::tempdir().unwrap().keep()));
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
        for id in [2, 8] {
            assert!(known.is_other_quality(FileId([id; 20]), 320));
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

    #[cfg(unix)]
    #[test]
    fn never_reads_or_writes_through_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let linked = dir.path().join("tokens.enc");
        let content = line(FileId([1; 20]), 2);
        fs::write(&linked, &content).unwrap();
        std::os::unix::fs::symlink(&linked, dir.path().join(FILE)).unwrap();
        let index = QualityIndex::new(Some(dir.path().to_owned()));
        assert!(!index.known().is_other_quality(FileId([1; 20]), 320));

        index.record(&files(&[(AudioFileFormat::OGG_VORBIS_160, 2)]));
        index.prune(&HashSet::new());

        assert_eq!(fs::read_to_string(linked).unwrap(), content);
    }
}
