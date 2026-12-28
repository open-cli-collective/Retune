use super::*;
use crate::message::UserMessage;
pub const LASTFM_QUEUE_PAGE_LIMIT: usize = 1000;
pub fn hidden_apply_batches(
    session: &LastFmImportSessionV2,
    jobs: &[ReviewApplyJob],
) -> BTreeSet<u32> {
    QueueRowHints::default().hidden(session, jobs)
}

pub fn queue_page_view(
    session: Option<&LastFmImportSessionV2>,
    jobs: &[ReviewApplyJob],
    cursor: usize,
    limit: usize,
) -> Result<ImportQueuePage, UserMessage> {
    QueueRowHints::default().page(session, jobs, cursor, limit)
}

/// Compact offsets into the resident rows, never a copy of user metadata.
/// Batch ordering and row ordering can change independently. Verify every
/// requested ID before using a hint, even when both lengths are unchanged.
#[derive(Default)]
pub struct QueueRowHints {
    offsets: Vec<usize>,
    positions: Vec<usize>,
}
impl QueueRowHints {
    pub(super) fn hidden(
        &self,
        session: &LastFmImportSessionV2,
        jobs: &[ReviewApplyJob],
    ) -> BTreeSet<u32> {
        plans::pending_batches(session, jobs, Some(self), |job| {
            job.status != ApplyJobStatus::Failed
        })
        .into_iter()
        .filter_map(|(_, page)| page)
        .collect()
    }

    fn rebuild(&mut self, session: &LastFmImportSessionV2, batches: &[ImportBatch]) {
        let by_id = if batches.len() < session.batches.len() {
            // A single-page read needs no index for later pages.
            let mut wanted = batches
                .iter()
                .flat_map(|batch| batch.source_ids.iter().map(|id| (id.as_str(), usize::MAX)))
                .collect::<HashMap<_, _>>();
            for (index, row) in session.rows.iter().enumerate() {
                if let Some(position) = wanted.get_mut(row.stable_id.as_str()) {
                    *position = index;
                }
            }
            wanted
        } else {
            session
                .rows
                .iter()
                .enumerate()
                .map(|(index, row)| (row.stable_id.as_str(), index))
                .collect::<HashMap<_, _>>()
        };
        self.offsets = Vec::with_capacity(batches.len() + 1);
        self.positions = Vec::with_capacity(by_id.len());
        self.offsets.push(0);
        for batch in batches {
            self.positions.extend(
                batch
                    .source_ids
                    .iter()
                    .map(|id| by_id.get(id.as_str()).copied().unwrap_or(usize::MAX)),
            );
            self.offsets.push(self.positions.len());
        }
    }

