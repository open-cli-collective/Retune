use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, BufWriter, Write},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use super::{
    model::{CachedRawPage, LastFmSyncState, RawCacheManifest},
    repair, LASTFM_MAPPINGS_VERSION, LASTFM_SYNC_VERSION, SESSION_VERSION,
};
use crate::lastfm::{
    history::ParsedRecentTracksPage,
    review::{
        model::{
            ImportDefaults, ImportPhase, LastFmImportSessionV2, MatchResult, ParsedScrobble,
            PersistedLastFmMappings,
        },
        snapshot_cache_id,
    },
};

use crate::durable_file::{durable_remove, sync_parent};

use crate::lastfm::layout::{ReviewDrafts, ReviewLayout};

mod deferred;
mod match_journal;
use crate::lastfm::match_records::{Decoded, Records};
pub use deferred::{DeferredQueue, DeferredSaves};
use match_journal::{MatchFile, MatchJournal};

// Larger overlays fold into a full checkpoint, which has no size limit.
const COMPACT_LAYOUT_BYTES: usize = 16 * 1024 * 1024;
const CHECKPOINT_PREFIX: &[u8] = b"{\"reviewCheckpoint\":\"";

#[derive(serde::Serialize, serde::Deserialize)]
struct StoredLayout<T, M = Decoded> {
    checkpoint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    compacted: Option<MatchFile<M>>,
    layout: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    drafts: Option<ReviewDrafts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    matches: Option<M>,
}

#[derive(Clone, PartialEq)]
enum Overlay {
    Base,
    Structure,
    Drafts,
    Matches(BTreeSet<String>),
    Journal(MatchJournal),
}

#[derive(Clone)]
struct Checkpoint {
    id: u128,
    overlay: Overlay,
}

fn fits(base: u64, size: usize) -> bool {
    size <= COMPACT_LAYOUT_BYTES && (size as u64) < base
}

/// Why the newest review edits could not be used.
enum Edits {
    /// The disk failed.
    Unread(String),
    /// What the layout contains.
    Bad(String),
}

fn restore_matches(
    session: &mut LastFmImportSessionV2,
    results: Vec<MatchResult>,
) -> Result<BTreeSet<String>, String> {
    use crate::lastfm::review::{review_batches_for_read, review_phase_allowed};
    const INVALID: &str = "Invalid Last.fm match overlay.";
    if results.is_empty()
        || !review_phase_allowed(session.phase)
        || session.spotify_account_id.is_none()
    {
        return Err(INVALID.into());
    }
    let mut keys = BTreeSet::new();
    let batches = review_batches_for_read(session);
    let mut remaining: std::collections::HashMap<_, _> = results
        .iter()
        .map(|result| (result.source_id.as_str(), result))
        .collect();
    if remaining.len() != results.len() {
        return Err(INVALID.into());
    }
    for batch in batches.iter() {
        for id in &batch.source_ids {
            if let Some(result) = remaining.remove(id.as_str()) {
                if session.collection_album_matches.contains_key(&batch.page)
                    && result.includes_release()
                {
                    return Err(INVALID.into());
                }
            }
        }
        if remaining.is_empty() {
            break;
        }
    }
    if !remaining.is_empty() {
        return Err(INVALID.into());
    }
    drop(batches);
    for result in results {
        keys.insert(result.source_id.clone());
        session.matches.insert(result.source_id.clone(), result);
    }
    Ok(keys)
}

// The checkpoint tag is an extra V2 field at a fixed offset, so writers
// can check identity without reading the entire session. Untagged V2 files
// get a full checkpoint on their next structural save.
fn checkpoint_id(bytes: &[u8]) -> Option<u128> {
    let header = bytes.strip_prefix(CHECKPOINT_PREFIX)?;
    let digits = std::str::from_utf8(header.get(..32)?).ok()?;
    u128::from_str_radix(digits, 16).ok()
}

fn stream_checkpoint(
    file: &mut fs::File,
    session: &LastFmImportSessionV2,
    id: u128,
) -> io::Result<()> {
    #[derive(serde::Serialize)]
    struct Tagged<'a> {
        #[serde(rename = "reviewCheckpoint")]
        id: String,
        #[serde(flatten)]
        session: &'a LastFmImportSessionV2,
    }
    let mut out = BufWriter::with_capacity(128 * 1024, file);
    serde_json::to_writer(
        &mut out,
        &Tagged {
            id: format!("{id:032x}"),
            session,
        },
    )?;
    out.flush()
}

pub type ReviewTransaction = crate::lastfm::ReviewTransaction<
    LastFmImportSessionV2,
    LastFmSyncState,
    PersistedLastFmMappings,
>;

#[derive(Clone)]
pub struct ImportStorage {
    pub journal: ReviewTransactionStore,
    pub sessions: ImportSessionStore,
    pub sync: IncrementalStore,
    pub mappings: MappingsStore,
}

type Json = Box<serde_json::value::RawValue>;
type EncodedReview = crate::lastfm::ReviewTransaction<Json, Json, Json>;

fn encode_review(record: &ReviewTransaction) -> Result<EncodedReview, String> {
    let session = record
        .session
        .as_ref()
        .map(ImportSessionStore::encode)
        .transpose()?;
    let mappings = MappingsStore::encode(&record.mappings)?;
    Ok(match &record.sync_state {
        Some(sync) => EncodedReview::migration(session, IncrementalStore::encode(sync)?, mappings),
        None => EncodedReview::new(session, mappings),
    })
}

impl ImportStorage {
    pub fn commit(&self, transaction: &ReviewTransaction) -> Result<(), String> {
        encode_review(transaction)?.commit(self)
    }
}

impl crate::lastfm::ReviewStore<Json, Json, Json> for ImportStorage {
    fn begin(&self, transaction: &EncodedReview) -> Result<(), String> {
        self.journal.save_encoded(transaction)
    }
    fn save_session(&self, session: &Json) -> Result<(), String> {
        self.sessions.write_encoded(session.get().as_bytes())
    }
    fn save_sync(&self, sync: &Json) -> Result<(), String> {
        self.sync.write_encoded(sync.get().as_bytes())
    }
    fn save_mappings(&self, mappings: &Json) -> Result<(), String> {
        self.mappings.write_encoded(mappings.get().as_bytes())
    }
    fn clear(&self) -> Result<(), String> {
        self.journal.clear()
    }
}

#[derive(Clone)]
pub struct ReviewTransactionStore {
    path: PathBuf,
    #[cfg(test)]
    recovery_hook:
        std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<crate::durable_file::SaveHook>>>>,
}

#[derive(Clone)]
pub struct ImportSessionStore {
    summary_id: std::sync::Arc<std::sync::Mutex<Option<u64>>>,
    checkpoint: std::sync::Arc<std::sync::Mutex<Option<Checkpoint>>>,
    pub(super) path: PathBuf,
    pub(super) cache_root: PathBuf,
    #[cfg(test)]
    fail_overlay_sync: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(test)]
    save_hook:
        std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<crate::durable_file::SaveHook>>>>,
    #[cfg(test)]
    quarantine_hook:
        std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<crate::durable_file::SaveHook>>>>,
}

#[derive(Clone)]
pub struct IncrementalStore {
    path: PathBuf,
    #[cfg(test)]
    save_hook:
        std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<crate::durable_file::SaveHook>>>>,
}

#[derive(Clone)]
pub struct MappingsStore {
    path: PathBuf,
    #[cfg(test)]
    save_hook:
        std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<crate::durable_file::SaveHook>>>>,
}

