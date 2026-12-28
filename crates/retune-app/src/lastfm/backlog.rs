//! Reconcile committed Last.fm plays with the active review.
use super::{
    layout::LayoutPlan,
    reconciliation::ReviewBacklog,
    residency::SessionResidency,
    review::{
        model::{ImportDefaults, LastFmImportSessionV2},
        review_phase_allowed, QueueChanges,
    },
    storage::{
        cluster_store::{ClusterStore, Scope},
        model::{LastFmApplicationJournal, LastFmSyncState},
        ImportSessionStore,
    },
};
use crate::message::UserMessage;
use std::sync::{Arc, Mutex};

/// Run on a blocking worker under the host's persistence gate. The slot
/// stays available to readers while aggregating, clustering and saving.
pub struct BacklogReconciler<'a, L> {
    pub slot: &'a tokio::sync::Mutex<SessionResidency<L>>,
    pub clusters: &'a Mutex<ClusterStore>,
    pub store: &'a ImportSessionStore,
}
impl LastFmSyncState {
    /// Review projection can bind an unowned session. Applying mapped plays
    /// to a library requires a confirmed owner on both sides.
    pub fn owns_backlog(&self, username: &str, account: Option<&str>) -> bool {
        self.lastfm_username.as_deref() == Some(username)
            && self.spotify_account_id.as_deref() == account
    }
    pub(super) fn commit_ignored_sweep(
        &mut self,
        before: &Self,
        unresolved: Vec<super::reconciliation::ExternalScrobble>,
    ) -> Result<(), UserMessage> {
        self.validate_mapping_sweep(before)?;
        if self.journal.is_some() || before.journal.is_some() {
            return Err("Recover pending Last.fm history before removing ignored events.".into());
        }
        self.backlog = unresolved;
        self.sync_problem = None;
        Ok(())
    }

    pub fn stage_mapping_sweep(
        &mut self,
        before: &Self,
        journal: LastFmApplicationJournal,
    ) -> Result<(), UserMessage> {
        self.validate_mapping_sweep(before)?;
        if self.journal.is_some() || !journal.matches_checkpoint(self.synced_through, &self.backlog)
        {
            return Err("Last.fm review backlog has a pending or conflicting journal.".into());
        }
        self.journal = Some(journal);
        Ok(())
    }

    pub fn finish_mapping_sweep(
        &mut self,
        before: &Self,
        unresolved: Vec<super::reconciliation::ExternalScrobble>,
    ) -> Result<(), UserMessage> {
        self.validate_mapping_sweep(before)?;
        if !self.journal.as_ref().is_some_and(|journal| {
            journal.matches_checkpoint(self.synced_through, &self.backlog)
                && journal.backlog_after == unresolved
        }) {
            return Err("Last.fm mapping journal changed before checkpointing.".into());
        }
        self.backlog = unresolved;
        self.journal = None;
        self.sync_problem = None;
        Ok(())
    }

    fn validate_mapping_sweep(&self, before: &Self) -> Result<(), UserMessage> {
        if self.active.is_some()
            || self.lastfm_username != before.lastfm_username
            || self.spotify_account_id != before.spotify_account_id
            || self.synced_through != before.synced_through
            || self.backlog != before.backlog
        {
            return Err("Last.fm review backlog changed before applying mappings.".into());
        }
        Ok(())
    }
}

