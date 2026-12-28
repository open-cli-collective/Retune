//! The on-disk cache of encoded audio kept by the built-in player.
use std::{
    collections::HashSet,
    fs,
    future::{poll_fn, Future},
    io,
    path::{Path, PathBuf},
    sync::Arc,
    task::Poll,
};

use librespot_core::{
    cache::{AudioCacheOwner, Cache},
    FileId,
};

use super::audio_quality::{parse_id, QualityIndex};

const DIRECTORY: &str = "audio-cache";
const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AudioCacheUsage {
    pub bytes: u64,
    /// The part that is not played at the requested streaming quality.
    pub other_quality_bytes: u64,
}

/// Runs blocking cache work one job at a time, so a new session never indexes
/// files that a clear is deleting.
pub(super) struct AudioCacheStore {
    app_data_dir: Option<PathBuf>,
    qualities: Arc<QualityIndex>,
    gate: Arc<tokio::sync::Mutex<Option<AudioCacheOwner>>>,
}

impl AudioCacheStore {
    pub(super) fn new(app_data_dir: Option<PathBuf>) -> Self {
        Self {
            qualities: Arc::new(QualityIndex::new(app_data_dir.clone())),
            gate: Arc::new(tokio::sync::Mutex::new(app_data_dir.as_deref().map(owner))),
            app_data_dir,
        }
    }

    pub(super) fn qualities(&self) -> Arc<QualityIndex> {
        Arc::clone(&self.qualities)
    }

    pub(super) async fn open(&self, limit_gb: u16) -> Option<Cache> {
        self.turn().await.open(limit_gb).await
    }

    /// Measures without a turn, so a slow scan never delays other work.
    pub(super) async fn usage(&self, bitrate: u16) -> io::Result<AudioCacheUsage> {
        let Some(dir) = self.app_data_dir.clone() else {
            return Ok(AudioCacheUsage::default());
        };
        let qualities = self.qualities();
        tokio::task::spawn_blocking(move || {
            let known = qualities.known();
            usage(&dir, |file| known.is_other_quality(file, bitrate))
        })
        .await
        .map_err(io::Error::other)?
    }

    /// Waits for earlier work and holds off later work until the turn ends.
    pub(super) async fn turn(&self) -> Turn {
        self.reserve_turn().await.await
    }

    /// Joins the queue without waiting for earlier work. The returned future
    /// resolves when the turn starts.
    pub(super) async fn reserve_turn(&self) -> impl Future<Output = Turn> {
        let app_data_dir = self.app_data_dir.clone();
        let qualities = self.qualities();
        // The first poll joins the mutex's fair queue. Unconstrained, because an
        // exhausted task budget would return before joining it.
        let mut lock = Box::pin(tokio::task::unconstrained(
            Arc::clone(&self.gate).lock_owned(),
        ));
        let first = poll_fn(|context| Poll::Ready(lock.as_mut().poll(context))).await;
        async move {
            let guard = match first {
                Poll::Ready(guard) => guard,
                Poll::Pending => lock.await,
            };
            Turn {
                app_data_dir,
                qualities,
                guard,
            }
        }
    }
}

pub(super) struct Turn {
    app_data_dir: Option<PathBuf>,
    qualities: Arc<QualityIndex>,
    guard: tokio::sync::OwnedMutexGuard<Option<AudioCacheOwner>>,
}

impl Turn {
    pub(super) async fn open(self, limit_gb: u16) -> Option<Cache> {
        let qualities = Arc::clone(&self.qualities);
        self.run(move |_, owner| Ok(open(owner, limit_gb, &qualities)))
            .await
            .unwrap_or_else(|error| {
                log::warn!("Audio cache unavailable: {error}");
                None
            })
            .flatten()
    }

    /// Returns `None` when there is no cache directory.
    pub(super) async fn run<T: Send + 'static>(
        self,
        work: impl FnOnce(&Path, &AudioCacheOwner) -> io::Result<T> + Send + 'static,
    ) -> io::Result<Option<T>> {
        let Some(dir) = self.app_data_dir else {
            return Ok(None);
        };
        tokio::task::spawn_blocking(move || {
            // Owned by the job, which outlives a cancelled caller.
            work(&dir, self.guard.as_ref().expect("configured audio cache"))
        })
        .await
        .map_err(io::Error::other)?
        .map(Some)
    }
}

fn owner(dir: &Path) -> AudioCacheOwner {
    AudioCacheOwner::new(dir.join(DIRECTORY))
}

