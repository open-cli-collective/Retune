use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
};

use crate::{AudioError, AudioInfo, FileTags, probe, read_basic_tags};

const EXTENSIONS: &[&str] = &[
    "aac", "aif", "aiff", "flac", "m4a", "mp3", "mp4", "oga", "ogg", "opus", "wav", "webm",
];

/// Failures listed in one summary. All of them are counted and logged.
pub const MAX_SCAN_FAILURE_DETAILS: usize = 100;

/// A decodable local file and its read-only metadata.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImportedFile {
    pub canonical_path: PathBuf,
    pub info: AudioInfo,
    pub tags: FileTags,
}

/// A filesystem path that could not be inspected while scanning.
#[derive(Debug)]
pub struct ScanFailure {
    pub path: PathBuf,
    pub error: io::Error,
}

/// Supported files and path-specific failures found during one scan.
#[derive(Debug, Default)]
pub struct ScanResult {
    pub files: Vec<PathBuf>,
    pub failures: Vec<ScanFailure>,
    pub failure_count: usize,
    pub duplicates: usize,
}

/// Finds supported files without following directory symlinks or file symlinks
/// that escape their selected directory root.
pub fn scan_paths(paths: impl IntoIterator<Item = impl AsRef<Path>>) -> ScanResult {
    let mut scan = Scanner::default();
    for root in paths {
        let root = root.as_ref();
        let canonical_root = match fs::canonicalize(root) {
            Ok(path) => path,
            Err(error) => {
                scan.fail(root, error);
                continue;
            }
        };
        if !scan.roots.insert(canonical_root.clone()) {
            if canonical_root.is_file() {
                scan.duplicates += 1;
            }
            continue;
        }
        scan.visit(root, &canonical_root);
    }
    scan.finish()
}

/// Finds supported files below one selected path.
pub fn scan_path(path: &Path) -> ScanResult {
    scan_paths([path])
}

/// Validates and reads one file without modifying it.
pub fn import_file(path: impl AsRef<Path>) -> Result<ImportedFile, AudioError> {
    let path = fs::canonicalize(path)?;
    let info = probe(&path)?;
    let tags = read_basic_tags(&path).unwrap_or_else(|error| {
        log::debug!("audio tags unavailable for {}: {error}", path.display());
        FileTags {
            duration: info.duration.unwrap_or_default(),
            ..Default::default()
        }
    });
    Ok(ImportedFile {
        info,
        tags,
        canonical_path: path,
    })
}

#[derive(Default)]
struct Scanner {
    roots: BTreeSet<PathBuf>,
    files: BTreeSet<PathBuf>,
    failures: Vec<ScanFailure>,
    failure_count: usize,
    duplicates: usize,
}

impl Scanner {
    fn visit(&mut self, path: &Path, root: &Path) {
        if hidden(path) {
            return;
        }
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) => {
                self.fail(path, error);
                return;
            }
        };
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            let target = match fs::canonicalize(path) {
                Ok(target) => target,
                Err(error) => {
                    self.fail(path, error);
                    return;
                }
            };
            let target_metadata = match fs::metadata(path) {
                Ok(metadata) => metadata,
                Err(error) => {
                    self.fail(path, error);
                    return;
                }
            };
            if target_metadata.is_dir() {
                return;
            }
            if !target_metadata.is_file() {
                self.fail(path, io::Error::other("special files are not scanned"));
            } else if !target.starts_with(root) {
                self.fail(path, io::Error::other("file symlink escapes selected root"));
            } else if supported(path) {
                self.add_file(target);
            }
        } else if metadata.is_dir() {
            let entries = match fs::read_dir(path) {
                Ok(entries) => entries,
                Err(error) => {
                    self.fail(path, error);
                    return;
                }
            };
            for entry in entries {
                match entry {
                    Ok(entry) => self.visit(&entry.path(), root),
                    Err(error) => self.fail(path, error),
                }
            }
        } else if metadata.is_file() {
            if supported(path) {
                match fs::canonicalize(path) {
                    Ok(canonical) => self.add_file(canonical),
                    Err(error) => self.fail(path, error),
                }
            }
        } else {
            self.fail(path, io::Error::other("special files are not scanned"));
        }
    }

    fn add_file(&mut self, canonical: PathBuf) {
        if self.files.contains(&canonical) {
            self.duplicates += 1;
            return;
        }
        self.files.insert(canonical);
    }

    fn fail(&mut self, path: &Path, error: io::Error) {
        log::warn!("Import left out {}: {error}", path.display());
        self.failure_count += 1;
        if self.failures.len() < MAX_SCAN_FAILURE_DETAILS {
            self.failures.push(ScanFailure {
                path: path.to_owned(),
                error,
            });
        }
    }

    fn finish(mut self) -> ScanResult {
        self.failures
            .sort_by(|left, right| left.path.cmp(&right.path));
        ScanResult {
            files: self.files.into_iter().collect(),
            failures: self.failures,
            failure_count: self.failure_count,
            duplicates: self.duplicates,
        }
    }
}

fn hidden(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with('.'))
}

fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn every_selected_folder_is_scanned_at_any_depth() {
        let directory = tempdir().unwrap();
        let roots = (0..200)
            .map(|index| directory.path().join(format!("folder-{index}")))
            .collect::<Vec<_>>();
        for root in &roots {
            fs::create_dir(root).unwrap();
            fs::write(root.join("song.mp3"), []).unwrap();
        }
        let mut deep = roots[0].clone();
        deep.extend(std::iter::repeat_n("a", 100));
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("deep.mp3"), []).unwrap();

        let scan = scan_paths(&roots);

        assert_eq!(scan.files.len(), 201);
        assert_eq!(scan.failure_count, 0);
    }

    #[test]
    fn failure_details_are_truncated_but_counted() {
        let directory = tempdir().unwrap();
        let missing = (0..MAX_SCAN_FAILURE_DETAILS + 2)
            .map(|index| directory.path().join(format!("missing-{index}")));

        let scan = scan_paths(missing);

        assert_eq!(scan.failure_count, MAX_SCAN_FAILURE_DETAILS + 2);
        assert_eq!(scan.failures.len(), MAX_SCAN_FAILURE_DETAILS);
    }
}
