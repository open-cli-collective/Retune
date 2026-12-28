//! Last.fm review lifetime. Hosts serialize transitions with durable writes,
//! and keep their resident slot locked until a reader has acquired a lease.
use super::{
    reconciliation::{ImportOwnerPhase, ParkedReview},
    review::{
        model::LastFmImportSessionV2, review_phase_allowed, upgrade_legacy_pending_batches,
        PendingApplies, QueueChanges,
    },
    status::ImportStateView,
    storage::{model::LastFmSyncState, summary, ImportSessionStore, StoredSession},
};
use crate::message::{MessageCode, UserMessage};
use std::sync::Arc;
pub enum SessionResidency<L = ()> {
    Unhydrated,
    Resident(Option<Arc<LastFmImportSessionV2>>, QueueChanges),
    Parked {
        owner: ImportOwnerPhase,
        view: Box<ImportStateView<L>>,
        review: Option<Arc<ParkedReview>>,
    },
}

pub enum QueueEdit {
    Rebuild,
    Batch(u32),
    Display(u32),
    Unchanged,
}

impl<L> SessionResidency<L> {
    pub fn publish(&mut self, next: Option<LastFmImportSessionV2>, edit: QueueEdit) {
        if let Self::Resident(current, changes) = self {
            match edit {
                QueueEdit::Batch(page) => changes.changed(page),
                QueueEdit::Display(page) => changes.display_changed(page),
                QueueEdit::Rebuild => *changes = QueueChanges::default(),
                QueueEdit::Unchanged => {}
            }
            *current = next.map(Arc::new);
        } else {
            *self = Self::resident(next);
        }
    }

    pub fn resident(session: Option<LastFmImportSessionV2>) -> Self {
        Self::Resident(session.map(Arc::new), QueueChanges::default())
    }
}

impl<L> From<StoredSession<L>> for SessionResidency<L> {
    fn from(session: StoredSession<L>) -> Self {
        match session {
            StoredSession::Resident(value) => Self::resident(value.map(|s| *s)),
            StoredSession::Parked {
                owner,
                view,
                review,
            } => Self::Parked {
                owner,
                view,
                review: Some(Arc::new(review)),
            },
        }
    }
}

/// Keep the old payload alive until the host releases its locks. The optional
/// summary must be written while the host still owns the persistence gate.
pub struct ParkedPayload {
    _session: Arc<LastFmImportSessionV2>,
    summary: Option<Vec<u8>>,
}
impl ParkedPayload {
    pub fn save_summary(&self, store: &ImportSessionStore) {
        if let Some(bytes) = &self.summary {
            summary::save(store, bytes);
        }
    }
}

impl<L> SessionResidency<L> {
    /// The sync guard is needed only to capture pending decisions.
    pub fn park<S: std::ops::Deref<Target = LastFmSyncState>>(
        &mut self,
        store: &ImportSessionStore,
        sync: impl FnOnce() -> S,
    ) -> Option<ParkedPayload>
    where
        L: serde::Serialize,
    {
        let Self::Resident(Some(session), changes) = self else {
            return None;
        };
        let owner = ImportOwnerPhase::from(session.as_ref());
        let sync = sync();
        let idle = sync.apply_queue.is_empty() && sync.accept_all.is_none();
        let pending = PendingApplies::capture(session, &sync.apply_queue);
        drop(sync);
        let view =
            ImportStateView::with_progress(Some(session), changes.progress(session, &pending));
        let review = if review_phase_allowed(session.phase) {
            ParkedReview::capture(session, view.matched_scrobbles)
        } else {
            None
        };
        let summary = review
            .as_ref()
            .filter(|_| idle)
            .and_then(|review| summary::encode(store, &owner, &view, review));
        let Self::Resident(Some(session), _) = std::mem::replace(
            self,
            Self::Parked {
                owner,
                view: Box::new(view),
                review: review.map(Arc::new),
            },
        ) else {
            unreachable!()
        };
        Some(ParkedPayload {
            _session: session,
            summary,
        })
    }

