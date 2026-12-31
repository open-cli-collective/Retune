//! Schedule-only and journaled sync publication share a cancellation-safe owner.
use super::{record_sync_schedule, schedule_only, PublishedMembership, SpotifyLibraryState};
use crate::{
    message::UserMessage,
    persistence::{LibraryState, LibraryTransactionGuard, OverlayStore, WritePolicy},
    settings::Settings,
    settings_session::{SettingsSession, SettingsStore},
    transaction::Change,
};
use retune_core::model::Library;
use std::sync::Arc;

pub trait MembershipGuard: Send + 'static {
    fn published(&self) -> Arc<PublishedMembership>;
    fn install(&self, state: Arc<PublishedMembership>);
}
pub struct Changes {
    pub membership: Change<SpotifyLibraryState>,
    pub library: Change<Library>,
    pub settings: Change<Settings>,
}
impl Changes {
    fn new(
        membership: Change<SpotifyLibraryState>,
        library: Change<Library>,
        settings: Change<Settings>,
    ) -> Self {
        Self {
            membership,
            library,
            settings,
        }
    }
}
pub trait SyncStore<P>: Clone + Send + 'static {
    fn files_present(&self) -> bool;
    fn commit(
        self,
        changes: Changes,
        policy: &P,
    ) -> Result<(SpotifyLibraryState, Library, Settings), UserMessage>;
}
async fn files_present<P>(store: impl SyncStore<P>) -> bool {
    tokio::task::spawn_blocking(move || store.files_present())
        .await
        .unwrap_or(false)
}
pub struct SyncCommitReceipt {
    pub session_commit: tokio::sync::OwnedRwLockReadGuard<()>,
    pub library_changed: bool,
}
#[allow(clippy::too_many_arguments)]
pub async fn commit_sync_state<P: WritePolicy>(
    membership: impl MembershipGuard,
    library: LibraryState<impl OverlayStore, P>,
    settings: SettingsSession<impl SettingsStore, P>,
    restore_mutations: Arc<P>,
    store: impl SyncStore<P>,
    library_transaction: LibraryTransactionGuard,
    next_membership: SpotifyLibraryState,
    next_library: Library,
    partial: bool,
    committed_at: u64,
    cooldown_deadline: Option<u64>,
    session_commit: tokio::sync::OwnedRwLockReadGuard<()>,
) -> Result<SyncCommitReceipt, UserMessage> {
    tokio::spawn(async move {
        let mut settings_guard = settings.begin_transaction().await?;
        let before_library = library.snapshot();
        let library_changed = before_library != next_library;
        let before_settings = settings_guard.snapshot();
        let mut next_settings = before_settings.clone();
        record_sync_schedule(&mut next_settings, partial, committed_at, cooldown_deadline);
        if schedule_only(&before_settings, library_changed, || {
            membership.published().state() == &next_membership
        }) && files_present(store.clone()).await
        {
            // No library publication follows this point. Edits can now persist
            // independently while the existing settings owner syncs the schedule.
            drop(library_transaction);
            tokio::task::spawn_blocking(move || settings_guard.replace(next_settings))
                .await
                .map_err(|error| error.to_string())??;
            return Ok(SyncCommitReceipt {
                session_commit,
                library_changed,
            });
        }
        let previous = membership.published();
        let policy = restore_mutations.clone();
        let writer = library.clone();
        let (next_membership, next_library, next_settings) =
            tokio::task::spawn_blocking(move || {
                let before_membership = previous.state().clone();
                let journal = Changes::new(
                    Change {
                        before: before_membership,
                        after: next_membership,
                    },
                    Change {
                        before: before_library,
                        after: next_library,
                    },
                    Change {
                        before: before_settings,
                        after: next_settings,
                    },
                );
                let _gate = writer.commit_gate()?;
                store
                    .commit(journal, policy.as_ref())
                    .map(|(state, library, settings)| {
                        (previous.refreshed(state), library, settings)
                    })
            })
            .await
            .map_err(|error| {
                restore_mutations.mark_recovery_required();
                error.to_string()
            })??;
        membership.install(next_membership);
        library.install_in_transaction(&library_transaction, next_library);
        settings_guard.install(next_settings);
        drop(settings_guard);
        drop(library_transaction);
        drop(membership);
        Ok(SyncCommitReceipt {
            session_commit,
            library_changed,
        })
    })
    .await
    .map_err(|error| error.to_string())?
}