impl ReviewTransactionStore {
    pub fn new(app_data_dir: impl AsRef<Path>) -> Self {
        Self {
            path: app_data_dir.as_ref().join("lastfm-review-transaction.json"),
            #[cfg(test)]
            recovery_hook: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }

    #[cfg(test)]
    pub fn arm_recovery(&self, hook: std::sync::Arc<crate::durable_file::SaveHook>) {
        *self.recovery_hook.lock().unwrap() = Some(hook);
    }

    #[cfg(test)]
    pub fn save(&self, transaction: &ReviewTransaction) -> Result<(), String> {
        self.save_encoded(&encode_review(transaction)?)
    }

    fn save_encoded(&self, transaction: &EncodedReview) -> Result<(), String> {
        // Stream the envelope around the already serialized components. Never
        // allocate a second session-sized buffer or publish an unreadable record.
        crate::durable_file::atomic_write_stream(&self.path, Some(0o600), |file| {
            let mut writer = BufWriter::new(file);
            serde_json::to_writer(&mut writer, transaction)?;
            writer.flush()
        })
        .map_err(|error| format!("Could not save the Last.fm review transaction: {error}"))
    }

    fn load(&self) -> Result<Option<ReviewTransaction>, String> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("Could not read the Last.fm review transaction.".into()),
        };
        let transaction: ReviewTransaction = serde_json::from_slice(&bytes)
            .map_err(|_| "Could not read the Last.fm review transaction.".to_string())?;
        if !transaction.supported() {
            return Err("The Last.fm review transaction version is unsupported.".into());
        }
        Ok(Some(transaction))
    }

    pub fn clear(&self) -> Result<(), String> {
        durable_remove(&self.path)
            .map_err(|_| "Could not finish the Last.fm review transaction.".to_string())
    }

    pub fn sync_parent(&self) -> Result<(), String> {
        match sync_parent(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("Could not finish the Last.fm review transaction.".into()),
        }
    }

    pub fn recover(
        &self,
        sessions: &ImportSessionStore,
        sync: &IncrementalStore,
        mappings: &MappingsStore,
    ) -> Result<Option<ReviewTransaction>, String> {
        let Some(transaction) = self.load()? else {
            return Ok(None);
        };
        encode_review(&transaction)?.replay(&ImportStorage {
            journal: self.clone(),
            sessions: sessions.clone(),
            sync: sync.clone(),
            mappings: mappings.clone(),
        })?;
        #[cfg(test)]
        if let Some(hook) = self.recovery_hook.lock().unwrap().take() {
            hook.pause().map_err(|error| error.to_string())?;
        }
        Ok(Some(transaction))
    }
}

fn quarantine_file(path: &Path, description: &str) -> Result<PathBuf, String> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "persistence".into());
    let target = path.with_file_name(format!("{file_name}.quarantine-{stamp}"));
    fs::rename(path, &target)
        .map(|_| target)
        .map_err(|_| format!("Could not quarantine {description}."))
}

/// Keep the file as it was before a repair rewrites it.
fn keep_original(path: &Path, description: &str) -> Result<PathBuf, String> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let copy = path.with_file_name(format!("{name}.before-repair-{stamp}"));
    fs::copy(path, &copy)
        .map(|_| copy)
        .map_err(|error| format!("Could not copy {description} before repairing it: {error}"))
}

/// Leaves out a file with bad review edits, and only that.
fn set_edits_aside(path: &Path, reason: &str, problems: &mut Vec<String>) -> Result<(), String> {
    const LEFT_OUT: &str =
        "Retune could not read the latest Last.fm review edits and kept the rest.";
    let kept = keep_original(path, "the latest Last.fm review edits")?;
    log::error!(
        "Left out the latest Last.fm review edits: {reason}; they are kept at {}",
        kept.display()
    );
    durable_remove(path)
        .map_err(|error| format!("Could not set aside the latest Last.fm review edits: {error}"))?;
    if !problems.iter().any(|problem| problem == LEFT_OUT) {
        problems.push(LEFT_OUT.into());
    }
    Ok(())
}

fn repaired(path: &Path, description: &str, lost: &repair::Lost) -> Result<Option<String>, String> {
    let Some(summary) = lost.summary() else {
        return Ok(None);
    };
    let copy = keep_original(path, description)?;
    log::warn!(
        "Repaired {description}: left out {summary} and kept the rest; the original is at {}",
        copy.display()
    );
    Ok(Some(format!(
        "Retune could not read part of {description} ({summary}) and kept the rest."
    )))
}

fn set_aside(path: &Path, description: &str, reason: &str) -> Result<String, String> {
    let kept = quarantine_file(path, description)?;
    log::error!(
        "Could not read or repair {description}: {reason}; the file is kept at {}",
        kept.display()
    );
    Ok(format!(
        "Retune could not read {description} and started a new one. The old file is kept as {}.",
        kept.file_name().unwrap_or_default().to_string_lossy()
    ))
}

fn validate_cache_id(cache_id: &str) -> Result<(), String> {
    let mut components = Path::new(cache_id).components();
    if matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none() {
        Ok(())
    } else {
        Err("The Last.fm import cache ID is invalid.".into())
    }
}

fn reject_symlink(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err("The Last.fm import cache contains an unsafe symbolic link.".into())
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("Could not inspect the Last.fm import cache path.".into()),
    }
}

fn validate_snapshot_cache_id(session: &LastFmImportSessionV2) -> Result<(), String> {
    validate_cache_id(&session.cache_id)?;
    if session.cache_id == snapshot_cache_id(&session.lastfm_username, session.history_to) {
        Ok(())
    } else {
        Err("The Last.fm import cache ID does not match its session.".into())
    }
}

fn validate_incremental_cache_id(state: &LastFmSyncState) -> Result<(), String> {
    let Some(range) = state.active.as_ref() else {
        return Ok(());
    };
    let username = state
        .lastfm_username
        .as_deref()
        .ok_or_else(|| "The Last.fm incremental cache has no account owner.".to_string())?;
    validate_cache_id(&range.cache_id)?;
    if range.cache_id == incremental_cache_id(username, range.from, range.to) {
        Ok(())
    } else {
        Err("The Last.fm incremental cache ID does not match its range.".into())
    }
}