    pub(super) fn lookup<'a>(
        &self,
        session: &'a LastFmImportSessionV2,
        index: usize,
        batch: &ImportBatch,
    ) -> Option<Vec<&'a SourceRow>> {
        let positions = self
            .positions
            .get(*self.offsets.get(index)?..*self.offsets.get(index + 1)?)?;
        if positions.len() != batch.source_ids.len() {
            return None;
        }
        positions
            .iter()
            .zip(&batch.source_ids)
            .map(|(&pos, id)| session.rows.get(pos).filter(|row| row.stable_id == *id))
            .collect()
    }

    pub fn page(
        &mut self,
        session: Option<&LastFmImportSessionV2>,
        jobs: &[ReviewApplyJob],
        cursor: usize,
        limit: usize,
    ) -> Result<ImportQueuePage, UserMessage> {
        if limit == 0 || limit > LASTFM_QUEUE_PAGE_LIMIT {
            return Err(format!(
                "Last.fm import queue limit must be between 1 and {LASTFM_QUEUE_PAGE_LIMIT}."
            )
            .into());
        }
        self.project(session, jobs, cursor, limit)
    }
    pub fn all(
        &mut self,
        session: &LastFmImportSessionV2,
        jobs: &[ReviewApplyJob],
    ) -> Result<ImportQueuePage, UserMessage> {
        self.project(Some(session), jobs, 0, usize::MAX)
    }
    fn project(
        &mut self,
        session: Option<&LastFmImportSessionV2>,
        jobs: &[ReviewApplyJob],
        cursor: usize,
        limit: usize,
    ) -> Result<ImportQueuePage, UserMessage> {
        let Some(session) = session.filter(|session| session.phase != ImportPhase::Suspended)
        else {
            return Ok(ImportQueuePage {
                items: Vec::new(),
                cursor,
                next_cursor: None,
                total: 0,
            });
        };
        let hidden = self.hidden(session, jobs);
        let batches = review_batches_for_read(session);
        let visible = || {
            batches
                .iter()
                .enumerate()
                .filter(|(_, batch)| !hidden.contains(&batch.page))
        };
        let total = visible().count();
        if cursor > total {
            return Err("Last.fm import queue cursor is out of range.".into());
        }
        let end = cursor.saturating_add(limit).min(total);
        let mut rebuilt = false;
        // Index only the visible prefix on first open. A second page signals a full refresh.
        let prefix = if cursor == 0 && self.offsets.is_empty() && end < total {
            visible()
                .nth(end - 1)
                .map_or(batches.len(), |(index, _)| index + 1)
        } else {
            batches.len()
        };
        let failed = jobs
            .iter()
            .filter_map(|job| {
                plans::failed_scope(session, job)
                    .map(|(page, selected_only)| (page, (job, selected_only)))
            })
            .collect::<HashMap<_, _>>();
        let items = visible()
            .skip(cursor)
            .take(end - cursor)
            .filter_map(|(index, batch)| {
                let rows = self.lookup(session, index, batch).unwrap_or_else(|| {
                    if !rebuilt {
                        self.rebuild(session, &batches[..prefix]);
                        rebuilt = true;
                    }
                    // Preserve legacy behavior for a batch containing missing rows.
                    self.positions[self.offsets[index]..self.offsets[index + 1]]
                        .iter()
                        .filter_map(|&pos| session.rows.get(pos))
                        .collect()
                });
                queue_item(session, batch, &rows, failed.get(&batch.page).copied())
            })
            .collect();
        Ok(ImportQueuePage {
            items,
            cursor,
            next_cursor: (end < total).then_some(end),
            total,
        })
    }
}

// Retain boundaries so a substring cannot span two unrelated labels.
pub(super) fn append_label(text: &mut String, label: &str) {
    if label.is_empty() {
        return;
    }
    if !text.is_empty() {
        text.push(' ');
    }
    // JavaScript uses contextual lowercase for Greek sigma. Fold both
    // lowercase forms in queue keys and queries, including literal final ς.
    if label.contains('ς') {
        append_catalog_text(text, &label.replace('ς', "σ"));
    } else {
        append_catalog_text(text, label);
    }
}

#[test]
fn queue_search_folds_final_sigma() {
    let mut text = String::new();
    for label in ["ΟΣ", "ος", "οσ"] {
        append_label(&mut text, label);
    }
    assert_eq!(text, "οσ οσ οσ");
}

fn append_source(text: &mut String, projection: &BatchProjection, row: &SourceRow) {
    append_label(text, &row.track);
    if row.artist != projection.representative_artist {
        append_label(text, &row.artist);
    }
    if row.album != projection.representative_album {
        append_label(text, &row.album);
    }
    for variant in &row.variants {
        if variant.track != row.track {
            append_label(text, &variant.track);
        }
        if variant.artist != row.artist && variant.artist != projection.representative_artist {
            append_label(text, &variant.artist);
        }
        if variant.album != row.album && variant.album != projection.representative_album {
            append_label(text, &variant.album);
        }
    }
}