/// Reuse the publication gate and index while a previous writer still exists.
pub(super) fn open(
    owner: &AudioCacheOwner,
    limit_gb: u16,
    qualities: &QualityIndex,
) -> Option<Cache> {
    let (cache, files) = open_with_limit(owner, u64::from(limit_gb) * GIB)?;
    // Files evicted just now are forgotten the next time.
    qualities.prune(&files);
    Some(cache)
}

/// Also returns the files that were cached before any eviction.
fn open_with_limit(owner: &AudioCacheOwner, limit: u64) -> Option<(Cache, HashSet<FileId>)> {
    let mut files = HashSet::new();
    match owner.open(limit, |path| {
        files.extend(file_id(path));
    }) {
        Ok(cache) => Some((cache, files)),
        Err(error) => {
            log::warn!("Audio cache unavailable: {error}");
            None
        }
    }
}

pub(super) fn usage(
    app_data_dir: &Path,
    is_other_quality: impl Fn(FileId) -> bool,
) -> io::Result<AudioCacheUsage> {
    let root = app_data_dir.join(DIRECTORY);
    let mut usage = AudioCacheUsage::default();
    if is_symlink(&root) {
        // Not used as a cache, so its target holds no cached audio.
        return Ok(usage);
    }
    visit_files(&root, &mut |entry| {
        match entry.metadata() {
            Ok(metadata) => {
                usage.bytes += metadata.len();
                if file_id(&entry.path()).is_some_and(&is_other_quality) {
                    usage.other_quality_bytes += metadata.len();
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        Ok(())
    })?;
    Ok(usage)
}

/// A live session may publish files as we clear. Route its deletions through
/// the same cache and remeasure when done. Without a session the caller holds
/// the cache turn, so one visit can count the survivors before any new open.
pub(super) fn clear(
    app_data_dir: &Path,
    live: Option<&Cache>,
    only_other_qualities: bool,
    is_other_quality: impl Fn(FileId) -> bool,
) -> io::Result<AudioCacheUsage> {
    let root = app_data_dir.join(DIRECTORY);
    if is_symlink(&root) {
        return Err(io::Error::other(
            "the cache is a symlink, so its target may hold other files",
        ));
    }
    let mut remaining = AudioCacheUsage::default();
    visit_files(&root, &mut |entry| {
        let path = entry.path();
        let file = file_id(&path);
        if only_other_qualities && !file.is_some_and(&is_other_quality) {
            if live.is_none() {
                match entry.metadata() {
                    Ok(metadata) => remaining.bytes += metadata.len(),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                    Err(error) => return Err(error),
                }
            }
            return Ok(());
        }
        if let (Some(cache), Some(id)) = (live, file) {
            if cache.file_path(id).as_deref() == Some(path.as_path()) {
                // A concurrent eviction may already have removed this path.
                // Retrying outside the cache could delete a newer publication.
                return match cache.remove_file(id) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind == librespot_core::error::ErrorKind::NotFound => {
                        Ok(())
                    }
                    Err(error) => Err(io::Error::other(error)),
                };
            }
        }
        // A fallback publication has no FileId until its final rename.
        if live.is_some_and(|cache| cache.is_staging_file(&path)) {
            return Ok(());
        }
        match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    })?;
    if live.is_some() {
        usage(app_data_dir, is_other_quality)
    } else {
        Ok(remaining)
    }
}

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink())
}