impl IncrementalStore {
    pub fn new(app_data_dir: impl AsRef<Path>) -> Self {
        Self {
            path: app_data_dir.as_ref().join("lastfm-sync.json"),
            #[cfg(test)]
            save_hook: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }

    #[cfg(test)]
    pub fn arm_save(&self, hook: std::sync::Arc<crate::durable_file::SaveHook>) {
        *self.save_hook.lock().unwrap() = Some(hook);
    }

    pub(super) fn directory(&self) -> &Path {
        self.path.parent().expect("sync state is a file")
    }

    #[cfg(test)]
    pub fn load(&self) -> Result<LastFmSyncState, String> {
        self.load_reporting(&mut Vec::new())
    }

    /// Load the file, repairing what it can. Adds a message for the user for
    /// anything that could not be kept.
    pub fn load_reporting(&self, problems: &mut Vec<String>) -> Result<LastFmSyncState, String> {
        self.read_sync(problems, false)
    }

    pub(super) fn read_sync(
        &self,
        problems: &mut Vec<String>,
        strict: bool,
    ) -> Result<LastFmSyncState, String> {
        const NAME: &str = "the Last.fm sync state";
        let fresh = || LastFmSyncState {
            version: LASTFM_SYNC_VERSION,
            ..LastFmSyncState::default()
        };
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(fresh());
            }
            Err(error) => return Err(format!("Could not read {NAME}: {error}")),
        };
        let mut state = match serde_json::from_slice::<LastFmSyncState>(&bytes) {
            Ok(state) if state.version == LASTFM_SYNC_VERSION => state,
            _ => match repair::sync_state(&bytes) {
                Ok((state, lost)) => {
                    problems.extend(repaired(&self.path, NAME, &lost)?);
                    self.save(&state)?;
                    state
                }
                Err(reason) => {
                    problems.push(set_aside(&self.path, NAME, &reason)?);
                    return Ok(fresh());
                }
            },
        };
        if let Err(reason) = validate_incremental_cache_id(&state) {
            if strict {
                return Err(reason);
            }
            // The next sync asks for the same plays again from `synced_through`.
            log::warn!("Restarting the unfinished Last.fm sync: {reason}");
            state.active = None;
        }
        Ok(state)
    }

    fn encode(state: &LastFmSyncState) -> Result<Json, String> {
        validate_incremental_cache_id(state)?;
        let bytes = serde_json::value::to_raw_value(state)
            .map_err(|_| "Could not serialize Last.fm incremental sync state.".to_string())?;
        Ok(bytes)
    }

    pub fn save(&self, state: &LastFmSyncState) -> Result<(), String> {
        self.write_encoded(Self::encode(state)?.get().as_bytes())
    }
    fn write_encoded(&self, bytes: &[u8]) -> Result<(), String> {
        #[cfg(test)]
        if let Some(hook) = self.save_hook.lock().unwrap().take() {
            hook.pause().map_err(|error| error.to_string())?;
        }

        crate::durable_file::atomic_write(&self.path, bytes, Some(0o600))
            .map_err(|_| "Could not save Last.fm incremental sync state.".to_string())
    }
}

impl MappingsStore {
    pub fn new(app_data_dir: impl AsRef<Path>) -> Self {
        Self {
            path: app_data_dir.as_ref().join("lastfm-mappings.json"),
            #[cfg(test)]
            save_hook: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }

    #[cfg(test)]
    pub fn arm_save(&self, hook: std::sync::Arc<crate::durable_file::SaveHook>) {
        *self.save_hook.lock().unwrap() = Some(hook);
    }

    #[cfg(test)]
    pub fn load(&self) -> Result<PersistedLastFmMappings, String> {
        self.load_reporting(&mut Vec::new())
    }

    /// Load the file, repairing what it can. Adds a message for the user for
    /// anything that could not be kept.
    pub fn load_reporting(
        &self,
        problems: &mut Vec<String>,
    ) -> Result<PersistedLastFmMappings, String> {
        const NAME: &str = "your saved Last.fm matches";
        let fresh = || PersistedLastFmMappings {
            version: LASTFM_MAPPINGS_VERSION,
            ..PersistedLastFmMappings::default()
        };
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(fresh());
            }
            Err(error) => return Err(format!("Could not read {NAME}: {error}")),
        };
        match serde_json::from_slice::<PersistedLastFmMappings>(&bytes) {
            Ok(mappings) if mappings.version == LASTFM_MAPPINGS_VERSION => Ok(mappings),
            _ => match repair::mappings(&bytes) {
                Ok((mappings, lost)) => {
                    problems.extend(repaired(&self.path, NAME, &lost)?);
                    self.save(&mappings)?;
                    Ok(mappings)
                }
                Err(reason) => {
                    problems.push(set_aside(&self.path, NAME, &reason)?);
                    Ok(fresh())
                }
            },
        }
    }

    fn encode(mappings: &PersistedLastFmMappings) -> Result<Json, String> {
        let bytes = serde_json::value::to_raw_value(mappings)
            .map_err(|_| "Could not serialize Last.fm mappings.".to_string())?;
        Ok(bytes)
    }

    pub fn save(&self, mappings: &PersistedLastFmMappings) -> Result<(), String> {
        self.write_encoded(Self::encode(mappings)?.get().as_bytes())
    }
    fn write_encoded(&self, bytes: &[u8]) -> Result<(), String> {
        #[cfg(test)]
        if let Some(hook) = self.save_hook.lock().unwrap().take() {
            hook.pause().map_err(|error| error.to_string())?;
        }
        crate::durable_file::atomic_write(&self.path, bytes, Some(0o600))
            .map_err(|_| "Could not save Last.fm mappings.".to_string())
    }
}

pub fn normalize_restored_mappings(
    imported: PersistedLastFmMappings,
) -> Result<PersistedLastFmMappings, String> {
    if imported.version != LASTFM_MAPPINGS_VERSION {
        return Err("The Last.fm mappings version is unsupported.".into());
    }
    let normalized = PersistedLastFmMappings {
        version: LASTFM_MAPPINGS_VERSION,
        lastfm_username: imported.lastfm_username,
        spotify_account_id: imported.spotify_account_id,
        dormant: true,
        mappings: imported.mappings,
    };
    MappingsStore::encode(&normalized)?;
    Ok(normalized)
}

pub fn load_mappings_for_recovery(app_data_dir: &Path) -> Result<PersistedLastFmMappings, String> {
    let store = MappingsStore::new(app_data_dir);
    let bytes = match fs::read(&store.path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(PersistedLastFmMappings {
                version: LASTFM_MAPPINGS_VERSION,
                ..PersistedLastFmMappings::default()
            });
        }
        Err(error) => return Err(format!("Could not read Last.fm mappings: {error}")),
    };
    let mappings: PersistedLastFmMappings = serde_json::from_slice(&bytes)
        .map_err(|error| format!("Could not parse Last.fm mappings: {error}"))?;
    if mappings.version != LASTFM_MAPPINGS_VERSION {
        return Err("The Last.fm mappings version is unsupported.".into());
    }
    Ok(mappings)
}

pub fn save_mappings_for_recovery(
    app_data_dir: &Path,
    mappings: &PersistedLastFmMappings,
) -> Result<(), String> {
    MappingsStore::new(app_data_dir).save(mappings)
}

use crate::lastfm::sync::incremental_cache_id;

pub fn incremental_cache_session(
    state: &LastFmSyncState,
    username: &str,
) -> Result<LastFmImportSessionV2, String> {
    let range = state
        .active
        .as_ref()
        .ok_or_else(|| "No Last.fm incremental range is active.".to_string())?;
    validate_cache_id(&range.cache_id)?;
    if range.cache_id != incremental_cache_id(username, range.from, range.to) {
        return Err("The Last.fm incremental cache ID does not match its range.".into());
    }
    let total_pages = range
        .total_pages
        .ok_or_else(|| "Last.fm incremental metadata is not available yet.".to_string())?;
    let mut session = LastFmImportSessionV2::new_with_defaults(
        username.to_owned(),
        range.to,
        ImportDefaults::default(),
    );
    session.cache_id = range.cache_id.clone();
    session.total_pages = Some(total_pages);
    session.next_page = range.next_page;
    session.downloaded_pages = range.downloaded_pages;
    Ok(session)
}

