use super::*;
pub const LASTFM_QUEUE_PAGE_LIMIT: usize = 1000;
pub fn hidden_apply_batches(
    session: &LastFmImportSessionV2,
    jobs: &[ReviewApplyJob],
) -> BTreeSet<u32> {
    jobs.iter()
        .filter(|job| {
            job.plan.session_id == session.cache_id
                && matches!(job.status, ApplyJobStatus::Queued | ApplyJobStatus::Running)
        })
        .filter_map(|job| decision_batch(session, &job.plan).map(|batch| batch.page))
        .collect()
}

pub fn queue_page_view(
    session: Option<&LastFmImportSessionV2>,
    jobs: &[ReviewApplyJob],
    cursor: usize,
    limit: usize,
) -> Result<ImportQueuePage, String> {
    if limit == 0 || limit > LASTFM_QUEUE_PAGE_LIMIT {
        return Err(format!(
            "Last.fm import queue limit must be between 1 and {LASTFM_QUEUE_PAGE_LIMIT}."
        ));
    }
    let Some(session) = session.filter(|session| session.phase != ImportPhase::Suspended) else {
        return Ok(ImportQueuePage {
            items: Vec::new(),
            cursor,
            next_cursor: None,
            total: 0,
        });
    };
    let hidden = hidden_apply_batches(session, jobs);
    let batches = review_batches_for_read(session);
    let visible = || batches.iter().filter(|batch| !hidden.contains(&batch.page));
    let total = visible().count();
    if cursor > total {
        return Err("Last.fm import queue cursor is out of range.".into());
    }
    let end = cursor.saturating_add(limit).min(total);
    let requested_ids = visible()
        .skip(cursor)
        .take(end - cursor)
        .flat_map(|batch| batch.source_ids.iter().map(String::as_str))
        .collect::<HashSet<_>>();
    let rows_by_id = session
        .rows
        .iter()
        .filter(|row| requested_ids.contains(row.stable_id.as_str()))
        .map(|row| (row.stable_id.as_str(), row))
        .collect::<HashMap<_, _>>();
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
        .filter_map(|batch| {
            let rows = batch_rows(batch, &rows_by_id);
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

pub fn queue_item(
    session: &LastFmImportSessionV2,
    batch: &ImportBatch,
    rows: &[&SourceRow],
    failure: Option<(&ReviewApplyJob, bool)>,
) -> Option<ImportQueueItem> {
    rows.first()?;
    let failed = failure.map(|(job, _)| job);
    let projection = batch_projection(batch, rows);
    let artist = projection.representative_artist.clone();
    let album = projection.representative_album.clone();
    let collection_shaped = batch_is_collection_shaped(session, batch, rows);
    let options = session.options_for_page_batch(batch, &artist, &album, rows);
    let archived = has_archived_review_work(session, rows);
    let remaining = rows.iter().any(|row| {
        let decision = default_decision(session, &row.stable_id);
        !archived && matches!(decision.status, RowStatus::Pending | RowStatus::Skipped)
    });
    let (imported_play_count, remaining_play_count) =
        rows.iter()
            .fold((0_u64, 0_u64), |(imported, remaining), row| {
                let decision = default_decision(session, &row.stable_id);
                match decision.status {
                    RowStatus::Done => (imported.saturating_add(row.play_count), remaining),
                    RowStatus::Pending | RowStatus::Skipped if !archived => {
                        (imported, remaining.saturating_add(row.play_count))
                    }
                    _ => (imported, remaining),
                }
            });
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
            if !is_converted_collection_batch(session, batch.page, &album) {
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
    Some(ImportQueueItem {
        page: batch.page,
        name: resolved_batch_name(batch, &projection),
        artist,
        album,
        custom_batch: batch.custom,
        collection_shaped,
        album_label_count: projection.album_labels.len(),
        play_count: rows
            .iter()
            .map(|row| row.play_count)
            .fold(0, u64::saturating_add),
        imported_play_count,
        remaining_play_count,
        latest: rows.iter().map(|row| row.latest).max().unwrap_or_default(),
        source_count: batch.source_ids.len(),
        remaining,
        archived,
        album_entities,
        track_entities: track_uris.len() as u32,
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

pub fn remaining_with_apply_queue(
    session: &LastFmImportSessionV2,
    apply_queue: &[ReviewApplyJob],
) -> usize {
    let archived = apply_queue
        .iter()
        .filter(|job| {
            job.plan.session_id == session.cache_id
                && matches!(job.status, ApplyJobStatus::Queued | ApplyJobStatus::Running)
        })
        .flat_map(|job| job.plan.committed_ids.iter())
        .collect::<BTreeSet<_>>();
    session
        .rows
        .iter()
        .filter(|row| !archived.contains(&row.stable_id))
        .filter(|row| !session.archived_source_ids.contains(&row.stable_id))
        .filter(|row| {
            let decision = default_decision(session, &row.stable_id);
            matches!(decision.status, RowStatus::Pending | RowStatus::Skipped)
        })
        .count()
}
