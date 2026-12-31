//! A complete, offline snapshot. Only explicitly named data can cross this
//! boundary. No entry is extracted directly into the live data directory.
use crate::{
    durable_file::{atomic_write, durable_remove, sync_parent},
    lastfm::{connection, storage},
    relink::{fingerprints, Fingerprints, FINGERPRINTS},
    settings::Settings,
    store::{
        FsOverlayStore, FsPlaylistStore, FsSettingsStore, FsSpotifyLibraryStore, OverlayStore,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Read, Write},
    path::Path,
};
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
type Files = BTreeMap<String, Vec<u8>>;
const OPTIONAL: &[&str] = &[
    FINGERPRINTS,
    "playlists.json",
    "spotify-library.json",
    "artist-genres.json",
    "retroamp.json",
    "lastfm-import.json",
    "lastfm-import-layout.json",
    "lastfm-import-matches.json",
    "lastfm-mappings.json",
    "lastfm-scrobbles.json",
    "lastfm-sync.json",
    "lastfm-deferred-saves.jsonl",
];
const CACHE: &str = "lastfm-import-cache";
const MANIFEST: &str = "manifest.json";
const PENDING: &str = "restore-pending.zip";
const APPLYING: &str = "restore-applying.zip";
const LIMIT: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Serialize, Deserialize, PartialEq)]
struct Entry {
    bytes: u64,
    sha256: String,
}
#[derive(Serialize, Deserialize)]
struct Manifest {
    version: u32,
    created: u64,
    producer: String,
    files: BTreeMap<String, Entry>,
}
fn entry(data: &[u8]) -> Entry {
    let hash = ring::digest::digest(&ring::digest::SHA256, data);
    Entry {
        bytes: data.len() as u64,
        sha256: hash.as_ref().iter().map(|b| format!("{b:02x}")).collect(),
    }
}
fn page(name: &str) -> bool {
    name == MANIFEST
        || name
            .strip_prefix("page-")
            .and_then(|n| n.strip_suffix(".json"))
            .is_some_and(|n| n.parse::<u32>().is_ok() && n.bytes().all(|b| b.is_ascii_digit()))
}
fn cache_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn allowed(name: &str) -> bool {
    matches!(name, "library.json" | "settings.json")
        || OPTIONAL.contains(&name)
        || matches!(name.split('/').collect::<Vec<_>>().as_slice(), [root,id,file] if *root == CACHE && cache_id(id) && page(file))
}
fn regular(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(true),
        Ok(_) => Err(format!("Expected a regular file at {}", path.display()).into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn cache_files(root: &Path) -> Result<Vec<String>> {
    let mut paths = Vec::new();
    let dir = root.join(CACHE);
    if dir.is_symlink() {
        return Err("Unsafe Last.fm cache directory".into());
    }
    if !dir.try_exists()? {
        return Ok(paths);
    }
    for item in fs::read_dir(dir)? {
        let item = item?;
        let id = item.file_name().to_string_lossy().into_owned();
        if !cache_id(&id) {
            continue;
        }
        if !item.file_type()?.is_dir() {
            return Err("Unsafe Last.fm cache folder".into());
        }
        for file in fs::read_dir(item.path())? {
            let file = file?;
            let name = file.file_name().to_string_lossy().into_owned();
            if page(&name) && regular(&file.path())? {
                paths.push(format!("{CACHE}/{id}/{name}"))
            }
        }
    }
    Ok(paths)
}
fn preferences(mut settings: Settings) -> Result<Vec<u8>> {
    settings.next_spotify_sync = None;
    let mut json = serde_json::to_value(settings)?;
    for key in ["repeat", "volume", "spotifyClientId"] {
        json.as_object_mut().unwrap().remove(key);
    }
    Ok(serde_json::to_vec(&json)?)
}
fn layout(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut json: serde_json::Value = serde_json::from_slice(bytes)?;
    let fields = json.as_object_mut().ok_or("Invalid Retroamp settings")?;
    fields.retain(|key, _| matches!(key.as_str(), "playlistOpen" | "lastfmOpen" | "library"));
    if let Some(library) = json["library"].as_object_mut() {
        library.retain(|key, _| matches!(key.as_str(), "open" | "tab" | "lists" | "columns"));
    }
    Ok(serde_json::to_vec(&json)?)
}

fn collect(root: &Path) -> Result<Files> {
    for journal in [
        "spotify-sync-journal.json",
        "restore-journal.json",
        "lastfm-review-transaction.json",
    ] {
        if root.join(journal).try_exists()? {
            return Err("Finish pending transactions before backing up.".into());
        }
    }
    for name in [
        "settings.json",
        "library.json",
        "library-state-0.json",
        "library-state-1.json",
    ] {
        regular(&root.join(name))?;
    }
    let mut files = Files::new();
    let library = FsOverlayStore::new(root).load()?.ok_or("Missing library")?;
    files.insert(
        "library.json".into(),
        retune_core::io::export_json(&library),
    );
    files.insert(
        "settings.json".into(),
        preferences(FsSettingsStore::new(root).load()?.unwrap_or_default())?,
    );
    for name in OPTIONAL
        .iter()
        .map(|s| s.to_string())
        .chain(cache_files(root)?)
    {
        let path = root.join(&name);
        if regular(&path)? {
            let data = fs::read(path)?;
            let data = if name == "retroamp.json" {
                layout(&data)?
            } else {
                data
            };
            files.insert(name, data);
        }
    }
    Ok(files)
}

fn encode(files: &Files) -> Result<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut manifest = Manifest {
        version: 1,
        created: crate::unix_now(),
        producer: env!("CARGO_PKG_VERSION").into(),
        files: BTreeMap::new(),
    };
    for (name, data) in files {
        zip.start_file(name, options)?;
        zip.write_all(data)?;
        manifest.files.insert(name.clone(), entry(data));
    }
    zip.start_file(MANIFEST, options)?;
    serde_json::to_writer(&mut zip, &manifest)?;
    Ok(zip.finish()?.into_inner())
}

fn unpack(bytes: &[u8]) -> Result<(Manifest, Files)> {
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    let mut files = Files::new();
    let mut remaining = LIMIT;
    for i in 0..zip.len() {
        let file = zip.by_index(i)?;
        let name = file.name()?.into_owned();
        if (!allowed(&name) && name != MANIFEST) || !file.is_file() || files.contains_key(&name) {
            return Err("Unexpected or repeated backup entry".into());
        }
        let mut data = Vec::new();
        let size = file.size();
        remaining = remaining
            .checked_sub(size)
            .ok_or("Backup exceeds the 2 GiB data limit")?;
        file.take(size + 1).read_to_end(&mut data)?;
        if data.len() as u64 != size {
            return Err("Incomplete backup entry".into());
        }
        files.insert(name, data);
    }
    let manifest: Manifest =
        serde_json::from_slice(&files.remove(MANIFEST).ok_or("Missing backup manifest")?)?;
    if manifest.version != 1
        || manifest.files.len() != files.len()
        || !files.contains_key("library.json")
        || !files.contains_key("settings.json")
    {
        return Err("Unsupported or incomplete Retune backup".into());
    }
    for (name, data) in &files {
        if manifest.files.get(name) != Some(&entry(data)) {
            return Err(format!("Backup checksum failed for {name}").into());
        }
    }
    Ok((manifest, files))
}

fn write_files(root: &Path, files: &Files) -> Result<()> {
    for (name, data) in files {
        let path = root.join(name);
        if name.starts_with("lastfm-import-cache/") {
            let parent = path.parent().unwrap();
            if root.join(CACHE).is_symlink() || parent.is_symlink() {
                return Err("Unsafe cache path".into());
            }
            fs::create_dir_all(parent)?;
            sync_parent(parent)?;
        }
        atomic_write(&path, data, Some(0o600))?;
    }
    Ok(())
}

fn validate(files: &Files) -> Result<(usize, Option<String>)> {
    let tracks = retune_core::io::import(&files["library.json"])?
        .tracks()
        .len();
    if let Some(data) = files.get(FINGERPRINTS) {
        if data.len() as u64 > crate::relink::INDEX_LIMIT {
            return Err("Local music fingerprint index too large".into());
        }
        serde_json::from_slice::<Fingerprints>(data)?;
    }
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    // These readers need a directory, but the scratch copy never survives validation.
    for (name, data) in files {
        let path = root.join(name);
        if name.starts_with("lastfm-import-cache/") {
            fs::create_dir_all(path.parent().unwrap())?;
        }
        fs::write(path, data)?;
    }
    let settings = FsSettingsStore::new(root)
        .load()?
        .ok_or("Missing settings")?;
    settings.validate()?;
    FsPlaylistStore::new(root).load()?;
    FsSpotifyLibraryStore::new(root).load()?;
    if let Some(data) = files.get("retroamp.json") {
        layout(data)?;
    }
    if let Some(data) = files.get("artist-genres.json") {
        serde_json::from_slice::<BTreeMap<String, Vec<String>>>(data)?;
    }
    let mut owner = None;
    for username in [
        storage::validate_backup(root)?,
        connection::validate_backup(root)?,
        settings.lastfm_scrobbling_profile.map(|p| p.username),
    ]
    .into_iter()
    .flatten()
    {
        if owner.as_ref().is_some_and(|known| known != &username) {
            return Err(
                "The Last.fm history, queue and profile belong to different accounts.".into(),
            );
        }
        owner = Some(username);
    }
    Ok((tracks, owner))
}

fn verified(files: Files) -> Result<Vec<u8>> {
    let bytes = encode(&files)?;
    if bytes.len() as u64 > LIMIT {
        return Err("Backup exceeds 2 GiB".into());
    }
    drop(files);
    let (_, decoded) = unpack(&bytes)?;
    validate(&decoded)?;
    Ok(bytes)
}

pub(crate) fn export(root: &Path, path: &Path) -> Result<()> {
    let target = path
        .parent()
        .ok_or("Select a backup file")?
        .canonicalize()?;
    if target.starts_with(root.canonicalize()?) {
        return Err("Choose a location outside Retune's data folder".into());
    }
    // Two identical collections give a common instant between reads. Transactions
    // spanning files also leave a journal, rejected by collect and validate.
    let mut files = collect(root)?;
    if files != collect(root)? {
        return Err("Retune data changed during backup. Please retry when sync finishes.".into());
    }
    // Hash audio only once, outside the two snapshot reads. Never open paths
    // from an incoming archive during validation or restore.
    let previous = files
        .remove(FINGERPRINTS)
        .map(|data| serde_json::from_slice::<Fingerprints>(&data))
        .transpose()?
        .unwrap_or_default();
    let hashes = fingerprints(&retune_core::io::import(&files["library.json"])?, &previous);
    if !hashes.is_empty() {
        files.insert(FINGERPRINTS.into(), serde_json::to_vec(&hashes)?);
    }
    atomic_write(path, &verified(files)?, Some(0o600))?;
    Ok(())
}

pub struct FullRestore {
    bytes: Vec<u8>,
    pub tracks: usize,
    pub date: String,
    pub lastfm: Option<String>,
}
impl FullRestore {
    pub fn account_label(&self) -> String {
        self.lastfm
            .as_ref()
            .map(|name| format!(" · Last.fm ({name})"))
            .unwrap_or_default()
    }
    pub(crate) fn read(path: &Path) -> Result<Self> {
        let bytes = crate::durable_file::read_limited(path, LIMIT)?;
        let (manifest, files) = unpack(&bytes)?;
        let (tracks, lastfm) = validate(&files)?;
        let date = chrono::DateTime::from_timestamp(manifest.created as i64, 0)
            .ok_or("Invalid backup date")?
            .format("%Y-%m-%d")
            .to_string();
        Ok(Self {
            bytes,
            tracks,
            date,
            lastfm,
        })
    }
    pub(crate) fn stage(self, root: &Path) -> Result<()> {
        if root.join(PENDING).try_exists()? || root.join(APPLYING).try_exists()? {
            return Err("Restart Retune to finish the previous restore".into());
        }
        let pending = root.join(PENDING);
        if let Err(error) = atomic_write(&pending, &self.bytes, Some(0o600)) {
            // A failed directory sync can follow a successful rename. If the
            // confirmed bytes are visible, tell the caller to quit as usual.
            if !matches!(crate::durable_file::read_limited(&pending, LIMIT), Ok(data) if data == self.bytes)
            {
                durable_remove(&pending)?;
                return Err(error.into());
            }
            if let Err(e) = sync_parent(&pending) {
                log::warn!("Restore staged but directory sync failed: {e}");
            }
        }
        Ok(())
    }
}

// The old player has drained and released the folder. No importer, playback
// worker or provider can publish while we replace the snapshot. Rename only
// after the safety copy is durable; interrupted applications replay the ZIP.
pub(crate) fn recover(root: &Path) -> Result<bool> {
    let result = apply(root);
    // Before the applying rename nothing has changed. Do not trap the user
    // in a startup loop if the safety copy fails or a staged file is damaged.
    if result.is_err() && !root.join(APPLYING).try_exists()? && regular(&root.join(PENDING))? {
        durable_remove(&root.join(PENDING))?;
    }
    result
}

// Frontend selection runs before startup takes the directory lock.
pub(crate) fn staged_setting(root: &Path, key: &str) -> Option<String> {
    for name in [APPLYING, PENDING] {
        let Ok(file) = fs::File::open(root.join(name)) else {
            continue;
        };
        let mut zip = ZipArchive::new(file).ok()?;
        let settings = zip.by_name("settings.json").ok()?;
        let json: serde_json::Value =
            serde_json::from_reader(settings.take(4 * 1024 * 1024)).ok()?;
        return Some(
            json.get(key)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_owned(),
        );
    }
    None
}

fn apply(root: &Path) -> Result<bool> {
    let pending = root.join(PENDING);
    let applying = root.join(APPLYING);
    let resume = regular(&applying)?;
    if !resume && !regular(&pending)? {
        return Ok(false);
    }
    let read_archive = |path: &Path| -> Result<_> {
        let bytes = crate::durable_file::read_limited(path, LIMIT)?;
        let (_, files) = unpack(&bytes)?;
        Ok((ring::digest::digest(&ring::digest::SHA256, &bytes), files))
    };
    let (digest, mut files) = read_archive(if resume { &applying } else { &pending })?;
    let (_, owner) = validate(&files)?;
    if !resume {
        // Keep only the validated identity while creating the safety copy.
        drop(files);
        let backup = verified(collect(root)?)?;
        let safety = root.join(format!(
            "before-restore-{}-{}.zip",
            crate::unix_now(),
            rand::random::<u32>()
        ));
        atomic_write(&safety, &backup, Some(0o600))?;
        drop(backup);
        let (reopened, incoming) = read_archive(&pending)?;
        if digest.as_ref() != reopened.as_ref() {
            return Err("Staged backup changed during restore".into());
        }
        files = incoming;
        fs::rename(&pending, &applying)?;
        sync_parent(&applying)?;
    }
    let current = FsSettingsStore::new(root).load()?.unwrap_or_default();
    let mut settings: Settings = serde_json::from_slice(&files["settings.json"])?;
    settings.normalize();
    // A standalone export has no state slot. Never accept a supplied slot pointer.
    files.insert(
        "library.json".into(),
        retune_core::io::export_json(&retune_core::io::import(&files["library.json"])?),
    );
    settings.spotify_client_id = current.spotify_client_id;
    settings.volume = current.volume;
    settings.repeat = current.repeat;
    settings.next_spotify_sync = None;
    files.insert("settings.json".into(), serde_json::to_vec(&settings)?);
    if let Some(data) = files.get_mut("retroamp.json") {
        *data = layout(data)?
    }
    for name in OPTIONAL
        .iter()
        .map(|s| s.to_string())
        .chain(cache_files(root)?)
    {
        if !files.contains_key(&name) {
            durable_remove(&root.join(name))?;
        }
    }
    for name in [
        "library-state-0.json",
        "library-state-1.json",
        "lastfm-import-summary.cache",
        "lastfm-import-clusters.cache",
        "handover.json",
        "lastfm-pending-token.json",
    ] {
        durable_remove(&root.join(name))?;
    }
    // JSON null still suppresses the destination session until explicit sign-in.
    atomic_write(
        &root.join("restored-lastfm.json"),
        &serde_json::to_vec(&owner)?,
        Some(0o600),
    )?;
    write_files(root, &files)?;
    durable_remove(&applying)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        lastfm::review::model::{ImportPhase, LastFmImportSessionV2},
        startup::{load, FirstLibrary},
    };

    #[test]
    fn no_provider_restore_replaces_stale_state_preserves_volume_and_excludes_secrets() -> Result<()>
    {
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("source");
        let dest = tmp.path().join("dest");
        let path = tmp.path().join("music.zip");
        let original = load(&source, FirstLibrary::Demo)?.library;
        let settings = Settings {
            volume: 12,
            spotify_client_id: "source-client".into(),
            play_threshold_percent: 75,
            language: Some("fr".into()),
            ..Default::default()
        };
        FsSettingsStore::new(&source).save(&settings)?;
        fs::write(source.join("dev-tokens.json"), b"secret")?;
        fs::write(source.join("song.mp3"), b"audio")?;
        fs::write(
            source.join("retroamp.json"),
            br#"{"places":{},"library":{"open":true,"width":80}}"#,
        )?;
        export(&source, &path)?;
        let (_, mut files) = unpack(&fs::read(&path)?)?;
        assert!(!files.contains_key(FINGERPRINTS));
        assert!(!files.contains_key("dev-tokens.json") && !files.contains_key("song.mp3"));
        assert!(!String::from_utf8_lossy(&files["settings.json"]).contains("\"volume\""));
        assert_eq!(files["retroamp.json"], br#"{"library":{"open":true}}"#);
        let mut legacy: serde_json::Value = serde_json::from_slice(&files["settings.json"])?;
        assert!(legacy.get("spotifyClientId").is_none());
        legacy["spotifyClientId"] = "foreign-client".into();
        files.insert("settings.json".into(), serde_json::to_vec(&legacy)?);
        fs::write(&path, encode(&files)?)?;
        let backup = FullRestore::read(&path)?;
        assert!(backup.lastfm.is_none());
        drop(load(&dest, FirstLibrary::Empty)?);
        fs::write(dest.join(FINGERPRINTS), b"{}")?;
        FsSettingsStore::new(&dest).save(&Settings {
            volume: 33,
            spotify_client_id: "destination-client".into(),
            ..Default::default()
        })?;
        storage::ImportSessionStore::new(&dest).save(&LastFmImportSessionV2::new(
            "someone".into(),
            "account".into(),
            500,
        ))?;
        backup.stage(&dest)?;
        let restored = load(&dest, FirstLibrary::Empty)?;
        assert_eq!(restored.library, original);
        assert!(!dest.join(FINGERPRINTS).exists());
        assert_eq!(restored.settings.volume, 33);
        assert_eq!(restored.settings.spotify_client_id, "destination-client");
        assert_eq!(fs::read(dest.join("restored-lastfm.json"))?, b"null");
        assert_eq!(restored.settings.play_threshold_percent, 75);
        assert!(!dest.join("lastfm-import.json").exists());
        assert!(fs::read_dir(&dest)?.flatten().any(|f| f
            .file_name()
            .to_string_lossy()
            .starts_with("before-restore-")));
        Ok(())
    }

    #[test]
    fn parent_sync_failure_still_reports_visible_restore_as_staged() -> Result<()> {
        use crate::durable_file::{fail_next_atomic_write, FailureStage};
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("source");
        let dest = tmp.path().join("dest");
        let archive = tmp.path().join("music.zip");
        let expected = load(&source, FirstLibrary::Demo)?.library;
        drop(load(&dest, FirstLibrary::Empty)?);
        export(&source, &archive)?;
        fail_next_atomic_write(&dest.join(PENDING), FailureStage::ParentSync);
        FullRestore::read(&archive)?.stage(&dest)?;
        assert_eq!(load(&dest, FirstLibrary::Empty)?.library, expected);
        assert!(!dest.join(PENDING).exists());
        Ok(())
    }

    #[test]
    fn dormant_mappings_do_not_bind_restore_but_conflicting_work_is_rejected() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        drop(load(root, FirstLibrary::Demo)?);
        let mappings = storage::MappingsStore::new(root);
        let mut saved = mappings.load()?;
        saved.lastfm_username = Some("old".into());
        saved.dormant = true;
        mappings.save(&saved)?;
        assert_eq!(validate(&collect(root)?)?.1, None);
        let mut session = LastFmImportSessionV2::new("listener".into(), "spotify".into(), 500);
        session.phase = ImportPhase::Review;
        storage::ImportSessionStore::new(root).save(&session)?;
        assert_eq!(validate(&collect(root)?)?.1.as_deref(), Some("listener"));
        let path = root.join("mixed.zip");
        let mixed = || -> Result<()> {
            fs::write(&path, encode(&collect(root)?)?)?;
            assert!(FullRestore::read(&path).is_err());
            Ok(())
        };
        saved.dormant = false;
        mappings.save(&saved)?;
        mixed()?;
        saved.dormant = true;
        mappings.save(&saved)?;
        FsSettingsStore::new(root).save(&Settings {
            lastfm_scrobbling_profile: Some(crate::settings::LastFmScrobblingProfile {
                username: "other".into(),
                started_at: 500,
            }),
            ..Default::default()
        })?;
        mixed()?;
        FsSettingsStore::new(root).save(&Settings::default())?;
        storage::IncrementalStore::new(root).save(&storage::model::LastFmSyncState {
            version: 1,
            lastfm_username: Some("other".into()),
            ..Default::default()
        })?;
        mixed()
    }

    #[test]
    fn replay_after_interruption_preserves_review_and_incremental_state() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        drop(load(root, FirstLibrary::Demo)?);
        let mut session = LastFmImportSessionV2::new("listener".into(), "spotify".into(), 500);
        session.phase = ImportPhase::Review;
        session.archived_source_ids.insert("previous".into());
        storage::ImportSessionStore::new(root).save(&session)?;
        let sync = storage::model::LastFmSyncState {
            version: 1,
            lastfm_username: Some("listener".into()),
            synced_through: Some(510),
            ..Default::default()
        };
        storage::IncrementalStore::new(root).save(&sync)?;
        let files = collect(root)?;
        fs::write(root.join(APPLYING), verified(files.clone())?)?;
        fs::remove_file(root.join("lastfm-import.json"))?;
        recover(root)?;
        assert_eq!(collect(root)?, files);
        assert_eq!(
            fs::read_to_string(root.join("restored-lastfm.json"))?,
            r#""listener""#
        );
        assert!(!root.join(APPLYING).exists());
        Ok(())
    }

    #[test]
    fn incomplete_download_requires_its_acknowledged_pages() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        drop(load(root, FirstLibrary::Empty)?);
        let mut session = LastFmImportSessionV2::new("listener".into(), "spotify".into(), 500);
        session.total_pages = Some(2);
        session.downloaded_pages = 1;
        let store = storage::ImportSessionStore::new(root);
        store.write_page(
            &session,
            &crate::lastfm::history::ParsedRecentTracksPage {
                page: 2,
                total_pages: Some(2),
                ..Default::default()
            },
        )?;
        store.save(&session)?;
        let files = collect(root)?;
        let (_, mut restored) = unpack(&verified(files.clone())?)?;
        assert_eq!(restored, files);
        restored.remove(&format!("{CACHE}/{}/page-2.json", session.cache_id));
        assert!(validate(&restored).is_err());
        Ok(())
    }

    #[test]
    fn reject_unlisted_paths_and_damaged_archives() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        drop(load(tmp.path(), FirstLibrary::Demo)?);
        let mut files = collect(tmp.path())?;
        let mut bytes = encode(&files)?;
        bytes.truncate(bytes.len() / 2);
        assert!(unpack(&bytes).is_err());
        for path in [
            "../settings.json",
            "tokens.enc",
            "lastfm-import-cache/../manifest.json",
            "lastfm-import-cache/abc/../../tokens.enc",
        ] {
            files.insert(path.into(), vec![]);
            assert!(unpack(&encode(&files)?).is_err());
            files.remove(path);
        }
        Ok(())
    }

    #[test]
    #[ignore = "Set RETUNE_BACKUP_FIXTURE to a copy of a closed data directory"]
    fn copied_profile_round_trip() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var_os("RETUNE_BACKUP_FIXTURE").unwrap());
        let tmp = tempfile::tempdir()?;
        let dest = tmp.path().join("fresh");
        let zip = tmp.path().join("archive.zip");
        export(&root, &zip)?;
        let backup = FullRestore::read(&zip)?;
        drop(load(&dest, FirstLibrary::Empty)?);
        backup.stage(&dest)?;
        drop(load(&dest, FirstLibrary::Empty)?);
        let mut before = collect(&root)?;
        // The export refreshes the index if the source was itself relinked.
        let (_, archived) = unpack(&fs::read(&zip)?)?;
        before.remove(FINGERPRINTS);
        let after = collect(&dest)?;
        assert_eq!(after.get(FINGERPRINTS), archived.get(FINGERPRINTS));
        for (name, data) in &before {
            assert!(after.get(name) == Some(data), "Changed {name}");
        }
        eprintln!(
            "{} components verified, {} compressed bytes",
            before.len(),
            fs::metadata(zip)?.len()
        );
        Ok(())
    }
}
