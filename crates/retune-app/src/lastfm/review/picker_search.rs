//! A picker search borrows its source snapshot across provider I/O.
//! The host resolves a share URI or text query, then commits the ranked result.
use super::*;
use crate::message::{MessageCode, UserMessage};

fn target<'a>(
    session: &'a LastFmImportSessionV2,
    batch_id: u32,
    id: &str,
) -> Result<(&'a SourceRow, ImportBatch), UserMessage> {
    let row = session
        .rows
        .iter()
        .find(|row| row.stable_id == id)
        .ok_or_else(|| {
            MessageCode::ImportReviewChanged.saying("Unknown Last.fm import source row.")
        })?;
    let batch =
        requested_batch_containing_source(session, batch_id, &row.stable_id).ok_or_else(|| {
            MessageCode::ImportReviewChanged
                .saying("The source row does not belong to this review batch.")
        })?;

    Ok((row, batch))
}

pub struct TrackPickerSearch<'a> {
    row: &'a SourceRow,
    previous: Option<&'a MatchResult>,
    projection: BatchProjection,
    collection_shaped: bool,
    search_term: String,
    direct_uri: Option<String>,
}
impl<'a> TrackPickerSearch<'a> {
    pub fn new(
        session: &'a LastFmImportSessionV2,
        batch_id: u32,
        id: &str,
        query: &str,
    ) -> Result<Self, UserMessage> {
        let (row, batch) = target(session, batch_id, id)?;
        let projection = picker::picker_projection(session, &batch);
        let collection_shaped = projection.collection_shaped
            || session.collection_album_matches.contains_key(&batch_id);
        let search_term = if query.trim().is_empty() {
            track_search_term(&row.artist, &row.track)
        } else {
            query.trim().to_owned()
        };

        let direct_uri = spotify_share_uri(&search_term, "track")?;
        Ok(Self {
            row,
            previous: session.matches.get(id),
            projection,
            collection_shaped,
            search_term,
            direct_uri,
        })
    }
    pub fn term(&self) -> &str {
        &self.search_term
    }
    pub fn direct_uri(&self) -> Option<&str> {
        self.direct_uri.as_deref()
    }
    pub fn finish(
        self,
        candidates: Vec<AlbumCandidate>,
        membership: &dyn CollectionLookup,
    ) -> (MatchResult, BatchProjection) {
        let Self {
            row,
            previous,
            projection,
            collection_shaped,
            search_term,
            ..
        } = self;
        let id = row.stable_id.as_str();
        let mut candidates = candidates;
        if row.album.is_empty() || collection_shaped {
            rank_collection_candidates(row, &mut candidates, membership);
        } else {
            classify_album_candidates_for_rows(std::slice::from_ref(row), &mut candidates);
        }
        let result = if row.album.is_empty() || collection_shaped {
            match_result_for(id.to_owned(), search_term, candidates, &row.track, None)
        } else {
            match_result_for_release(row, search_term, candidates, None)
        };
        let result = preserve_match_selection(result, previous, id, &row.track);

        (result, projection)
    }
}

pub struct AlbumPickerSearch<'a> {
    session: &'a LastFmImportSessionV2,
    row: &'a SourceRow,
    related_rows: Vec<SourceRow>,
    projection: BatchProjection,
    search_term: String,
    direct_uri: Option<String>,
}
impl<'a> AlbumPickerSearch<'a> {
    pub fn new(
        session: &'a LastFmImportSessionV2,
        batch_id: u32,
        id: &str,
        query: &str,
    ) -> Result<Self, UserMessage> {
        let (row, batch) = target(session, batch_id, id)?;
        let related_rows = preview::scoped_rows(session, &batch)
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        let related_refs = related_rows.iter().collect::<Vec<_>>();
        let projection = batch_projection(&batch, &related_refs);
        if projection.collection_shaped
            || is_converted_collection_batch(session, batch_id, &row.album)
        {
            return Err(MessageCode::ImportUsesAlbumMatches.saying(
                "Changing the Spotify release is unavailable after switching to album matches.",
            ));
        }
        let search_term = if query.trim().is_empty() {
            album_search_term(&row.artist, &row.album)
        } else {
            query.trim().to_owned()
        };

        let direct_uri = spotify_share_uri(&search_term, "album")?;
        Ok(Self {
            session,
            row,
            related_rows,
            projection,
            search_term,
            direct_uri,
        })
    }
    pub fn term(&self) -> &str {
        &self.search_term
    }
    pub fn direct_uri(&self) -> Option<&str> {
        self.direct_uri.as_deref()
    }
    pub fn projection(&self) -> &BatchProjection {
        &self.projection
    }
    #[cfg(test)]
    pub fn related_titles(&self) -> Vec<String> {
        self.related_rows.iter().map(|r| r.track.clone()).collect()
    }
    pub fn finish(self, mut candidates: Vec<AlbumCandidate>) -> Vec<MatchResult> {
        let Self {
            session,
            row,
            related_rows,
            search_term,
            ..
        } = self;
        classify_album_candidates_for_rows(&related_rows, &mut candidates);
        let selected_uri =
            automatic_album_candidate_for_rows(&row.album, &related_rows, &candidates)
                .map(|candidate| candidate.uri.clone());
        let candidates = std::sync::Arc::new(candidates);
        related_rows
            .iter()
            .map(|candidate_row| {
                preserve_match_selection(
                    match_result_for_release(
                        candidate_row,
                        search_term.clone(),
                        candidates.clone(),
                        selected_uri.as_deref(),
                    ),
                    session.matches.get(&candidate_row.stable_id),
                    &candidate_row.stable_id,
                    &candidate_row.track,
                )
            })
            .collect()
    }
}
