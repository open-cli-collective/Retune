//! Disposable closed-window status. The checkpoint and layout remain
//! authoritative and are always reloaded before accessing review rows.
use super::{model::LastFmSyncState, store::ImportSessionStore};
use crate::lastfm::status::ImportStateView;
use crate::lastfm::{
    reconciliation::{ImportOwnerPhase, ParkedReview},
    review::snapshot_cache_id,
};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
};

const FILE: &str = "lastfm-import-summary.cache";
const LIMIT: usize = 2 * 1024 * 1024;
const VERSION: u32 = 1;

fn identify(path: &Path, hash: &mut DefaultHasher) -> Option<()> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    meta.len().hash(hash);
    meta.modified().ok()?.hash(hash);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()).hash(hash);
    }
    #[cfg(not(unix))]
    meta.created().ok()?.hash(hash);
    Some(())
}

// All files are replaced atomically. A same-size replacement must also
// invalidate the summary, including after a journal recovery.
pub fn identity(store: &ImportSessionStore) -> Option<u64> {
    let mut hash = DefaultHasher::new();
    VERSION.hash(&mut hash);
    identify(&store.path, &mut hash)?;
    for path in [store.layout_path(), store.match_journal_path()] {
        if path.try_exists().ok()? {
            identify(&path, &mut hash)?;
        }
    }
    Some(hash.finish())
}

fn checksum(id: u64, bytes: &[u8]) -> [u8; 8] {
    let mut hash = DefaultHasher::new();
    (id, bytes).hash(&mut hash);
    hash.finish().to_le_bytes()
}

pub fn encode<L: serde::Serialize>(
    store: &ImportSessionStore,
    owner: &ImportOwnerPhase,
    view: &ImportStateView<L>,
    review: &ParkedReview,
) -> Option<Vec<u8>> {
    let id = store.summary_identity()?;
    let mut bytes = vec![0; 8];
    serde_json::to_writer(&mut bytes, &(owner, view, review)).ok()?;
    if bytes.len() > LIMIT {
        return None;
    }
    let tag = checksum(id, &bytes[8..]);
    bytes[..8].copy_from_slice(&tag);
    Some(bytes)
}

pub fn save(store: &ImportSessionStore, bytes: &[u8]) {
    let path = store.path.with_file_name(FILE);
    if fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
        return;
    }
    if crate::durable_file::read_limited(&path, LIMIT as u64).is_ok_and(|old| old == bytes) {
        return;
    }
    if crate::durable_file::atomic_write(&path, bytes, Some(0o600)).is_err() {
        log::debug!("Could not cache closed Last.fm review");
    }
}

pub fn discard(store: &ImportSessionStore) {
    let _ = fs::remove_file(store.path.with_file_name(FILE));
}

pub fn load<L: serde::de::DeserializeOwned>(
    store: &ImportSessionStore,
    sync: &LastFmSyncState,
) -> Option<(ImportOwnerPhase, ImportStateView<L>, ParkedReview)> {
    if !sync.apply_queue.is_empty() || sync.accept_all.is_some() {
        return None;
    }
    let path = store.path.with_file_name(FILE);
    if !fs::symlink_metadata(&path).ok()?.is_file() {
        return None;
    }
    let bytes = crate::durable_file::read_limited(&path, LIMIT as u64).ok()?;
    let payload = bytes.get(8..)?;
    if checksum(identity(store)?, payload) != bytes[..8] {
        return None;
    }
    let (owner, mut view, review): (ImportOwnerPhase, ImportStateView<L>, ParkedReview) =
        serde_json::from_slice(payload).ok()?;
    if view.phase != Some(owner.phase)
        || view.username.as_ref() != Some(&owner.lastfm_username)
        || view.spotify_account_id != owner.spotify_account_id
        || snapshot_cache_id(&owner.lastfm_username, view.history_to?) != owner.cache_id
    {
        return None;
    }
    view.matched_scrobbles = review.restored_total(
        &owner,
        sync.lastfm_username.as_deref(),
        sync.spotify_account_id.as_deref(),
        &sync.backlog,
    )?;
    Some((owner, view, review))
}
