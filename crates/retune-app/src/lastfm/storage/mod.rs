//! File-backed Last.fm importer. All disk operations are synchronous.
#[cfg(test)]
mod release_tests;
mod store;
pub use store::*;
pub mod checkpoint;
pub mod cluster_store;
pub mod model;
mod repair;
pub mod summary;
use crate::lastfm::review::{LASTFM_MAPPINGS_VERSION, SESSION_VERSION};
pub const LASTFM_SYNC_VERSION: u8 = 1;

use crate::lastfm::{
    reconciliation::{ImportOwnerPhase, ParkedReview},
    review::{
        model::{LastFmImportSessionV2, PersistedLastFmMappings},
        upgrade_legacy_pending_batches,
    },
    status::ImportStateView,
};
use model::LastFmSyncState;
use std::path::Path;

pub struct LoadedImport<L = ()> {
    pub session: StoredSession<L>,
    pub sync_state: LastFmSyncState,
    pub deferred_saves: DeferredQueue,
    pub mappings: PersistedLastFmMappings,
}
pub enum StoredSession<L = ()> {
    Resident(Option<Box<LastFmImportSessionV2>>),
    Parked {
        owner: ImportOwnerPhase,
        view: Box<ImportStateView<L>>,
        review: ParkedReview,
    },
}
impl ImportStorage {
    /// Use one storage owner per data directory. Hosts serialize mutations and
    /// run file operations on a blocking thread.
    pub fn new(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        Self {
            sessions: ImportSessionStore::new(root),
            sync: IncrementalStore::new(root),
            mappings: MappingsStore::new(root),
            journal: ReviewTransactionStore::new(root),
        }
    }
    /// Recover interrupted writes and load the full session.
    #[cfg(test)]
    pub fn load(&self) -> Result<LoadedImport, String> {
        self.load_with_summary(false)
    }
    /// Closed views can use a verified summary with the host's rate-limit type.
    /// A stale or incompatible summary falls back to a full load.
    pub fn load_with_summary<L: serde::de::DeserializeOwned>(
        &self,
        closed: bool,
    ) -> Result<LoadedImport<L>, String> {
        let Self {
            sessions: store,
            sync: incremental_store,
            mappings: mappings_store,
            journal: review_transaction_store,
        } = self;

        review_transaction_store
            .recover(store, incremental_store, mappings_store)
            .map(drop)?;
        review_transaction_store.sync_parent()?;
        let mut load_problems = Vec::new();

        let mut sync_state = incremental_store.load_reporting(&mut load_problems)?;
        let deferred_saves = DeferredQueue::load(
            incremental_store.directory(),
            &sync_state.legacy_deferred_saves,
            &mut load_problems,
        )?;
        // The journal already holds these. A crash before this save only
        // compares them again.
        if !std::mem::take(&mut sync_state.legacy_deferred_saves).is_empty() {
            incremental_store.save(&sync_state)?;
        }
        let mappings = mappings_store.load_reporting(&mut load_problems)?;
        if closed && load_problems.is_empty() {
            if let Some((owner, view, review)) = summary::load::<L>(store, &sync_state) {
                return Ok(LoadedImport {
                    session: StoredSession::Parked {
                        owner,
                        view: Box::new(view),
                        review,
                    },
                    sync_state,
                    deferred_saves,
                    mappings,
                });
            }
        }
        // A failed layout read must not be mistaken for an empty queue
        // that the next poll could overwrite.
        let mut session = store.load_reporting(&mut load_problems)?;
        if let Some(session) = session.as_mut() {
            restore_review(store, session, &sync_state);
            if retire_displaced_decisions(session, &mut sync_state) {
                incremental_store.save(&sync_state)?;
            }
            if upgrade_legacy_pending_batches(session, &sync_state.apply_queue) {
                store.require_full_checkpoint();
                if let Err(error) = store.save(session) {
                    log::warn!("Could not persist upgraded Last.fm review batches: {error}");
                }
            }
        }
        if !load_problems.is_empty() {
            let problem = load_problems.join(" ");
            let text = match sync_state.sync_problem.take() {
                Some(existing) => format!("{existing} {problem}"),
                None => problem,
            };
            let repaired = crate::message::MessageCode::LastfmDataRepaired;
            sync_state.sync_problem = Some(repaired.saying(text));
        }
        Ok(LoadedImport {
            session: StoredSession::Resident(session.map(Box::new)),
            sync_state,
            deferred_saves,
            mappings,
        })
    }
}
pub fn restore_review(
    store: &ImportSessionStore,
    session: &mut LastFmImportSessionV2,
    sync: &LastFmSyncState,
) {
    // Layouts retain match keys only. A refreshed selection must survive
    // even when a later structural edit changes its source batch.
    if crate::lastfm::reconciliation::restore_review(
        session,
        sync.lastfm_username.as_deref(),
        sync.spotify_account_id.as_deref(),
        &sync.backlog,
    ) {
        store.require_full_checkpoint();
    }
}

pub fn retire_displaced_decisions(
    session: &LastFmImportSessionV2,
    sync: &mut LastFmSyncState,
) -> bool {
    crate::lastfm::review::retire_displaced_decisions(
        session,
        &mut sync.apply_queue,
        sync.accept_all.is_some(),
        sync.lastfm_username.as_deref(),
        sync.spotify_account_id.as_deref(),
    )
}

/// Run the ordinary readers only on a scratch copy. Repair is not success
/// when evaluating whether a backup is safe to install.
pub(crate) fn validate_backup(root: &Path) -> Result<Option<String>, String> {
    let storage = ImportStorage::new(root);
    let mut problems = Vec::new();
    let sync = storage.sync.read_sync(&mut problems, true)?;
    if sync.journal.is_some() {
        return Err("Finish the Last.fm sync before backing up".into());
    }
    DeferredQueue::load(root, &sync.legacy_deferred_saves, &mut problems)?;
    let mappings = storage.mappings.load_reporting(&mut problems)?;
    let session = storage.sessions.read_session(&mut problems, true)?;
    if !problems.is_empty() {
        return Err(problems.join(" "));
    }
    if session.is_none()
        && (root.join("lastfm-import-layout.json").exists()
            || root.join("lastfm-import-matches.json").exists())
    {
        return Err("Missing Last.fm review checkpoint".into());
    }
    if sync.active.is_some() {
        let username = sync
            .lastfm_username
            .as_deref()
            .ok_or("Missing Last.fm sync owner")?;
        storage
            .sessions
            .validate_cache(&incremental_cache_session(&sync, username)?)?;
    }
    // Dormant mappings are retained across account switches and checked
    // against both owners on reuse. They do not select the reconnect account.
    let mut owner = sync.lastfm_username;
    for username in [
        session.map(|s| s.lastfm_username),
        mappings.lastfm_username.filter(|_| !mappings.dormant),
    ]
    .into_iter()
    .flatten()
    {
        if owner.as_ref().is_some_and(|known| known != &username) {
            return Err("Last.fm import components belong to different accounts.".into());
        }
        owner = Some(username);
    }
    Ok(owner)
}
