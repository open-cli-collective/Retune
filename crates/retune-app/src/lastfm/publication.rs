//! Turn a complete historical snapshot into a durable, owner-bound review.
use super::{
    history::HistoryAggregation,
    history_worker::HistoryHost,
    reconciliation::ImportOwnerPhase,
    review::{model::ImportPhase, review_phase_allowed},
    storage::{
        cluster_store::{ClusterStore, Scope},
        ImportSessionStore,
    },
};
use crate::message::UserMessage;
use std::{
    future::Future,
    sync::{Arc, Mutex},
};
use tokio::sync::OwnedMutexGuard;

/// Hold the authenticated account through durable publication. Return false
/// without polling the commit future if this account is no longer connected.
pub trait HistoryOwner: Sync {
    fn commit(
        &self,
        user: &str,
        write: impl Future<Output = Result<(), UserMessage>> + Send,
    ) -> impl Future<Output = Result<bool, UserMessage>> + Send;
}

pub trait PublicationHost: HistoryHost {
    fn history_store(&self) -> &ImportSessionStore;
    fn persistence_guard(&self) -> impl Future<Output = OwnedMutexGuard<()>> + Send;
    fn current_owner(&self) -> impl Future<Output = Option<ImportOwnerPhase>> + Send;
    fn clusters(&self) -> Arc<Mutex<ClusterStore>>;
    fn refresh_backlog(
        &self,
        user: &str,
        account: Option<&str>,
    ) -> impl Future<Output = Result<(), UserMessage>> + Send;
}

pub async fn publish_history<H: PublicationHost>(
    host: &H,
    connector: &impl HistoryOwner,
    session: H::Snapshot,
) -> Result<(), UserMessage>
where
    H::Snapshot: 'static,
{
    if session.phase != ImportPhase::Aggregating {
        return Err("Last.fm history is not ready for aggregation.".into());
    }
    let owner = ImportOwnerPhase::from(&*session);
    let cutoff = session.history_to;
    let store = host.history_store().clone();
    // Keep the residency lease through cleanup, including when the review window is closed.
    let (_lease, prepared) = tokio::task::spawn_blocking(move || {
        let built = HistoryAggregation::from_cache(&session, &store)
            .map(|(result, graph)| (result, ClusterStore::seeded(Scope::new(&session), graph)));
        (session, built)
    })
    .await
    .map_err(|_| "Last.fm import aggregation task stopped.".to_string())?;
    let (result, mut cache) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            // Keep the readable pages. Resuming downloads only the damaged ones.
            let store = host.history_store().clone();
            host.update(|current| {
                if current.history_to == cutoff
                    && same_owner(&owner, &ImportOwnerPhase::from(&*current))
                    && current.phase == ImportPhase::Aggregating
                {
                    store.rewind_download(current, &error.message);
                }
                Ok(())
            })
            .await?;
            return Err(error);
        }
    };
    let write = host.update(|current| result.publish(current));
    if !connector.commit(&owner.lastfm_username, write).await? {
        // The user may have started another import while pages were being read.
        return host
            .update(|current| {
                if current.history_to == cutoff
                    && same_owner(&owner, &ImportOwnerPhase::from(&*current))
                    && current.phase == ImportPhase::Aggregating
                {
                    current.suspend_for_account_change();
                }
                Ok(())
            })
            .await;
    }
    // Hold the gate through graph installation and raw-page retirement. A
    // replacement snapshot can reuse a cache path even after a successful save.
    let gate = host.persistence_guard().await;
    if !host
        .current_owner()
        .await
        .is_some_and(|active| same_owner(&owner, &active) && review_phase_allowed(active.phase))
    {
        return Ok(());
    }
    let slot = host.clusters();
    let store = host.history_store().clone();
    let id = owner.cache_id;
    let cleanup = tokio::task::spawn_blocking(move || {
        let _gate = gate;
        cache.save(&store);
        *slot.lock().expect("review cluster cache poisoned") = cache;
        if let Err(error) = store.remove_snapshot(&id) {
            log::warn!("Could not remove completed Last.fm import cache: {error}");
        }
    })
    .await;
    if let Err(error) = cleanup {
        log::warn!("Last.fm review cache update stopped: {error}");
    }
    host.refresh_backlog(&owner.lastfm_username, owner.spotify_account_id.as_deref())
        .await
}

fn same_owner(before: &ImportOwnerPhase, after: &ImportOwnerPhase) -> bool {
    before.cache_id == after.cache_id
        && before.lastfm_username == after.lastfm_username
        && before.spotify_account_id == after.spotify_account_id
}