    pub fn reload_owner(&self) -> Result<Option<ImportOwnerPhase>, UserMessage> {
        match self {
            Self::Unhydrated => Err(MessageCode::LastfmLoading.into()),
            Self::Resident(_, _) => Ok(None),
            Self::Parked { owner, .. } => Ok(Some(owner.clone())),
        }
    }

    pub fn install(&mut self, reloaded: LastFmImportSessionV2) -> Result<(), UserMessage> {
        match self {
            Self::Parked { owner, .. } if *owner == ImportOwnerPhase::from(&reloaded) => {
                *self = Self::resident(Some(reloaded));
                Ok(())
            }
            Self::Resident(_, _) => Ok(()),
            _ => Err("Last.fm import residency changed while reloading its session.".into()),
        }
    }
}

impl ImportSessionStore {
    /// Run off the UI thread. Borrow the latest committed backlog only after
    /// reading the checkpoint and release the guard before any upgrade write.
    pub fn reopen<S: std::ops::Deref<Target = LastFmSyncState>>(
        &self,
        owner: &ImportOwnerPhase,
        sync: impl FnOnce() -> S,
    ) -> Result<LastFmImportSessionV2, UserMessage> {
        let mut session = self
            .load()?
            .ok_or_else(|| "The parked Last.fm import session is missing from disk.".to_string())?;
        if ImportOwnerPhase::from(&session) != *owner {
            return Err("The parked Last.fm import session identity changed on disk.".into());
        }
        let upgrade = {
            let sync = sync();
            super::storage::restore_review(self, &mut session, &sync);
            upgrade_legacy_pending_batches(&mut session, &sync.apply_queue)
        };
        if upgrade {
            self.save(&session)?;
        }
        Ok(session)
    }
}

use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Weak,
};

/// Shared by all readers of a review. Hosts check eligibility again under
/// the session lock, where readers take their leases.
#[derive(Default)]
pub struct ReviewActivity {
    visible: AtomicBool,
    readers: AtomicUsize,
}
pub trait ReviewHost {
    fn activity(&self) -> &ReviewActivity;
    fn request_park(&self);
}
pub struct SessionLease<H: ReviewHost>(Weak<H>);

impl ReviewActivity {
    pub fn set_visible(&self, visible: bool) {
        self.visible.store(visible, Ordering::Release);
    }
    pub fn visible(&self) -> bool {
        self.visible.load(Ordering::Acquire)
    }
    pub fn can_park(&self, running: bool, writing: bool) -> bool {
        !self.visible() && !running && !writing && self.readers.load(Ordering::Acquire) == 0
    }
}

impl<H: ReviewHost> SessionLease<H> {
    pub fn acquire(host: &Arc<H>) -> Self {
        host.activity().readers.fetch_add(1, Ordering::AcqRel);
        Self(Arc::downgrade(host))
    }
}
impl<H: ReviewHost> Drop for SessionLease<H> {
    fn drop(&mut self) {
        if let Some(host) = self.0.upgrade() {
            let activity = host.activity();
            if activity.readers.fetch_sub(1, Ordering::AcqRel) == 1 && !activity.visible() {
                host.request_park();
            }
        }
    }
}

#[test]
fn only_the_final_reader_of_a_hidden_review_requests_parking() {
    #[derive(Default)]
    struct Host(ReviewActivity, AtomicUsize);
    impl ReviewHost for Host {
        fn activity(&self) -> &ReviewActivity {
            &self.0
        }
        fn request_park(&self) {
            self.1.fetch_add(1, Ordering::Relaxed);
        }
    }
    let host = Arc::new(Host::default());
    host.0.set_visible(true);
    drop(SessionLease::acquire(&host));
    assert!(!host.0.can_park(false, false));
    let a = SessionLease::acquire(&host);
    let b = SessionLease::acquire(&host);
    host.0.set_visible(false);
    drop(a);
    assert_eq!(host.1.load(Ordering::Relaxed), 0);
    assert!(!host.0.can_park(false, false));
    drop(b);
    assert_eq!(host.1.load(Ordering::Relaxed), 1);
    assert!(!host.0.can_park(true, false));
    assert!(!host.0.can_park(false, true));
    assert!(host.0.can_park(false, false));
}
