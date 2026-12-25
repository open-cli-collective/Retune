//! Host-independent Last.fm review sessions and source batch identity.
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
};
mod actions;
mod batch_edit;
pub use batch_edit::*;
mod collection;
mod collection_edit;
pub use collection::collection_match_view;
pub use collection_edit::*;
mod draft;
mod edits;
pub use draft::*;
pub(crate) use edits::validated_batch_name;
pub use edits::DraftEdit;
mod clustering;
mod jobs;
pub use jobs::*;
mod discovery;
pub use discovery::*;
mod hints;
pub use hints::*;
mod picker_search;
pub use picker_search::*;
mod page;
pub use page::*;
mod picker;
pub use picker::*;
mod plans;
mod preview;
pub use preview::*;
mod queue;
mod views;
pub use actions::*;
pub use plans::*;
pub use queue::*;
pub use views::*;
pub mod matching;
pub mod model;
pub(crate) use clustering::representative_label;
pub use clustering::{build_review_batches, source_artists_compatible, ReviewClusterCache};
pub use matching::refresh_cached_album_matches;
use matching::*;
use model::*;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};
pub const SESSION_VERSION: u8 = 2;
pub const LASTFM_MAPPINGS_VERSION: u8 = 1;
impl LastFmImportSessionV2 {
    pub fn new(lastfm_username: String, spotify_account_id: String, history_to: u64) -> Self {
        let mut session =
            Self::new_with_defaults(lastfm_username, history_to, ImportDefaults::default());
        session.spotify_account_id = Some(spotify_account_id);
        session
    }

    pub fn new_with_defaults(
        lastfm_username: String,
        history_to: u64,
        defaults: ImportDefaults,
    ) -> Self {
        let cache_id = snapshot_cache_id(&lastfm_username, history_to);
        Self {
            version: SESSION_VERSION,
            lastfm_username,
            spotify_account_id: None,
            history_to,
            downloaded_through: None,
            cache_id,
            next_page: 1,
            total_pages: None,
            downloaded_pages: 0,
            total_scrobbles: 0,
            included_scrobbles: 0,
            skipped_now_playing: 0,
            skipped_undated: 0,
            phase: ImportPhase::Downloading,
            retryable_error: None,
            defaults,
            batches: Vec::new(),
            rows: Vec::new(),
            matches: BTreeMap::new(),
            decisions: BTreeMap::new(),
            archived_source_ids: BTreeSet::new(),
            page_options: BTreeMap::new(),
            count_modes: BTreeMap::new(),
            collection_album_matches: BTreeMap::new(),
            default_count_mode: CountMode::Sum,
            incremental_source_keys: BTreeMap::new(),
            search_terms: true,
        }
    }

