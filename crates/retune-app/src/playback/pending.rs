//! A deferred login owns the unresolved request. A playback authorization
//! owns the precise prepared occurrence, including shuffle and display order.
use super::*;
use crate::playback_resources::{LibraryQueue, PlaybackResource, PlaylistQueue};

pub enum QueueRequest {
    Library(LibraryQueue),
    Playlist(PlaylistQueue),
    Resources(Vec<PlaybackResource>),
}

pub struct PlayRequest {
    pub queue: QueueRequest,
    pub start: Option<usize>,
}

#[derive(Debug)]
pub struct PlaylistRevision {
    pub id: String,
    pub generation: u64,
    pub metadata: u64,
}

impl PlaylistRevision {
    pub fn validate(&self, generation: u64, metadata: u64) -> Result<(), String> {
        if (self.generation, self.metadata) != (generation, metadata) {
            return Err("Playlist changed before playback. Select the track again.".into());
        }
        Ok(())
    }
}

pub(super) enum Pending {
    Login(PlayRequest),
    Staged(Snapshot),
    Prompt(Snapshot, PlaybackAuthorizationPrompt),
}

pub enum PendingRetry {
    Connected(PlayRequest, u64),
    Authorized(AuthorizedRetry),
}

pub struct AuthorizedRetry {
    snapshot: Snapshot,
    intent: u64,
}

impl AuthorizedRetry {
    pub fn playlist(&self) -> Option<&PlaylistRevision> {
        self.snapshot.tracks.playlist_revision()
    }
    pub fn target(&self) -> &SnapshotTrack {
        self.snapshot.current()
    }
}

impl Playback {
    /// Return the request immediately unless a Spotify target needs sign-in.
    pub fn begin_request(
        &self,
        request: PlayRequest,
        disconnected_target: Option<&str>,
    ) -> Result<Option<(PlayRequest, u64)>, String> {
        let intent = self.begin_play_intent();
        if disconnected_target.is_some_and(|uri| uri.starts_with("spotify:")) {
            use crate::playback_resources::{validate_request, validate_size, LibraryOrder};
            let index = request.start.unwrap_or_default();
            match &request.queue {
                QueueRequest::Resources(rows) => validate_request(rows, index)?,
                QueueRequest::Library(LibraryQueue {
                    order: LibraryOrder::Positions(rows),
                    ..
                })
                | QueueRequest::Playlist(PlaylistQueue {
                    positions: Some(rows),
                    ..
                }) => validate_size(rows.len(), index)?,
                _ => {}
            }
            let mut pending = self.pending.lock().unwrap();
            if self.is_current_play_intent(intent) {
                *pending = Some(Pending::Login(request));
            }
            return Ok(None);
        }
        Ok(Some((request, intent)))
    }

    /// A failed browser flow must not start music on an unrelated later login.
    pub fn login_failed(&self) {
        let mut pending = self.pending.lock().unwrap();
        if matches!(*pending, Some(Pending::Login(_))) {
            let old = pending.take();
            drop(pending);
            drop(old);
        }
    }

    pub(super) fn stage_retry(&self, intent: u64, snapshot: Snapshot) {
        let mut pending = self.pending.lock().unwrap();
        if self.is_current_play_intent(intent) && pending.is_none() {
            *pending = Some(Pending::Staged(snapshot));
        }
    }

    pub(super) fn confirm_retry(
        &self,
        prompt: &PlaybackAuthorizationPrompt,
        current: Option<&Snapshot>,
    ) {
        let mut pending = self.pending.lock().unwrap();
        if !self.is_current_play_intent(prompt.intent) {
            return;
        }
        let target = match pending.take() {
            Some(Pending::Staged(snapshot)) => Some(snapshot),
            Some(other) => {
                *pending = Some(other);
                return;
            }
            None => current.cloned(),
        };
        if let Some(snapshot) = target.filter(|s| {
            s.index < s.len()
                && s.current().id == prompt.target_track_id
                && s.current().uri == prompt.target_track_uri
        }) {
            *pending = Some(Pending::Prompt(snapshot, prompt.clone()));
        }
    }

    pub fn pending_prompt(&self) -> Option<PlaybackAuthorizationPrompt> {
        match self.pending.lock().unwrap().as_ref() {
            Some(Pending::Prompt(_, prompt)) => Some(prompt.clone()),
            _ => None,
        }
    }

    /// Consume at most once. A connection alone cannot satisfy a playback
    /// challenge. Newer commands supersede even an already claimed retry.
    pub fn take_retry(&self, connected: bool, authorized: bool) -> Option<PendingRetry> {
        let mut pending = self.pending.lock().unwrap();
        if !connected {
            return None;
        }
        let intent = self.current_play_intent();
        match pending.as_ref()? {
            Pending::Staged(_) => return None,
            Pending::Prompt(_, _) if !authorized => return None,
            _ => {}
        }
        match pending.take()? {
            Pending::Login(request) => Some(PendingRetry::Connected(request, intent)),
            Pending::Prompt(snapshot, _) => Some(PendingRetry::Authorized(AuthorizedRetry {
                snapshot,
                intent,
            })),
            Pending::Staged(_) => unreachable!(),
        }
    }

