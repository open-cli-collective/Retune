//! Host-independent picker decisions and collection changes.
use super::*;
use crate::message::{MessageCode, UserMessage};

pub fn batch_projection_for_session(
    session: &LastFmImportSessionV2,
    batch_id: u32,
) -> Option<BatchProjection> {
    let batches = review_batches_for_read(session);
    let batch = batches.iter().find(|b| b.page == batch_id)?;
    Some(picker_projection(session, batch))
}

pub(super) fn picker_projection(
    session: &LastFmImportSessionV2,
    batch: &ImportBatch,
) -> BatchProjection {
    batch_projection_with(batch, || {
        derived_batch_projection(&preview::scoped_rows(session, batch))
    })
}

pub fn batch_is_collection_shaped_for_id(session: &LastFmImportSessionV2, batch_id: u32) -> bool {
    batch_projection_for_session(session, batch_id)
        .is_some_and(|projection| projection.collection_shaped)
        || session.collection_album_matches.contains_key(&batch_id)
}

pub fn requested_batch_containing_source(
    session: &LastFmImportSessionV2,
    batch_id: u32,
    source_id: &str,
) -> Option<ImportBatch> {
    review_batches_for_read(session)
        .iter()
        .find(|batch| batch.page == batch_id && batch.source_ids.iter().any(|id| id == source_id))
        .cloned()
}

pub fn requested_collection_batch_with_album(
    session: &LastFmImportSessionV2,
    batch_id: u32,
    artist: &str,
) -> Result<(ImportBatch, String), UserMessage> {
    let Some(batch) = review_batches_for_read(session)
        .iter()
        .find(|batch| batch.page == batch_id)
        .cloned()
    else {
        return Err(MessageCode::ImportBatchNotFound.into());
    };
    let batch_rows = preview::scoped_rows(session, &batch);
    if batch_rows.len() != batch.source_ids.len() {
        return Err(MessageCode::ImportNotForThisBatch
            .saying("Album matching is available only for collection batches."));
    }
    let projection = batch_projection(&batch, &batch_rows);
    if projection.representative_artist != artist
        || (!projection.collection_shaped
            && !session.collection_album_matches.contains_key(&batch_id))
    {
        return Err(MessageCode::ImportNotForThisBatch
            .saying("Album matching is available only for collection batches."));
    }
    Ok((batch, projection.representative_album))
}

#[cfg(test)]
pub fn select_match_in_session(
    session: &mut LastFmImportSessionV2,
    batch_id: u32,
    source_id: &str,
    uri: &str,
) -> Result<(String, String), UserMessage> {
    let picker = PickerBatch::new(session, batch_id)?;
    picker.select(session, source_id, uri)?;
    Ok(picker.identity())
}

// Selections only change matches. Resolve immutable membership and labels
// once, but consult the evolving matches for each choice in request order.
struct PickerBatch {
    batch: ImportBatch,
    projection: BatchProjection,
    positions: HashMap<String, usize>,
}

impl PickerBatch {
    fn new(session: &LastFmImportSessionV2, batch_id: u32) -> Result<Self, UserMessage> {
        let batch = review_batches_for_read(session)
            .iter()
            .find(|batch| batch.page == batch_id)
            .ok_or_else(|| {
                MessageCode::ImportReviewChanged
                    .saying("The source row does not belong to this review batch.")
            })?
            .clone();
        let wanted = batch
            .source_ids
            .iter()
            .map(String::as_str)
            .collect::<HashSet<_>>();
        let mut positions = HashMap::with_capacity(wanted.len());
        let mut rows = HashMap::with_capacity(wanted.len());
        for (i, row) in session.rows.iter().enumerate() {
            if wanted.contains(row.stable_id.as_str()) {
                // Legacy duplicate IDs use the first source for editing and
                // the last source for display, as in source_row_map.
                positions.entry(row.stable_id.clone()).or_insert(i);
                rows.insert(row.stable_id.as_str(), row);
            }
        }
        let projection = batch_projection(&batch, &batch_rows(&batch, &rows));
        Ok(Self {
            batch,
            projection,
            positions,
        })
    }

    fn identity(self) -> (String, String) {
        (
            self.projection.representative_artist,
            self.projection.representative_album,
        )
    }

