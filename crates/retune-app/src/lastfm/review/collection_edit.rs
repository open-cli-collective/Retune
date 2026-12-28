//! Apply one collection edit to an owned session. The caller publishes
//! the returned session only after every check and rerank succeeds.
use super::*;
use crate::message::{MessageCode, UserMessage};

pub struct CollectionTarget {
    cache_id: String,
    batch_id: u32,
    artist: String,
    album: String,
    source_ids: Vec<String>,
}

impl CollectionTarget {
    pub fn capture(
        session: &LastFmImportSessionV2,
        batch_id: u32,
        artist: &str,
    ) -> Result<Self, UserMessage> {
        let (batch, album) = requested_collection_batch_with_album(session, batch_id, artist)?;
        Ok(Self {
            cache_id: session.cache_id.clone(),
            batch_id,
            artist: artist.into(),
            album,
            source_ids: batch.source_ids,
        })
    }

    pub fn validate(&self, session: &LastFmImportSessionV2) -> Result<(), UserMessage> {
        let (batch, album) =
            requested_collection_batch_with_album(session, self.batch_id, &self.artist)?;
        if session.cache_id != self.cache_id
            || batch.source_ids != self.source_ids
            || album != self.album
            || !review_phase_allowed(session.phase)
        {
            return Err(MessageCode::ImportReviewChanged
                .saying("Last.fm collection changed while loading details."));
        }
        Ok(())
    }
    pub fn batch_id(&self) -> u32 {
        self.batch_id
    }
}

pub struct AlbumRequest {
    target: CollectionTarget,
    uri: String,
    cached: bool,
    add: bool,
}

impl AlbumRequest {
    pub fn prepare(
        session: &LastFmImportSessionV2,
        batch_id: u32,
        artist: &str,
        uri: &str,
        add: bool,
    ) -> Result<Self, UserMessage> {
        if !valid_collection_album_uri(uri) {
            return Err(MessageCode::SpotifyLinkInvalid {
                expected: "album".into(),
            }
            .saying("Choose a valid Spotify album URI."));
        }
        let target = CollectionTarget::capture(session, batch_id, artist)?;
        let cached = session
            .collection_album_matches
            .get(&batch_id)
            .is_some_and(|s| s.cached_candidates.iter().any(|c| c.matching.uri == uri));
        Ok(Self {
            target,
            uri: uri.into(),
            cached,
            add,
        })
    }
    pub fn fetch_uri(&self) -> Option<&str> {
        (!self.cached).then_some(self.uri.as_str())
    }
    pub fn batch_id(&self) -> u32 {
        self.target.batch_id
    }
    pub fn adding(&self) -> bool {
        self.add
    }
    pub fn finish(
        self,
        mut session: LastFmImportSessionV2,
        candidate: Option<CollectionAlbumCandidate>,
        membership: &dyn CollectionLookup,
        mappings: &LastFmMappings,
    ) -> Result<(LastFmImportSessionV2, String), UserMessage> {
        self.target.validate(&session)?;
        let batch_id = self.target.batch_id;
        let state = session
            .collection_album_matches
            .entry(batch_id)
            .or_default();
        if let Some(candidate) = candidate {
            if candidate.matching.uri != self.uri || candidate.matching.track_uris.is_empty() {
                return Err(MessageCode::SpotifyUnavailable
                    .saying("Spotify returned an invalid or empty album preview."));
            }
            // Another request may already have warmed this entry.
            if !state
                .cached_candidates
                .iter()
                .any(|c| c.matching.uri == self.uri)
            {
                state.cached_candidates.push(candidate);
            }
        } else if !state
            .cached_candidates
            .iter()
            .any(|c| c.matching.uri == self.uri)
        {
            return Err("Preview the Spotify album before adding it.".into());
        }
        if self.add && !state.selected_album_uris.contains(&self.uri) {
            state.selected_album_uris.push(self.uri);
        }
        rerank_collection_session(&mut session, batch_id, membership, mappings)?;
        Ok((session, self.target.album))
    }
}
pub fn valid_collection_album_uri(uri: &str) -> bool {
    uri.strip_prefix("spotify:album:")
        .is_some_and(|id| !id.is_empty() && !id.contains(':'))
}

