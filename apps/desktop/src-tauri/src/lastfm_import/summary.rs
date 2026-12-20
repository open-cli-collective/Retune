//! Disposable closed-window status. The checkpoint and layout remain
//! authoritative and are always reloaded before accessing review rows.
use super::{
    model::{ImportStateView, LastFmSyncState},
    service::ImportOwnerPhase,
    store::ImportSessionStore,
};
use retune_app::lastfm::{
    reconciliation::{ParkedReview, ReviewBacklog},
    review::review_phase_allowed,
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

// Both files are replaced atomically. A same-size replacement must also
// invalidate the summary, including after a journal recovery.
pub(super) fn identity(store: &ImportSessionStore) -> Option<u64> {
    let mut hash = DefaultHasher::new();
    VERSION.hash(&mut hash);
    identify(&store.path, &mut hash)?;
    let layout = store.layout_path();
    if layout.try_exists().ok()? {
        identify(&layout, &mut hash)?;
    }
    Some(hash.finish())
}

fn checksum(id: u64, bytes: &[u8]) -> [u8; 8] {
    let mut hash = DefaultHasher::new();
    (id, bytes).hash(&mut hash);
    hash.finish().to_le_bytes()
}

pub(super) fn encode(
    store: &ImportSessionStore,
    owner: &ImportOwnerPhase,
    view: &ImportStateView,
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

pub(super) fn save(store: &ImportSessionStore, bytes: &[u8]) {
    let path = store.path.with_file_name(FILE);
    if fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
        return;
    }
    if crate::persistence::read_limited(&path, LIMIT as u64).is_ok_and(|old| old == bytes) {
        return;
    }
    if crate::persistence::atomic_write(&path, bytes, Some(0o600)).is_err() {
        log::debug!("Could not cache closed Last.fm review");
    }
}

pub(super) fn discard(store: &ImportSessionStore) {
    let _ = fs::remove_file(store.path.with_file_name(FILE));
}

pub(super) fn load(
    store: &ImportSessionStore,
    sync: &LastFmSyncState,
) -> Option<(ImportOwnerPhase, ImportStateView, ParkedReview)> {
    if !sync.apply_queue.is_empty() || sync.accept_all.is_some() {
        return None;
    }
    let path = store.path.with_file_name(FILE);
    if !fs::symlink_metadata(&path).ok()?.is_file() {
        return None;
    }
    let bytes = crate::persistence::read_limited(&path, LIMIT as u64).ok()?;
    let payload = bytes.get(8..)?;
    if checksum(identity(store)?, payload) != bytes[..8] {
        return None;
    }
    let (owner, mut view, review): (ImportOwnerPhase, ImportStateView, ParkedReview) =
        serde_json::from_slice(payload).ok()?;
    if !review_phase_allowed(owner.phase)
        || view.phase != Some(owner.phase)
        || view.username.as_ref() != Some(&owner.lastfm_username)
        || view.spotify_account_id != owner.spotify_account_id
        || sync
            .lastfm_username
            .as_ref()
            .is_some_and(|u| u != &owner.lastfm_username)
        || sync
            .spotify_account_id
            .as_ref()
            .is_some_and(|a| Some(a) != owner.spotify_account_id.as_ref())
    {
        return None;
    }
    if !sync.backlog.is_empty()
        && (sync.lastfm_username.as_ref() != Some(&owner.lastfm_username)
            || sync.spotify_account_id != owner.spotify_account_id)
    {
        return None;
    }
    view.matched_scrobbles = review.matched_plays(&ReviewBacklog::aggregate(&sync.backlog))?;
    Some((owner, view, review))
}