impl ImportSessionStore {
    #[cfg(test)]
    pub fn cache_root(&self) -> &Path {
        &self.cache_root
    }
    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn new(app_data_dir: impl AsRef<Path>) -> Self {
        let app_data_dir = app_data_dir.as_ref();
        Self {
            checkpoint: Default::default(),
            #[cfg(test)]
            fail_overlay_sync: Default::default(),
            summary_id: Default::default(),
            path: app_data_dir.join("lastfm-import.json"),
            cache_root: app_data_dir.join("lastfm-import-cache"),
            #[cfg(test)]
            save_hook: std::sync::Arc::new(std::sync::Mutex::new(None)),
            #[cfg(test)]
            quarantine_hook: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }

    #[cfg(test)]
    pub fn arm_save(&self, hook: std::sync::Arc<crate::durable_file::SaveHook>) {
        *self.save_hook.lock().unwrap() = Some(hook);
    }

    #[cfg(test)]
    pub fn arm_quarantine(&self, hook: std::sync::Arc<crate::durable_file::SaveHook>) {
        *self.quarantine_hook.lock().unwrap() = Some(hook);
    }

    pub fn load(&self) -> Result<Option<LastFmImportSessionV2>, String> {
        self.load_reporting(&mut Vec::new())
    }

    /// Load the session, repairing what it can. Adds a message for the user
    /// for anything that could not be kept.
    pub fn load_reporting(
        &self,
        problems: &mut Vec<String>,
    ) -> Result<Option<LastFmImportSessionV2>, String> {
        self.read_session(problems, false)
    }

    pub(super) fn read_session(
        &self,
        problems: &mut Vec<String>,
        strict: bool,
    ) -> Result<Option<LastFmImportSessionV2>, String> {
        const NAME: &str = "the saved Last.fm import";
        let before = super::summary::identity(self);
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("Could not read {NAME}: {error}")),
        };
        let generation = checkpoint_id(&bytes);
        let read_layout = || match generation {
            Some(id) => self.read_layout(id),
            None => Ok(None),
        };
        // Only overlap independent reads. Apply the layout after checking
        // the base session, which may need a repair first.
        let (decoded, layout) = std::thread::scope(|scope| {
            let worker = (generation.is_some()
                && bytes.len() >= 8 * 1024 * 1024
                && self.layout_path().is_file())
            .then(|| {
                std::thread::Builder::new()
                    .spawn_scoped(scope, read_layout)
                    .ok()
            })
            .flatten();
            let decoded = super::checkpoint::decode(&bytes);
            let layout = match worker {
                Some(task) => task.join().unwrap_or_else(|_| {
                    Err(Edits::Unread("Last.fm layout load task stopped.".into()))
                }),
                None => read_layout(),
            };
            (decoded, layout)
        });
        let mut lost = repair::Lost::default();
        let mut session = match decoded {
            Ok(session) if session.version == SESSION_VERSION => session,
            _ => match repair::session(&bytes) {
                Ok((session, left_out)) => {
                    lost = left_out;
                    session
                }
                Err(reason) => {
                    problems.push(set_aside(&self.path, NAME, &reason)?);
                    self.forget_session()?;
                    return Ok(None);
                }
            },
        };
        let mut changed = lost.summary().is_some();
        if let Err(reason) = validate_snapshot_cache_id(&session) {
            if strict {
                return Err(reason);
            }
            log::warn!("Corrected the saved Last.fm import's cache ID: {reason}");
            session.cache_id = snapshot_cache_id(&session.lastfm_username, session.history_to);
            changed = true;
        }
        repair::options(&mut session, &mut lost);
        problems.extend(repaired(&self.path, NAME, &lost)?);
        changed |= lost.summary().is_some();
        if matches!(
            session.phase,
            ImportPhase::Downloading | ImportPhase::Aggregating
        ) || suspended_source_phase(&session)
        {
            if let Err(reason) = self.validate_cache(&session) {
                if strict {
                    return Err(reason);
                }
                self.rewind_download(&mut session, &reason);
                changed = true;
            }
        }
        let base = lost.summary().is_some().then(|| session.clone());
        let apply = |session: &mut LastFmImportSessionV2| -> Result<Overlay, Edits> {
            Ok(match layout? {
                None => Overlay::Base,
                Some(StoredLayout {
                    compacted: None,
                    layout: Some(layout),
                    drafts: None,
                    matches: None,
                    ..
                }) => {
                    layout
                        .restore(session)
                        .map_err(|error| Edits::Bad(error.message))?;
                    Overlay::Structure
                }
                Some(StoredLayout {
                    compacted: None,
                    layout: None,
                    drafts: Some(drafts),
                    matches: None,
                    ..
                }) => {
                    drafts
                        .restore(session)
                        .map_err(|error| Edits::Bad(error.message))?;
                    Overlay::Drafts
                }
                Some(StoredLayout {
                    compacted: None,
                    layout: None,
                    drafts: None,
                    matches: Some(Decoded(results)),
                    ..
                }) => Overlay::Matches(restore_matches(session, results).map_err(Edits::Bad)?),
                Some(StoredLayout {
                    compacted: Some(file),
                    layout: None,
                    drafts: None,
                    matches: None,
                    ..
                }) => Overlay::Journal(self.restore_journal(session, file, problems)?),
                _ => return Err(Edits::Bad("Invalid Last.fm review overlay.".into())),
            })
        };
        let overlay = match (apply(&mut session), base) {
            (Ok(overlay), _) => overlay,
            // The disk may work next time, so leave everything as it is.
            (Err(Edits::Unread(reason)), _) => return Err(reason),
            // The newest edits can refer to entries the repair left out.
            (Err(Edits::Bad(reason)), Some(base)) => {
                for path in [self.layout_path(), self.match_journal_path()] {
                    if !path.exists() {
                        continue;
                    }
                    let kept = keep_original(&path, "the latest Last.fm review edits")?;
                    log::warn!(
                        "Left out the latest Last.fm review edits, which no longer match the repaired import: {reason}; they are kept at {}",
                        kept.display()
                    );
                }
                problems.push("The latest review edits did not fit the repaired import.".into());
                session = base;
                Overlay::Base
            }
            // The import itself is fine, so do not lose all of it to its
            // newest edits.
            (Err(Edits::Bad(reason)), None) => {
                set_edits_aside(&self.layout_path(), &reason, problems)?;
                return self.load_reporting(problems);
            }
        };
        *self.checkpoint.lock().unwrap() = generation.map(|id| Checkpoint { id, overlay });
        *self.summary_id.lock().unwrap() =
            before.filter(|_| before == super::summary::identity(self));
        if changed {
            self.save(&session)?;
        }
        session.share_release_candidates();
        Ok(Some(session))
    }

    pub fn require_full_checkpoint(&self) {
        *self.checkpoint.lock().unwrap() = None;
    }

    pub fn summary_identity(&self) -> Option<u64> {
        *self.summary_id.lock().unwrap()
    }

    fn remember_files(&self) {
        *self.summary_id.lock().unwrap() = super::summary::identity(self);
    }

    pub fn layout_path(&self) -> PathBuf {
        self.path.with_file_name("lastfm-import-layout.json")
    }

    fn read_layout(&self, generation: u128) -> Result<Option<StoredLayout<ReviewLayout>>, Edits> {
        let path = self.layout_path();
        let data = match fs::read(&path) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                let reason = format!("Could not read the Last.fm review layout: {error}");
                return Err(Edits::Unread(reason));
            }
        };
        let layout: StoredLayout<ReviewLayout> = serde_json::from_slice(&data)
            .map_err(|_| Edits::Bad("Invalid Last.fm review layout.".into()))?;
        if layout.checkpoint == format!("{generation:032x}") {
            return Ok(Some(layout));
        }
        Ok(None)
    }

    pub fn save_layout(&self, layout: &ReviewLayout) -> Result<bool, String> {
        self.save_overlay(Some(layout), None, Overlay::Structure)
    }

    pub fn save_drafts_or_checkpoint(&self, session: &LastFmImportSessionV2) -> Result<(), String> {
        validate_snapshot_cache_id(session)?;
        if self.save_overlay(None, Some(session), Overlay::Drafts)? {
            Ok(())
        } else {
            self.save(session)
        }
    }

    // The persistence gate serializes these writes. Crossing between overlay
    // kinds requires compaction because neither one includes the other.
    fn save_overlay(
        &self,
        layout: Option<&ReviewLayout>,
        session: Option<&LastFmImportSessionV2>,
        overlay: Overlay,
    ) -> Result<bool, String> {
        let current = self.checkpoint.lock().unwrap().clone();
        let Some(Checkpoint {
            id: checkpoint,
            overlay: previous,
        }) = current
        else {
            return Ok(false);
        };
        if previous != Overlay::Base && previous != overlay {
            return Ok(false);
        }
        self.write_overlay(
            checkpoint,
            overlay,
            layout,
            session.map(ReviewDrafts::capture),
            None,
        )
    }

    /// Keep only changed keys between saves. Fold the pending journal into
    /// a new match generation when its working set reaches the threshold.
    pub(crate) fn save_matches(
        &self,
        session: &LastFmImportSessionV2,
        updates: &BTreeMap<String, MatchResult>,
    ) -> Result<bool, String> {
        validate_snapshot_cache_id(session)?;
        let Some(Checkpoint { id, overlay }) = self.checkpoint.lock().unwrap().clone() else {
            return Ok(false);
        };
        let mut keys = match overlay {
            Overlay::Base => BTreeSet::new(),
            Overlay::Matches(keys) => keys,
            Overlay::Journal(mut journal) => {
                journal.pending.extend(updates.keys().cloned());
                if self.save_journal(id, &journal, session, updates)? {
                    return Ok(true);
                }
                let mut keys = journal.pending;
                keys.extend(journal.compacted.iter().cloned());
                keys
            }
            _ => return Ok(false),
        };
        keys.extend(updates.keys().cloned());
        let Some(values) = match_journal::values(&keys, session, updates) else {
            return Ok(false);
        };
        self.write_overlay(id, Overlay::Matches(keys), None, None, Some(values))
    }

    fn write_overlay(
        &self,
        checkpoint: u128,
        overlay: Overlay,
        layout: Option<&ReviewLayout>,
        drafts: Option<ReviewDrafts>,
        matches: Option<Vec<&MatchResult>>,
    ) -> Result<bool, String> {
        let base_size = self.base_size(checkpoint)?;
        let mut stored = StoredLayout {
            checkpoint: format!("{checkpoint:032x}"),
            compacted: None,
            layout,
            drafts,
            matches: matches.map(Records::pack),
        };
        let overlay = match overlay {
            Overlay::Matches(keys) if keys.len() >= match_journal::COMPACT_AT => {
                let generation = format!("{:032x}", rand::random::<u128>());
                stored.compacted = Some(MatchFile {
                    generation: generation.clone(),
                    results: stored.matches.take().expect("match overlay"),
                });
                Overlay::Journal(MatchJournal {
                    generation,
                    compacted: std::sync::Arc::new(keys),
                    pending: BTreeSet::new(),
                })
            }
            other => other,
        };
        let bytes = serde_json::to_vec(&stored).map_err(|e| e.to_string())?;
        if !fits(base_size, bytes.len()) {
            return Ok(false);
        }
        self.commit_overlay(checkpoint, overlay, &self.layout_path(), &bytes)
    }

    fn base_size(&self, checkpoint: u128) -> Result<u64, String> {
        use std::io::Read;
        let mut file = fs::File::open(&self.path)
            .map_err(|_| "Cannot open the Last.fm review checkpoint.".to_string())?;
        let mut header = [0; 64];
        file.read_exact(&mut header)
            .map_err(|_| "Cannot read the Last.fm review checkpoint.".to_string())?;
        if checkpoint_id(&header) != Some(checkpoint) {
            return Err("The Last.fm review checkpoint changed on disk.".into());
        }
        file.metadata().map(|m| m.len()).map_err(|e| e.to_string())
    }

    #[cfg(test)]
    pub fn fail_next_overlay_parent_sync(&self) {
        self.fail_overlay_sync
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn commit_overlay(
        &self,
        checkpoint: u128,
        overlay: Overlay,
        path: &Path,
        bytes: &[u8],
    ) -> Result<bool, String> {
        #[cfg(test)]
        if let Some(hook) = self.save_hook.lock().unwrap().take() {
            hook.pause().map_err(|error| error.to_string())?;
        }
        // Propagate even post-rename errors. The mutation owner latches
        // recovery under the writer gate before another edit can start.
        let write = crate::durable_file::atomic_write;
        #[cfg(test)]
        let write = |path: &Path, bytes: &[u8], mode| {
            if self
                .fail_overlay_sync
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                crate::durable_file::atomic_write_with_failure(
                    path,
                    bytes,
                    mode,
                    crate::durable_file::FailureStage::ParentSync,
                )
            } else {
                write(path, bytes, mode)
            }
        };
        write(path, bytes, Some(0o600))
            .map_err(|_| "Could not save the Last.fm review layout.".to_string())?;
        *self.checkpoint.lock().unwrap() = Some(Checkpoint {
            id: checkpoint,
            overlay,
        });
        self.remember_files();
        Ok(true)
    }

    fn encode(session: &LastFmImportSessionV2) -> Result<Json, String> {
        validate_snapshot_cache_id(session)?;
        let bytes = serde_json::value::to_raw_value(session)
            .map_err(|_| "Could not serialize the Last.fm import session.".to_string())?;
        Ok(bytes)
    }

    pub fn save(&self, session: &LastFmImportSessionV2) -> Result<(), String> {
        validate_snapshot_cache_id(session)?;
        self.publish(|file, id| stream_checkpoint(file, session, id))
    }

    fn write_encoded(&self, bytes: &[u8]) -> Result<(), String> {
        self.publish(|file, id| {
            let header = format!("{{\"reviewCheckpoint\":\"{id:032x}\",");
            file.write_all(header.as_bytes())?;
            file.write_all(&bytes[1..])
        })
    }

    fn publish(
        &self,
        write: impl FnOnce(&mut fs::File, u128) -> io::Result<()>,
    ) -> Result<(), String> {
        #[cfg(test)]
        if let Some(hook) = self.save_hook.lock().unwrap().take() {
            hook.pause().map_err(|error| error.to_string())?;
        }

        let id = rand::random::<u128>();
        // Publish a fresh generation before retiring the old layout.
        crate::durable_file::atomic_write_stream(&self.path, Some(0o600), |file| write(file, id))
            .map_err(|error| format!("Could not save the Last.fm import session: {error}"))?;
        *self.checkpoint.lock().unwrap() = Some(Checkpoint {
            id,
            overlay: Overlay::Base,
        });
        self.retire_layout();
        self.remember_files();
        Ok(())
    }

    fn retire_layout(&self) {
        for path in [self.layout_path(), self.match_journal_path()] {
            if path.exists() && durable_remove(&path).is_err() {
                log::warn!("Could not remove a superseded Last.fm review layout.");
            }
        }
    }

    pub fn cache_path(&self, cache_id: &str) -> Result<PathBuf, String> {
        validate_cache_id(cache_id)?;
        reject_symlink(&self.cache_root)?;
        let path = self.cache_root.join(cache_id);
        reject_symlink(&path)?;
        Ok(path)
    }

    pub fn manifest_path(&self, cache_id: &str) -> Result<PathBuf, String> {
        let path = self.cache_path(cache_id)?.join("manifest.json");
        reject_symlink(&path)?;
        Ok(path)
    }

    pub fn page_path(&self, cache_id: &str, page: u32) -> Result<PathBuf, String> {
        let path = self.cache_path(cache_id)?.join(format!("page-{page}.json"));
        reject_symlink(&path)?;
        Ok(path)
    }

    pub fn read_manifest(
        &self,
        session: &LastFmImportSessionV2,
    ) -> Result<Option<RawCacheManifest>, String> {
        let path = self.manifest_path(&session.cache_id)?;
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err("Could not read the Last.fm import cache manifest.".into()),
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| "The Last.fm import cache manifest is corrupt.".into())
    }

    pub fn write_page(
        &self,
        session: &LastFmImportSessionV2,
        parsed: &ParsedRecentTracksPage,
    ) -> Result<(), String> {
        let total_pages = session
            .total_pages
            .ok_or_else(|| "Last.fm import metadata is not available yet.".to_string())?;
        if parsed.page == 0 || parsed.page > total_pages {
            return Err("Last.fm import page metadata is out of range.".into());
        }
        let cached = CachedRawPage {
            lastfm_username: session.lastfm_username.clone(),
            history_to: session.history_to,
            total_pages,
            parsed,
        };
        let bytes = serde_json::to_vec(&cached)
            .map_err(|_| "Could not serialize a Last.fm import page.".to_string())?;

        let manifest = self.read_manifest(session)?;
        if let Some(manifest) = &manifest {
            self.validate_manifest_metadata(manifest, session, total_pages)?;
        }
        let mut manifest = manifest.unwrap_or_else(|| RawCacheManifest {
            version: SESSION_VERSION,
            cache_id: session.cache_id.clone(),
            lastfm_username: session.lastfm_username.clone(),
            history_to: session.history_to,
            total_pages,
            pages: BTreeMap::new(),
        });
        manifest.pages.insert(parsed.page, bytes.len() as u64);
        fs::create_dir_all(self.cache_path(&session.cache_id)?)
            .map_err(|_| "Could not create the Last.fm import cache.".to_string())?;
        crate::durable_file::atomic_write(
            &self.page_path(&session.cache_id, parsed.page)?,
            &bytes,
            Some(0o600),
        )
        .map_err(|_| "Could not save the Last.fm import page.".to_string())?;
        self.write_manifest(&manifest)
    }

    pub fn validate_cache(&self, session: &LastFmImportSessionV2) -> Result<(), String> {
        self.visit_validated_pages(session, |_| {})
    }

    // Callbacks may run before a later page fails validation. Only publish
    // the accumulated result after this method returns success.
    pub(in crate::lastfm) fn visit_validated_pages(
        &self,
        session: &LastFmImportSessionV2,
        mut visit: impl FnMut(ParsedRecentTracksPage),
    ) -> Result<(), String> {
        validate_session_cursor(session)?;
        let Some(manifest) = self.read_manifest(session)? else {
            return if session.downloaded_pages == 0 {
                Ok(())
            } else {
                Err("The Last.fm import cache manifest is missing.".into())
            };
        };
        let total_pages = session
            .total_pages
            .ok_or_else(|| "The Last.fm import cache has no page total.".to_string())?;
        self.validate_manifest_metadata(&manifest, session, total_pages)?;
        let acknowledged_pages = session.downloaded_pages as usize;
        let max_pages = acknowledged_pages + usize::from(session.next_page > 0);
        if manifest.pages.len() < acknowledged_pages || manifest.pages.len() > max_pages {
            return Err("The Last.fm import cache has a non-contiguous page suffix.".into());
        }
        if let Some((&first_page, _)) = manifest.pages.first_key_value() {
            let expected_last_page = manifest.pages.last_key_value().map(|(&page, _)| page);
            if expected_last_page != Some(total_pages)
                || first_page < session.next_page.max(1)
                || manifest
                    .pages
                    .keys()
                    .copied()
                    .zip(first_page..=total_pages)
                    .any(|(actual, expected)| actual != expected)
            {
                return Err("The Last.fm import cache has a non-contiguous page suffix.".into());
            }
        }
        for (&page, &recorded_size) in &manifest.pages {
            if page == 0 || page > total_pages {
                return Err("The Last.fm import cache contains an invalid page.".into());
            }
            let (actual_size, parsed) = self.read_page(session, total_pages, page)?;
            if actual_size != recorded_size {
                return Err("An acknowledged Last.fm import page is truncated.".into());
            }
            visit(parsed);
        }
        Ok(())
    }

    fn read_page(
        &self,
        session: &LastFmImportSessionV2,
        total_pages: u32,
        page: u32,
    ) -> Result<(u64, ParsedRecentTracksPage), String> {
        let bytes = fs::read(self.page_path(&session.cache_id, page)?)
            .map_err(|_| "An acknowledged Last.fm import page is missing.".to_string())?;
        let cached = serde_json::from_slice::<CachedRawPage>(&bytes)
            .map_err(|_| "An acknowledged Last.fm import page is corrupt.".to_string())?;
        if cached.lastfm_username != session.lastfm_username
            || cached.history_to != session.history_to
            || cached.total_pages != total_pages
            || cached.parsed.page != page
            || cached
                .parsed
                .total_pages
                .is_some_and(|value| value != total_pages)
        {
            return Err("An acknowledged Last.fm import page has mismatched metadata.".into());
        }
        Ok((bytes.len() as u64, cached.parsed))
    }

    fn validate_manifest_metadata(
        &self,
        manifest: &RawCacheManifest,
        session: &LastFmImportSessionV2,
        total_pages: u32,
    ) -> Result<(), String> {
        if manifest.version != SESSION_VERSION
            || manifest.cache_id != session.cache_id
            || manifest.lastfm_username != session.lastfm_username
            || manifest.history_to != session.history_to
            || manifest.total_pages != total_pages
        {
            return Err("The Last.fm import cache metadata does not match its session.".into());
        }
        Ok(())
    }

    pub fn read_pages(
        &self,
        session: &LastFmImportSessionV2,
    ) -> Result<Vec<ParsedScrobble>, String> {
        // Publish only after the entire manifest and every page have passed.
        let mut scrobbles = Vec::new();
        self.visit_validated_pages(session, |page| {
            scrobbles.extend(
                page.tracks
                    .into_iter()
                    .filter(|row| row.timestamp < session.history_to),
            );
        })?;
        Ok(scrobbles)
    }

    pub fn remove_snapshot(&self, cache_id: &str) -> std::io::Result<()> {
        let path = self
            .cache_path(cache_id)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error))?;
        match fs::remove_dir_all(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    /// Pages download from the last to the first. Keep the unbroken run of
    /// readable pages at the end and download again from the first bad one.
    pub fn rewind_download(&self, session: &mut LastFmImportSessionV2, reason: &str) {
        let total = session.total_pages.unwrap_or(0);
        let mut pages = BTreeMap::new();
        let mut stopped = None;
        session.included_scrobbles = 0;
        session.skipped_now_playing = 0;
        session.skipped_undated = 0;
        for page in (1..=total).rev() {
            match self.read_page(session, total, page) {
                Ok((size, parsed)) => {
                    pages.insert(page, size);
                    session.included_scrobbles += parsed
                        .tracks
                        .iter()
                        .filter(|play| play.timestamp < session.history_to)
                        .count() as u64;
                    session.skipped_now_playing += parsed.skipped_now_playing;
                    session.skipped_undated += parsed.skipped_undated;
                }
                Err(error) => {
                    stopped = Some((page, error));
                    break;
                }
            }
        }
        let kept = pages.len() as u32;
        log::warn!(
            "The downloaded Last.fm history needs repair: {reason}; kept {kept} of {total} pages; {}",
            stopped.map_or("no page is damaged".into(), |(page, error)| format!(
                "downloading again from page {page}: {error}"
            ))
        );
        if total == 0 {
            session.total_pages = None;
        }
        session.downloaded_pages = kept;
        session.next_page = if total == 0 { 1 } else { total - kept };
        if session.phase == ImportPhase::Aggregating && session.next_page > 0 {
            session.phase = ImportPhase::Downloading;
        }
        let manifest = RawCacheManifest {
            version: SESSION_VERSION,
            cache_id: session.cache_id.clone(),
            lastfm_username: session.lastfm_username.clone(),
            history_to: session.history_to,
            total_pages: total,
            pages,
        };
        let written = if kept == 0 {
            self.manifest_path(&session.cache_id).and_then(|path| {
                durable_remove(&path).or_else(|error| match error.kind() {
                    io::ErrorKind::NotFound => Ok(()),
                    _ => Err(error.to_string()),
                })
            })
        } else {
            self.write_manifest(&manifest)
        };
        if let Err(error) = written {
            // The page writer reports the same problem when the download resumes.
            log::warn!("Could not update the Last.fm page list during a repair: {error}");
        }
    }

    fn write_manifest(&self, manifest: &RawCacheManifest) -> Result<(), String> {
        let bytes = serde_json::to_vec(manifest)
            .map_err(|_| "Could not serialize the Last.fm import cache manifest.".to_string())?;
        crate::durable_file::atomic_write(
            &self.manifest_path(&manifest.cache_id)?,
            &bytes,
            Some(0o600),
        )
        .map_err(|_| "Could not save the Last.fm import cache manifest.".to_string())
    }

    fn forget_session(&self) -> Result<(), String> {
        *self.checkpoint.lock().unwrap() = None;
        self.retire_layout();
        super::cluster_store::discard(self);
        *self.summary_id.lock().unwrap() = None;
        super::summary::discard(self);
        #[cfg(test)]
        if let Some(hook) = self.quarantine_hook.lock().unwrap().take() {
            hook.pause().map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

fn validate_session_cursor(session: &LastFmImportSessionV2) -> Result<(), String> {
    match session.total_pages {
        None if session.next_page == 1 && session.downloaded_pages == 0 => Ok(()),
        None => Err("The Last.fm import cursor has no valid page total.".into()),
        Some(0) if session.next_page == 0 && session.downloaded_pages == 0 => Ok(()),
        Some(total_pages)
            if session.downloaded_pages <= total_pages
                && session.next_page == total_pages.saturating_sub(session.downloaded_pages) =>
        {
            Ok(())
        }
        Some(_) => Err("The Last.fm import cursor is inconsistent with its page total.".into()),
    }
}

pub fn suspended_source_phase(session: &LastFmImportSessionV2) -> bool {
    session.phase == ImportPhase::Suspended && session.rows.is_empty()
}

#[cfg(test)]
mod tests {
    use super::super::model::IncrementalRange;
    use super::*;

    #[test]
    fn review_journal_keeps_its_wire_format() {
        let dir = tempfile::tempdir().unwrap();
        let store = ReviewTransactionStore::new(dir.path());
        let session = LastFmImportSessionV2::new("a\"b".into(), "spotify".into(), 42);
        let mappings = PersistedLastFmMappings {
            version: LASTFM_MAPPINGS_VERSION,
            ..Default::default()
        };
        let transaction =
            ReviewTransaction::migration(Some(session), incremental_state("user", 1, 2), mappings);
        let expected = serde_json::to_vec(&transaction).unwrap();
        let encoded = encode_review(&transaction).unwrap();
        store.save_encoded(&encoded).unwrap();
        assert_eq!(fs::read(&store.path).unwrap(), expected);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn invalid_late_component_cannot_leave_an_unreplayable_review_journal() {
        let dir = tempfile::tempdir().unwrap();
        let store = ReviewTransactionStore::new(dir.path());
        let mut sync = incremental_state("user", 1, 2);
        sync.active.as_mut().unwrap().cache_id = "wrong".into();
        let record = ReviewTransaction::migration(
            None,
            sync,
            PersistedLastFmMappings {
                version: LASTFM_MAPPINGS_VERSION,
                ..Default::default()
            },
        );
        assert!(store.save(&record).is_err());
        assert!(!store.path.exists());
    }

    fn write_json(path: &Path, value: &impl serde::Serialize) {
        fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
    }

    fn incremental_state(username: &str, from: u64, to: u64) -> LastFmSyncState {
        LastFmSyncState {
            version: LASTFM_SYNC_VERSION,
            lastfm_username: Some(username.into()),
            active: Some(IncrementalRange {
                from,
                to,
                query_from: from.saturating_sub(1),
                query_to: to.saturating_add(1),
                cache_id: incremental_cache_id(username, from, to),
                next_page: 1,
                total_pages: None,
                downloaded_pages: 0,
                total_scrobbles: 0,
            }),
            ..LastFmSyncState::default()
        }
    }

    #[test]
    fn invalid_persisted_cache_ids_never_touch_sibling_paths() {
        for invalid in ["", ".", "..", "../sentinel", "nested/cache"] {
            let directory = tempfile::tempdir().unwrap();
            let store = ImportSessionStore::new(directory.path());
            let sentinel = directory.path().join("sentinel");
            fs::create_dir(&sentinel).unwrap();
            fs::write(sentinel.join("keep"), b"safe").unwrap();

            let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 42);
            session.phase = ImportPhase::Review;
            session.cache_id = invalid.into();
            write_json(&store.path, &session);

            let repaired = store.load().unwrap().unwrap();
            assert_eq!(repaired.cache_id, snapshot_cache_id("user", 42));
            assert_eq!(fs::read(sentinel.join("keep")).unwrap(), b"safe");
            assert!(store.remove_snapshot(invalid).is_err());
            assert_eq!(fs::read(sentinel.join("keep")).unwrap(), b"safe");
        }

        let directory = tempfile::tempdir().unwrap();
        let store = ImportSessionStore::new(directory.path());
        let sentinel = directory.path().join("sentinel");
        fs::create_dir(&sentinel).unwrap();
        fs::write(sentinel.join("keep"), b"safe").unwrap();
        let absolute = sentinel.to_string_lossy().into_owned();
        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 42);
        session.phase = ImportPhase::Review;
        session.cache_id = absolute.clone();
        write_json(&store.path, &session);

        let repaired = store.load().unwrap().unwrap();
        assert_eq!(repaired.cache_id, snapshot_cache_id("user", 42));
        assert!(store.remove_snapshot(&absolute).is_err());
        assert_eq!(fs::read(sentinel.join("keep")).unwrap(), b"safe");
    }

    #[test]
    fn invalid_incremental_cache_ids_restart_the_range_without_cache_access() {
        for invalid in ["", ".", "..", "../sentinel", "nested/cache"] {
            let directory = tempfile::tempdir().unwrap();
            let store = IncrementalStore::new(directory.path());
            let sentinel = directory.path().join("sentinel");
            fs::create_dir(&sentinel).unwrap();
            fs::write(sentinel.join("keep"), b"safe").unwrap();
            let mut state = incremental_state("user", 10, 20);
            state.active.as_mut().unwrap().cache_id = invalid.into();
            write_json(&store.path, &state);

            assert_eq!(store.load().unwrap().active, None);
            assert_eq!(fs::read(sentinel.join("keep")).unwrap(), b"safe");
            assert!(incremental_cache_session(&state, "user").is_err());
        }

        let directory = tempfile::tempdir().unwrap();
        let store = IncrementalStore::new(directory.path());
        let sentinel = directory.path().join("sentinel");
        fs::create_dir(&sentinel).unwrap();
        fs::write(sentinel.join("keep"), b"safe").unwrap();
        let mut state = incremental_state("user", 10, 20);
        state.active.as_mut().unwrap().cache_id = sentinel.to_string_lossy().into_owned();
        write_json(&store.path, &state);

        assert_eq!(store.load().unwrap().active, None);
        assert_eq!(fs::read(sentinel.join("keep")).unwrap(), b"safe");
        assert!(incremental_cache_session(&state, "user").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_snapshot_is_never_read_written_renamed_or_deleted() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let store = ImportSessionStore::new(directory.path());
        let sentinel = directory.path().join("sentinel");
        fs::create_dir(&sentinel).unwrap();
        fs::write(sentinel.join("keep"), b"safe").unwrap();
        fs::create_dir(&store.cache_root).unwrap();

        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 42);
        session.total_pages = Some(1);
        let link = store.cache_root.join(&session.cache_id);
        symlink(&sentinel, &link).unwrap();
        write_json(&store.path, &session);
        let page = ParsedRecentTracksPage {
            page: 1,
            total_pages: Some(1),
            ..ParsedRecentTracksPage::default()
        };

        assert!(store.read_manifest(&session).is_err());
        assert!(store.read_pages(&session).is_err());
        assert!(store.write_page(&session, &page).is_err());
        assert!(store.remove_snapshot(&session.cache_id).is_err());
        assert!(store.load().unwrap().is_some());
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(fs::read(sentinel.join("keep")).unwrap(), b"safe");
    }

    #[test]
    fn streaming_tags_the_exact_session_bytes() {
        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 42);
        session.lastfm_username = "🎵".repeat(70_000);
        let bytes = serde_json::to_vec(&session).unwrap();
        let mut tagged = format!("{{\"reviewCheckpoint\":\"{:032x}\",", 123).into_bytes();
        tagged.extend_from_slice(&bytes[1..]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session");
        stream_checkpoint(&mut fs::File::create(&path).unwrap(), &session, 123).unwrap();
        assert_eq!(fs::read(&path).unwrap(), tagged);
    }

    #[test]
    fn unreadable_entries_are_left_out_and_the_rest_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = ImportSessionStore::new(dir.path());
        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 42);
        session.phase = ImportPhase::Review;
        let mut saved = serde_json::to_value(&session).unwrap();
        let row = |id: &str| {
            serde_json::json!({"stableId": id, "artist": "A", "album": "B", "track": id,
                "variants": [], "playCount": 1, "earliest": 1, "latest": 1})
        };
        saved["rows"] = serde_json::json!([row("good"), {"stableId": "bad"}]);
        saved["batches"] = serde_json::json!([
            {"page": 1, "sourceIds": ["good", "bad"]},
            {"page": 2, "sourceIds": ["bad"]}
        ]);
        saved["decisions"] = serde_json::json!({"good": {"status": "done"}, "bad": 7});
        let original = serde_json::to_vec(&saved).unwrap();
        fs::write(&store.path, &original).unwrap();

        let mut problems = Vec::new();
        let repaired = store.load_reporting(&mut problems).unwrap().unwrap();

        assert_eq!(repaired.rows.len(), 1);
        assert_eq!(repaired.batches.len(), 1);
        assert_eq!(repaired.batches[0].source_ids, ["good"]);
        assert!(repaired.decisions.contains_key("good"));
        assert_eq!(
            problems,
            ["Retune could not read part of the saved Last.fm import (1 history entries, 1 decisions) and kept the rest."]
        );
        let copies = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .contains("before-repair")
            })
            .map(|entry| fs::read(entry.path()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(copies, [original]);
        // The repaired file loads cleanly from now on.
        problems.clear();
        assert_eq!(store.load_reporting(&mut problems).unwrap(), Some(repaired));
        assert!(problems.is_empty());
    }

    #[test]
    fn a_bad_match_or_queued_play_costs_only_itself() {
        let dir = tempfile::tempdir().unwrap();
        let mappings = MappingsStore::new(dir.path());
        write_json(
            &mappings.path,
            &serde_json::json!({"version": LASTFM_MAPPINGS_VERSION, "lastfmUsername": "user",
                "spotifyAccountId": null, "dormant": false, "mappings": {
                    "trackMappings": {"good": "spotify:track:1", "bad": 7},
                    "albumMappings": {}, "ignoredAlbums": [], "ignoredArtists": ["Artist"]}}),
        );
        let mut problems = Vec::new();
        let loaded = mappings.load_reporting(&mut problems).unwrap();
        assert_eq!(loaded.mappings.track_mappings.len(), 1);
        assert!(loaded.mappings.ignored_artists.contains("Artist"));

        let sync = IncrementalStore::new(dir.path());
        let mut state = serde_json::to_value(LastFmSyncState {
            version: LASTFM_SYNC_VERSION,
            synced_through: Some(9),
            ..LastFmSyncState::default()
        })
        .unwrap();
        state["backlog"] = serde_json::json!([
            {"artist": "A", "album": "B", "track": "C", "timestamp": 1}, null
        ]);
        write_json(&sync.path, &state);
        let loaded = sync.load_reporting(&mut problems).unwrap();
        assert_eq!((loaded.backlog.len(), loaded.synced_through), (1, Some(9)));
        assert_eq!(problems.len(), 2);
    }
}