/// Reads the ID back from librespot's `ab/cdef...` cache layout.
fn file_id(path: &Path) -> Option<FileId> {
    let prefix = path.parent()?.file_name()?.as_encoded_bytes();
    let name = path.file_name()?.as_encoded_bytes();
    if prefix.len() != 2 || name.len() != 38 {
        return None;
    }
    let mut hex = [0; 40];
    hex[..2].copy_from_slice(prefix);
    hex[2..].copy_from_slice(name);
    parse_id(&hex)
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

    fn open(dir: &Path, limit_gb: u16) -> Option<Cache> {
        super::open(&owner(dir), limit_gb, &QualityIndex::new(None))
    }

    fn open_with_limit(dir: &Path, limit: u64) -> Option<Cache> {
        super::open_with_limit(&owner(dir), limit).map(|(cache, _)| cache)
    }

    #[test]
    fn cache_ids_require_the_two_digit_directory_and_38_digit_name() {
        let root = Path::new("cache");
        let file = root.join("Ab").join("cd".repeat(19));
        let mut expected = [0xcd; 20];
        expected[0] = 0xab;
        assert_eq!(file_id(&file), Some(FileId(expected)));
        // Never classify an unrelated file as safe to clear by quality.
        assert_eq!(file_id(&root.join("abc").join("d".repeat(37))), None);
        assert_eq!(file_id(&root.join("ab").join("c".repeat(39))), None);
        assert_eq!(file_id(&root.join("ab").join("é".repeat(19))), None);
    }

    #[test]
    fn opening_forgets_the_qualities_of_removed_files() {
        use crate::playback::audio_quality::tests::files;
        use librespot_metadata::audio::AudioFileFormat;
        let dir = tempfile::tempdir().unwrap();
        let qualities = QualityIndex::new(Some(dir.path().to_owned()));
        save(&open(dir.path(), 1).unwrap(), 1, 100);
        qualities.record(&files(&[
            (AudioFileFormat::OGG_VORBIS_160, 1),
            (AudioFileFormat::OGG_VORBIS_96, 2),
        ]));

        super::open(&owner(dir.path()), 1, &qualities).unwrap();

        let known = qualities.known();
        assert!(known.is_other_quality(FileId([1; 20]), 96));
        assert!(!known.is_other_quality(FileId([2; 20]), 160));
    }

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
        assert_eq!(usage(dir.path(), |_| false).unwrap().bytes, 0);
        clear(dir.path(), None, false, |_| false).unwrap();

        let cache = open(dir.path(), 1).unwrap();
        save(&cache, 1, 300);
        save(&cache, 2, 200);
        let library = dir.path().join("library.json");
        fs::write(&library, b"keep").unwrap();
        fs::write(dir.path().join(DIRECTORY).join("stray"), [0; 10]).unwrap();
        assert_eq!(usage(dir.path(), |_| false).unwrap().bytes, 510);

        clear(dir.path(), Some(&cache), false, |_| false).unwrap();

        assert_eq!(usage(dir.path(), |_| false).unwrap().bytes, 0);
        assert_eq!(fs::read(library).unwrap(), b"keep");
    }

    #[test]
    fn idle_clear_counts_unidentified_and_current_files_without_a_rescan() {
        let dir = tempfile::tempdir().unwrap();
        let cache = open(dir.path(), 1).unwrap();
        let removed = save(&cache, 1, 400);
        save(&cache, 2, 500);
        drop(cache);
        fs::write(dir.path().join(DIRECTORY).join("other"), [0; 10]).unwrap();
        let is_other = |id| id == FileId([1; 20]);
        let kept = clear(dir.path(), None, true, is_other).unwrap();
        assert_eq!(kept.bytes, 510);
        assert_eq!(kept, usage(dir.path(), is_other).unwrap());
        assert!(!removed.exists());
        let empty = clear(dir.path(), None, false, is_other).unwrap();
        assert_eq!(empty, AudioCacheUsage::default());
        assert_eq!(empty, usage(dir.path(), is_other).unwrap());
    }

    #[test]
    fn full_clear_and_reopen_preserve_a_staged_copy() {
        let dir = tempfile::tempdir().unwrap();
        let owner = owner(dir.path());
        let writer = owner.open(1000, |_| {}).unwrap();
        let old = save(&writer, 1, 12);
        // The second read happens with the temporary file already open.
        let action = || {
            let live = owner.active().unwrap();
            clear(dir.path(), Some(&live), false, |_| false).unwrap();
            assert!(!old.exists());
            let (_, inventory) = super::open_with_limit(&owner, 10).unwrap();
            assert!(inventory.is_empty());
        };
        struct DuringCopy<F>(Option<F>);
        impl<F: FnOnce()> io::Read for DuringCopy<F> {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                self.0.take().unwrap()();
                Ok(0)
            }
        }
        use io::Read;
        let mut contents = (&b"payload"[..]).chain(DuringCopy(Some(action)));
        let path = writer.save_file(FileId([2; 20]), &mut contents).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"payload");
    }

    #[test]
    fn live_clear_tolerates_an_eviction_before_removal() {
        let dir = tempfile::tempdir().unwrap();
        let cache = open(dir.path(), 1).unwrap();
        save(&cache, 1, 400);
        let remaining = clear(dir.path(), Some(&cache), true, |id| {
            if id == FileId([1; 20]) {
                cache.remove_file(id).unwrap();
                save(&cache, 2, 100);
                true
            } else {
                false
            }
        })
        .unwrap();
        assert_eq!(remaining.bytes, 100);
        assert_eq!(remaining.other_quality_bytes, 0);
    }

    #[test]
    fn clears_only_the_selected_files_and_keeps_the_live_limit() {
        let dir = tempfile::tempdir().unwrap();
        let cache = open_with_limit(dir.path(), 1000).unwrap();
        let other = save(&cache, 1, 400);
        let current = save(&cache, 2, 500);
        let is_other = |file| file == FileId([1; 20]);
        assert_eq!(
            usage(dir.path(), is_other).unwrap(),
            AudioCacheUsage {
                bytes: 900,
                other_quality_bytes: 400
            }
        );

        clear(dir.path(), Some(&cache), true, is_other).unwrap();

        assert!(!other.exists());
        // Fits only if the live session stopped counting the cleared file.
        save(&cache, 3, 500);
        assert!(current.exists());
    }

    #[test]
    fn live_session_keeps_new_files_and_its_limit_after_clearing() {
        let dir = tempfile::tempdir().unwrap();
        let cache = open_with_limit(dir.path(), 1000).unwrap();
        save(&cache, 1, 500);
        save(&cache, 0xab, 500);
        clear(dir.path(), Some(&cache), false, |_| false).unwrap();

        let third = save(&cache, 3, 600);
        assert!(third.exists());
        let fourth = save(&cache, 4, 600);

        assert!(!third.exists());
        assert!(fourth.exists());
        assert_eq!(usage(dir.path(), |_| false).unwrap().bytes, 600);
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

    #[tokio::test]
    async fn opening_waits_for_running_cache_work() {
        let dir = tempfile::tempdir().unwrap();
        let store = AudioCacheStore::new(Some(dir.path().to_owned()));
        let (started, running) = tokio::sync::oneshot::channel();
        let (finish, finished) = std::sync::mpsc::channel::<()>();
        let mut work = Box::pin(store.turn().await.run(move |_, _| {
            started.send(()).unwrap();
            finished.recv().unwrap();
            Ok(())
        }));
        tokio::select! {
            _ = &mut work => panic!("work should still be running"),
            started = running => started.unwrap(),
        }
        assert_eq!(store.usage(320).await.unwrap().bytes, 0);
        // A caller that goes away must not let a session in early.
        drop(work);
        let mut open = Box::pin(store.open(1));
        assert!(tokio::time::timeout(Duration::from_millis(50), &mut open)
            .await
            .is_err());

        finish.send(()).unwrap();

        assert!(open.await.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn opening_leaves_files_behind_symlinks_alone() {
        for nested in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();
            let kept = outside.path().join("tokens.enc");
            fs::write(&kept, [0; 100]).unwrap();
            let mut link = dir.path().join(DIRECTORY);
            if nested {
                link.push("ab");
                fs::create_dir_all(&link).unwrap();
                link.push("link");
            }
            std::os::unix::fs::symlink(outside.path(), link).unwrap();

            assert!(open_with_limit(dir.path(), 1).is_none());

            assert!(kept.exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_cache_directory_is_neither_cleared_nor_measured() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let kept = outside.path().join("kept");
        fs::write(&kept, b"kept").unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join(DIRECTORY)).unwrap();

        assert!(clear(dir.path(), None, false, |_| false).is_err());
        assert_eq!(usage(dir.path(), |_| false).unwrap().bytes, 0);

        assert!(kept.exists());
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

        clear(dir.path(), None, false, |_| false).unwrap();

        assert!(kept.exists());
    }
}

#[test]
#[ignore = "release filesystem benchmark, isolated cache"]
fn measure_audio_cache_open() {
    use std::time::Instant;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join(DIRECTORY);
    for i in 0..256 {
        fs::create_dir_all(root.join(format!("{i:02x}"))).unwrap();
    }
    for n in 0..10_000 {
        fs::write(root.join(format!("{:02x}/{n:038x}", n % 256)), []).unwrap();
    }
    let mut times = Vec::new();
    for _ in 0..11 {
        let now = Instant::now();
        let (_cache, files) = open_with_limit(&owner(dir.path()), GIB).unwrap();
        times.push(now.elapsed().as_micros());
        assert_eq!(files.len(), 10_000);
    }
    times.sort_unstable();
    eprintln!("cache_open median_us={} max_us={}", times[5], times[10]);
}
