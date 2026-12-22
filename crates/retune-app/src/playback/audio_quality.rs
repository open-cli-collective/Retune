//! Which streaming qualities each cached Spotify file belongs to.
use std::{
    collections::HashMap,
    fs,
    io::{self, Write as _},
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

#[derive(Clone, Default)]
pub(super) struct KnownFiles(HashMap<FileId, Qualities>);

impl KnownFiles {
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
        let known = &mut known.get_or_insert_default().0;
        let mut added = String::new();
        for (file, qualities) in qualities(files) {
            if known.insert(file, qualities) != Some(qualities) {
                added.push_str(&line(file, qualities));
            }
        }
        if added.is_empty() {
            return;
        }
        let saved = fs::File::options()
            .create(true)
            .append(true)
            .open(dir.join(FILE))
            .and_then(|mut file| file.write_all(added.as_bytes()));
        if let Err(error) = saved {
            log::warn!("Could not save cached audio qualities: {error}");
        }
    }

    /// Forgets files that `is_cached` no longer finds.
    pub(super) fn prune(&self, is_cached: impl Fn(FileId) -> bool) {
        let Some(dir) = &self.app_data_dir else {
            return;
        };
        let mut known = self.load();
        let known = &mut known.get_or_insert_default().0;
        let before = known.len();
        known.retain(|file, _| is_cached(*file));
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
    match fs::read_to_string(dir.join(FILE)) {
        // Later lines win. A line cut short by a crash is skipped.
        Ok(text) => KnownFiles(text.lines().filter_map(parse).collect()),
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                log::warn!("Could not read cached audio qualities: {error}");
            }
            KnownFiles::default()
        }
    }
}

fn line(file: FileId, qualities: Qualities) -> String {
    let id: String = file.0.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{id} {qualities}\n")
}

fn parse(line: &str) -> Option<(FileId, Qualities)> {
    let (id, qualities) = line.split_once(' ')?;
    Some((parse_id(id)?, qualities.parse().ok()?))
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
        let mut damaged = b"0303\n".to_vec();
        damaged.extend(&saved);
        fs::write(dir.path().join(FILE), damaged).unwrap();

        let index = open();
        assert!(index.known().is_other_quality(FileId([2; 20]), 320));
        index.prune(|file| file == FileId([3; 20]));

        let known = open().known();
        assert!(!known.is_other_quality(FileId([2; 20]), 320));
        assert!(known.is_other_quality(FileId([3; 20]), 160));
    }
}