    pub fn remaining(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| {
                let decision = self
                    .decisions
                    .get(&row.stable_id)
                    .cloned()
                    .unwrap_or_default();
                !self.archived_source_ids.contains(&row.stable_id)
                    && matches!(decision.status, RowStatus::Pending | RowStatus::Skipped)
            })
            .count()
    }

    #[cfg(test)]
    pub fn options_for(&self, artist: &str, album: &str) -> PageOptions {
        self.page_options
            .get(&format!("{artist}\u{1f}{album}"))
            .cloned()
            .unwrap_or_else(|| {
                let selected_track_ids = self
                    .rows
                    .iter()
                    .filter(|row| {
                        row.artist == artist
                            && row.album == album
                            && matches!(
                                default_decision(self, &row.stable_id).status,
                                RowStatus::Pending | RowStatus::Skipped
                            )
                            && !self.archived_source_ids.contains(&row.stable_id)
                    })
                    .map(|row| row.stable_id.clone())
                    .collect();
                PageOptions {
                    selected_track_ids,
                    ..PageOptions::from_defaults(&self.defaults)
                }
            })
    }

    #[cfg(test)]
    pub fn options_for_batch(&self, batch_id: u32, artist: &str, album: &str) -> PageOptions {
        let batches = review_batches_for_read(self);
        let Some(batch) = batches.iter().find(|batch| batch.page == batch_id) else {
            let mut options = self.options_for(artist, album);
            options.selected_track_ids.clear();
            return options;
        };
        let rows = batch
            .source_ids
            .iter()
            .filter_map(|id| self.rows.iter().find(|row| row.stable_id == *id))
            .collect::<Vec<_>>();
        self.options_for_page_batch(batch, artist, album, &rows)
    }

    pub fn options_for_page_batch(
        &self,
        batch: &ImportBatch,
        artist: &str,
        album: &str,
        rows: &[&SourceRow],
    ) -> PageOptions {
        let mut options = self
            .page_options
            .get(&batch_options_key(batch.page))
            .or_else(|| self.page_options.get(&format!("{artist}\u{1f}{album}")))
            .cloned()
            .unwrap_or_else(|| {
                let mut options = PageOptions::from_defaults(&self.defaults);
                options.whole_album =
                    options.import_content && exact_album_match_for_rows(self, batch.page, rows);
                options
            });
        let collection_shaped = batch_is_collection_shaped(self, batch, rows);
        // Saved IDs retain completed history participation; unfinished rows follow mappings.
        options.selected_track_ids = rows
            .iter()
            .filter(|row| {
                let decision = default_decision(self, &row.stable_id);
                if decision.status == RowStatus::Done {
                    options.selected_track_ids.contains(&row.stable_id)
                } else {
                    is_actionable(self, &row.stable_id)
                        && self
                            .matches
                            .get(&row.stable_id)
                            .and_then(|result| {
                                matched_track_uri_for_row(result, row, collection_shaped)
                            })
                            .is_some()
                }
            })
            .map(|row| row.stable_id.clone())
            .collect();
        options.whole_album &= collection_shaped
            || rows.iter().any(|row| {
                self.matches
                    .get(&row.stable_id)
                    .and_then(|result| result.selected_uri.as_deref())
                    .is_some_and(|uri| uri.starts_with("spotify:album:"))
            });
        let has_collection_match = self.collection_album_matches.contains_key(&batch.page);
        if (collection_shaped && !has_collection_match)
            || (!album.is_empty() && has_collection_match)
        {
            options.whole_album = false;
        } else if album.is_empty() && options.whole_album {
            options.whole_album =
                options.import_content && exact_album_match_for_rows(self, batch.page, rows);
        }
        options
    }
}

pub fn normalize_catalog_text(value: &str) -> String {
    let mut text = String::with_capacity(value.len());
    append_catalog_text(&mut text, value);
    text
}

fn append_catalog_text(text: &mut String, value: &str) {
    if value.is_ascii() {
        for byte in value.bytes().filter(u8::is_ascii_alphanumeric) {
            text.push(byte.to_ascii_lowercase() as char);
        }
    } else {
        text.extend(
            value
                .nfd()
                .filter(|character| !is_combining_mark(*character) && character.is_alphanumeric())
                .flat_map(char::to_lowercase),
        );
    }
}

