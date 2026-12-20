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
    let rows = scoped_rows(session, batch);
    let projection = validate_detail(batch, &rows, artist, album)?;
    Some((rows, projection))
}

pub(super) fn validate_detail(
    batch: &ImportBatch,
    rows: &[&SourceRow],
    artist: &str,
    album: &str,
) -> Option<BatchProjection> {
    if rows.len() != batch.source_ids.len() {
        return None;
    }
    let projection = batch_projection(batch, rows);
    if projection.representative_artist != artist || projection.representative_album != album {
        return None;
    }

    Some(projection)
}

pub struct CollectionDetail {
    pub username: String,
    pub account_id: String,
    cache_id: String,
    pub batch_id: u32,
    artist: String,
    album: String,
    source_ids: Vec<String>,
}

impl CollectionDetail {
    pub fn is_current(&self, session: &LastFmImportSessionV2) -> bool {
        session.cache_id == self.cache_id
            && session.lastfm_username == self.username
            && session.spotify_account_id.as_ref() == Some(&self.account_id)
            && review_phase_allowed(session.phase)
            && requested_batch(session, self.batch_id, &self.artist, &self.album).is_some_and(
                |batch| {
                    batch.source_ids == self.source_ids
                        && batch_is_collection_shaped(
                            session,
                            &batch,
                            &batch_rows(&batch, &source_row_map(session)),
                        )
                },
            )
    }
}

fn seed_rows<'a>(
    session: &LastFmImportSessionV2,
    batch_id: u32,
    artist: &str,
    album: &str,
    rows: &[&'a SourceRow],
) -> Option<Vec<&'a SourceRow>> {
    if album.is_empty()
        || session.collection_album_matches.contains_key(&batch_id)
        || !rows
            .iter()
            .any(|row| is_actionable(session, &row.stable_id))
    {
        return None;
    }
    let seed = rows
        .iter()
        .copied()
        .filter(|row| row.artist == artist && row.album == album)
        .collect::<Vec<_>>();
    (!seed.is_empty()).then_some(seed)
}

pub fn collection_album_seed_rows(
    session: &LastFmImportSessionV2,
    batch_id: u32,
    artist: &str,
    album: &str,
) -> Option<Vec<SourceRow>> {
    let batches = review_batches_for_read(session);
    let batch = batches.iter().find(|batch| batch.page == batch_id)?;
    let (rows, _) = detail_rows(session, batch, artist, album)?;
    if !batch_is_collection_shaped(session, batch, &rows) {
        return None;
    }
    Some(
        seed_rows(session, batch_id, artist, album, &rows)?
            .into_iter()
            .cloned()
            .collect(),
    )
}

/// Preparing a review item runs matching but leaves projection to a later
/// open, when live membership and the queue position may have changed.
pub enum DetailIntent {
    Open,
    Prepare,
    ReadyOnly,
}

impl DetailIntent {
    pub fn allows(&self, work: &DetailWork) -> bool {
        !matches!(self, Self::ReadyOnly)
            || (!work.seed && !work.needs_match && work.collection_owner.is_none())
    }
}

pub struct DetailWork {
    pub seed: bool,
    pub needs_match: bool,
    pub collection_owner: Option<CollectionDetail>,
}

pub fn detail_work(
    session: &LastFmImportSessionV2,
    jobs: &[ReviewApplyJob],
    batch_id: u32,
    artist: &str,
    album: &str,
) -> Option<DetailWork> {
    inspect_detail(session, jobs, batch_id, artist, album).map(|(work, _)| work)
}

pub enum DetailSearch {
    Cached,
    Search(Vec<SourceRow>),
}

/// Recheck after acquiring the match lock. Another request may have filled
/// the cache, hidden this batch or frozen its choices in the meantime.
pub fn detail_search(
    session: &LastFmImportSessionV2,
    jobs: &[ReviewApplyJob],
    batch_id: u32,
    artist: &str,
    album: &str,
) -> Option<DetailSearch> {
    let (work, rows) = inspect_detail(session, jobs, batch_id, artist, album)?;
    if !work.needs_match {
        return Some(DetailSearch::Cached);
    }
    let rows = rows
        .into_iter()
        .filter(|row| {
            !album.is_empty()
                || session
                    .matches
                    .get(&row.stable_id)
                    .is_none_or(|result| is_album_search_term(&result.search_term))
        })
        .cloned()
        .collect();
    Some(DetailSearch::Search(rows))
}

fn inspect_detail<'a>(
    session: &'a LastFmImportSessionV2,
    jobs: &[ReviewApplyJob],
    batch_id: u32,
    artist: &str,
    album: &str,
) -> Option<(DetailWork, Vec<&'a SourceRow>)> {
    if session.phase == ImportPhase::Suspended {
        return None;
    }
    let batches = review_batches_for_read(session);
    let batch = batches.iter().find(|batch| batch.page == batch_id)?;
    let (rows, _) = detail_rows(session, batch, artist, album)?;
    let collection = batch_is_collection_shaped(session, batch, &rows);
    // Failed jobs are visible for retry. Opening them must not start new
    // matching work that could change their frozen choices.
    if check_unfrozen_batches(session, jobs, &[batch_id]).is_err() {
        // A hidden batch must contain the committed sources of a pending
        // job. Only overlapping work needs full identity resolution here.
        if hidden_apply_batches(session, jobs).contains(&batch_id) {
            return None;
        }
        return Some((
            DetailWork {
                seed: false,
                needs_match: false,
                collection_owner: None,
            },
            rows,
        ));
    }
    Some((
        DetailWork {
            seed: collection && seed_rows(session, batch_id, artist, album, &rows).is_some(),
            needs_match: !collection
                && rows
                    .iter()
                    .any(|row| row_needs_match(row, session.matches.get(&row.stable_id))),
            collection_owner: session
                .spotify_account_id
                .as_ref()
                .filter(|_| collection)
                .map(|id| CollectionDetail {
                    username: session.lastfm_username.clone(),
                    account_id: id.clone(),
                    cache_id: session.cache_id.clone(),
                    batch_id,
                    artist: artist.into(),
                    album: album.into(),
                    source_ids: batch.source_ids.clone(),
                }),
        },
        rows,
    ))
}

pub(super) fn scoped_rows<'a>(
    session: &'a LastFmImportSessionV2,
    batch: &ImportBatch,
) -> Vec<&'a SourceRow> {
    use std::collections::HashSet;
    // A single source needs only a comparison. Match the last-wins
    // semantics of source_row_map even on a legacy duplicate ID.
    if let [id] = batch.source_ids.as_slice() {
        session
            .rows
            .iter()
            .rfind(|row| &row.stable_id == id)
            .into_iter()
            .collect()
    } else {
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
        batch_rows(batch, &rows_by_id)
    }
}