impl<L> BacklogReconciler<'_, L> {
    pub fn reconcile(
        &self,
        sync: &LastFmSyncState,
        username: &str,
        spotify_account_id: Option<&str>,
        now: u64,
        writer_pending: bool,
        on_write_failure: impl FnOnce(),
    ) -> Result<(), UserMessage> {
        if sync
            .lastfm_username
            .as_deref()
            .is_some_and(|owner| owner != username)
            || sync
                .spotify_account_id
                .as_deref()
                .is_some_and(|id| Some(id) != spotify_account_id)
        {
            return Ok(());
        }
        let exact_owner = sync.owns_backlog(username, spotify_account_id);
        let (parked, summary) = {
            let slot = self.slot.blocking_lock();
            // The parked owner retains the phase. As in apply(), only a
            // review or completed import can consume backlog changes.
            if matches!(&*slot, SessionResidency::Parked { owner, .. }
                if !review_phase_allowed(owner.phase))
            {
                return Ok(());
            }
            let summary = match &*slot {
                SessionResidency::Parked {
                    owner,
                    review: Some(review),
                    ..
                } if exact_owner
                    && owner.lastfm_username == username
                    && owner.spotify_account_id.as_deref() == spotify_account_id =>
                {
                    Some(review.clone())
                }
                _ => None,
            };
            (slot.reload_owner()?, summary)
        };
        // Hold neither the session nor the sync lock while scanning history.
        let mut projection = None;
        if let Some(review) = summary {
            let total = review.exact_total(&sync.backlog).or_else(|| {
                let aggregate = projection.insert(ReviewBacklog::aggregate(&sync.backlog));
                review.matched_plays(aggregate)
            });
            if let Some(total) = total {
                let mut slot = self.slot.blocking_lock();
                if let SessionResidency::Parked {
                    view,
                    review: Some(current),
                    ..
                } = &mut *slot
                {
                    if Arc::ptr_eq(&review, current) {
                        view.matched_scrobbles = total;
                        return Ok(());
                    }
                }
                return Err("Last.fm review changed during reconciliation.".into());
            }
        }
        let projection = projection.unwrap_or_else(|| ReviewBacklog::aggregate(&sync.backlog));
        if let Some(owner) = parked {
            let session = self.store.reopen(&owner, || sync)?;
            self.slot.blocking_lock().install(session)?;
        }
        self.apply(
            projection,
            username,
            spotify_account_id.map(str::to_owned),
            now,
            exact_owner,
            writer_pending,
        )
        .inspect_err(|_| on_write_failure())
    }

    fn apply(
        &self,
        projection: ReviewBacklog,
        username: &str,
        account: Option<String>,
        now: u64,
        exact_owner: bool,
        writer_pending: bool,
    ) -> Result<(), UserMessage> {
        let clean = exact_owner && !writer_pending;
        let mut projection = projection;
        let (mut session, rebuild) = {
            let mut guard = self.slot.blocking_lock();
            let SessionResidency::Resident(current, changes) = &mut *guard else {
                unreachable!("review is resident under the persistence gate");
            };
            if let Some(session) = current {
                if session.lastfm_username != username
                    || !review_phase_allowed(session.phase)
                    || (session.spotify_account_id.is_some()
                        && session.spotify_account_id != account)
                {
                    return Ok(());
                }
                let rebuild = !projection.matches(session);
                if session.spotify_account_id == account {
                    if !rebuild {
                        return Ok(());
                    }

                    if exact_owner && projection.same_sources(session) {
                        projection =
                            match projection.refresh_tracking(Arc::make_mut(session), changes) {
                                Ok(()) => return Ok(()),
                                Err(projection) => projection,
                            };
                    }
                }
                if clean && session.spotify_account_id == account {
                    let scope = Scope::new(session);
                    let plan = projection.plan(session);
                    drop(guard);
                    return self.publish_layout(plan, scope);
                }
                (session.as_ref().clone(), rebuild)
            } else if projection.is_empty() {
                return Ok(());
            } else {
                (
                    LastFmImportSessionV2::new_with_defaults(
                        username.to_owned(),
                        now,
                        ImportDefaults::default(),
                    ),
                    true,
                )
            }
        };
        // Structural work and binding changes still publish only after
        // the durable save. Readers can use the old session while clustering.
        session.spotify_account_id = account;
        let mut updated = None;
        if rebuild {
            if let Err(projection) = projection.refresh(&mut session) {
                let scope = Scope::new(&session);
                let mut cache = self.clusters.lock().expect("review cluster cache poisoned");
                projection.replace_cached(&mut session, cache.for_session(self.store, scope));
                updated = Some(cache);
            }
        }
        self.store.save(&session)?;
        *self.slot.blocking_lock() = SessionResidency::resident(Some(session));
        if let Some(mut cache) = updated {
            cache.save(self.store);
        }
        Ok(())
    }
    fn publish_layout(&self, plan: LayoutPlan, scope: Scope) -> Result<(), UserMessage> {
        let mut cache = self.clusters.lock().expect("review cluster cache poisoned");
        let layout = plan.build(Some(cache.for_session(self.store, scope)));
        let saved = self.store.save_layout(&layout)?;
        let mut guard = self.slot.blocking_lock();
        let SessionResidency::Resident(Some(current), changes) = &mut *guard else {
            unreachable!("session is pinned by the persistence gate")
        };
        if saved {
            layout.apply(Arc::make_mut(current));
            *changes = QueueChanges::default();
            drop(guard);
            cache.save(self.store);
            return Ok(());
        }
        let mut next = current.as_ref().clone();
        drop(guard);
        layout.apply(&mut next);
        self.store.save(&next)?;
        *self.slot.blocking_lock() = SessionResidency::resident(Some(next));
        cache.save(self.store);
        Ok(())
    }
}

#[test]
fn owner_changes_block_both_mapping_journal_transitions_without_mutation() {
    use super::reconciliation::ExternalScrobble;
    use retune_core::model::Library;
    let before = LastFmSyncState {
        lastfm_username: Some("user".into()),
        spotify_account_id: Some("spotify".into()),
        synced_through: Some(42),
        backlog: vec![ExternalScrobble {
            artist: "Artist".into(),
            album: "Album".into(),
            track: "Song".into(),
            timestamp: 12,
            submitted: None,
        }],
        ..Default::default()
    };
    let mut ignored = before.clone();
    ignored.commit_ignored_sweep(&before, vec![]).unwrap();
    assert!(ignored.backlog.is_empty() && ignored.journal.is_none());
    assert_eq!(ignored.synced_through, before.synced_through);
    let journal = LastFmApplicationJournal {
        library: crate::lastfm::LibraryTransition::Full {
            before_library: Library::new(),
            after_library: Library::new(),
        },
        checkpoint_before: before.synced_through,
        checkpoint_after: before.synced_through,
        backlog_before: before.backlog.clone(),
        backlog_after: vec![],
        consumed_receipts: vec![],
    };
    for change in [
        (|s: &mut LastFmSyncState| s.lastfm_username = Some("other".into()))
            as fn(&mut LastFmSyncState),
        |s| s.spotify_account_id = Some("other".into()),
    ] {
        let mut stale = before.clone();
        change(&mut stale);
        let expected = stale.clone();
        assert!(stale.commit_ignored_sweep(&before, vec![]).is_err());
        assert!(stale.stage_mapping_sweep(&before, journal.clone()).is_err());
        assert_eq!(stale, expected);

        let mut pending = before.clone();
        pending
            .stage_mapping_sweep(&before, journal.clone())
            .unwrap();
        assert!(pending.commit_ignored_sweep(&before, vec![]).is_err());
        change(&mut pending);
        let expected = pending.clone();
        assert!(pending.finish_mapping_sweep(&before, vec![]).is_err());
        assert_eq!(pending, expected);
    }
}