    pub async fn resume_authorized(
        &self,
        retry: AuthorizedRetry,
        client: Arc<LiveClient>,
    ) -> Result<PlayOutcome, String> {
        let mut backend = self.backend.lock().await;
        self.play_snapshot_locked(&mut backend, Some(client), retry.snapshot, retry.intent)
            .await
            .or_else(|err| play_outcome_from_error(err, retry.intent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback_resources::PlaybackResource;
    fn request(uri: &str) -> PlayRequest {
        PlayRequest {
            queue: QueueRequest::Resources(vec![PlaybackResource {
                id: 1,
                uri: uri.into(),
            }]),
            start: None,
        }
    }
    fn track(id: u64) -> SnapshotTrack {
        SnapshotTrack {
            id,
            uri: format!("spotify:track:{id}"),
            name: id.to_string(),
            art: String::new(),
            alb: String::new(),
            duration_secs: 100,
        }
    }
    fn prompt(intent: u64, id: u64) -> PlaybackAuthorizationPrompt {
        PlaybackError::authorization(PlaybackAuthorizationReason::Missing)
            .into_prompt(id, &track(id).uri, intent)
            .unwrap()
    }
    #[test]
    fn login_preserves_collection_start_and_files_supersede_login() {
        let p = Playback::default();
        let uri = "spotify:track:1";
        assert!(p.begin_request(request(uri), Some(uri)).unwrap().is_none());
        p.login_failed();
        assert!(p.take_retry(true, true).is_none());
        assert!(p.begin_request(request("invalid"), Some(uri)).is_err());
        assert!(p.begin_request(request(uri), Some(uri)).unwrap().is_none());
        assert!(p.take_retry(false, true).is_none());
        let Some(PendingRetry::Connected(req, _)) = p.take_retry(true, false) else {
            panic!()
        };
        assert_eq!(req.start, None);
        assert!(p.take_retry(true, true).is_none());
        p.begin_request(request(uri), Some(uri)).unwrap();
        assert!(p
            .begin_request(request("file:///a"), Some("file:///a"))
            .unwrap()
            .is_some());
        assert!(p.take_retry(true, true).is_none());
    }

    #[test]
    fn duplicate_occurrence_and_shuffled_order_survive_without_reprojection() {
        let p = Playback::default();
        let intent = p.begin_play_intent();
        let mut snapshot =
            Snapshot::new_with(vec![track(1), track(2), track(1)], None, true, |rows| {
                rows.reverse()
            });
        snapshot.index = 2;
        p.stage_retry(intent, snapshot.clone());
        p.confirm_retry(&prompt(intent, 1), None);
        assert!(p.take_retry(true, false).is_none());
        assert!(p.take_retry(false, true).is_none());
        let Some(PendingRetry::Authorized(retry)) = p.take_retry(true, true) else {
            panic!()
        };
        assert!(Arc::ptr_eq(&snapshot.tracks, &retry.snapshot.tracks));
        assert_eq!(retry.snapshot.index, 2);
        assert_eq!(retry.snapshot.order[2], 0);
        assert!(p.take_retry(true, true).is_none());
    }

    #[test]
    fn stale_prompts_do_not_replace_new_requests_or_match_a_reused_id() {
        let p = Playback::default();
        let old = p.begin_play_intent();
        let snapshot = Snapshot::new(vec![track(1)], 0);
        p.stage_retry(old, snapshot.clone());
        let new = p.begin_play_intent();
        p.confirm_retry(&prompt(old, 1), Some(&snapshot));
        let mut wrong = prompt(new, 1);
        wrong.target_track_uri = "spotify:track:other".into();
        p.confirm_retry(&wrong, Some(&snapshot));
        assert!(p.pending_prompt().is_none());
        p.confirm_retry(&prompt(new, 1), Some(&snapshot));
        assert!(p.pending_prompt().is_some());
        p.begin_play_intent();
        assert!(p.take_retry(true, true).is_none());
    }

    #[tokio::test]
    async fn advance_challenges_exact_duplicate_and_newer_click_supersedes_claim() {
        let p = Playback::default();
        p.set_requested_backend(PlaybackBackend::Local);
        p.state
            .lock()
            .await
            .reducer
            .set_snapshot(Some(Snapshot::new(vec![track(1), track(2), track(1)], 1)));
        let client = super::super::tests::client_without_playback_credentials();
        let PlayOutcome::PlaybackAuthorizationRequired(prompt) =
            p.next(Some(client.clone())).await.unwrap()
        else {
            panic!()
        };
        p.stop_for_authorization(Some(&client), prompt).await;
        let Some(PendingRetry::Authorized(retry)) = p.take_retry(true, true) else {
            panic!()
        };
        assert_eq!(retry.snapshot.index, 2);
        assert_eq!(retry.target().id, 1);
        p.begin_play_intent();
        assert_eq!(
            p.resume_authorized(retry, client).await.unwrap(),
            PlayOutcome::Started
        );
        assert!(p.state.lock().await.reducer.snapshot().is_none());
    }

    #[test]
    fn changed_playlist_or_metadata_rejects_retry() {
        let source = PlaylistRevision {
            id: "playlist".into(),
            generation: 5,
            metadata: 7,
        };
        assert!(source.validate(5, 7).is_ok());
        assert!(source.validate(6, 7).is_err());
        assert!(source.validate(5, 8).is_err());
    }
}
