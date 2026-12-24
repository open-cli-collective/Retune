use std::{
    collections::VecDeque,
    fs::{self, File, FileTimes},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

use md5::{Digest, Md5};
use retune_audio::Artwork;

use crate::durable_file as persistence;
use retune_core::model::Library;

/// Where a frontend finds a cover.
#[derive(Clone, Debug, PartialEq)]
pub enum Cover {
    /// A public link to load.
    Url(String),
    /// Read from a local audio file.
    Image(Artwork),
}

async fn spotify_cover<T: retune_spotify::client::Transport>(
    client: &retune_spotify::client::SpotifyClient<T>,
    id: &str,
    min_width: u32,
) -> Option<String> {
    let uri = format!("spotify:track:{id}");
    if let Some(images) = client
        .catalog()
        .lock()
        .expect("Spotify catalog mutex poisoned")
        .complete_track_images(&uri)
    {
        return crate::spotify_browse::select_image(
            images.iter().map(|image| (image.width, image.url.as_str())),
            min_width,
        );
    }
    crate::spotify_browse::image_url_at_least(&client.track_images(id).await, min_width)
}

/// `local_path` is the file behind a local `uri`, already checked against the
/// library. Spotify covers stay links; they are never copied to disk.
pub(crate) async fn cover<T: retune_spotify::client::Transport>(
    client: Option<&retune_spotify::client::SpotifyClient<T>>,
    cache: &LocalArtworkCache,
    local_path: Option<PathBuf>,
    uri: &str,
    min_width: u32,
) -> Result<Option<Cover>, String> {
    let local_cache = cache.clone();
    let local_uri = uri.to_owned();
    cover_with(client, local_path, uri, min_width, move |path| {
        local_cache.read(&local_uri, &path, min_width)
    })
    .await
}

async fn cover_with<T, F>(
    client: Option<&retune_spotify::client::SpotifyClient<T>>,
    local_path: Option<PathBuf>,
    uri: &str,
    min_width: u32,
    read_local: F,
) -> Result<Option<Cover>, String>
where
    T: retune_spotify::client::Transport,
    F: FnOnce(PathBuf) -> Result<Option<Artwork>, String> + Send + 'static,
{
    let id = local_path
        .is_none()
        .then(|| crate::spotify_provider::spotify_id(uri, "track").ok())
        .flatten();
    if local_path.is_none() && id.is_none() {
        return Ok(None);
    }
    let artwork = if let Some(path) = local_path {
        crate::tasks::spawn_blocking(move || read_local(path))
            .await
            .map_err(|error| error.to_string())??
            .map(Cover::Image)
    } else {
        let client = client.ok_or_else(|| "Connect to Spotify to load artwork.".to_string())?;
        spotify_cover(client, id.expect("validated Spotify track URI"), min_width)
            .await
            .map(Cover::Url)
    };
    Ok(artwork)
}

pub fn authorized_local_artwork_path(
    library: &Library,
    uri: &str,
) -> Result<Option<PathBuf>, String> {
    if !uri.starts_with("file:") {
        return Ok(None);
    }
    let canonical_uri = library
        .get_by_uri(uri)
        .map(|track| track.uri.as_str())
        .ok_or_else(|| "Local artwork resource is not in the library.".to_string())?;
    retune_audio::path_from_file_uri(canonical_uri).map(Some)
}

const MAGIC: &[u8; 8] = b"RTNART01";
const FIXED_HEADER_BYTES: usize = 40;
const MAX_MIME_BYTES: usize = 255;
const MAX_CACHE_ENTRY_BYTES: u64 =
    FIXED_HEADER_BYTES as u64 + MAX_MIME_BYTES as u64 + MAX_CACHED_ARTWORK_BYTES as u64;

pub const CACHE_LIMIT_BYTES: u64 = 512 * 1024 * 1024;
/// Larger covers are shown from the audio file instead of a cached copy.
const MAX_CACHED_ARTWORK_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct SourceStamp {
    length: u64,
    modified_seconds: u64,
    modified_nanos: u32,
}

impl SourceStamp {
    fn read(path: &Path) -> io::Result<Self> {
        let metadata = fs::metadata(path)?;
        let modified = metadata
            .modified()?
            .duration_since(UNIX_EPOCH)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        Ok(Self {
            length: metadata.len(),
            modified_seconds: modified.as_secs(),
            modified_nanos: modified.subsec_nanos(),
        })
    }
}

const RECOUNT_INTERVAL: u8 = 64;

struct Victim {
    path: PathBuf,
    bytes: u64,
    modified: SystemTime,
}

// Keep only the next few eviction candidates from a pressure scan. Never
// retain the full directory or trust an old timestamp after a cache hit.
struct CacheBudget {
    bytes: u64,
    directory_modified: SystemTime,
    writes: u8,
    victims: VecDeque<Victim>,
}

impl CacheBudget {
    fn make_room(&mut self, limit: u64, replacing: &Path) -> Option<()> {
        while self.bytes > limit {
            let victim = self.victims.pop_front()?;
            let meta = fs::symlink_metadata(&victim.path).ok()?;
            if victim.path == replacing
                || !meta.is_file()
                || meta.len() != victim.bytes
                || meta.modified().ok()? != victim.modified
            {
                return None;
            }
            fs::remove_file(&victim.path).ok()?;
            self.bytes = self.bytes.checked_sub(victim.bytes)?;
        }
        Some(())
    }
}

const PREVIEW_EDGE: u32 = 512;

#[cfg(target_os = "macos")]
fn jpeg_preview(bytes: &[u8]) -> Option<Vec<u8>> {
    unsafe extern "C" {
        fn retune_jpeg_preview(
            bytes: *const u8,
            length: usize,
            edge: i32,
            output: *mut u8,
            capacity: usize,
        ) -> usize;
    }
    let mut result = Vec::with_capacity(bytes.len().min(256 * 1024));
    // SAFETY: ImageIO borrows the input only until return. The shim writes at
    // most capacity bytes and returns the initialized prefix length.
    unsafe {
        let length = retune_jpeg_preview(
            bytes.as_ptr(),
            bytes.len(),
            PREVIEW_EDGE as i32,
            result.as_mut_ptr(),
            result.capacity(),
        );
        if length == 0 {
            return None;
        }
        result.set_len(length);
    }
    Some(result.into_boxed_slice().into_vec())
}

#[cfg(target_os = "macos")]
#[derive(Default)]
struct AlbumPreviews(VecDeque<(ring::digest::Digest, Vec<u8>)>);

#[cfg(target_os = "macos")]
impl AlbumPreviews {
    fn get(&mut self, bytes: &[u8]) -> Option<Vec<u8>> {
        let key = ring::digest::digest(&ring::digest::SHA256, bytes);
        if let Some(i) = self
            .0
            .iter()
            .position(|(id, _)| id.as_ref() == key.as_ref())
        {
            let hit = self.0.remove(i)?;
            self.0.push_front(hit);
        } else {
            let preview = jpeg_preview(bytes)?;
            // At most 16 encoded images of at most 256 KiB each.
            self.0.truncate(15);
            self.0.push_front((key, preview));
        }
        Some(self.0[0].1.clone())
    }
}

// Only the most recently requested preview is retained. Requests for another
// track never wait on this cell, even if its decoder is still working.
struct Preview {
    uri: String,
    stamp: SourceStamp,
    result: OnceLock<Result<Option<Artwork>, String>>,
}

#[derive(Clone)]
pub struct LocalArtworkCache {
    root: PathBuf,
    max_bytes: u64,
    #[cfg(target_os = "macos")]
    albums: Arc<Mutex<AlbumPreviews>>,
    preview: Arc<Mutex<Option<Arc<Preview>>>>,
    io_gate: Arc<Mutex<Option<CacheBudget>>>,
}

impl LocalArtworkCache {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::with_max_bytes(root, CACHE_LIMIT_BYTES)
    }

    fn with_max_bytes(root: impl Into<PathBuf>, max_bytes: u64) -> Self {
        Self {
            root: root.into(),
            max_bytes,
            #[cfg(target_os = "macos")]
            albums: Arc::default(),
            preview: Arc::default(),
            io_gate: Arc::new(Mutex::new(None)),
        }
    }

    fn prepare_preview(&self, original: Artwork) -> Artwork {
        #[cfg(target_os = "macos")]
        if original.bytes.len() > 64 * 1024 && original.bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            // Serialize native decodes to bound scratch memory during rapid
            // skips. Neither the disk cache nor the current URI lock is held.
            let mut albums = self.albums.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(bytes) = albums.get(&original.bytes) {
                return Artwork {
                    mime: Some("image/jpeg".into()),
                    bytes,
                };
            }
        }
        original
    }

    pub fn read(&self, uri: &str, path: &Path, width: u32) -> Result<Option<Artwork>, String> {
        let load = || {
            self.get_or_load(uri, path, |path| {
                retune_audio::read_artwork(path).map_err(|e| e.to_string())
            })
        };
        if width > PREVIEW_EDGE {
            return load();
        }
        self.preview(uri, path, || {
            load().map(|art| art.map(|image| self.prepare_preview(image)))
        })
    }

    fn preview(
        &self,
        uri: &str,
        path: &Path,
        load: impl FnOnce() -> Result<Option<Artwork>, String>,
    ) -> Result<Option<Artwork>, String> {
        let Ok(stamp) = SourceStamp::read(path) else {
            return load();
        };
        let entry = {
            let mut slot = self.preview.lock().unwrap_or_else(|e| e.into_inner());
            if slot
                .as_ref()
                .is_some_and(|entry| entry.uri != uri || entry.stamp != stamp)
            {
                *slot = None;
            }
            slot.get_or_insert_with(|| {
                Arc::new(Preview {
                    uri: uri.to_owned(),
                    stamp,
                    result: OnceLock::new(),
                })
            })
            .clone()
        };
        let result = entry.result.get_or_init(load);
        let changed = SourceStamp::read(path).ok() != Some(stamp);
        if changed || result.is_err() {
            let mut slot = self.preview.lock().unwrap_or_else(|e| e.into_inner());
            if slot
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, &entry))
            {
                *slot = None;
            }
        }
        if changed {
            return Err("Artwork source changed during read.".into());
        }
        result.clone()
    }

    fn get_or_load<F>(
        &self,
        uri: &str,
        source_path: &Path,
        load: F,
    ) -> Result<Option<Artwork>, String>
    where
        F: FnOnce(&Path) -> Result<Option<Artwork>, String>,
    {
        let cache_path = self.entry_path(uri);
        // Atomic replacement lets a reader finish from a complete file while
        // another miss owns the writer. Never remove anything on this path.
        let mut budget = match self.io_gate.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                if let Ok(stamp) = SourceStamp::read(source_path) {
                    if let Ok(artwork) = read_current(&cache_path, source_path, stamp) {
                        return Ok(Some(artwork));
                    }
                }
                // Recheck under the writer lock. A concurrent load may have
                // filled this exact entry while we were waiting.
                self.io_gate.lock().unwrap_or_else(|p| p.into_inner())
            }
        };
        let source_before = SourceStamp::read(source_path).ok();

        if let Some(source_before) = source_before {
            match read_current(&cache_path, source_path, source_before) {
                Ok(artwork) => return Ok(Some(artwork)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => {
                    // Removal invalidates both the byte count and the order,
                    // even when directory timestamps have coarse resolution.
                    *budget = None;
                    let _ = fs::remove_file(&cache_path);
                }
            }
        }

        let artwork = load(source_path)?;
        if let (Some(source_before), Some(artwork)) = (source_before, artwork.as_ref()) {
            if SourceStamp::read(source_path).ok() == Some(source_before) {
                self.store_entry(&mut budget, &cache_path, source_before, artwork);
            }
        }
        Ok(artwork)
    }

    fn entry_path(&self, uri: &str) -> PathBuf {
        let digest = Md5::digest(uri.as_bytes());
        self.root.join(format!("{digest:x}"))
    }

    fn store_entry(
        &self,
        budget: &mut Option<CacheBudget>,
        path: &Path,
        source: SourceStamp,
        artwork: &Artwork,
    ) {
        let Some(encoded) = encode_entry(source, artwork) else {
            return;
        };
        let entry_bytes = encoded.len() as u64;
        let Some(limit) = self.max_bytes.checked_sub(entry_bytes) else {
            return;
        };
        // Also bound stale estimates after out-of-band changes that don't
        // bump directory mtime (for example an in-place file edit).
        let cached = budget.take().filter(|b| {
            b.writes < RECOUNT_INTERVAL
                && fs::metadata(&self.root).and_then(|m| m.modified()).ok()
                    == Some(b.directory_modified)
        });
        // If a candidate changed or we ran out, rescan what remains.
        let (used, writes, victims) = match cached.and_then(|mut b| {
            b.make_room(limit, path)?;
            Some(b)
        }) {
            Some(b) => (b.bytes, b.writes, b.victims),
            None => match self.prune_other_entries(limit, path) {
                Ok((bytes, victims)) => (bytes, 0, victims),
                Err(_) => return,
            },
        };
        // A failed atomic write can leave the destination replaced. Recount
        // on the next miss in that case, even if the timestamp looks current.
        if persistence::atomic_write(path, &encoded, Some(0o600)).is_ok() {
            if let Ok(directory_modified) = fs::metadata(&self.root).and_then(|m| m.modified()) {
                *budget = Some(CacheBudget {
                    bytes: used + entry_bytes,
                    directory_modified,
                    writes: writes + 1,
                    victims,
                });
            }
        }
    }

    fn prune_other_entries(
        &self,
        max_bytes: u64,
        replacing: &Path,
    ) -> io::Result<(u64, VecDeque<Victim>)> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok((0, VecDeque::new()))
            }
            Err(error) => return Err(error),
        };
        let mut files = Vec::new();
        let mut total = 0u64;
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path == replacing || !is_cache_entry_name(&entry.file_name()) {
                continue;
            }
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.file_type().is_file() => metadata,
                Ok(_) => continue,
                Err(error) => return Err(error),
            };
            let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
            let length = metadata.len();
            total = total.saturating_add(length);
            files.push(Victim {
                path,
                bytes: length,
                modified,
            });
        }
        if total <= max_bytes {
            return Ok((total, VecDeque::new()));
        }
        files.sort_by_key(|v| v.modified);
        let mut files = files.into_iter();
        while total > max_bytes {
            let Some(victim) = files.next() else {
                return Err(io::Error::other(
                    "could not trim artwork cache to its byte limit",
                ));
            };
            if fs::remove_file(victim.path).is_ok() {
                total = total.saturating_sub(victim.bytes);
            }
        }
        let now = SystemTime::now();
        let victims = files
            .take(RECOUNT_INTERVAL as usize)
            .take_while(|v| v.modified <= now)
            .collect();
        Ok((total, victims))
    }
}