    fn select(
        &self,
        session: &mut LastFmImportSessionV2,
        source_id: &str,
        uri: &str,
    ) -> Result<(), UserMessage> {
        let batch = &self.batch;
        let Some(&pos) = self.positions.get(source_id) else {
            let known = session.rows.iter().any(|r| r.stable_id == source_id);
            return Err(MessageCode::ImportReviewChanged.saying(if known {
                "The source row does not belong to this review batch."
            } else {
                "Unknown Last.fm import source row."
            }));
        };
        let row = &session.rows[pos];
        let (row_artist, row_album, row_track) = (&row.artist, &row.album, &row.track);
        let explicit_album = session.matches.get(source_id).is_some_and(|result| {
            spotify_share_uri(&result.search_term, "album")
                .ok()
                .flatten()
                .as_deref()
                == Some(uri)
        });
        let candidate = session
            .matches
            .get(source_id)
            .and_then(|result| {
                result
                    .candidates
                    .iter()
                    .find(|candidate| candidate.uri == uri)
                    .cloned()
            })
            .or_else(|| self.selected_album_track_candidate(session, source_id, row_album, uri))
            .or_else(|| {
                uri.starts_with("spotify:track:")
                    .then(|| {
                        batch.source_ids.iter().find_map(|id| {
                            session
                                .matches
                                .get(id)?
                                .candidates
                                .iter()
                                .find(|candidate| candidate.uri == uri)
                                .cloned()
                        })
                    })
                    .flatten()
            });
        let Some(candidate) = candidate else {
            return Err(MessageCode::ImportMatchUnsupported
                .saying("This source row has no Spotify candidates."));
        };
        if candidate.relation.is_none()
            && !candidate.uri.starts_with("spotify:track:")
            && !explicit_album
        {
            return Err(MessageCode::ImportMatchUnsupported.into());
        }
        if candidate.uri.starts_with("spotify:album:") {
            let related = session
                .rows
                .iter()
                .filter(|row| self.positions.contains_key(&row.stable_id))
                .cloned()
                .collect::<Vec<_>>();
            let mut group_track_matches = BTreeMap::new();
            for row in related {
                let Some(result) = session.matches.get_mut(&row.stable_id) else {
                    continue;
                };
                let Some(candidate) = result
                    .candidates
                    .iter()
                    .find(|candidate| candidate.uri == uri)
                    .cloned()
                else {
                    continue;
                };
                update_selected_release_match(result, &row, &candidate);
                if let Some(uri) = result.track_matches.get(&row.stable_id) {
                    group_track_matches.insert(row.stable_id, uri.clone());
                }
            }
            for row in session
                .rows
                .iter()
                .filter(|row| self.positions.contains_key(&row.stable_id))
            {
                if let Some(result) = session.matches.get_mut(&row.stable_id) {
                    result.track_matches = group_track_matches.clone();
                }
            }
        } else {
            let result = session
                .matches
                .entry(source_id.to_owned())
                .or_insert_with(|| MatchResult {
                    source_id: source_id.to_owned(),
                    search_term: track_search_term(row_artist, row_track),
                    confidence: None,
                    selected_uri: None,
                    candidates: Default::default(),
                    track_matches: BTreeMap::new(),
                });
            if !result
                .candidates
                .iter()
                .any(|existing| existing.uri == candidate.uri)
            {
                result.candidates_mut().push(candidate.clone());
            }
            let album_uri = session
                .matches
                .get(source_id)
                .and_then(|result| result.selected_uri.as_deref())
                .filter(|uri| uri.starts_with("spotify:album:"))
                .map(str::to_owned);
            if let Some(album_uri) = album_uri {
                let related_ids = session
                    .rows
                    .iter()
                    .filter(|row| self.positions.contains_key(&row.stable_id))
                    .map(|row| row.stable_id.clone())
                    .collect::<BTreeSet<_>>();
                let mut group_track_matches = BTreeMap::new();
                for id in &related_ids {
                    if let Some(result) = session.matches.get(id) {
                        for (mapped_id, mapped_uri) in &result.track_matches {
                            if related_ids.contains(mapped_id) {
                                group_track_matches.insert(mapped_id.clone(), mapped_uri.clone());
                            }
                        }
                    }
                }
                group_track_matches.insert(source_id.to_owned(), candidate.uri.clone());
                for id in related_ids {
                    if let Some(result) = session.matches.get_mut(&id) {
                        if result.selected_uri.as_deref() == Some(album_uri.as_str()) {
                            result.track_matches = group_track_matches.clone();
                        }
                    }
                }
            } else if let Some(result) = session.matches.get_mut(source_id) {
                update_selected_match(result, source_id, row_track, &candidate);
            }
        }
        Ok(())
    }

