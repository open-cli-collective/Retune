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
