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

pub struct SessionMutation {
    next: Option<Session>,
    edit: QueueEdit,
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
            && results.iter().any(|result| {
                result
                    .selected_uri
                    .as_deref()
                    .is_some_and(|uri| uri.starts_with("spotify:album:"))
                    || result
                        .candidates
                        .iter()
                        .any(|candidate| candidate.uri.starts_with("spotify:album:"))
            })
        {
            return Err("Release matching is unavailable after switching to album matches.".into());
        }

        let updates: BTreeMap<_, _> = results
            .into_iter()
            .map(|result| (result.source_id.clone(), result))
            .collect();
        if session.spotify_account_id.is_some()
            && updates
                .iter()
                .all(|(id, value)| session.matches.get(id) == Some(value))
        {
            return Ok(None);
        }
        let mut next = session.clone();
        if next.spotify_account_id.is_none() {
            next.spotify_account_id = Some(spotify_account_id.to_owned());
            if let Some(mode) = persisted_default_count_mode {
                next.default_count_mode = mode;
            }
        }
        next.matches.extend(updates);
        Ok(Some(Self {
            next: Some(next),
            edit: QueueEdit::Display(batch_id),
        }))
    }

    pub fn replacement(
        previous: Option<&Session>,
        next: Option<Session>,
        edit: QueueEdit,
    ) -> Option<Self> {
        (next.as_ref() != previous).then_some(Self { next, edit })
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
    drop(previous);
    let Some(SessionMutation { next, edit }) = change else {
        return Ok(result);
    };
    let current = Arc::clone(current);
    let store = store.clone();
    tokio::spawn(async move {
        let next = if let Some(session) = next {
            let saved = tokio::task::spawn_blocking(move || store.save(&session).map(|()| session))
                .await
                .map_err(|error| format!("Last.fm import persistence task stopped: {error}"))
                .and_then(|saved| saved)
                .inspect_err(|_| recovery_required())?;
            Some(saved)
        } else {
            None
        };
        current.lock().await.publish(next, edit);
        drop(gate);
        Ok::<_, String>(result)
    })
    .await
    .map_err(|error| error.to_string())?
}