pub fn remove_collection_selection(
    mut session: LastFmImportSessionV2,
    batch_id: u32,
    artist: &str,
    uri: &str,
    membership: &dyn CollectionLookup,
    mappings: &LastFmMappings,
) -> Result<(LastFmImportSessionV2, String), UserMessage> {
    let (_, album) = requested_collection_batch_with_album(&session, batch_id, artist)?;
    let state = session
        .collection_album_matches
        .get_mut(&batch_id)
        .ok_or_else(|| {
            MessageCode::ImportReviewChanged.saying("That Spotify album is not in the match set.")
        })?;
    let before = state.selected_album_uris.len();
    state.selected_album_uris.retain(|selected| selected != uri);
    if state.selected_album_uris.len() == before {
        return Err(
            MessageCode::ImportReviewChanged.saying("That Spotify album is not in the match set.")
        );
    }
    state.full_album_choices.remove(uri);
    state.automatic_selection_disabled = true;
    rerank_collection_session(&mut session, batch_id, membership, mappings)?;
    Ok((session, album))
}

pub fn set_collection_import(
    mut session: LastFmImportSessionV2,
    batch_id: u32,
    artist: &str,
    uri: &str,
    enabled: bool,
) -> Result<(LastFmImportSessionV2, String), UserMessage> {
    let (_, album) = requested_collection_batch_with_album(&session, batch_id, artist)?;
    let state = session
        .collection_album_matches
        .get_mut(&batch_id)
        .ok_or_else(|| {
            MessageCode::ImportReviewChanged.saying("That Spotify album is not in the match set.")
        })?;
    if !state
        .selected_album_uris
        .iter()
        .any(|selected| selected == uri)
    {
        return Err(
            MessageCode::ImportReviewChanged.saying("That Spotify album is not in the match set.")
        );
    }
    state.full_album_choices.insert(uri.to_owned(), enabled);
    Ok((session, album))
}

impl CollectionTarget {
    pub fn seed(
        self,
        mut session: LastFmImportSessionV2,
        candidates: Vec<CollectionAlbumCandidate>,
        selected_uri: Option<String>,
        membership: &dyn CollectionLookup,
        mappings: &LastFmMappings,
    ) -> Result<(LastFmImportSessionV2, ()), UserMessage> {
        self.validate(&session)?;
        let batch_id = self.batch_id;
        if session.collection_album_matches.contains_key(&batch_id) {
            return Ok((session, ()));
        }
        if candidates.iter().any(|candidate| {
            !candidate.matching.uri.starts_with("spotify:album:")
                || candidate.matching.track_uris.is_empty()
        }) {
            return Err(MessageCode::SpotifyUnavailable
                .saying("Spotify returned an invalid or empty album match."));
        }
        let selected_album_uris = match selected_uri {
            Some(uri)
                if candidates
                    .iter()
                    .any(|candidate| candidate.matching.uri == uri) =>
            {
                vec![uri]
            }
            Some(_) => return Err("The automatic Spotify album match is invalid.".into()),
            None => Vec::new(),
        };
        session.collection_album_matches.insert(
            batch_id,
            CollectionAlbumMatchState {
                cached_candidates: candidates,
                selected_album_uris,
                ..CollectionAlbumMatchState::default()
            },
        );
        rerank_collection_session(&mut session, batch_id, membership, mappings)?;
        Ok((session, ()))
    }
}

/// The write set of one collection operation. Stage against the resident
/// session and publish under the same writer gate. A failed operation never
/// touches the published session.
pub struct CollectionPatch {
    batch_id: u32,
    account: String,
    state: Option<CollectionAlbumMatchState>,
    matches: BTreeMap<String, MatchResult>,
    options: BTreeMap<String, PageOptions>,
}

