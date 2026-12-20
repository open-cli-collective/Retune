//! Apply one collection edit to an owned session. The caller publishes
//! the returned session only after every check and rerank succeeds.
use super::*;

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
    ) -> Result<Self, String> {
        let (batch, album) = requested_collection_batch_with_album(session, batch_id, artist)?;
        Ok(Self {
            cache_id: session.cache_id.clone(),
            batch_id,
            artist: artist.into(),
            album,
            source_ids: batch.source_ids,
        })
    }

    pub fn validate(&self, session: &LastFmImportSessionV2) -> Result<(), String> {
        let (batch, album) =
            requested_collection_batch_with_album(session, self.batch_id, &self.artist)?;
        if session.cache_id != self.cache_id
            || batch.source_ids != self.source_ids
            || album != self.album
            || !review_phase_allowed(session.phase)
        {
            return Err("Last.fm collection changed while loading details.".into());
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
    ) -> Result<Self, String> {
        if !valid_collection_album_uri(uri) {
            return Err("Choose a valid Spotify album URI.".into());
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
    ) -> Result<(LastFmImportSessionV2, String), String> {
        self.target.validate(&session)?;
        let batch_id = self.target.batch_id;
        let state = session
            .collection_album_matches
            .entry(batch_id)
            .or_default();
        if let Some(candidate) = candidate {
            if candidate.matching.uri != self.uri || candidate.matching.track_uris.is_empty() {
                return Err("Spotify returned an invalid or empty album preview.".into());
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
) -> Result<(LastFmImportSessionV2, String), String> {
    let (_, album) = requested_collection_batch_with_album(&session, batch_id, artist)?;
    let state = session
        .collection_album_matches
        .get_mut(&batch_id)
        .ok_or_else(|| "That Spotify album is not in the match set.".to_string())?;
    let before = state.selected_album_uris.len();
    state.selected_album_uris.retain(|selected| selected != uri);
    if state.selected_album_uris.len() == before {
        return Err("That Spotify album is not in the match set.".into());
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
) -> Result<(LastFmImportSessionV2, String), String> {
    let (_, album) = requested_collection_batch_with_album(&session, batch_id, artist)?;
    let state = session
        .collection_album_matches
        .get_mut(&batch_id)
        .ok_or_else(|| "That Spotify album is not in the match set.".to_string())?;
    if !state
        .selected_album_uris
        .iter()
        .any(|selected| selected == uri)
    {
        return Err("That Spotify album is not in the match set.".into());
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
    ) -> Result<(LastFmImportSessionV2, ()), String> {
        self.validate(&session)?;
        let batch_id = self.batch_id;
        if session.collection_album_matches.contains_key(&batch_id) {
            return Ok((session, ()));
        }
        if candidates.iter().any(|candidate| {
            !candidate.matching.uri.starts_with("spotify:album:")
                || candidate.matching.track_uris.is_empty()
        }) {
            return Err("Spotify returned an invalid or empty album match.".into());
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
