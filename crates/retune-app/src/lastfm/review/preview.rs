//! Offline matching requests and deduplicated Accept All totals.
use super::*;
pub fn row_needs_match(row: &SourceRow, result: Option<&MatchResult>) -> bool {
    result.is_none()
        || (row.album.is_empty()
            && result.is_some_and(|result| is_album_search_term(&result.search_term)))
}

pub fn batch_match_plan(
    session: &LastFmImportSessionV2,
    requested: Option<(u32, &str, &str)>,
) -> Vec<(u32, String, String)> {
    let rows_by_id = source_row_map(session);
    review_batches_for_read(session)
        .iter()
        .filter(|batch| requested.is_none_or(|(id, _, _)| batch.page == id))
        .filter_map(|batch| {
            let rows = batch_rows(batch, &rows_by_id);
            rows.first()?;
            let projection = batch_projection(batch, &rows);
            if batch_is_collection_shaped(session, batch, &rows) {
                return None;
            }
            let selected = requested.is_some_and(|(requested_page, artist, album)| {
                requested_page == batch.page
                    && artist == projection.representative_artist
                    && album == projection.representative_album
            });
            let remaining = requested.is_none()
                && rows
                    .iter()
                    .any(|row| is_actionable(session, &row.stable_id));
            if (selected || remaining)
                && rows
                    .iter()
                    .any(|row| row_needs_match(row, session.matches.get(&row.stable_id)))
            {
                Some((
                    batch.page,
                    projection.representative_artist,
                    projection.representative_album,
                ))
            } else {
                None
            }
        })
        .collect()
}

pub fn accept_all_entity_uris(
    session: &LastFmImportSessionV2,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut album_uris = BTreeSet::new();
    let mut track_uris = BTreeSet::new();
    let rows_by_id = source_row_map(session);
    for batch in review_batches_for_read(session).iter() {
        let rows = batch_rows(batch, &rows_by_id);
        if rows.is_empty() {
            continue;
        }
        let projection = batch_projection(batch, &rows);
        let collection_shaped = batch_is_collection_shaped(session, batch, &rows);
        let options = session.options_for_page_batch(
            batch,
            &projection.representative_artist,
            &projection.representative_album,
            &rows,
        );
        let selected = rows
            .iter()
            .filter(|row| {
                options.selected_track_ids.contains(&row.stable_id)
                    && is_actionable(session, &row.stable_id)
            })
            .collect::<Vec<_>>();
        if !options.import_content || selected.is_empty() {
            continue;
        }
        if collection_shaped {
            let full_albums = collection_full_albums(session, batch.page);
            let covered_tracks = full_albums
                .iter()
                .flat_map(|album| album.matching.track_uris.iter())
                .collect::<BTreeSet<_>>();
            album_uris.extend(full_albums.iter().map(|album| album.matching.uri.clone()));
            for row in selected {
                if let Some(uri) = session
                    .matches
                    .get(&row.stable_id)
                    .and_then(|result| matched_track_uri_for_row(result, row, true))
                    .filter(|uri| !covered_tracks.contains(uri))
                {
                    track_uris.insert(uri);
                }
            }
            continue;
        }
        if options.whole_album {
            for row in selected {
                if let Some(uri) = session
                    .matches
                    .get(&row.stable_id)
                    .and_then(|result| {
                        result.selected_uri.as_deref().or_else(|| {
                            best_candidate(result).map(|candidate| candidate.uri.as_str())
                        })
                    })
                    .filter(|uri| uri.starts_with("spotify:album:"))
                {
                    album_uris.insert(uri.to_owned());
                }
            }
        } else {
            for row in selected {
                if let Some(uri) = session
                    .matches
                    .get(&row.stable_id)
                    .and_then(|result| matched_track_uri_for_row(result, row, collection_shaped))
                {
                    track_uris.insert(uri);
                }
            }
        }
    }
    (album_uris, track_uris)
}

/// Validate the complete stable identity without building display items.
pub fn detail_rows<'a>(
    session: &'a LastFmImportSessionV2,
    batch: &ImportBatch,
    artist: &str,
    album: &str,
) -> Option<(Vec<&'a SourceRow>, BatchProjection)> {
    use std::collections::HashSet;
    let requested_ids = batch
        .source_ids
        .iter()
        .map(String::as_str)
        .collect::<HashSet<_>>();
    let rows_by_id = session
        .rows
        .iter()
        .filter(|row| requested_ids.contains(row.stable_id.as_str()))
        .map(|row| (row.stable_id.as_str(), row))
        .collect::<HashMap<_, _>>();
    let rows = batch_rows(batch, &rows_by_id);
    if rows.len() != batch.source_ids.len() {
        return None;
    }
    let projection = batch_projection(batch, &rows);
    if projection.representative_artist != artist || projection.representative_album != album {
        return None;
    }

    Some((rows, projection))
}

pub struct DetailWork {
    pub seed: bool,
    pub needs_match: bool,
    pub collection_owner: Option<(String, String)>,
}

pub fn detail_work(
    session: &LastFmImportSessionV2,
    jobs: &[ReviewApplyJob],
    batch_id: u32,
    artist: &str,
    album: &str,
) -> Option<DetailWork> {
    if session.phase == ImportPhase::Suspended
        || hidden_apply_batches(session, jobs).contains(&batch_id)
    {
        return None;
    }
    let batches = review_batches_for_read(session);
    let batch = batches.iter().find(|batch| batch.page == batch_id)?;
    let (rows, _) = detail_rows(session, batch, artist, album)?;
    let collection = batch_is_collection_shaped(session, batch, &rows);
    Some(DetailWork {
        seed: collection
            && !album.is_empty()
            && !session.collection_album_matches.contains_key(&batch_id)
            && rows
                .iter()
                .any(|row| is_actionable(session, &row.stable_id))
            && rows
                .iter()
                .any(|row| row.artist == artist && row.album == album),
        needs_match: !collection
            && rows
                .iter()
                .any(|row| row_needs_match(row, session.matches.get(&row.stable_id))),
        collection_owner: session
            .spotify_account_id
            .as_ref()
            .filter(|_| collection)
            .map(|id| (session.lastfm_username.clone(), id.clone())),
    })
}
