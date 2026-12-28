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
use crate::message::{MessageCode, UserMessage};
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

/// A queued save reads the latest published values under the persistence
/// gate. Combining incompatible overlays must include both kinds of edit.
#[derive(Debug, PartialEq, Eq)]
pub enum SessionWrite {
    Checkpoint,
    Draft,
    Matches(std::collections::BTreeSet<String>),
}

impl SessionWrite {
    pub fn queue(self, pending: &mut Option<Self>) {
        *pending = Some(match (pending.take(), self) {
            (None, next) => next,
            (Some(Self::Draft), Self::Draft) => Self::Draft,
            (Some(Self::Matches(mut ids)), Self::Matches(more)) => {
                ids.extend(more);
                Self::Matches(ids)
            }
            _ => Self::Checkpoint,
        });
    }

    pub fn persist(self, store: &ImportSessionStore, session: &Session) -> Result<(), UserMessage> {
        match self {
            Self::Draft => return store.save_drafts_or_checkpoint(session).map_err(not_saved),
            Self::Checkpoint => {}
            Self::Matches(ids) => {
                let mut updates = BTreeMap::new();
                for id in ids {
                    let Some(result) = session.matches.get(&id) else {
                        return store.save(session).map_err(not_saved);
                    };
                    updates.insert(id, result.clone());
                }
                if store.save_matches(session, &updates).map_err(not_saved)? {
                    return Ok(());
                }
            }
        }
        store.save(session).map_err(not_saved)
    }
}

fn not_saved(error: String) -> UserMessage {
    MessageCode::ChangeNotSaved.saying(error)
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
    ) -> Result<Self, UserMessage> {
        match self {
            Self::Replace(next, edit) => {
                if let Some(session) = &next {
                    store.save(session).map_err(not_saved)?;
                }
                Ok(Self::Replace(next, edit))
            }
            Self::Matches(page, updates) => {
                let session = previous.expect("validated resident match session");
                if store.save_matches(&session, &updates).map_err(not_saved)? {
                    return Ok(Self::Matches(page, updates));
                }
                let mut next = Box::new((*session).clone());
                next.matches.extend(updates);
                store.save(&next).map_err(not_saved)?;
                Ok(Self::Replace(Some(next), QueueEdit::Display(page)))
            }
        }
    }

    // Decide ownership only while holding the slot. A reader can arrive
    // at any time during persistence. Defer shared copies to the blocking pool.
    fn publish_or_defer<L>(
        self,
        slot: &mut SessionResidency<L>,
    ) -> Option<impl FnOnce() -> (Session, QueueEdit) + Send + 'static> {
        match self {
            Self::Replace(next, edit) => slot.publish(next.map(|s| *s), edit),
            Self::Matches(page, updates) => {
                let SessionResidency::Resident(Some(session), changes) = slot else {
                    unreachable!("review pinned by persistence gate")
                };
                if let Some(unique) = Arc::get_mut(session) {
                    unique.matches.extend(updates);
                    changes.display_changed(page);
                } else {
                    let source = Arc::clone(session);
                    return Some(move || {
                        let mut next = Arc::unwrap_or_clone(source);
                        next.matches.extend(updates);
                        (next, QueueEdit::Display(page))
                    });
                }
            }
        }
        None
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
    ) -> Result<Option<Self>, UserMessage> {
        let session = previous.ok_or(MessageCode::ImportNotActive)?;
        if session.lastfm_username != username
            || (session.spotify_account_id.is_some()
                && session.spotify_account_id.as_deref() != Some(spotify_account_id))
            || !review_phase_allowed(session.phase)
        {
            return Err(MessageCode::ImportNotActive
                .saying("The Last.fm import is no longer active for this account or phase."));
        }
        let batches = review_batches_for_read(session);
        let Some(batch) = batches.iter().find(|batch| batch.page == batch_id) else {
            return Err(MessageCode::ImportBatchNotFound.into());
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
            return Err(MessageCode::ImportReviewChanged
                .saying("A match does not belong to this review batch."));
        }
        if session.collection_album_matches.contains_key(&batch_id)
            && results.iter().any(MatchResult::includes_release)
        {
            return Err(MessageCode::ImportUsesAlbumMatches
                .saying("Release matching is unavailable after switching to album matches."));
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
    prepare: impl FnOnce(Option<&Session>) -> Result<(Option<SessionMutation>, R), UserMessage>,
    recovery_required: impl FnOnce() + Send + 'static,
) -> Result<R, UserMessage> {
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
        async {
            let saved = tokio::task::spawn_blocking(move || change.persist(previous, &store))
                .await
                .map_err(|error| format!("Last.fm import persistence task stopped: {error}"))??;
            let deferred = {
                let mut slot = current.lock().await;
                saved.publish_or_defer(&mut *slot)
            };
            if let Some(copy) = deferred {
                let (next, edit) = tokio::task::spawn_blocking(copy)
                    .await
                    .map_err(|error| format!("Last.fm import publication task stopped: {error}"))?;
                current.lock().await.publish(Some(next), edit);
            }
            Ok::<_, UserMessage>(())
        }
        .await
        .inspect_err(|_| recovery_required())?;
        drop(gate);
        Ok::<_, UserMessage>(result)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[test]
fn reader_arriving_after_match_save_defers_the_copy_until_after_unlock() {
    use super::review::{
        build_review_batches,
        model::{ImportPhase, SourceRow},
    };
    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    let mut session = Session::new("user".into(), "spotify".into(), 42);
    session.phase = ImportPhase::Review;
    session.rows.push(SourceRow {
        stable_id: "id".into(),
        artist: "Artist".into(),
        album: "Album".into(),
        track: "Track".into(),
        variants: vec![],
        play_count: 1,
        earliest: 1,
        latest: 1,
    });
    session.batches = build_review_batches(&session.rows);
    store.save(&session).unwrap();
    let result = MatchResult {
        source_id: "id".into(),
        search_term: "query".into(),
        selected_uri: None,
        confidence: None,
        candidates: Default::default(),
        track_matches: BTreeMap::new(),
    };
    let change = SessionMutation::matches(
        Some(&session),
        "user",
        "spotify",
        session.batches[0].page,
        vec![result],
        None,
    )
    .unwrap()
    .unwrap();
    let source = Arc::new(session);
    let mut slot: SessionResidency =
        SessionResidency::Resident(Some(source.clone()), Default::default());
    let saved = change.0.persist(Some(source), &store).unwrap();
    let SessionResidency::Resident(Some(current), _) = &slot else {
        panic!()
    };
    let reader = Arc::clone(current);
    let copy = saved
        .publish_or_defer(&mut slot)
        .expect("late reader must defer the copy");
    let (next, _) = copy();
    assert!(reader.matches.is_empty());
    assert_eq!(next.matches["id"].search_term, "query");
    assert_eq!(store.load().unwrap().unwrap(), next);
}

#[test]
fn queued_picker_writes_merge_sources_and_checkpoint_mixed_edits() {
    use SessionWrite::*;
    let change = |key: &str| Matches([key.to_owned()].into());
    let mut pending = None;
    change("a").queue(&mut pending);
    change("b").queue(&mut pending);
    change("a").queue(&mut pending);
    assert_eq!(
        pending,
        Some(Matches(["a".to_owned(), "b".to_owned()].into()))
    );
    Draft.queue(&mut pending);
    assert_eq!(pending, Some(Checkpoint));
    change("c").queue(&mut pending);
    assert_eq!(pending, Some(Checkpoint));
    let mut draft = Some(Draft);
    change("d").queue(&mut draft);
    assert_eq!(draft, Some(Checkpoint));
}