impl CollectionPatch {
    pub fn stage<R>(
        current: &LastFmImportSessionV2,
        username: &str,
        account: &str,
        batch_id: u32,
        activation: Option<(&str, &str)>,
        edit: impl FnOnce(LastFmImportSessionV2) -> Result<(LastFmImportSessionV2, R), UserMessage>,
    ) -> Result<(Option<Self>, R), UserMessage> {
        if current.lastfm_username != username
            || current
                .spotify_account_id
                .as_deref()
                .is_some_and(|id| id != account)
            || !review_phase_allowed(current.phase)
        {
            return Err(MessageCode::ImportNotActive
                .saying("The Last.fm import is no longer active for this account or phase."));
        }
        let batches = review_batches_for_read(current);
        let batch = batches
            .iter()
            .find(|b| b.page == batch_id)
            .ok_or(MessageCode::ImportBatchNotFound)?;
        let mut scoped =
            LastFmImportSessionV2::new(username.into(), account.into(), current.history_to);
        scoped.phase = current.phase;
        scoped.cache_id.clone_from(&current.cache_id);
        scoped.batches.push(batch.clone());
        // Preserve source order and duplicate IDs for legacy sessions.
        let ids = batch
            .source_ids
            .iter()
            .collect::<std::collections::HashSet<_>>();
        scoped.rows = current
            .rows
            .iter()
            .filter(|r| ids.contains(&r.stable_id))
            .cloned()
            .collect();
        for id in ids {
            if let Some(value) = current.matches.get(id) {
                scoped.matches.insert(id.clone(), value.clone());
            }
            if let Some(value) = current.decisions.get(id) {
                scoped.decisions.insert(id.clone(), value.clone());
            }
            if current.archived_source_ids.contains(id) {
                scoped.archived_source_ids.insert(id.clone());
            }
        }
        if let Some(value) = current.collection_album_matches.get(&batch_id) {
            scoped
                .collection_album_matches
                .insert(batch_id, value.clone());
        }
        if let Some((artist, album)) = activation {
            for key in [
                batch_options_key(batch_id),
                format!("{artist}\u{1f}{album}"),
            ] {
                if let Some(value) = current.page_options.get(&key) {
                    scoped.page_options.insert(key, value.clone());
                }
            }
        }
        let (mut next, result) = edit(scoped)?;
        // Collection operations insert or update entries. Removal of a
        // selection changes the state value, never the enclosing map key.
        next.matches
            .retain(|id, value| current.matches.get(id) != Some(value));
        next.page_options
            .retain(|id, value| current.page_options.get(id) != Some(value));
        let state = next
            .collection_album_matches
            .remove(&batch_id)
            .filter(|value| current.collection_album_matches.get(&batch_id) != Some(value));
        if state.is_none()
            && next.matches.is_empty()
            && next.page_options.is_empty()
            && current.spotify_account_id.is_some()
        {
            return Ok((None, result));
        }
        Ok((
            Some(Self {
                batch_id,
                account: account.into(),
                state,
                matches: next.matches,
                options: next.page_options,
            }),
            result,
        ))
    }

    pub fn picker_write(
        &self,
        current: &LastFmImportSessionV2,
    ) -> crate::lastfm::mutation::SessionWrite {
        use crate::lastfm::mutation::SessionWrite;
        if current.spotify_account_id.as_deref() != Some(&self.account)
            || self.state.is_some()
            || !self.options.is_empty()
            || self.matches.is_empty()
            || (current
                .collection_album_matches
                .contains_key(&self.batch_id)
                && self.matches.values().any(MatchResult::includes_release))
        {
            return SessionWrite::Checkpoint;
        }
        SessionWrite::Matches(self.matches.keys().cloned().collect())
    }

    /// The overlay can only carry toggles on existing selections. Compare
    /// every other collection field explicitly so new fields require review.
    pub fn is_choice_only(&self, current: &LastFmImportSessionV2) -> bool {
        if current.spotify_account_id.as_deref() != Some(&self.account)
            || !self.matches.is_empty()
            || !self.options.is_empty()
        {
            return false;
        }
        let (Some(old), Some(next)) = (
            current.collection_album_matches.get(&self.batch_id),
            &self.state,
        ) else {
            return false;
        };
        let CollectionAlbumMatchState {
            cached_candidates,
            selected_album_uris,
            automatic_selection_disabled,
            injected_candidate_uris,
            full_album_choices,
        } = next;
        old.cached_candidates == *cached_candidates
            && old.selected_album_uris == *selected_album_uris
            && old.automatic_selection_disabled == *automatic_selection_disabled
            && old.injected_candidate_uris == *injected_candidate_uris
            && old
                .full_album_choices
                .keys()
                .all(|k| full_album_choices.contains_key(k))
            && full_album_choices.iter().all(|(uri, value)| {
                old.full_album_choices.get(uri) == Some(value) || selected_album_uris.contains(uri)
            })
    }

    pub fn apply(self, session: &mut LastFmImportSessionV2) {
        session.spotify_account_id = Some(self.account);
        if let Some(state) = self.state {
            session
                .collection_album_matches
                .insert(self.batch_id, state);
        }
        for (id, value) in self.matches {
            session.matches.insert(id, value);
        }
        for (id, value) in self.options {
            session.page_options.insert(id, value);
        }
    }
}
