//! Durable review edits. The host provides a recovered, resident session
//! and serializes writers with the same gate used for parking and restore.
use super::{
    residency::{QueueEdit, SessionResidency},
    review::{
        model::{CountMode, LastFmImportSessionV2 as Session, MatchResult},
        review_batches_for_read, review_phase_allowed,
    },
    storage::ImportSessionStore,
};
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};
use tokio::sync::{Mutex, OwnedMutexGuard};

impl MatchResult {
    pub(crate) fn includes_release(&self) -> bool {
        self.selected_uri
            .as_deref()
            .is_some_and(|uri| uri.starts_with("spotify:album:"))
            || self
                .candidates
                .iter()
                .any(|candidate| candidate.uri.starts_with("spotify:album:"))
    }
}

pub struct SessionMutation(Change);

enum Change {
    Replace(Option<Box<Session>>, QueueEdit),
    Matches(u32, BTreeMap<String, MatchResult>),
}

impl Change {
    fn persist(
        self,
        previous: Option<Arc<Session>>,
        store: &ImportSessionStore,
    ) -> Result<Self, String> {
        match self {
            Self::Replace(next, edit) => {
                if let Some(session) = &next {
                    store.save(session)?;
                }
                Ok(Self::Replace(next, edit))
            }
            Self::Matches(page, updates) => {
                let session = previous.expect("validated resident match session");
                let incremental = store.save_matches(&session, &updates)?;
                // Only the resident slot and this worker normally own the session.
                // If a reader is retaining it, do the copy off the reader lock.
                if incremental && Arc::strong_count(&session) == 2 {
                    return Ok(Self::Matches(page, updates));
                }
                let mut next = Box::new((*session).clone());
                next.matches.extend(updates);
                if !incremental {
                    store.save(&next)?;
                }
                Ok(Self::Replace(Some(next), QueueEdit::Display(page)))
            }
        }
    }

    fn publish<L>(self, slot: &mut SessionResidency<L>) {
        match self {
            Self::Replace(next, edit) => slot.publish(next.map(|s| *s), edit),
            Self::Matches(page, updates) => {
                let SessionResidency::Resident(Some(session), changes) = slot else {
                    unreachable!("review pinned by persistence gate")
                };
                // A new reader can arrive after the worker checks ownership.
                Arc::make_mut(session).matches.extend(updates);
                changes.display_changed(page);
            }
        }
    }
}

impl SessionMutation {
    /// Validate every result before resolving duplicate sources. The last
    /// result wins, as it would with sequential inserts into the session.
    pub fn matches(
        previous: Option<&Session>,
        username: &str,
        spotify_account_id: &str,
        batch_id: u32,
        results: Vec<MatchResult>,
        persisted_default_count_mode: Option<CountMode>,
    ) -> Result<Option<Self>, String> {
        let session = previous.ok_or("No Last.fm import session is active.")?;
        if session.lastfm_username != username
            || (session.spotify_account_id.is_some()
                && session.spotify_account_id.as_deref() != Some(spotify_account_id))
            || !review_phase_allowed(session.phase)
        {
            return Err("The Last.fm import is no longer active for this account or phase.".into());
        }
        let batches = review_batches_for_read(session);
        let Some(batch) = batches.iter().find(|batch| batch.page == batch_id) else {
            return Err("Unknown Last.fm import review batch.".into());
        };

        let foreign = if results.len() <= 1 {
            results
                .first()
                .is_some_and(|result| !batch.source_ids.contains(&result.source_id))
        } else {
            let sources: HashSet<_> = batch.source_ids.iter().collect();
            results
                .iter()
                .any(|result| !sources.contains(&result.source_id))
        };
        if foreign {
            return Err("A match does not belong to this review batch.".into());
        }
        if session.collection_album_matches.contains_key(&batch_id)
            && results.iter().any(MatchResult::includes_release)
        {
            return Err("Release matching is unavailable after switching to album matches.".into());
        }

        let mut updates = BTreeMap::new();
        for result in results {
            updates.insert(result.source_id.clone(), result);
        }
        updates.retain(|id, result| session.matches.get(id) != Some(result));
        let change = if session.spotify_account_id.is_none() {
            let mut next = session.clone();
            next.spotify_account_id = Some(spotify_account_id.to_owned());
            if let Some(mode) = persisted_default_count_mode {
                next.default_count_mode = mode;
            }
            next.matches.extend(updates);
            Change::Replace(Some(Box::new(next)), QueueEdit::Display(batch_id))
        } else if updates.is_empty() {
            return Ok(None);
        } else {
            Change::Matches(batch_id, updates)
        };
        Ok(Some(Self(change)))
    }

    pub fn replacement(
        previous: Option<&Session>,
        next: Option<Session>,
        edit: QueueEdit,
    ) -> Option<Self> {
        (next.as_ref() != previous).then(|| Self(Change::Replace(next.map(Box::new), edit)))
    }
}

/// Prepare against a stable snapshot outside the reader lock. Once a save
/// starts, cancellation of the caller must not separate it from publication.
pub async fn commit<L: Send + Sync + 'static, R: Send + 'static>(
    gate: OwnedMutexGuard<()>,
    current: &Arc<Mutex<SessionResidency<L>>>,
    store: &ImportSessionStore,
    prepare: impl FnOnce(Option<&Session>) -> Result<(Option<SessionMutation>, R), String>,
    recovery_required: impl FnOnce() + Send + 'static,
) -> Result<R, String> {
    let previous = match &*current.lock().await {
        SessionResidency::Resident(session, _) => session.clone(),
        _ => unreachable!("Last.fm session must be resident under persistence gate"),
    };
    let (change, result) = prepare(previous.as_deref())?;
    let Some(SessionMutation(change)) = change else {
        return Ok(result);
    };
    let current = Arc::clone(current);
    let store = store.clone();
    tokio::spawn(async move {
        let saved = tokio::task::spawn_blocking(move || change.persist(previous, &store))
            .await
            .map_err(|error| format!("Last.fm import persistence task stopped: {error}"))
            .and_then(|saved| saved)
            .inspect_err(|_| recovery_required())?;
        saved.publish(&mut *current.lock().await);
        drop(gate);
        Ok::<_, String>(result)
    })
    .await
    .map_err(|error| error.to_string())?
}