    fn selected_album_track_candidate(
        &self,
        session: &LastFmImportSessionV2,
        source_id: &str,
        row_album: &str,
        uri: &str,
    ) -> Option<AlbumCandidate> {
        let batch_id = self.batch.page;
        if row_album.is_empty()
            || self.projection.collection_shaped
            || session.collection_album_matches.contains_key(&batch_id)
        {
            return collection_selected_albums(session, batch_id)
                .into_iter()
                .find_map(|album| album_track_candidate(&album.matching, uri, false));
        }
        let result = session.matches.get(source_id)?;
        let selected_uri = result.selected_uri.as_deref()?;
        let album = result.candidates.iter().find(|candidate| {
            candidate.uri == selected_uri && selected_uri.starts_with("spotify:album:")
        })?;
        album_track_candidate(album, uri, false)
    }
}

pub fn spotify_share_uri(value: &str, expected_kind: &str) -> Result<Option<String>, UserMessage> {
    let value = value.trim();
    let parsed = if let Some(rest) = value.strip_prefix("spotify://") {
        let parts = rest.trim_end_matches('/').split('/').collect::<Vec<_>>();
        (parts.len() == 2).then(|| (parts[0], parts[1]))
    } else if let Some(rest) = value.strip_prefix("spotify:") {
        let parts = rest.split(':').collect::<Vec<_>>();
        (parts.len() == 2).then(|| (parts[0], parts[1]))
    } else if let Some(rest) = value.strip_prefix("https://open.spotify.com/") {
        let path = rest.split(['?', '#']).next().unwrap_or_default();
        let mut parts = path.trim_end_matches('/').split('/').collect::<Vec<_>>();
        if parts.first().is_some_and(|part| part.starts_with("intl-")) {
            parts.remove(0);
        }
        (parts.len() == 2).then(|| (parts[0], parts[1]))
    } else {
        return Ok(None);
    };
    let link_invalid = || {
        let expected = expected_kind.into();
        UserMessage::from(MessageCode::SpotifyLinkInvalid { expected })
    };
    let Some((kind, id)) = parsed else {
        return Err(link_invalid());
    };
    if kind != expected_kind {
        return Err(MessageCode::SpotifyLinkOfOtherKind {
            found: kind.into(),
            expected: expected_kind.into(),
        }
        .into());
    }
    if id.is_empty()
        || !id
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        return Err(link_invalid());
    }
    Ok(Some(format!("spotify:{kind}:{id}")))
}

fn share_selected_batch_tracks(
    session: &mut LastFmImportSessionV2,
    batch: &ImportBatch,
    contains: impl Fn(&str) -> bool,
) {
    let chosen = selected_batch_track_candidates(session, batch);
    if chosen.is_empty() {
        return;
    }
    let rows = session
        .rows
        .iter()
        .filter(|row| contains(&row.stable_id) && is_actionable(session, &row.stable_id))
        .cloned()
        .collect::<Vec<_>>();
    for row in rows {
        let previous = session.matches.get(&row.stable_id);
        if previous.is_some_and(|result| matched_track_uri(result, &row.stable_id).is_some()) {
            continue;
        }
        let shared = shared_track_candidates(&row, &chosen)
            .into_iter()
            .filter(|candidate| candidate.relation == Some(super::AlbumRelation::BestMatch))
            .collect::<Vec<_>>();
        if shared.is_empty() {
            continue;
        }
        let result = session
            .matches
            .entry(row.stable_id.clone())
            .or_insert_with(|| empty_track_match(&row));
        for candidate in shared {
            if let Some(existing) = result
                .candidates_mut()
                .iter_mut()
                .find(|existing| existing.uri == candidate.uri)
            {
                existing.relation = candidate.relation;
            } else {
                result.candidates_mut().push(candidate);
            }
        }
        let exact = shared_track_candidates(&row, &result.candidates)
            .into_iter()
            .filter(|candidate| candidate.relation == Some(super::AlbumRelation::BestMatch))
            .map(|candidate| candidate.uri)
            .collect::<BTreeSet<_>>();
        if exact.len() == 1 {
            result
                .track_matches
                .insert(row.stable_id.clone(), exact.into_iter().next().unwrap());
            result.confidence = Some(super::Confidence::Exact);
        }
    }
}

pub fn select_matches_in_session(
    mut session: LastFmImportSessionV2,
    batch_id: u32,
    selections: &[(String, String)],
) -> Result<(LastFmImportSessionV2, (String, String)), UserMessage> {
    if selections.is_empty() {
        return Err(MessageCode::NoTrackChosen.saying("No Spotify matches were selected."));
    }
    let picker = PickerBatch::new(&session, batch_id)?;
    for (source_id, uri) in selections {
        picker.select(&mut session, source_id, uri)?;
    }
    share_selected_batch_tracks(&mut session, &picker.batch, |id| {
        picker.positions.contains_key(id)
    });
    Ok((session, picker.identity()))
}

