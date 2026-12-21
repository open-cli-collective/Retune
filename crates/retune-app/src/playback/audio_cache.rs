//! The on-disk cache of encoded audio kept by the built-in player.
use std::{fs, io, path::Path};

use librespot_core::{cache::Cache, FileId};

const DIRECTORY: &str = "audio-cache";
const GIB: u64 = 1024 * 1024 * 1024;

/// Opens the cache. librespot evicts least recently used files down to the
/// limit here and after every later save, but cannot change a live limit.
pub(super) fn open(app_data_dir: &Path, limit_gb: u16) -> Option<Cache> {
    open_with_limit(app_data_dir, u64::from(limit_gb) * GIB)
}

fn open_with_limit(app_data_dir: &Path, limit: u64) -> Option<Cache> {
    let audio_path = app_data_dir.join(DIRECTORY);
    match Cache::new(
        None::<&Path>,
        None::<&Path>,
        Some(audio_path.as_path()),
        Some(limit),
    ) {
        Ok(cache) => Some(cache),
        Err(error) => {
            log::warn!("Audio cache unavailable: {error}");
            None
        }
    }
}

pub(super) fn usage(app_data_dir: &Path) -> io::Result<u64> {
    let mut bytes = 0;
    visit_files(&app_data_dir.join(DIRECTORY), &mut |entry| {
        match entry.metadata() {
            Ok(metadata) => bytes += metadata.len(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(())
    })?;
    Ok(bytes)
}

/// Deletes cached files but keeps their directories, so a live session can
/// still save. Files go through that session's cache when there is one, or its
/// eviction would keep counting them and log an error for each later save.
pub(super) fn clear(app_data_dir: &Path, live: Option<&Cache>) -> io::Result<()> {
    visit_files(&app_data_dir.join(DIRECTORY), &mut |entry| {
        let path = entry.path();
        if let (Some(cache), Some(id)) = (live, file_id(&path)) {
            if cache.file_path(id).as_deref() == Some(path.as_path())
                && cache.remove_file(id).is_ok()
            {
                return Ok(());
            }
        }
        match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    })
}

/// Reads the ID back from librespot's `ab/cdef...` cache layout.
fn file_id(path: &Path) -> Option<FileId> {
    let name = path.file_name()?.to_str()?;
    let hex = format!("{}{name}", path.parent()?.file_name()?.to_str()?);
    if hex.len() != 40 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut id = [0; 20];
    for (index, byte) in id.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(FileId(id))
}

/// Visits regular files without following symlinks out of the cache.
fn visit_files(
    directory: &Path,
    visit: &mut impl FnMut(&fs::DirEntry) -> io::Result<()>,
) -> io::Result<()> {
    let entries = match fs::read_dir(directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            visit_files(&entry.path(), visit)?;
        } else if kind.is_file() {
            visit(&entry)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn save(cache: &Cache, id: u8, bytes: usize) -> std::path::PathBuf {
        let id = FileId([id; 20]);
        // Fails if librespot tries to evict an already deleted file.
        cache
            .save_file(id, &mut vec![0_u8; bytes].as_slice())
            .unwrap()
    }

    #[test]
    fn measures_and_clears_only_the_audio_cache() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(usage(dir.path()).unwrap(), 0);
        clear(dir.path(), None).unwrap();

        let cache = open(dir.path(), 1).unwrap();
        save(&cache, 1, 300);
        save(&cache, 2, 200);
        let library = dir.path().join("library.json");
        fs::write(&library, b"keep").unwrap();
        fs::write(dir.path().join(DIRECTORY).join("stray"), [0; 10]).unwrap();
        assert_eq!(usage(dir.path()).unwrap(), 510);

        clear(dir.path(), Some(&cache)).unwrap();

        assert_eq!(usage(dir.path()).unwrap(), 0);
        assert_eq!(fs::read(library).unwrap(), b"keep");
    }

    #[test]
    fn live_session_keeps_new_files_and_its_limit_after_clearing() {
        let dir = tempfile::tempdir().unwrap();
        let cache = open_with_limit(dir.path(), 1000).unwrap();
        save(&cache, 1, 500);
        save(&cache, 0xab, 500);
        clear(dir.path(), Some(&cache)).unwrap();

        let third = save(&cache, 3, 600);
        assert!(third.exists());
        let fourth = save(&cache, 4, 600);

        assert!(!third.exists());
        assert!(fourth.exists());
        assert_eq!(usage(dir.path()).unwrap(), 600);
    }

    #[test]
    fn reopening_with_a_smaller_limit_removes_least_recently_used_files() {
        let dir = tempfile::tempdir().unwrap();
        let cache = open_with_limit(dir.path(), 1000).unwrap();
        let recent = save(&cache, 1, 400);
        let stale = save(&cache, 2, 400);
        let old = SystemTime::now() - Duration::from_secs(3600);
        fs::File::options()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_times(fs::FileTimes::new().set_accessed(old).set_modified(old))
            .unwrap();

        open_with_limit(dir.path(), 500).unwrap();

        assert!(recent.exists());
        assert!(!stale.exists());
    }

    #[cfg(unix)]
    #[test]
    fn clearing_does_not_follow_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let kept = outside.path().join("kept");
        fs::write(&kept, b"kept").unwrap();
        open(dir.path(), 1).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join(DIRECTORY).join("link"))
            .unwrap();

        clear(dir.path(), None).unwrap();

        assert!(kept.exists());
    }
}
