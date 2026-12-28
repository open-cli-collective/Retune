//! Review changes that span multiple batches.
use super::*;
use crate::message::{MessageCode, UserMessage};
pub fn set_count_mode_in_review(
    session: Option<LastFmImportSessionV2>,
    persisted: PersistedLastFmMappings,
    username: &str,
    spotify_account_id: &str,
    target_uri: &str,
    mode: CountMode,
) -> Result<(LastFmImportSessionV2, PersistedLastFmMappings), UserMessage> {
    let Some(mut session) = session else {
        return Err(MessageCode::ImportNotActive.into());
    };
    if session.lastfm_username != username
        || session
            .spotify_account_id
            .as_deref()
            .is_some_and(|bound| bound != spotify_account_id)
        || !review_phase_allowed(session.phase)
    {
        return Err(MessageCode::ImportNotActive
            .saying("The Last.fm import is no longer active for this account or phase."));
    }
    if persisted
        .lastfm_username
        .as_deref()
        .is_some_and(|existing| existing != username)
        || persisted
            .spotify_account_id
            .as_deref()
            .is_some_and(|existing| existing != spotify_account_id)
    {
        return Err(MessageCode::ImportAccountMismatch
            .saying("Last.fm mappings belong to another account and are dormant."));
    }
    if session.spotify_account_id.is_none() {
        session.spotify_account_id = Some(spotify_account_id.to_owned());
    }
    let current = session
        .count_modes
        .get(target_uri)
        .copied()
        .unwrap_or(session.default_count_mode);
    let locked = locked_count_modes(&session);
    if current != mode && locked.contains(target_uri) {
        return Err(MessageCode::ImportPlayCountsLocked.into());
    }
    session.default_count_mode = mode;
    session
        .count_modes
        .retain(|target, _| locked.contains(target));
    let mut mappings = persisted.mappings;
    mappings.default_count_mode = mode;
    Ok((
        session,
        PersistedLastFmMappings {
            version: LASTFM_MAPPINGS_VERSION,
            lastfm_username: Some(username.to_owned()),
            spotify_account_id: Some(spotify_account_id.to_owned()),
            dormant: false,
            mappings,
        },
    ))
}