pub fn batch_options_key(batch_id: u32) -> String {
    format!("batch:{batch_id}")
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BatchProjection {
    pub collection_shaped: bool,
    pub representative_artist: String,
    pub representative_album: String,
    pub album_labels: Vec<String>,
}

pub fn derived_batch_projection(rows: &[&SourceRow]) -> BatchProjection {
    let representative = rows.iter().copied().max_by(|left, right| {
        left.play_count.cmp(&right.play_count).then_with(|| {
            (
                right.artist.as_str(),
                right.album.as_str(),
                right.track.as_str(),
            )
                .cmp(&(
                    left.artist.as_str(),
                    left.album.as_str(),
                    left.track.as_str(),
                ))
        })
    });
    let album_labels = rows
        .iter()
        .map(|row| row.album.clone())
        .filter(|album| !album.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    BatchProjection {
        collection_shaped: album_labels.len() > 1 || rows.iter().any(|row| row.album.is_empty()),
        representative_artist: representative
            .map(|row| row.artist.clone())
            .unwrap_or_default(),
        representative_album: representative
            .map(|row| row.album.clone())
            .unwrap_or_default(),
        album_labels,
    }
}

pub fn batch_projection(batch: &ImportBatch, rows: &[&SourceRow]) -> BatchProjection {
    batch_projection_with(batch, || derived_batch_projection(rows))
}

fn batch_projection_with(
    batch: &ImportBatch,
    derive: impl FnOnce() -> BatchProjection,
) -> BatchProjection {
    if let (Some(shape), Some(artist), Some(album)) = (
        batch.collection_shaped,
        &batch.representative_artist,
        &batch.representative_album,
    ) {
        if !batch.album_labels.is_empty() {
            return BatchProjection {
                collection_shaped: shape,
                representative_artist: artist.clone(),
                representative_album: album.clone(),
                album_labels: batch.album_labels.clone(),
            };
        }
    }
    let derived = derive();
    BatchProjection {
        collection_shaped: batch.collection_shaped.unwrap_or(derived.collection_shaped),
        representative_artist: batch
            .representative_artist
            .clone()
            .unwrap_or(derived.representative_artist),
        representative_album: batch
            .representative_album
            .clone()
            .unwrap_or(derived.representative_album),
        album_labels: if batch.album_labels.is_empty() {
            derived.album_labels
        } else {
            batch.album_labels.clone()
        },
    }
}

pub fn resolved_batch_name(batch: &ImportBatch, projection: &BatchProjection) -> String {
    batch
        .presentation_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if batch.custom {
                "Custom batch".to_owned()
            } else if projection.representative_album.is_empty() {
                "Singles".to_owned()
            } else {
                projection.representative_album.clone()
            }
        })
}

pub fn build_review_batches_preserving_names(
    rows: &[SourceRow],
    previous: &[ImportBatch],
) -> Vec<ImportBatch> {
    batches_preserving_names(rows, previous, None)
}

pub(crate) fn batches_preserving_names(
    rows: &[SourceRow],
    previous: &[ImportBatch],
    cache: Option<&mut ReviewClusterCache>,
) -> Vec<ImportBatch> {
    let previous_names = previous
        .iter()
        .filter_map(|batch| {
            batch
                .presentation_name
                .as_ref()
                .filter(|name| !name.trim().is_empty())
                .map(|name| {
                    (
                        batch.source_ids.iter().cloned().collect::<BTreeSet<_>>(),
                        name.clone(),
                    )
                })
        })
        .collect::<Vec<_>>();
    clustering::batches_with_cache(rows, cache)
        .into_iter()
        .map(|mut batch| {
            let source_ids = batch.source_ids.iter().cloned().collect::<BTreeSet<_>>();
            batch.presentation_name = previous_names
                .iter()
                .find(|(previous_ids, _)| *previous_ids == source_ids)
                .map(|(_, name)| name.clone());
            batch
        })
        .collect()
}

pub fn batch_is_collection_shaped(
    session: &LastFmImportSessionV2,
    batch: &ImportBatch,
    rows: &[&SourceRow],
) -> bool {
    batch
        .collection_shaped
        .unwrap_or_else(|| derived_batch_projection(rows).collection_shaped)
        || session.collection_album_matches.contains_key(&batch.page)
}

pub fn review_batches(session: &LastFmImportSessionV2) -> Vec<ImportBatch> {
    review_batches_for_read(session).into_owned()
}

pub fn review_batches_for_read(session: &LastFmImportSessionV2) -> Cow<'_, [ImportBatch]> {
    if session.batches.is_empty()
        || session
            .batches
            .iter()
            .any(|batch| batch.page == 0 || batch.source_ids.is_empty())
    {
        Cow::Owned(build_review_batches_preserving_names(
            &session.rows,
            &session.batches,
        ))
    } else {
        Cow::Borrowed(&session.batches)
    }
}

