//! Durable review edits. The host provides a recovered, resident session
//! and serializes writers with the same gate used for parking and restore.
use super::{
    residency::{QueueEdit, SessionResidency},
    review::model::LastFmImportSessionV2 as Session,
    storage::ImportSessionStore,
};
use std::sync::Arc;
use tokio::sync::{Mutex, OwnedMutexGuard};

pub struct SessionMutation {
    next: Option<Session>,
    edit: QueueEdit,
}

impl SessionMutation {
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