pub fn queue_item(
    session: &LastFmImportSessionV2,
    batch: &ImportBatch,
    rows: &[&SourceRow],
    failure: Option<(&ReviewApplyJob, bool)>,
) -> Option<ImportQueueItem> {
    let first = rows.first()?;
    let failed = failure.map(|(job, _)| job);
    let projection = batch_projection(batch, rows);
    let collection_shaped =
        projection.collection_shaped || session.collection_album_matches.contains_key(&batch.page);
    let archived = has_archived_review_work(session, rows);
    let mut remaining = false;
    let mut has_match = false;
    let mut source_search = String::with_capacity(
        projection.representative_artist.len()
            + projection.representative_album.len()
            + first.track.len()
            + 2,
    );
    append_label(&mut source_search, &projection.representative_artist);
    append_label(&mut source_search, &projection.representative_album);
    let (mut play_count, mut imported_play_count, mut remaining_play_count) = (0_u64, 0_u64, 0_u64);
    let mut latest = 0;
    for row in rows {
        latest = latest.max(row.latest);
        play_count = play_count.saturating_add(row.play_count);
        match default_decision(session, &row.stable_id).status {
            RowStatus::Done => {
                imported_play_count = imported_play_count.saturating_add(row.play_count)
            }
            RowStatus::Pending | RowStatus::Skipped if !archived => {
                append_source(&mut source_search, &projection, row);
                remaining = true;
                remaining_play_count = remaining_play_count.saturating_add(row.play_count);
                has_match |= session.matches.contains_key(&row.stable_id);
            }
            _ => {}
        }
    }
    // Unmatched rows contribute plays but cannot create import entities.
    // A collection can still contribute full releases without selected rows.
    let (album_entities, track_entities) =
        if has_match || session.collection_album_matches.contains_key(&batch.page) {
            queue_entities(
                session,
                batch,
                rows,
                &projection,
                archived,
                collection_shaped,
            )
        } else {
            (0, 0)
        };
    Some(ImportQueueItem {
        source_search,
        page: batch.page,
        name: resolved_batch_name(batch, &projection),
        artist:projection.representative_artist,
        album:projection.representative_album,
        custom_batch: batch.custom,
        collection_shaped,
        album_label_count: projection.album_labels.len(),
        play_count,imported_play_count,
        remaining_play_count,
        latest,
        source_count: batch.source_ids.len(),
        remaining,
        archived,
        album_entities,
        track_entities,
        status: failed
            .map(|_| QueueStatus::Failed)
            .or_else(|| queue_status(session, rows)),
        error: match failure {
            Some((_,true))=>Some(concat!("The original batch could not be verified. ",
                "Retry Apply will finish only the selected tracks and leave the remaining tracks unchanged.").into()),
            _=>failed.and_then(|job|job.error.clone()),
        },
        error_code: failed.map(|job| job.error_code.unwrap_or_default()),
        retry_at: failed.and_then(|job| job.retry_at),
    })
}