fn selected_release_candidate_for_activation(
    session: &LastFmImportSessionV2,
    batch: &ImportBatch,
    rows: &[SourceRow],
) -> Result<AlbumCandidate, UserMessage> {
    let mut selected_uri = None;
    for row in rows {
        let Some(result) = session.matches.get(&row.stable_id) else {
            continue;
        };
        let Some(uri) = result
            .selected_uri
            .as_deref()
            .filter(|uri| uri.starts_with("spotify:album:"))
        else {
            continue;
        };
        if selected_uri
            .as_deref()
            .is_some_and(|selected| selected != uri)
        {
            return Err(MessageCode::ImportAlbumNeeded
                .saying("Choose one Spotify release before adding album matches."));
        }
        selected_uri = Some(uri.to_owned());
    }
    let selected_uri = selected_uri.ok_or_else(|| {
        MessageCode::ImportAlbumNeeded
            .saying("Choose a Spotify release before adding album matches.")
    })?;
    let candidate = batch
        .source_ids
        .iter()
        .filter_map(|id| session.matches.get(id))
        .find_map(|result| {
            result
                .candidates
                .iter()
                .find(|candidate| candidate.uri == selected_uri)
                .cloned()
        })
        .ok_or_else(|| {
            MessageCode::ImportReviewChanged
                .saying("The selected Spotify release is no longer cached.")
        })?;
    if !candidate.uri.starts_with("spotify:album:") || candidate.track_uris.is_empty() {
        return Err(MessageCode::ImportReviewChanged
            .saying("The selected Spotify release has no cached tracks."));
    }
    Ok(candidate)
}

pub fn activate_collection_session(
    session: &mut LastFmImportSessionV2,
    batch_id: u32,
    artist: &str,
    album: &str,
    membership: &dyn CollectionLookup,
    mappings: &LastFmMappings,
) -> Result<String, UserMessage> {
    let Some((batch, detail)) = requested_detail(session, batch_id, artist, album) else {
        return Err(MessageCode::ImportBatchNotFound.into());
    };
    let collection_shaped = batch_is_collection_shaped(session, &batch, &detail);
    let rows = detail.into_iter().cloned().collect::<Vec<_>>();
    if !collection_shaped && album.is_empty() {
        return Err(MessageCode::ImportNotForThisBatch
            .saying("Multi-album matching is available only for release batches."));
    }
    let was_converted = session.collection_album_matches.contains_key(&batch_id);
    let release = (!was_converted && !collection_shaped)
        .then(|| selected_release_candidate_for_activation(session, &batch, &rows))
        .transpose()?;
    if let Some(release) = release.as_ref() {
        let state = session
            .collection_album_matches
            .entry(batch_id)
            .or_default();
        let candidate = collection_album_candidate_from_release(release.clone());
        if !state
            .cached_candidates
            .iter()
            .any(|existing| existing.matching.uri == candidate.matching.uri)
        {
            state.cached_candidates.push(candidate);
        }
        if !state
            .selected_album_uris
            .iter()
            .any(|uri| uri == &release.uri)
        {
            state.selected_album_uris.push(release.uri.clone());
        }
    }

    if let Some(options) = session.page_options.get_mut(&batch_options_key(batch_id)) {
        options.whole_album = false;
    }
    if let Some(options) = session
        .page_options
        .get_mut(&format!("{artist}\u{1f}{album}"))
    {
        options.whole_album = false;
    }

    if let Some(release) = release.as_ref() {
        let release_uri = release.uri.clone();
        for row in &rows {
            let Some(result) = session.matches.get_mut(&row.stable_id) else {
                continue;
            };
            if result.selected_uri.as_deref() != Some(release_uri.as_str()) {
                continue;
            }
            let expected = release_track_match_index(row, &release.track_names)
                .and_then(|index| release.track_uris.get(index))
                .cloned();
            let explicit = result
                .track_matches
                .get(&row.stable_id)
                .filter(|uri| expected.as_deref() != Some(uri.as_str()))
                .cloned();
            result.selected_uri = explicit;
        }
    }
    // Release-shaped batches become collection sessions as soon as this action
    // succeeds.  Remove the release candidates even on the first conversion;
    // otherwise the old album target remains selectable beside the injected
    // collection tracks.
    if !collection_shaped {
        for row in &rows {
            if let Some(result) = session.matches.get_mut(&row.stable_id) {
                result
                    .candidates_mut()
                    .retain(|candidate| !candidate.uri.starts_with("spotify:album:"));
            }
        }
    }
    rerank_collection_session(session, batch_id, membership, mappings)?;
    Ok(album.to_owned())
}