pub fn legacy_batch_is_protected(
    session: &LastFmImportSessionV2,
    batch: &ImportBatch,
    apply_queue: &[ReviewApplyJob],
) -> bool {
    session
        .page_options
        .contains_key(&batch_options_key(batch.page))
        || session.collection_album_matches.contains_key(&batch.page)
        || apply_queue.iter().any(|job| {
            job.plan.session_id == session.cache_id
                && (job.plan.batch_id == batch.page
                    || job
                        .plan
                        .committed_ids
                        .iter()
                        .chain(&job.plan.batch_source_ids)
                        .any(|id| batch.source_ids.contains(id)))
                && matches!(
                    job.status,
                    ApplyJobStatus::Queued | ApplyJobStatus::Running | ApplyJobStatus::Failed
                )
        })
}

pub fn upgrade_legacy_pending_batches(
    session: &mut LastFmImportSessionV2,
    apply_queue: &[ReviewApplyJob],
) -> bool {
    let legacy = session
        .batches
        .iter()
        .any(|batch| batch.collection_shaped.is_none());
    if !legacy || !review_phase_allowed(session.phase) {
        return false;
    }
    let rows_by_id = source_row_map(session);
    let mut protected_batches = Vec::new();
    let mut pending_rows = Vec::new();
    let mut reserved_pages = BTreeSet::new();
    for batch in &session.batches {
        let rows = batch_rows(batch, &rows_by_id);
        if batch.collection_shaped.is_some()
            || legacy_batch_is_protected(session, batch, apply_queue)
        {
            let mut preserved = batch.clone();
            if preserved.collection_shaped.is_none() {
                let projection = batch_projection(&preserved, &rows);
                preserved.collection_shaped = Some(projection.collection_shaped);
                preserved.representative_artist = Some(projection.representative_artist);
                preserved.representative_album = Some(projection.representative_album);
                preserved.album_labels = projection.album_labels;
            }
            reserved_pages.insert(preserved.page);
            protected_batches.push(preserved);
        } else {
            pending_rows.extend(rows.into_iter().cloned());
        }
    }
    if pending_rows.is_empty() {
        let changed = protected_batches != session.batches;
        if changed {
            protected_batches.sort_by_key(|batch| batch.page);
            session.batches = protected_batches;
        }
        return changed;
    }
    let mut next_page = 1;
    let mut upgraded = build_review_batches(&pending_rows);
    for batch in &mut upgraded {
        while reserved_pages.contains(&next_page) {
            next_page += 1;
        }
        batch.page = next_page;
        reserved_pages.insert(next_page);
        next_page += 1;
    }
    protected_batches.extend(upgraded);
    protected_batches.sort_by_key(|batch| batch.page);
    let changed = protected_batches != session.batches;
    if changed {
        session.batches = protected_batches;
    }
    changed
}

pub fn source_row_map(session: &LastFmImportSessionV2) -> HashMap<&str, &SourceRow> {
    session
        .rows
        .iter()
        .map(|row| (row.stable_id.as_str(), row))
        .collect()
}

pub fn batch_rows<'a>(
    batch: &ImportBatch,
    rows: &HashMap<&'a str, &'a SourceRow>,
) -> Vec<&'a SourceRow> {
    batch
        .source_ids
        .iter()
        .filter_map(|id| rows.get(id.as_str()).copied())
        .collect()
}

pub fn requested_batch(
    session: &LastFmImportSessionV2,
    batch_id: u32,
    artist: &str,
    album: &str,
) -> Option<ImportBatch> {
    requested_detail(session, batch_id, artist, album).map(|(batch, _)| batch)
}

fn requested_detail<'a>(
    session: &'a LastFmImportSessionV2,
    batch_id: u32,
    artist: &str,
    album: &str,
) -> Option<(ImportBatch, Vec<&'a SourceRow>)> {
    review_batches_for_read(session)
        .iter()
        .filter(|batch| batch.page == batch_id)
        .find_map(|batch| {
            let (rows, _) = detail_rows(session, batch, artist, album)?;
            Some((batch.clone(), rows))
        })
}