fn queue_entities(
    session: &LastFmImportSessionV2,
    batch: &ImportBatch,
    rows: &[&SourceRow],
    projection: &BatchProjection,
    archived: bool,
    collection_shaped: bool,
) -> (u32, u32) {
    let options = session.options_for_page_batch(
        batch,
        &projection.representative_artist,
        &projection.representative_album,
        rows,
    );
    let selected = rows
        .iter()
        .filter(|row| {
            let decision = default_decision(session, &row.stable_id);
            options.selected_track_ids.contains(&row.stable_id)
                && !archived
                && matches!(decision.status, RowStatus::Pending | RowStatus::Skipped)
        })
        .collect::<Vec<_>>();
    let mut album_entities = 0;
    let mut track_uris = BTreeSet::new();
    if options.import_content {
        if collection_shaped {
            let full_albums = collection_full_albums(session, batch.page);
            let covered_tracks = full_albums
                .iter()
                .flat_map(|album| album.matching.track_uris.iter())
                .collect::<BTreeSet<_>>();
            album_entities = full_albums.len() as u32;
            for row in &selected {
                if let Some(uri) = session
                    .matches
                    .get(&row.stable_id)
                    .and_then(|result| matched_track_uri_for_row(result, row, true))
                    .filter(|uri| !covered_tracks.contains(uri))
                {
                    track_uris.insert(uri);
                }
            }
        } else if options.whole_album {
            if !is_converted_collection_batch(session, batch.page, &projection.representative_album)
            {
                album_entities = selected
                    .iter()
                    .filter_map(|row| session.matches.get(&row.stable_id))
                    .filter_map(|result| {
                        result.selected_uri.as_deref().or_else(|| {
                            best_candidate(result).map(|candidate| candidate.uri.as_str())
                        })
                    })
                    .any(|uri| uri.starts_with("spotify:album:"))
                    as u32;
            }
        } else {
            for row in &selected {
                if let Some(result) = session.matches.get(&row.stable_id) {
                    if let Some(uri) = matched_track_uri_for_row(result, row, collection_shaped) {
                        track_uris.insert(uri);
                    }
                }
            }
        }
    }
    (album_entities, track_uris.len() as u32)
}

pub fn queue_status(session: &LastFmImportSessionV2, rows: &[&SourceRow]) -> Option<QueueStatus> {
    let first = rows
        .first()
        .map(|row| default_decision(session, &row.stable_id).status)?;
    if first == RowStatus::Pending
        || !rows
            .iter()
            .all(|row| default_decision(session, &row.stable_id).status == first)
    {
        return None;
    }
    Some(match first {
        RowStatus::Done => QueueStatus::Done,
        RowStatus::Skipped => QueueStatus::Skipped,
        RowStatus::IgnoredAlbum => QueueStatus::IgnoredAlbum,
        RowStatus::IgnoredArtist => QueueStatus::IgnoredArtist,
        RowStatus::Pending => return None,
    })
}

pub fn has_archived_review_work(session: &LastFmImportSessionV2, rows: &[&SourceRow]) -> bool {
    rows.iter().any(|row| {
        session.archived_source_ids.contains(&row.stable_id)
            && is_reviewable(session, &row.stable_id)
    })
}

/// Snapshot only committed IDs so the host can release its job lock before scanning.
#[derive(Default)]
pub struct PendingApplies(HashSet<String>);
impl PendingApplies {
    pub fn capture(session: &LastFmImportSessionV2, jobs: &[ReviewApplyJob]) -> Self {
        Self(
            jobs.iter()
                .filter(|job| {
                    job.plan.session_id == session.cache_id
                        && matches!(job.status, ApplyJobStatus::Queued | ApplyJobStatus::Running)
                })
                .flat_map(|job| job.plan.committed_ids.iter().cloned())
                .collect(),
        )
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub struct ReviewProgress {
    pub matched_scrobbles: u64,
    pub remaining: usize,
}

impl ReviewProgress {
    pub fn calculate(session: &LastFmImportSessionV2, pending: &PendingApplies) -> Self {
        let mut result = Self::default();
        let review = matches!(session.phase, ImportPhase::Review | ImportPhase::Done);
        // The default row is pending. Without decisions there are no matched
        // plays, and an untouched review has exactly one item per source.
        if session.decisions.is_empty()
            && (!review || (session.archived_source_ids.is_empty() && pending.is_empty()))
        {
            if review {
                result.remaining = session.rows.len();
            }
            return result;
        }
        for row in &session.rows {
            match default_decision(session, &row.stable_id).status {
                RowStatus::Done => result.matched_scrobbles += row.play_count,
                RowStatus::Pending | RowStatus::Skipped
                    if review
                        && !session.archived_source_ids.contains(&row.stable_id)
                        && !pending.0.contains(&row.stable_id) =>
                {
                    result.remaining += 1
                }
                _ => {}
            }
        }
        result
    }
}