#[cfg(test)]
mod timing {
    use super::*;
    #[test]
    fn late_page_mismatch_rejects_the_entire_read() {
        let dir = tempfile::tempdir().unwrap();
        let store = ImportSessionStore::new(dir.path());
        let mut session = LastFmImportSessionV2::new("user".into(), "account".into(), 1000);
        session.total_pages = Some(2);
        session.next_page = 0;
        session.downloaded_pages = 2;
        for page in [2, 1] {
            store
                .write_page(
                    &session,
                    &ParsedRecentTracksPage {
                        page,
                        total_pages: Some(2),
                        tracks: vec![ParsedScrobble {
                            artist: "A".into(),
                            album: "B".into(),
                            track: page.to_string(),
                            timestamp: 99,
                        }],
                        ..Default::default()
                    },
                )
                .unwrap();
        }
        let path = store.page_path(&session.cache_id, 2).unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        fs::write(path, raw.replacen("user", "fake", 1)).unwrap();
        let error = store.read_pages(&session).unwrap_err();
        assert!(error.contains("mismatched metadata"));
        assert_eq!(store.validate_cache(&session).unwrap_err(), error);
    }

    #[test]
    #[ignore = "release warm on-disk page reads with full validation"]
    fn audit_storage_reads() {
        for count in [4u32, 100] {
            let dir = tempfile::tempdir().unwrap();
            let store = ImportSessionStore::new(dir.path());
            let mut session = LastFmImportSessionV2::new("user".into(), "account".into(), 1000);
            session.total_pages = Some(count);
            session.next_page = 0;
            session.downloaded_pages = count;
            for page in 1..=count {
                let parsed = ParsedRecentTracksPage {
                    page,
                    total_pages: Some(count),
                    tracks: (0..200)
                        .map(|i| ParsedScrobble {
                            artist: "Album Artist".into(),
                            album: "Release".into(),
                            track: format!("Track {page}/{i}"),
                            timestamp: 900 + i,
                        })
                        .collect(),
                    ..Default::default()
                };
                store.write_page(&session, &parsed).unwrap();
            }
            let mut times = Vec::new();
            for _ in 0..22 {
                let start = std::time::Instant::now();
                let rows = store.read_pages(&session).unwrap();
                times.push(start.elapsed().as_nanos());
                assert_eq!(rows.len(), count as usize * 100);
                assert_eq!(rows[0].track, "Track 1/0");
                assert_eq!(rows.last().unwrap().track, format!("Track {count}/99"));
            }
            times.remove(0);
            times.sort_unstable();
            println!(
                "STORAGE pages={count} median_ns={} p95_ns={}",
                times[10], times[19]
            );
        }
    }
}