pub fn is_converted_collection_batch(
    session: &LastFmImportSessionV2,
    batch_id: u32,
    album: &str,
) -> bool {
    !album.is_empty() && session.collection_album_matches.contains_key(&batch_id)
}

pub fn normalize_for_match(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

pub fn source_id(artist: &str, album: &str, track: &str) -> String {
    format!(
        "{}\u{1f}{}\u{1f}{}",
        normalize_for_match(artist),
        normalize_for_match(album),
        normalize_for_match(track)
    )
}

pub fn snapshot_cache_id(username: &str, history_to: u64) -> String {
    format!(
        "{}-{history_to}",
        username
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}

#[cfg(test)]
pub fn aggregate_scrobbles(rows: &mut Vec<SourceRow>, scrobbles: &[ParsedScrobble]) {
    let mut row_indices = HashMap::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        row_indices.entry(row.stable_id.clone()).or_insert(index);
    }
    for scrobble in scrobbles {
        let id = source_id(&scrobble.artist, &scrobble.album, &scrobble.track);
        let index = if let Some(index) = row_indices.get(&id).copied() {
            index
        } else {
            let index = rows.len();
            rows.push(SourceRow {
                stable_id: id.clone(),
                artist: scrobble.artist.clone(),
                album: scrobble.album.clone(),
                track: scrobble.track.clone(),
                variants: Vec::new(),
                play_count: 0,
                earliest: scrobble.timestamp,
                latest: scrobble.timestamp,
            });
            row_indices.insert(id, index);
            index
        };
        add_variant(&mut rows[index], scrobble);
    }
}

#[cfg(test)]
pub fn add_variant(row: &mut SourceRow, scrobble: &ParsedScrobble) {
    record_variant(
        row,
        &scrobble.artist,
        &scrobble.album,
        &scrobble.track,
        scrobble.timestamp,
    );
}

pub(super) fn record_variant(
    row: &mut SourceRow,
    artist: &str,
    album: &str,
    track: &str,
    timestamp: u64,
) {
    row.play_count = row.play_count.saturating_add(1);
    row.earliest = row.earliest.min(timestamp);
    row.latest = row.latest.max(timestamp);
    if let Some(variant) = row.variants.iter_mut().find(|variant| {
        variant.artist == artist && variant.album == album && variant.track == track
    }) {
        variant.play_count = variant.play_count.saturating_add(1);
        variant.earliest = variant.earliest.min(timestamp);
        variant.latest = variant.latest.max(timestamp);
        return;
    }
    row.variants.push(SourceVariant {
        artist: artist.to_owned(),
        album: album.to_owned(),
        track: track.to_owned(),
        play_count: 1,
        earliest: timestamp,
        latest: timestamp,
    });
}

pub fn resolved_play_count(rows: &[&SourceRow], mode: CountMode) -> u64 {
    match mode {
        CountMode::Sum => rows
            .iter()
            .map(|row| row.play_count)
            .fold(0, u64::saturating_add),
        CountMode::Overwrite => rows
            .iter()
            .flat_map(|row| row.variants.iter())
            .map(|variant| variant.play_count)
            .max()
            .unwrap_or(0),
        CountMode::Zero => 0,
    }
}

pub fn resolved_timestamps(rows: &[&SourceRow]) -> Option<(u64, u64)> {
    let earliest = rows.iter().map(|row| row.earliest).min()?;
    let latest = rows.iter().map(|row| row.latest).max()?;
    Some((earliest, latest))
}

pub fn source_album_key(artist: &str, album: &str) -> String {
    format!(
        "{}\u{1f}{}",
        normalize_for_match(artist),
        normalize_for_match(album)
    )
}

pub fn matched_track_uri(result: &MatchResult, source_id: &str) -> Option<String> {
    result
        .track_matches
        .get(source_id)
        .filter(|uri| uri.starts_with("spotify:track:"))
        .cloned()
        .or_else(|| {
            result
                .selected_uri
                .as_ref()
                .filter(|uri| uri.starts_with("spotify:track:"))
                .cloned()
        })
}

pub fn best_candidate(result: &MatchResult) -> Option<&AlbumCandidate> {
    result
        .candidates
        .iter()
        .filter(|candidate| {
            candidate.relation.is_some() || candidate.uri.starts_with("spotify:track:")
        })
        .min_by_key(|candidate| candidate_rank(candidate.relation))
}

pub fn exact_album_match_for_rows(
    session: &LastFmImportSessionV2,
    batch_id: u32,
    rows: &[&SourceRow],
) -> bool {
    let rows = rows
        .iter()
        .copied()
        .filter(|row| is_actionable(session, &row.stable_id))
        .collect::<Vec<_>>();
    let Some(first) = rows.first() else {
        return false;
    };
    if session.collection_album_matches.contains_key(&batch_id) {
        let state = &session.collection_album_matches[&batch_id];
        if state.selected_album_uris.iter().any(|uri| {
            !state
                .cached_candidates
                .iter()
                .any(|candidate| candidate.matching.uri == *uri)
        }) {
            return false;
        }
        let selected = collection_selected_albums(session, batch_id);
        let Some(album) = selected.first().copied() else {
            return false;
        };
        if selected.len() != 1 || album.matching.track_uris.len() != rows.len() {
            return false;
        }
        let mut targets = BTreeSet::new();
        return rows.iter().all(|row| {
            let candidates = (0..album.matching.track_uris.len())
                .map(|index| AlbumCandidate {
                    uri: album.matching.track_uris[index].clone(),
                    name: album
                        .matching
                        .track_names
                        .get(index)
                        .cloned()
                        .unwrap_or_default(),
                    artist: album
                        .matching
                        .track_artists
                        .get(index)
                        .cloned()
                        .unwrap_or_else(|| album.matching.artist.clone()),
                    in_library: false,
                    track_uris: vec![album.matching.track_uris[index].clone()],
                    track_names: vec![album
                        .matching
                        .track_names
                        .get(index)
                        .cloned()
                        .unwrap_or_default()],
                    track_artists: vec![album
                        .matching
                        .track_artists
                        .get(index)
                        .cloned()
                        .unwrap_or_else(|| album.matching.artist.clone())],
                    track_albums: vec![album.matching.name.clone()],
                    track_durations: Vec::new(),
                    relation: None,
                })
                .collect::<Vec<_>>();
            let supported = collection_best_title_matches(row, &candidates).len();
            let Some(result) = session.matches.get(&row.stable_id) else {
                return false;
            };
            let Some(target) = matched_track_uri(result, &row.stable_id) else {
                return false;
            };
            supported == 1 && album.matching.track_uris.contains(&target) && targets.insert(target)
        });
    }
    let Some(first_match) = session.matches.get(&first.stable_id) else {
        return false;
    };
    let Some(candidate) = first_match
        .selected_uri
        .as_deref()
        .filter(|uri| uri.starts_with("spotify:album:"))
        .and_then(|uri| {
            first_match
                .candidates
                .iter()
                .find(|candidate| candidate.uri == uri)
        })
        .or_else(|| best_candidate(first_match))
        .filter(|candidate| candidate.uri.starts_with("spotify:album:"))
    else {
        return false;
    };
    if candidate.relation != Some(AlbumRelation::BestMatch)
        || candidate.track_uris.len() != rows.len()
    {
        return false;
    }
    let mut targets = BTreeSet::new();
    rows.into_iter().all(|row| {
        let Some(result) = session.matches.get(&row.stable_id) else {
            return false;
        };
        let selected_album = result
            .selected_uri
            .as_deref()
            .filter(|uri| uri.starts_with("spotify:album:"))
            .or_else(|| best_candidate(result).map(|candidate| candidate.uri.as_str()));
        let Some(target) = matched_track_uri_for_row(result, row, false) else {
            return false;
        };
        selected_album == Some(candidate.uri.as_str())
            && candidate.track_uris.contains(&target)
            && targets.insert(target)
    })
}

pub fn matched_track_uri_for_row(
    result: &MatchResult,
    row: &SourceRow,
    converted_collection: bool,
) -> Option<String> {
    if row.album.is_empty() || converted_collection {
        return matched_track_uri(result, &row.stable_id);
    }
    matched_track_uri(result, &row.stable_id).or_else(|| {
        let candidate = best_candidate(result)?;
        if candidate.uri.starts_with("spotify:track:") {
            return Some(candidate.uri.clone());
        }
        let index = release_track_match_index(row, &candidate.track_names)?;
        candidate.track_uris.get(index).cloned()
    })
}

pub fn default_decision(session: &LastFmImportSessionV2, id: &str) -> RowDecision {
    session.decisions.get(id).cloned().unwrap_or_default()
}

pub fn collection_selected_albums(
    session: &LastFmImportSessionV2,
    batch_id: u32,
) -> Vec<&CollectionAlbumCandidate> {
    let Some(state) = session.collection_album_matches.get(&batch_id) else {
        return Vec::new();
    };
    let mut seen = BTreeSet::new();
    state
        .selected_album_uris
        .iter()
        .filter(|uri| seen.insert((*uri).clone()))
        .filter_map(|uri| {
            state
                .cached_candidates
                .iter()
                .find(|candidate| candidate.matching.uri == *uri)
        })
        .collect()
}

pub fn collection_full_albums(
    session: &LastFmImportSessionV2,
    batch_id: u32,
) -> Vec<&CollectionAlbumCandidate> {
    let Some(state) = session.collection_album_matches.get(&batch_id) else {
        return Vec::new();
    };
    collection_selected_albums(session, batch_id)
        .into_iter()
        .filter(|album| {
            state
                .full_album_choices
                .get(&album.matching.uri)
                .copied()
                .unwrap_or(album.matching.in_library)
        })
        .collect()
}

pub fn selected_collection_album(
    session: &LastFmImportSessionV2,
    batch_id: u32,
) -> Option<&CollectionAlbumCandidate> {
    let selected = collection_selected_albums(session, batch_id);
    (selected.len() == 1).then(|| selected[0])
}

pub fn selected_collection_album_for_rows(
    session: &LastFmImportSessionV2,
    batch_id: u32,
    rows: &[&SourceRow],
) -> Option<CollectionAlbumCandidate> {
    if let Some(candidate) = selected_collection_album(session, batch_id) {
        return Some(candidate.clone());
    }
    let selected_uri = rows.iter().find_map(|row| {
        session
            .matches
            .get(&row.stable_id)
            .and_then(|result| result.selected_uri.as_deref())
            .filter(|uri| uri.starts_with("spotify:album:"))
    })?;
    let candidate = rows.iter().find_map(|row| {
        session.matches.get(&row.stable_id).and_then(|result| {
            result
                .candidates
                .iter()
                .find(|candidate| candidate.uri == selected_uri)
        })
    })?;
    Some(collection_album_candidate_from_release(candidate.clone()))
}

pub fn update_review_phase(session: &mut LastFmImportSessionV2) {
    if session.remaining() == 0 {
        session.phase = ImportPhase::Done;
    } else if session.phase == ImportPhase::Done {
        session.phase = ImportPhase::Review;
    }
}

pub fn review_phase_allowed(phase: ImportPhase) -> bool {
    matches!(phase, ImportPhase::Review | ImportPhase::Done)
}

pub fn is_reviewable(session: &LastFmImportSessionV2, id: &str) -> bool {
    matches!(
        default_decision(session, id).status,
        RowStatus::Pending | RowStatus::Skipped
    )
}

pub fn is_actionable(session: &LastFmImportSessionV2, id: &str) -> bool {
    is_reviewable(session, id) && !session.archived_source_ids.contains(id)
}