pub fn rerank_collection_session(
    session: &mut LastFmImportSessionV2,
    batch_id: u32,
    membership: &dyn CollectionLookup,
    mappings: &LastFmMappings,
) -> Result<(), UserMessage> {
    let Some(batch) = review_batches_for_read(session)
        .iter()
        .find(|batch| batch.page == batch_id)
        .cloned()
    else {
        return Err(MessageCode::ImportBatchNotFound.into());
    };
    let rows = preview::scoped_rows(session, &batch)
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    let row_refs = rows.iter().collect::<Vec<_>>();
    let projection = batch_projection(&batch, &row_refs);
    let collection_shaped = batch_is_collection_shaped(session, &batch, &row_refs);
    if !collection_shaped && !session.collection_album_matches.contains_key(&batch_id) {
        return Err(MessageCode::ImportNotForThisBatch
            .saying("Album matching is available only for collection batches."));
    }
    let previous_injected = session
        .collection_album_matches
        .get(&batch_id)
        .map(|state| state.injected_candidate_uris.clone())
        .unwrap_or_default();
    if let Some(state) = session.collection_album_matches.get_mut(&batch_id) {
        for candidate in &mut state.cached_candidates {
            candidate.matching.in_library = membership.contains_album(&candidate.matching.uri);
        }
        if state.selected_album_uris.is_empty()
            && !state.automatic_selection_disabled
            && !projection.representative_album.is_empty()
        {
            let source_rows = rows
                .iter()
                .filter(|row| {
                    row.artist == projection.representative_artist
                        && row.album == projection.representative_album
                })
                .cloned()
                .collect::<Vec<_>>();
            let mut candidates = state
                .cached_candidates
                .iter()
                .map(|candidate| candidate.matching.clone())
                .collect::<Vec<_>>();
            classify_album_candidates_for_rows(&source_rows, &mut candidates);
            if let Some(candidate) = automatic_album_candidate_for_rows(
                &projection.representative_album,
                &source_rows,
                &candidates,
            ) {
                state.selected_album_uris.push(candidate.uri.clone());
            }
        }
        state
            .full_album_choices
            .retain(|uri, _| state.selected_album_uris.contains(uri));
    }
    let selected = collection_selected_albums(session, batch_id)
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    let selected_refs = selected.iter().collect::<Vec<_>>();
    let selected_tracks = collection_track_candidates(&selected_refs, membership);
    let prepared = super::collection::SelectedTracks::new(&selected_tracks);
    let selected_track_uris = selected_tracks
        .iter()
        .map(|candidate| candidate.uri.clone())
        .collect::<BTreeSet<_>>();
    let mut next_injected = BTreeMap::new();
    for row in rows {
        let previous = session.matches.get(&row.stable_id).cloned().or_else(|| {
            (!selected.is_empty()).then(|| MatchResult {
                source_id: row.stable_id.clone(),
                search_term: track_search_term(&row.artist, &row.track),
                confidence: None,
                selected_uri: None,
                candidates: Default::default(),
                track_matches: BTreeMap::new(),
            })
        });
        let Some(previous) = previous else { continue };
        let prior_injected = previous_injected
            .get(&row.stable_id)
            .cloned()
            .unwrap_or_default();
        let baseline = remove_injected_collection_candidates(previous.clone(), &prior_injected);
        let baseline_uris = baseline
            .candidates
            .iter()
            .map(|candidate| candidate.uri.clone())
            .collect::<BTreeSet<_>>();
        let next = if selected.is_empty() {
            ratify_collection_result(&row, baseline, membership, mappings)
        } else {
            ratify_with_selection(
                &row,
                previous.clone(),
                Some(&prepared),
                &prior_injected,
                membership,
                mappings,
            )
        };
        if !selected.is_empty() {
            let injected = selected_track_uris
                .iter()
                .filter(|uri| {
                    !baseline_uris.contains(*uri)
                        && next
                            .candidates
                            .iter()
                            .any(|candidate| candidate.uri == **uri)
                })
                .cloned()
                .collect::<BTreeSet<_>>();
            if !injected.is_empty() {
                next_injected.insert(row.stable_id.clone(), injected);
            }
        }
        if next != previous {
            session.matches.insert(row.stable_id.clone(), next);
        }
    }
    if let Some(state) = session.collection_album_matches.get_mut(&batch_id) {
        state.injected_candidate_uris = next_injected;
    }
    let ids = batch
        .source_ids
        .iter()
        .map(String::as_str)
        .collect::<HashSet<_>>();
    share_selected_batch_tracks(session, &batch, |id| ids.contains(id));
    Ok(())
}