fn encode_entry(source: SourceStamp, artwork: &Artwork) -> Option<Vec<u8>> {
    if artwork.bytes.len() > MAX_CACHED_ARTWORK_BYTES {
        return None;
    }
    let mime = artwork
        .mime
        .as_deref()
        .unwrap_or("application/octet-stream");
    if mime.is_empty()
        || mime.len() > MAX_MIME_BYTES
        || !mime
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b';' && byte != b',')
    {
        return None;
    }

    let mut encoded = Vec::with_capacity(FIXED_HEADER_BYTES + mime.len() + artwork.bytes.len());
    encoded.extend_from_slice(MAGIC);
    encoded.extend_from_slice(&source.length.to_le_bytes());
    encoded.extend_from_slice(&source.modified_seconds.to_le_bytes());
    encoded.extend_from_slice(&source.modified_nanos.to_le_bytes());
    encoded.extend_from_slice(&(mime.len() as u32).to_le_bytes());
    encoded.extend_from_slice(&(artwork.bytes.len() as u64).to_le_bytes());
    encoded.extend_from_slice(mime.as_bytes());
    encoded.extend_from_slice(&artwork.bytes);
    Some(encoded)
}

fn read_current(path: &Path, source_path: &Path, expected: SourceStamp) -> io::Result<Artwork> {
    let artwork = read_entry(path, expected)?;
    if SourceStamp::read(source_path).ok() != Some(expected) {
        return Err(invalid_entry());
    }
    touch(path);
    Ok(artwork)
}

