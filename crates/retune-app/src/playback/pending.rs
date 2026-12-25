//! A deferred login owns the unresolved request. A playback authorization
//! owns the precise prepared occurrence, including shuffle and display order.
use super::*;
use crate::playback_resources::{LibraryQueue, PlaybackResource, PlaylistQueue};
use std::sync::{atomic::AtomicBool, Weak};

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
    Login(PlayRequest, Option<Weak<AtomicBool>>),
    Staged(Snapshot),
    Claimed(Snapshot),
    Prompt(Snapshot, PlaybackAuthorizationPrompt),
}

impl Pending {
    pub(super) fn snapshot_mut(&mut self) -> Option<&mut Snapshot> {
        match self {
            Self::Login(..) => None,
            Self::Staged(s) | Self::Prompt(s, _) | Self::Claimed(s) => Some(s),
        }
    }
}

pub enum PendingRetry {
    Connected(PlayRequest, u64),
    Authorized(AuthorizedRetry),
}

pub struct AuthorizedRetry {
    tracks: Arc<QueueTracks>,
    /// Where playback goes on, for tests.
    #[cfg(test)]
    occurrence: usize,
    intent: u64,
}

impl AuthorizedRetry {
    pub fn playlist(&self) -> Option<&PlaylistRevision> {
        self.tracks.playlist_revision()
    }
    #[cfg(test)]
    pub fn target(&self) -> &SnapshotTrack {
        self.tracks.at(self.occurrence)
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
                *pending = Some(Pending::Login(request, None));
            }
            return Ok(None);
        }
        Ok(Some((request, intent)))
    }

    // Admission can lag behind the play command. Tag only the request that
    // actually joined this flow. A weak identity does not extend the listener.
    pub(crate) fn join_login(&self, attempt: &Arc<AtomicBool>) {
        if let Some(Pending::Login(_, owner)) = self.pending.lock().unwrap().as_mut() {
            *owner = Some(Arc::downgrade(attempt));
        }
    }

    pub fn login_failed(&self) {
        self.discard_login(None);
    }

    pub(crate) fn discard_login(&self, attempt: Option<&Arc<AtomicBool>>) {
        let mut pending = self.pending.lock().unwrap();
        let Some(Pending::Login(_, owner)) = pending.as_ref() else {
            return;
        };
        let matches = match (owner, attempt) {
            (None, None) => true,
            (Some(owner), Some(attempt)) => owner.ptr_eq(&Arc::downgrade(attempt)),
            _ => false,
        };
        if matches {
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

    pub(crate) fn claim_login(&self, attempt: &Arc<AtomicBool>) -> Option<PendingRetry> {
        let mut pending = self.pending.lock().unwrap();
        let Pending::Login(_, Some(owner)) = pending.as_ref()? else {
            return None;
        };
        if !owner.ptr_eq(&Arc::downgrade(attempt)) {
            return None;
        }
        let Pending::Login(request, _) = pending.take()? else {
            unreachable!()
        };
        Some(PendingRetry::Connected(request, self.current_play_intent()))
    }

    /// Consume at most once. A connection alone cannot satisfy a playback
    /// challenge. Newer commands supersede even an already claimed retry.
    pub fn take_retry(&self, connected: bool, authorized: bool) -> Option<PendingRetry> {
        let mut pending = self.pending.lock().unwrap();
        if !connected {
            return None;
        }
        let intent = self.current_play_intent();
        if !authorized || !matches!(pending.as_ref(), Some(Pending::Prompt(..))) {
            return None;
        }
        let Pending::Prompt(snapshot, _) = pending.take()? else {
            unreachable!()
        };
        let claim = AuthorizedRetry {
            tracks: Arc::clone(&snapshot.tracks),
            #[cfg(test)]
            occurrence: snapshot.order[snapshot.index],
            intent,
        };
        *pending = Some(Pending::Claimed(snapshot));
        Some(PendingRetry::Authorized(claim))
    }

    // Keep the live order editable during asynchronous playlist access checks.
    fn consume_claim(&self, retry: &AuthorizedRetry) -> Option<Snapshot> {
        let mut pending = self.pending.lock().unwrap();
        if !self.is_current_play_intent(retry.intent)
            || !matches!(pending.as_ref(), Some(Pending::Claimed(s)) if Arc::ptr_eq(&s.tracks,&retry.tracks))
        {
            return None;
        }
        let Some(Pending::Claimed(snapshot)) = pending.take() else {
            unreachable!()
        };
        Some(snapshot)
    }

    pub fn discard_retry(&self, retry: AuthorizedRetry) -> bool {
        self.consume_claim(&retry).is_some()
    }

    pub async fn resume_authorized(
        &self,
        retry: AuthorizedRetry,
        client: Arc<LiveClient>,
    ) -> Result<PlayOutcome, String> {
        let mut backend = self.backend.lock().await;
        let Some(snapshot) = self.consume_claim(&retry) else {
            return Ok(PlayOutcome::Started);
        };
        self.play_snapshot_locked(&mut backend, Some(client), snapshot, retry.intent)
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
        let session = crate::spotify_session::SpotifySession::default();
        let Some(PendingRetry::Connected(req, _)) = session
            .begin_login("client".into(), &p)
            .unwrap()
            .unwrap()
            .finish_login()
        else {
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
    fn failed_login_retires_joiners_before_admitting_the_next_play() {
        let session = crate::spotify_session::SpotifySession::default();
        let p = Playback::default();
        let login = || session.begin_login("client".into(), &p);
        let uri = "spotify:track:1";
        let failed = login().unwrap().unwrap();
        // A request admitted immediately before teardown joins the failed flow.
        assert!(p.begin_request(request(uri), Some(uri)).unwrap().is_none());
        assert!(login().unwrap().is_none());
        drop(failed);
        assert!(p.pending.lock().unwrap().is_none());
        // Admission after teardown must own a fresh attempt and keep its request.
        assert!(p.begin_request(request(uri), Some(uri)).unwrap().is_none());
        assert!(login().unwrap().unwrap().finish_login().is_some());
    }

    #[test]
    fn failed_attempt_cannot_discard_a_new_play_waiting_for_admission() {
        let session = crate::spotify_session::SpotifySession::default();
        let p = Playback::default();
        let login = || session.begin_login("client".into(), &p);
        let uri = "spotify:track:1";
        assert!(p.begin_request(request(uri), Some(uri)).unwrap().is_none());
        let old = login().unwrap().unwrap();
        let newer = "spotify:track:2";
        assert!(p
            .begin_request(request(newer), Some(newer))
            .unwrap()
            .is_none());
        drop(old);
        let claimed = login().unwrap().unwrap().finish_login();
        let Some(PendingRetry::Connected(
            PlayRequest {
                queue: QueueRequest::Resources(rows),
                ..
            },
            _,
        )) = claimed
        else {
            panic!()
        };
        assert_eq!(rows[0].uri, newer);
    }

    #[test]
    fn successful_login_claim_is_fixed_before_next_admission() {
        let session = crate::spotify_session::SpotifySession::default();
        let p = Playback::default();
        let login = || session.begin_login("client".into(), &p).unwrap().unwrap();
        let first = "spotify:track:1";
        let second = "spotify:track:2";
        p.begin_request(request(first), Some(first)).unwrap();
        let claim = login().finish_login();
        p.begin_request(request(second), Some(second)).unwrap();
        let next = login();
        let Some(PendingRetry::Connected(req, intent)) = claim else {
            panic!()
        };
        let QueueRequest::Resources(rows) = req.queue else {
            panic!()
        };
        assert_eq!(rows[0].uri, first);
        assert!(!p.is_current_play_intent(intent));
        assert!(p.take_retry(true, true).is_none());
        drop(next);
        assert!(p.pending.lock().unwrap().is_none());
    }

    #[test]
    fn only_a_live_web_login_can_keep_a_deferred_request() {
        let session = crate::spotify_session::SpotifySession::default();
        let p = Playback::default();
        let login = || session.begin_login("client".into(), &p);
        let active = login().unwrap().unwrap();
        let uri = "spotify:track:1";
        assert!(p.begin_request(request(uri), Some(uri)).unwrap().is_none());
        assert!(login().unwrap().is_none());
        assert!(matches!(
            *p.pending.lock().unwrap(),
            Some(Pending::Login(_, Some(_)))
        ));
        let listener = active.cancellation_flag();
        drop(active);
        assert!(p.begin_request(request(uri), Some(uri)).unwrap().is_none());
        assert!(login().is_err());
        drop(listener);
        assert!(login().unwrap().unwrap().finish_login().is_none());
        assert!(p.take_retry(true, false).is_none());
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
        assert!(Arc::ptr_eq(&snapshot.tracks, &retry.tracks));
        let resumed = p.consume_claim(&retry).unwrap();
        assert_eq!(resumed.index, 2);
        assert_eq!(resumed.order[2], 0);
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
        assert_eq!(retry.occurrence, 2);
        assert_eq!(retry.target().id, 1);
        p.begin_play_intent();
        assert_eq!(
            p.resume_authorized(retry, client).await.unwrap(),
            PlayOutcome::Started
        );
        assert!(p.state.lock().await.reducer.snapshot().is_none());
    }

    #[tokio::test]
    async fn pending_and_claimed_orders_follow_edits_and_shuffle_changes() {
        let p = Playback::default();
        p.set_shuffle(true).await;
        let intent = p.begin_play_intent();
        let s = Snapshot::new_with((1..=6).map(track).collect::<Vec<_>>(), None, true, |rows| {
            rows.swap(0, 1)
        });
        p.stage_retry(intent, s);
        p.exclude_track(3).await;
        p.confirm_retry(&prompt(intent, 2), None);
        p.exclude_track(4).await;
        let Some(PendingRetry::Authorized(retry)) = p.take_retry(true, true) else {
            panic!()
        };
        p.exclude_track(5).await;
        p.set_shuffle(false).await;
        let resumed = p.consume_claim(&retry).unwrap();
        assert_eq!(resumed.current().id, 2);
        assert_eq!(resumed.index, 1);
        assert_eq!(resumed.len(), 3);
        assert_eq!(resumed.track_at(2).id, 6);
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