pub fn combine_review_batches(
    session: &mut LastFmImportSessionV2,
    batch_ids: &[u32],
) -> Result<(u32, String, String), UserMessage> {
    let requested = batch_ids.iter().copied().collect::<BTreeSet<_>>();
    if requested.len() < 2 || requested.len() != batch_ids.len() {
        return Err(MessageCode::ImportTooFewBatches.into());
    }
    let batches = review_batches_for_read(session);
    let selected = batches
        .iter()
        .filter(|batch| requested.contains(&batch.page))
        .collect::<Vec<_>>();
    if selected.len() != requested.len()
        || selected
            .iter()
            .map(|batch| batch.page)
            .collect::<BTreeSet<_>>()
            != requested
    {
        return Err(MessageCode::ImportBatchNotFound
            .saying("A selected Last.fm batch is no longer available."));
    }
    // Index just the requested sources. Keep session order for the new
    // batch and the original batch order for resolving review options.
    let wanted = selected
        .iter()
        .flat_map(|batch| batch.source_ids.iter().map(String::as_str))
        .collect::<HashSet<_>>();
    let mut rows_by_id = HashMap::with_capacity(wanted.len());
    let mut ordered_source_ids = Vec::with_capacity(wanted.len());
    for row in &session.rows {
        let id = row.stable_id.as_str();
        if wanted.contains(id) {
            if rows_by_id.insert(id, row).is_some() {
                return Err(MessageCode::ImportReviewChanged.saying(
                    "A selected Last.fm batch contains unavailable or duplicate source rows.",
                ));
            }
            ordered_source_ids.push(row.stable_id.clone());
        }
    }
    if rows_by_id.len() != selected.iter().map(|b| b.source_ids.len()).sum::<usize>() {
        return Err(MessageCode::ImportReviewChanged
            .saying("A selected Last.fm batch contains unavailable or duplicate source rows."));
    }
    let rows = selected
        .iter()
        .flat_map(|batch| batch_rows(batch, &rows_by_id))
        .collect::<Vec<_>>();
    let projections = selected
        .iter()
        .map(|batch| batch_projection(batch, &batch_rows(batch, &rows_by_id)))
        .collect::<Vec<_>>();
    let artist_keys = rows
        .iter()
        .map(|row| normalize_catalog_text(&row.artist))
        .collect::<BTreeSet<_>>();
    let combined_projection = derived_batch_projection(&rows);
    let representative_artist = if artist_keys.len() == 1 {
        combined_projection.representative_artist
    } else {
        "Various Artists".into()
    };
    let target_page = *requested.first().expect("two requested batches");
    let options = selected
        .iter()
        .zip(&projections)
        .map(|(batch, projection)| {
            session.options_for_page_batch(
                batch,
                &projection.representative_artist,
                &projection.representative_album,
                &batch_rows(batch, &rows_by_id),
            )
        })
        .collect::<Vec<_>>();
    let first_options = &options[0];
    if options.iter().skip(1).any(|option| {
        option.import_content != first_options.import_content
            || option.include_historical_play_counts != first_options.include_historical_play_counts
            || option.genre != first_options.genre
            || option.rating != first_options.rating
    }) {
        return Err(MessageCode::ImportOptionsDiffer.into());
    }
    let mut combined_options = first_options.clone();
    combined_options.whole_album = false;
    combined_options.selected_track_ids = options
        .iter()
        .flat_map(|option| option.selected_track_ids.iter().cloned())
        .collect();
    let album_labels = combined_projection.album_labels;
    let mut combined_collection = CollectionAlbumMatchState {
        automatic_selection_disabled: true,
        ..CollectionAlbumMatchState::default()
    };
    let mut cached = HashSet::new();
    let mut selected_uris = HashSet::new();
    for batch_id in &requested {
        let Some(state) = session.collection_album_matches.get(batch_id) else {
            continue;
        };
        for candidate in &state.cached_candidates {
            if cached.insert(candidate.matching.uri.as_str()) {
                combined_collection
                    .cached_candidates
                    .push(candidate.clone());
            }
        }
        for uri in &state.selected_album_uris {
            if selected_uris.insert(uri.as_str()) {
                combined_collection.selected_album_uris.push(uri.clone());
            }
        }
        for (uri, enabled) in &state.full_album_choices {
            combined_collection
                .full_album_choices
                .entry(uri.clone())
                .and_modify(|current| *current |= enabled)
                .or_insert(*enabled);
        }
        for (source_id, uris) in &state.injected_candidate_uris {
            combined_collection
                .injected_candidate_uris
                .entry(source_id.clone())
                .or_default()
                .extend(uris.iter().cloned());
        }
    }
    if let Cow::Owned(rebuilt) = batches {
        session.batches = rebuilt;
    }
    session
        .batches
        .retain(|batch| !requested.contains(&batch.page));
    session.batches.push(ImportBatch {
        page: target_page,
        source_ids: ordered_source_ids,
        custom: true,
        presentation_name: Some("Custom batch".into()),
        collection_shaped: Some(true),
        representative_artist: Some(representative_artist.clone()),
        representative_album: Some(String::new()),
        album_labels,
    });
    session.batches.sort_by_key(|batch| batch.page);
    for batch_id in &requested {
        session.page_options.remove(&batch_options_key(*batch_id));
        session.collection_album_matches.remove(batch_id);
    }
    session
        .page_options
        .insert(batch_options_key(target_page), combined_options);
    session
        .collection_album_matches
        .insert(target_page, combined_collection);
    Ok((target_page, representative_artist, String::new()))
}