fn read_entry(path: &Path, expected_source: SourceStamp) -> io::Result<Artwork> {
    let mut encoded = persistence::read_limited(path, MAX_CACHE_ENTRY_BYTES)?;
    if encoded.len() < FIXED_HEADER_BYTES || encoded.get(..MAGIC.len()) != Some(MAGIC.as_slice()) {
        return Err(invalid_entry());
    }

    let length = read_u64(&encoded, 8)?;
    let modified_seconds = read_u64(&encoded, 16)?;
    let modified_nanos = read_u32(&encoded, 24)?;
    let mime_length = read_u32(&encoded, 28)? as usize;
    let artwork_length = read_u64(&encoded, 32)?;
    let source = SourceStamp {
        length,
        modified_seconds,
        modified_nanos,
    };
    if source != expected_source
        || mime_length == 0
        || mime_length > MAX_MIME_BYTES
        || artwork_length > MAX_CACHED_ARTWORK_BYTES as u64
    {
        return Err(invalid_entry());
    }
    let payload_start = FIXED_HEADER_BYTES
        .checked_add(mime_length)
        .ok_or_else(invalid_entry)?;
    let expected_length = (payload_start as u64)
        .checked_add(artwork_length)
        .ok_or_else(invalid_entry)?;
    if expected_length != encoded.len() as u64 {
        return Err(invalid_entry());
    }
    let mime = std::str::from_utf8(&encoded[FIXED_HEADER_BYTES..payload_start])
        .map_err(|_| invalid_entry())?
        .to_owned();
    if !mime
        .bytes()
        .all(|byte| byte.is_ascii_graphic() && byte != b';' && byte != b',')
    {
        return Err(invalid_entry());
    }
    encoded.drain(..payload_start);
    Ok(Artwork {
        mime: Some(mime),
        bytes: encoded,
    })
}

fn read_u32(bytes: &[u8], offset: usize) -> io::Result<u32> {
    let value = bytes.get(offset..offset + 4).ok_or_else(invalid_entry)?;
    Ok(u32::from_le_bytes(
        value.try_into().expect("four-byte slice"),
    ))
}

fn read_u64(bytes: &[u8], offset: usize) -> io::Result<u64> {
    let value = bytes.get(offset..offset + 8).ok_or_else(invalid_entry)?;
    Ok(u64::from_le_bytes(
        value.try_into().expect("eight-byte slice"),
    ))
}

fn invalid_entry() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid artwork cache entry")
}

fn touch(path: &Path) {
    let Ok(file) = File::options().write(true).open(path) else {
        return;
    };
    let _ = file.set_times(FileTimes::new().set_modified(SystemTime::now()));
}

fn is_cache_entry_name(name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    name.len() == 32 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        fs::{File, FileTimes},
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        time::{Duration, UNIX_EPOCH},
    };

    use super::{
        authorized_local_artwork_path, cover, cover_with, encode_entry, Cover, LocalArtworkCache,
        SourceStamp,
    };
    use retune_audio::Artwork;
    use retune_core::model::Library;
    use retune_spotify::client::{fake_client, FakeTransport, Response, SpotifyClient};
    use std::path::PathBuf;

    fn artwork(bytes: &[u8]) -> Artwork {
        Artwork {
            mime: Some("image/test".into()),
            bytes: bytes.to_vec(),
        }
    }

    fn source(dir: &std::path::Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    use super::spotify_cover;

    #[tokio::test]
    async fn overlapping_sizes_share_one_request_and_retry_failures() {
        let client = spotify_fixture();
        let (small, large) = tokio::join!(
            spotify_cover(&client, "test", 64),
            spotify_cover(&client, "test", 640)
        );
        assert_eq!(small.as_deref(), Some("a"));
        assert_eq!(large.as_deref(), Some("c"));
        assert_eq!(
            spotify_cover(&client, "test", 129).await.as_deref(),
            Some("b")
        );
        assert_eq!(
            spotify_cover(&client, "test", 900).await.as_deref(),
            Some("c")
        );
        assert_eq!(client.transport().requests().len(), 1);
        let failed = retune_spotify::client::fake_client([], "");
        assert_eq!(spotify_cover(&failed, "test", 64).await, None);
        assert_eq!(spotify_cover(&failed, "test", 300).await, None);
        assert_eq!(failed.transport().requests().len(), 2);
    }

    fn spotify_fixture(
    ) -> retune_spotify::client::SpotifyClient<retune_spotify::client::FakeTransport> {
        use retune_spotify::client::{fake_client, Response};
        let track = serde_json::json!({"uri":"spotify:track:test","name":"song","artists":[{"id":"artist","name":"artist"}],"album":{"uri":"spotify:album:a","id":"a","name":"album","images":[{"url":"a","width":64},{"url":"b","width":300},{"url":"c","width":640}]}});
        fake_client((0..3).map(|_| Response::json(200, track.clone())), "")
    }

    #[tokio::test]
    #[ignore = "release Spotify artwork resolution"]
    async fn audit_cover_spotify() {
        let client = spotify_fixture();
        let lookup = |width| spotify_cover(&client, "test", width);
        let result = tokio::join!(lookup(64), lookup(300), lookup(640));
        assert_eq!(
            result,
            (Some("a".into()), Some("b".into()), Some("c".into()))
        );
        let mut times = Vec::new();
        for _ in 0..101 {
            let start = std::time::Instant::now();
            for _ in 0..1000 {
                std::hint::black_box(lookup(300).await);
            }
            times.push(start.elapsed());
        }
        times.sort();
        eprintln!(
            "COVER spotify concurrent_requests={} 1000 hits={:?}",
            client.transport().requests().len(),
            times[50]
        );
    }

    #[test]
    fn preview_preserves_unsupported_and_invalid_data() {
        for prefix in [b"PNG".as_slice(), &[255, 216, 255]] {
            let mut bytes = prefix.to_vec();
            bytes.resize(70_000, 0);
            assert_eq!(
                LocalArtworkCache::new("unused").prepare_preview(artwork(&bytes)),
                artwork(&bytes)
            );
        }
    }

    #[test]
    fn preview_keeps_original_for_the_lightbox() {
        // Synthetic 1024x768 solid teal JPEG with a large comment segment.
        let jpg = include_bytes!("artwork/test-cover.jpg");
        let mut bytes = vec![255, 216, 255, 254, 255, 255];
        bytes.resize(6 + 65533, b' ');
        bytes.extend_from_slice(&jpg[2..]);
        let dir = tempfile::tempdir().unwrap();
        let path = source(dir.path(), "audio", b"track");
        let cache = LocalArtworkCache::new(dir.path().join("cache"));
        cache
            .get_or_load("uri", &path, |_| Ok(Some(artwork(&bytes))))
            .unwrap();
        let small = cache.read("uri", &path, 128).unwrap().unwrap();
        assert_eq!(cache.read("uri", &path, 300).unwrap().unwrap(), small);
        #[cfg(target_os = "macos")]
        {
            assert!(small.bytes.len() < bytes.len());
            cache
                .get_or_load("second", &path, |_| Ok(Some(artwork(&bytes))))
                .unwrap();
            assert_eq!(cache.read("second", &path, 128).unwrap().unwrap(), small);
            assert_eq!(cache.albums.lock().unwrap().0.len(), 1);
            assert!(
                small
                    .bytes
                    .windows(5)
                    .any(|window| window == [8, 1, 128, 2, 0]),
                "expected 512x384"
            );
            assert_eq!(small.mime.as_deref(), Some("image/jpeg"));
        }
        #[cfg(not(target_os = "macos"))]
        assert_eq!(small.bytes, bytes);
        assert_eq!(cache.read("uri", &path, 640).unwrap().unwrap().bytes, bytes);
    }

    #[test]
    #[ignore = "set RETUNE_COVER to a JPEG for release measurements"]
    fn audit_cover() {
        let bytes = fs::read(std::env::var_os("RETUNE_COVER").unwrap()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = source(dir.path(), "audio", b"stamp");
        let cache = LocalArtworkCache::new(dir.path().join("cache"));
        let original = Artwork {
            mime: Some("image/jpeg".into()),
            bytes,
        };
        cache
            .get_or_load("uri", &path, |_| Ok(Some(original.clone())))
            .unwrap();
        for (scenario, width) in [
            ("transport", 128),
            ("sidebar", 300),
            ("original", 640),
            ("same_album", 128),
            ("new_album", 128),
        ] {
            let mut samples = vec![];
            for iteration in 0..102 {
                if scenario.ends_with("_album") {
                    cache.preview.lock().unwrap().take();
                    #[cfg(target_os = "macos")]
                    if scenario == "new_album" {
                        cache.albums.lock().unwrap().0.clear();
                    }
                }
                let start = std::time::Instant::now();
                let response = cache.read("uri", &path, width).unwrap().unwrap().bytes;
                let elapsed = start.elapsed();
                if iteration == 0 {
                    eprintln!(
                        "COVER {scenario} bytes={} first={elapsed:?}",
                        response.len()
                    );
                } else {
                    samples.push(elapsed);
                }
                std::hint::black_box(response);
            }
            samples.sort();
            eprintln!(
                "COVER {scenario} p50={:?} p95={:?}",
                samples[50], samples[95]
            );
        }
    }

    #[test]
    #[ignore = "release local artwork cache writes"]
    fn audit_artwork_writes() {
        audit_writes(&[0, 1000, 5000], false, 22);
    }

    #[test]
    #[ignore = "release artwork eviction with periodic recounts"]
    fn audit_artwork_eviction() {
        audit_writes(&[100, 1000, 5000], true, 130);
    }

    fn audit_writes(counts: &[usize], full: bool, samples: usize) {
        for &count in counts {
            let dir = tempfile::tempdir().unwrap();
            let path = source(dir.path(), "source.mp3", b"audio");
            let root = dir.path().join("artwork-cache");
            fs::create_dir(&root).unwrap();
            let image = artwork(&[7; 4096]);
            let bytes = encode_entry(SourceStamp::read(&path).unwrap(), &image).unwrap();
            for i in 0..count {
                fs::write(root.join(format!("{i:032x}")), &bytes).unwrap();
            }
            let cache = if full {
                LocalArtworkCache::with_max_bytes(&root, (bytes.len() * count) as u64)
            } else {
                LocalArtworkCache::new(&root)
            };
            let mut times = vec![];
            for i in 0..samples {
                let start = std::time::Instant::now();
                let uri = format!("file:///track-{i}");
                cache
                    .get_or_load(&uri, &path, |_| Ok(Some(image.clone())))
                    .unwrap();
                times.push(start.elapsed().as_secs_f64() * 1e3);
                assert!(cache.entry_path(&uri).exists());
            }
            assert_eq!(
                fs::read_dir(root).unwrap().count(),
                if full { count } else { count + samples }
            );
            let first = times.remove(0);
            times.sort_by(f64::total_cmp);
            println!(
                "ART entries={count} first={first:.4} median={:.4} p95={:.4} mean={:.4} max={:.4}",
                times[times.len() / 2],
                times[(times.len() * 95).div_ceil(100) - 1],
                times.iter().sum::<f64>() / times.len() as f64,
                times.last().unwrap()
            );
        }
    }

    #[test]
    fn cloned_caches_share_usage_and_recount_after_directory_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = source(dir.path(), "track.mp3", b"audio");
        let root = dir.path().join("artwork-cache");
        let image = artwork(b"cover");
        let bytes = encode_entry(SourceStamp::read(&path).unwrap(), &image).unwrap();
        let cache = LocalArtworkCache::with_max_bytes(&root, bytes.len() as u64 * 3);
        let store = |cache: &LocalArtworkCache, uri: &str| {
            cache
                .get_or_load(uri, &path, |_| Ok(Some(image.clone())))
                .unwrap();
            assert!(cache.entry_path(uri).exists());
        };
        store(&cache, "one");
        store(&cache.clone(), "two");
        assert_eq!(
            cache.io_gate.lock().unwrap().as_ref().unwrap().bytes,
            bytes.len() as u64 * 2
        );
        fs::write(cache.entry_path("external"), &bytes).unwrap();
        // Force a mismatch even on filesystems with coarse timestamps.
        cache
            .io_gate
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .directory_modified = UNIX_EPOCH;
        store(&cache, "three");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
        // The next owner also honors files already on disk.
        store(
            &LocalArtworkCache::with_max_bytes(&root, bytes.len() as u64 * 3),
            "four",
        );
        assert_eq!(fs::read_dir(root).unwrap().count(), 3);
    }

    #[test]
    fn cached_hit_does_not_wait_for_unrelated_extraction() {
        use std::sync::mpsc::channel;
        let dir = tempfile::tempdir().unwrap();
        let source = source(dir.path(), "source.mp3", b"audio");
        let cache = LocalArtworkCache::new(dir.path().join("cache"));
        cache
            .get_or_load("hit", &source, |_| Ok(Some(artwork(b"hit"))))
            .unwrap();
        std::thread::scope(|scope| {
            let (started, wait) = channel();
            let (release, resume) = channel();
            let slow = cache.clone();
            let path = &source;
            scope.spawn(move || {
                slow.get_or_load("miss", path, |_| {
                    started.send(()).unwrap();
                    resume.recv_timeout(Duration::from_secs(5)).unwrap();
                    Ok(None)
                })
                .unwrap();
            });
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            let (done, result) = channel();
            let start = std::time::Instant::now();
            scope.spawn(move || {
                let hit = cache
                    .get_or_load("hit", path, |_| panic!("warm hit"))
                    .unwrap()
                    .unwrap();
                done.send(hit).unwrap();
            });
            let hit = result.recv_timeout(Duration::from_secs(2));
            release.send(()).unwrap();
            assert_eq!(hit.unwrap().bytes, b"hit");
            println!("HIT elapsed_us={}", start.elapsed().as_micros());
        });
    }

    #[test]
    fn periodic_recount_repairs_in_place_growth_after_64_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = source(dir.path(), "track.mp3", b"audio");
        let root = dir.path().join("cache");
        let image = artwork(b"cover");
        let bytes = encode_entry(SourceStamp::read(&path).unwrap(), &image).unwrap();
        let limit = 66 * bytes.len() as u64;
        let cache = LocalArtworkCache::with_max_bytes(&root, limit);
        let store = |i: usize| {
            let uri = format!("track-{i}");
            cache
                .get_or_load(&uri, &path, |_| Ok(Some(image.clone())))
                .unwrap();
            assert!(cache.entry_path(&uri).is_file());
        };
        for i in 0..64 {
            store(i);
        }
        let total = || {
            fs::read_dir(&root)
                .unwrap()
                .map(|e| e.unwrap().metadata().unwrap().len())
                .sum::<u64>()
        };
        fs::write(cache.entry_path("track-0"), bytes.repeat(4)).unwrap();
        assert!(total() > limit);
        {
            let mut budget = cache.io_gate.lock().unwrap();
            let cached = budget.as_mut().unwrap();
            assert_eq!(cached.writes, 64);
            assert!(cached.bytes + (bytes.len() as u64) < limit);
            // Isolate the periodic check even on filesystems which update
            // directory timestamps for in-place edits.
            cached.directory_modified = fs::metadata(&root).unwrap().modified().unwrap();
        }
        store(64);
        assert!(total() <= limit);
        assert_eq!(cache.io_gate.lock().unwrap().as_ref().unwrap().writes, 1);
    }

    #[test]
    fn eviction_rechecks_hits_and_reuses_the_remaining_order_for_larger_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = source(dir.path(), "track.mp3", b"audio");
        let root = dir.path().join("cache");
        fs::create_dir(&root).unwrap();
        let image = artwork(b"cover");
        let bytes = encode_entry(SourceStamp::read(&path).unwrap(), &image).unwrap();
        let limit = 4 * bytes.len() as u64;
        let cache = LocalArtworkCache::with_max_bytes(&root, limit);
        for (i, uri) in ["a", "b", "c", "d"].iter().enumerate() {
            let entry = cache.entry_path(uri);
            fs::write(&entry, &bytes).unwrap();
            File::options()
                .write(true)
                .open(entry)
                .unwrap()
                .set_times(
                    FileTimes::new()
                        .set_modified(UNIX_EPOCH + Duration::from_secs(10 + i as u64 * 10)),
                )
                .unwrap();
        }
        let store = |uri: &str, art: Artwork| {
            cache.get_or_load(uri, &path, |_| Ok(Some(art))).unwrap();
            assert!(cache.entry_path(uri).exists());
        };
        store("e", image.clone());
        assert!(!cache.entry_path("a").exists());
        // b was next in line. A hit must protect it without changing the directory.
        cache
            .get_or_load("b", &path, |_| panic!("expected a cache hit"))
            .unwrap();
        store("f", image.clone());
        assert!(cache.entry_path("b").exists());
        assert!(!cache.entry_path("c").exists());
        // Grow the next cover by one byte so it needs two evictions.
        store("g", artwork(b"larger"));
        assert!(!cache.entry_path("d").exists());
        assert_eq!(cache.io_gate.lock().unwrap().as_ref().unwrap().writes, 2);
        let total: u64 = fs::read_dir(root)
            .unwrap()
            .map(|e| e.unwrap().metadata().unwrap().len())
            .sum();
        assert_eq!(total, limit - bytes.len() as u64 + 1);
    }

    #[test]
    fn same_uri_reuses_raw_artwork_without_a_width_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = source(dir.path(), "track.mp3", b"audio source");
        let cache = LocalArtworkCache::new(dir.path().join("artwork-cache"));
        let reads = Arc::new(AtomicUsize::new(0));
        let reader = Arc::clone(&reads);
        let first = cache
            .get_or_load("file:///track.mp3", &path, move |_| {
                reader.fetch_add(1, Ordering::SeqCst);
                Ok(Some(artwork(b"raw image")))
            })
            .unwrap()
            .unwrap();
        let second = cache
            .get_or_load("file:///track.mp3", &path, |_| {
                panic!("a valid cache entry should skip extraction")
            })
            .unwrap()
            .unwrap();

        assert_eq!(reads.load(Ordering::SeqCst), 1);
        assert_eq!(first, second);
        let entry = fs::read(cache.entry_path("file:///track.mp3")).unwrap();
        assert!(entry.starts_with(b"RTNART01"));
        assert!(!entry
            .windows(b"data:image/test;base64".len())
            .any(|window| window == b"data:image/test;base64"));
    }

    #[test]
    fn previews_share_success_and_absence_but_retry_errors_and_recheck_source() {
        let dir = tempfile::tempdir().unwrap();
        let cache = LocalArtworkCache::new(dir.path());
        let path = source(dir.path(), "audio", b"1");
        assert!(cache
            .preview("a", &path, || Err("read error".into()))
            .is_err());
        assert_eq!(cache.preview("a", &path, || Ok(None)).unwrap(), None);
        assert_eq!(
            cache.clone().preview("a", &path, || panic!()).unwrap(),
            None
        );
        fs::write(&path, b"12").unwrap();
        assert!(cache
            .preview("a", &path, || {
                fs::write(&path, b"123").unwrap();
                Ok(None)
            })
            .is_err());
        let cover = Some(artwork(b"jpeg"));
        assert_eq!(
            cache.preview("a", &path, || Ok(cover.clone())).unwrap(),
            cover
        );
        assert_eq!(cache.preview("a", &path, || panic!()).unwrap(), cover);
        assert_eq!(cache.preview("b", &path, || Ok(None)).unwrap(), None);
    }

    #[test]
    fn local_artwork_errors_are_not_cached() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("oversized.mp3");
        fs::write(&source, b"audio source").unwrap();
        let cache_dir = dir.path().join("artwork-cache");
        let cache = LocalArtworkCache::new(&cache_dir);
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        for _ in 0..2 {
            let reader_reads = Arc::clone(&reads);
            let result = cache.get_or_load("file:///oversized.mp3", &source, move |_| {
                reader_reads.fetch_add(1, Ordering::SeqCst);
                Err("embedded artwork exceeds the byte limit".into())
            });
            assert!(result.is_err());
        }

        assert_eq!(reads.load(Ordering::SeqCst), 2);
        assert!(!cache_dir.exists());
    }

    #[test]
    fn source_modification_invalidates_its_entry() {
        let dir = tempfile::tempdir().unwrap();
        let path = source(dir.path(), "track.mp3", b"audio source");
        let cache = LocalArtworkCache::new(dir.path().join("artwork-cache"));
        let reads = Arc::new(AtomicUsize::new(0));
        for expected in [b"old".as_slice(), b"newer image".as_slice()] {
            let reader = Arc::clone(&reads);
            let artwork = cache
                .get_or_load("file:///track.mp3", &path, move |_| {
                    reader.fetch_add(1, Ordering::SeqCst);
                    Ok(Some(artwork(expected)))
                })
                .unwrap()
                .unwrap();
            if expected == b"old" {
                assert_eq!(artwork.bytes, b"old");
                fs::write(&path, b"changed source with a different length").unwrap();
            } else {
                assert_eq!(artwork.bytes, b"newer image");
            }
        }
        assert_eq!(reads.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn source_change_during_extraction_does_not_cache_stale_artwork() {
        let dir = tempfile::tempdir().unwrap();
        let path = source(dir.path(), "track.mp3", b"original source");
        let cache = LocalArtworkCache::new(dir.path().join("artwork-cache"));
        let first = cache
            .get_or_load("file:///track.mp3", &path, |path| {
                fs::write(path, b"replacement source with a different length").unwrap();
                Ok(Some(artwork(b"stale artwork")))
            })
            .unwrap()
            .unwrap();
        assert_eq!(first.bytes, b"stale artwork");

        let reads = Arc::new(AtomicUsize::new(0));
        let reader = Arc::clone(&reads);
        let second = cache
            .get_or_load("file:///track.mp3", &path, move |_| {
                reader.fetch_add(1, Ordering::SeqCst);
                Ok(Some(artwork(b"current artwork")))
            })
            .unwrap()
            .unwrap();

        assert_eq!(second.bytes, b"current artwork");
        assert_eq!(reads.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn corrupt_cache_entry_falls_back_to_source_reader() {
        let dir = tempfile::tempdir().unwrap();
        let path = source(dir.path(), "track.mp3", b"audio source");
        let cache = LocalArtworkCache::new(dir.path().join("artwork-cache"));
        cache
            .get_or_load("file:///track.mp3", &path, |_| Ok(Some(artwork(b"first"))))
            .unwrap();
        fs::write(cache.entry_path("file:///track.mp3"), b"broken").unwrap();
        let reads = Arc::new(AtomicUsize::new(0));
        let reader = Arc::clone(&reads);
        let result = cache
            .get_or_load("file:///track.mp3", &path, move |_| {
                reader.fetch_add(1, Ordering::SeqCst);
                Ok(Some(artwork(b"recovered")))
            })
            .unwrap()
            .unwrap();

        assert_eq!(result.bytes, b"recovered");
        assert_eq!(reads.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn unwritable_cache_falls_back_to_source_reader() {
        let dir = tempfile::tempdir().unwrap();
        let path = source(dir.path(), "track.mp3", b"audio source");
        let cache_dir = dir.path().join("artwork-cache");
        fs::write(&cache_dir, b"cache directory blocked").unwrap();
        let cache = LocalArtworkCache::new(cache_dir);
        let reads = Arc::new(AtomicUsize::new(0));

        for _ in 0..2 {
            let reader = Arc::clone(&reads);
            let result = cache
                .get_or_load("file:///track.mp3", &path, move |_| {
                    reader.fetch_add(1, Ordering::SeqCst);
                    Ok(Some(artwork(b"available despite cache error")))
                })
                .unwrap()
                .unwrap();
            assert_eq!(result.bytes, b"available despite cache error");
        }

        assert_eq!(reads.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn cache_limit_evicts_oldest_entry_and_keeps_recent_hit() {
        let dir = tempfile::tempdir().unwrap();
        let cache_dir = dir.path().join("artwork-cache");
        let first = source(dir.path(), "first.mp3", b"first source");
        let second = source(dir.path(), "second.mp3", b"second source");
        let third = source(dir.path(), "third.mp3", b"third source");
        let first_art = artwork(b"first image");
        let stamp = SourceStamp::read(&first).unwrap();
        let two_entries = (encode_entry(stamp, &first_art).unwrap().len() * 2) as u64;
        let cache = LocalArtworkCache::with_max_bytes(&cache_dir, two_entries);

        cache
            .get_or_load("file:///first.mp3", &first, |_| Ok(Some(first_art.clone())))
            .unwrap();
        cache
            .get_or_load("file:///second.mp3", &second, |_| {
                Ok(Some(artwork(b"first image")))
            })
            .unwrap();
        let first_entry = cache.entry_path("file:///first.mp3");
        let second_entry = cache.entry_path("file:///second.mp3");
        let old = UNIX_EPOCH + Duration::from_secs(1);
        File::options()
            .write(true)
            .open(&first_entry)
            .unwrap()
            .set_times(FileTimes::new().set_modified(old))
            .unwrap();
        let recent = old + Duration::from_secs(1);
        File::options()
            .write(true)
            .open(&second_entry)
            .unwrap()
            .set_times(FileTimes::new().set_modified(recent))
            .unwrap();

        cache
            .get_or_load("file:///first.mp3", &first, |_| {
                panic!("cache hit should update recency without reading source")
            })
            .unwrap();
        cache
            .get_or_load("file:///third.mp3", &third, |_| {
                Ok(Some(artwork(b"first image")))
            })
            .unwrap();

        assert!(first_entry.exists());
        assert!(!second_entry.exists());
        assert!(cache.entry_path("file:///third.mp3").exists());
        let total = fs::read_dir(&cache_dir)
            .unwrap()
            .map(|entry| entry.unwrap().metadata().unwrap().len())
            .sum::<u64>();
        assert!(total <= two_entries);
    }

    #[tokio::test]
    async fn covers_resolve_requested_sizes_from_spotify_catalog() {
        let track = serde_json::json!({
            "uri": "spotify:track:track",
            "name": "Track",
            "album": {
                "id": "album",
                "uri": "spotify:album:album",
                "name": "Album",
                "images": [
                    {"url": "large", "width": 300},
                    {"url": "small", "width": 64},
                    {"url": "tiny", "width": 63}
                ]
            }
        });
        let client = fake_client(
            [
                Response::json(200, track.clone()),
                Response::json(
                    200,
                    serde_json::json!({"uri": "spotify:track:missing", "name": "Missing"}),
                ),
            ],
            "",
        );
        let local_cache = LocalArtworkCache::new("unused");
        assert_eq!(
            cover(Some(&client), &local_cache, None, "spotify:track:track", 64)
                .await
                .unwrap(),
            Some(Cover::Url("small".into()))
        );
        assert_eq!(
            cover(Some(&client), &local_cache, None, "spotify:track:track", 64)
                .await
                .unwrap(),
            Some(Cover::Url("small".into()))
        );
        assert_eq!(
            cover(
                Some(&client),
                &local_cache,
                None,
                "spotify:track:track",
                300
            )
            .await
            .unwrap(),
            Some(Cover::Url("large".into()))
        );
        assert_eq!(
            cover(Some(&client), &local_cache, None, "spotify:album:album", 64)
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            cover(
                Some(&client),
                &local_cache,
                None,
                "spotify:track:missing",
                64
            )
            .await
            .unwrap(),
            None
        );
        assert_eq!(
            cover(
                Some(&client),
                &local_cache,
                None,
                "spotify:track:missing",
                64
            )
            .await
            .unwrap(),
            None
        );
        assert_eq!(
            cover(
                Some(&client),
                &local_cache,
                None,
                "spotify:track:../albums",
                64
            )
            .await
            .unwrap(),
            None
        );
        assert_eq!(client.transport().requests().len(), 2);
    }

    #[tokio::test]
    async fn local_track_artwork_uses_disk_cache_across_requested_sizes() {
        let dir = tempfile::tempdir().unwrap();
        let cache = LocalArtworkCache::new(dir.path().join("artwork-cache"));
        let tagged = dir.path().join("tagged.mp3");
        let tagged_fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../retune-audio/tests/fixtures/cc0-audio-tagged.mp3");
        std::fs::copy(&tagged_fixture, &tagged).unwrap();
        let uri = crate::local_files::file_uri(&tagged.canonicalize().unwrap());

        let artwork = cover(
            None::<&SpotifyClient<FakeTransport>>,
            &cache,
            Some(tagged.clone()),
            &uri,
            64,
        )
        .await
        .unwrap()
        .unwrap();
        let original = retune_audio::read_tags(&tagged_fixture)
            .unwrap()
            .artwork
            .unwrap();
        assert_eq!(artwork, Cover::Image(original));
        assert_eq!(
            cover(
                None::<&SpotifyClient<FakeTransport>>,
                &cache,
                Some(tagged.clone()),
                &uri,
                300
            )
            .await
            .unwrap(),
            Some(artwork)
        );

        let wav = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../retune-audio/tests/fixtures/cc0-audio.wav");
        assert_eq!(
            cover(
                None::<&SpotifyClient<FakeTransport>>,
                &cache,
                Some(wav.clone()),
                &crate::local_files::file_uri(&wav),
                64
            )
            .await
            .unwrap(),
            None
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn slow_local_artwork_read_does_not_block_the_async_worker() {
        let started = Arc::new(tokio::sync::Notify::new());
        let (release, released) = std::sync::mpsc::channel();
        let resolver = {
            let started = Arc::clone(&started);
            tokio::spawn(async move {
                cover_with(
                    None::<&SpotifyClient<FakeTransport>>,
                    Some(PathBuf::from("slow.mp3")),
                    "file:///slow.mp3",
                    64,
                    move |_| {
                        started.notify_one();
                        // Bounded, or a regression would hang the test.
                        released.recv_timeout(Duration::from_secs(5)).unwrap();
                        Ok(None)
                    },
                )
                .await
            })
        };
        started.notified().await;

        tokio::time::timeout(
            Duration::from_millis(100),
            tokio::time::sleep(Duration::from_millis(1)),
        )
        .await
        .expect("slow tag I/O must not block the Tokio worker");
        release.send(()).unwrap();
        assert_eq!(resolver.await.unwrap().unwrap(), None);
    }

    #[test]
    fn local_artwork_requires_membership() {
        let library = Library::new();
        assert!(authorized_local_artwork_path(&library, "file:///etc/passwd").is_err());
    }
}
