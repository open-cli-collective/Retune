use super::*;
use crate::message::{MessageCode, UserMessage};
#[cfg(test)]
fn apply_plan_to_effective_session(session: &mut LastFmImportSessionV2, plan: &ApplyPlan) {
    if plan.session_id != session.cache_id {
        return;
    }
    if let Some(batch) = decision_batch(session, plan) {
        session
            .page_options
            .insert(batch_options_key(batch.page), plan.options.clone());
    }
    let default_count_mode = session.default_count_mode;
    for id in &plan.committed_ids {
        session.decisions.insert(
            id.clone(),
            RowDecision {
                status: RowStatus::Done,
            },
        );
    }
    for update in &plan.updates {
        if update.play_count.is_some() {
            session
                .count_modes
                .entry(update.uri.clone())
                .or_insert(default_count_mode);
        }
    }
}

#[cfg(test)]
pub fn effective_apply_session<'a>(
    session: &'a LastFmImportSessionV2,
    queued_jobs: &[ReviewApplyJob],
) -> Cow<'a, LastFmImportSessionV2> {
    let mut effective = Cow::Borrowed(session);
    for job in queued_jobs.iter().filter(|job| {
        matches!(job.status, ApplyJobStatus::Queued | ApplyJobStatus::Running)
            && job.plan.session_id == session.cache_id
    }) {
        apply_plan_to_effective_session(effective.to_mut(), &job.plan);
    }
    effective
}

#[allow(clippy::too_many_arguments)]
pub fn retry_plan_matches_request(
    plan: &ApplyPlan,
    spotify_account_id: &str,
    batch_id: u32,
    artist: &str,
    album: &str,
    selected_ids: &[String],
    archive_batch: bool,
    archive_remainder: bool,
    options: &PageOptions,
) -> bool {
    let selected = selected_ids.iter().cloned().collect::<BTreeSet<_>>();
    let committed = plan.committed_ids.iter().cloned().collect::<BTreeSet<_>>();
    plan.spotify_account_id == spotify_account_id
        && plan.batch_id == batch_id
        && plan.artist == artist
        && plan.album == album
        && plan.archive_batch == archive_batch
        && plan.archive_remainder == archive_remainder
        && plan.options == *options
        && if archive_batch {
            selected.is_subset(&committed)
        } else {
            selected == committed
        }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn build_apply_plan(
    session: &LastFmImportSessionV2,
    spotify_account_id: &str,
    batch_id: u32,
    artist: &str,
    album: &str,
    selected_ids: &[String],
    archive_batch: bool,
    options: PageOptions,
) -> Result<ApplyPlan, UserMessage> {
    plan_with_pending(
        session,
        spotify_account_id,
        batch_id,
        artist,
        album,
        selected_ids,
        archive_batch,
        options,
        &PendingHistory::default(),
    )
}

/// Only these inputs differ while earlier jobs await their durable effects.
/// Queued count modes fill missing entries with the session default, which
/// is already the fallback used by historical_counts_with_pending.
#[derive(Default)]
struct PendingHistory<'a> {
    done: HashSet<&'a str>,
    options: HashMap<String, &'a PageOptions>,
}

impl<'a> PendingHistory<'a> {
    fn capture(session: &LastFmImportSessionV2, jobs: &'a [ReviewApplyJob]) -> Self {
        let mut pending = Self::default();
        for (plan, page) in pending_batches(session, jobs, None, counts_expected) {
            pending
                .done
                .extend(plan.committed_ids.iter().map(String::as_str));
            if let Some(page) = page {
                pending
                    .options
                    .insert(batch_options_key(page), &plan.options);
            }
        }
        pending
    }
}

/// A batch that failed after its play counts were written still owns them.
fn counts_expected(job: &ReviewApplyJob) -> bool {
    job.status != ApplyJobStatus::Failed || job.stage > ApplyJobStage::Local
}

/// Later batches may have been imported since this one failed. Recount its
/// tracks so the retry does not replace their plays with an older total.
pub(super) fn retry_updates(
    session: &LastFmImportSessionV2,
    jobs: &[ReviewApplyJob],
    job: &ReviewApplyJob,
) -> Vec<HistoryUpdate> {
    let mut updates = job.plan.updates.clone();
    if job.stage > ApplyJobStage::Local {
        return updates;
    }
    let targets = job
        .plan
        .mappings
        .iter()
        .filter(|mapping| job.plan.committed_ids.contains(&mapping.source_key))
        .map(|mapping| (mapping.source_key.as_str(), &mapping.target_uri))
        .collect::<HashMap<_, _>>();
    let mut by_target = BTreeMap::<String, Vec<&SourceRow>>::new();
    for row in &session.rows {
        if let Some(uri) = targets.get(row.stable_id.as_str()) {
            by_target.entry((*uri).clone()).or_default().push(row);
        }
    }
    let counts = historical_counts_with_pending(
        session,
        &by_target,
        &PendingHistory::capture(session, jobs),
    );
    for update in &mut updates {
        if let (Some(count), Some(current)) = (&mut update.play_count, counts.get(&update.uri)) {
            *count = *current;
        }
    }
    updates
}

#[allow(clippy::too_many_arguments)]
fn plan_with_pending(
    session: &LastFmImportSessionV2,
    spotify_account_id: &str,
    batch_id: u32,
    artist: &str,
    album: &str,
    selected_ids: &[String],
    archive_batch: bool,
    options: PageOptions,
    pending: &PendingHistory<'_>,
) -> Result<ApplyPlan, UserMessage> {
    options.validate()?;
    if session
        .spotify_account_id
        .as_deref()
        .is_some_and(|bound| bound != spotify_account_id)
    {
        return Err(MessageCode::ImportAccountMismatch
            .saying("The Last.fm review belongs to another Spotify account."));
    }
    let Some((batch, mut all_batch_rows)) = requested_detail(session, batch_id, artist, album)
    else {
        return Err(MessageCode::ImportBatchNotFound.into());
    };
    let collection_shaped = batch_is_collection_shaped(session, &batch, &all_batch_rows);
    // Determine legacy batch shape before excluding already committed rows.
    all_batch_rows.retain(|row| !pending.done.contains(row.stable_id.as_str()));
    let converted_collection = is_converted_collection_batch(session, batch_id, album);
    if converted_collection && options.whole_album {
        return Err(MessageCode::ImportUsesAlbumMatches
            .saying("Whole-album import is unavailable after switching to album matches."));
    }
    if collection_shaped
        && options.whole_album
        && !session.collection_album_matches.contains_key(&batch_id)
        && !exact_album_match_for_rows(session, batch_id, &all_batch_rows)
    {
        return Err(MessageCode::ImportAlbumNeeded.into());
    }
    let selected = selected_ids.iter().cloned().collect::<BTreeSet<_>>();
    if selected_ids
        .iter()
        .any(|id| !batch.source_ids.iter().any(|source_id| source_id == id))
    {
        return Err(MessageCode::ImportReviewChanged
            .saying("A selected source row does not belong to this review batch."));
    }
    let rows = all_batch_rows
        .iter()
        .copied()
        .filter(|row| selected.contains(&row.stable_id))
        .filter(|row| is_actionable(session, &row.stable_id))
        .cloned()
        .collect::<Vec<_>>();
    if rows.is_empty() {
        return Err(MessageCode::NoTrackChosen
            .saying("Select at least one actionable source row before accepting."));
    }
    if collection_shaped && options.whole_album {
        let row_refs = rows.iter().collect::<Vec<_>>();
        if !exact_album_match_for_rows(session, batch_id, &row_refs) {
            return Err(MessageCode::ImportAlbumNeeded.saying(
                "Choose one coherent Spotify album before importing a collection as a whole album.",
            ));
        }
    }

    let mut target_by_source = BTreeMap::<String, String>::new();
    for row in &rows {
        if let Some(result) = session.matches.get(&row.stable_id) {
            if let Some(uri) = matched_track_uri_for_row(result, row, collection_shaped) {
                target_by_source.insert(row.stable_id.clone(), uri);
            }
        }
    }
    if (options.include_historical_play_counts || !options.whole_album)
        && rows
            .iter()
            .any(|row| !target_by_source.contains_key(&row.stable_id))
    {
        return Err(MessageCode::ImportMatchNeeded.into());
    }

    let mut metadata_uris = target_by_source.values().cloned().collect::<BTreeSet<_>>();
    let full_albums = if options.import_content {
        collection_full_albums(session, batch_id)
    } else {
        Vec::new()
    };
    let membership = if options.import_content && collection_shaped && !full_albums.is_empty() {
        let covered_tracks = full_albums
            .iter()
            .flat_map(|album| album.matching.track_uris.iter().cloned())
            .collect::<BTreeSet<_>>();
        metadata_uris.extend(covered_tracks.iter().cloned());
        ApplyMembership::AlbumsAndTracks {
            albums: full_albums
                .iter()
                .map(|album| ApplyAlbum {
                    uri: album.matching.uri.clone(),
                    name: album.matching.name.clone(),
                    artist: album.matching.artist.clone(),
                })
                .collect(),
            tracks: target_by_source
                .values()
                .filter(|uri| !covered_tracks.contains(*uri))
                .cloned()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
        }
    } else if options.import_content && options.whole_album {
        if collection_shaped {
            let row_refs = rows.iter().collect::<Vec<_>>();
            let candidate = selected_collection_album_for_rows(session, batch_id, &row_refs)
                .ok_or_else(|| {
                    MessageCode::ImportMatchNeeded
                        .saying("Choose one supported Spotify album match before accepting.")
                })?;
            let album_uri =
                membership_uris_for_import(true, true, Some(&candidate.matching.uri), &[])
                    .and_then(|uris| uris.into_iter().next())
                    .ok_or_else(|| "Expected a Spotify album URI for the import.".to_string())?;
            metadata_uris.extend(candidate.matching.track_uris.iter().cloned());
            ApplyMembership::Album {
                uri: album_uri,
                name: candidate.matching.name.clone(),
                artist: candidate.matching.artist.clone(),
            }
        } else {
            let (result, album_uri) = rows
                .iter()
                .filter_map(|row| session.matches.get(&row.stable_id))
                .filter_map(|result| Some((result, result.selected_uri.as_deref()?)))
                .find(|(_, uri)| uri.starts_with("spotify:album:"))
                .ok_or_else(|| {
                    MessageCode::ImportMatchNeeded
                        .saying("Choose a supported Spotify album match before accepting.")
                })?;
            let album_uri = membership_uris_for_import(true, true, Some(album_uri), &[])
                .and_then(|uris| uris.into_iter().next())
                .ok_or_else(|| "Expected a Spotify album URI for the import.".to_string())?;
            if let Some(candidate) = result
                .candidates
                .iter()
                .find(|candidate| candidate.uri == album_uri)
            {
                metadata_uris.extend(candidate.track_uris.iter().cloned());
            }
            ApplyMembership::Album {
                uri: album_uri,
                name: album.to_owned(),
                artist: artist.to_owned(),
            }
        }
    } else if options.import_content {
        let requested = target_by_source.values().cloned().collect::<BTreeSet<_>>();
        ApplyMembership::Tracks(
            membership_uris_for_import(
                true,
                false,
                None,
                &requested.iter().cloned().collect::<Vec<_>>(),
            )
            .unwrap_or_default(),
        )
    } else {
        ApplyMembership::None
    };

    let mut by_target = BTreeMap::<String, Vec<&SourceRow>>::new();
    for row in &rows {
        if !session.incremental_source_keys.contains_key(&row.stable_id) {
            if let Some(uri) = target_by_source.get(&row.stable_id) {
                by_target.entry(uri.clone()).or_default().push(row);
            }
        }
    }
    let historical_counts = options
        .include_historical_play_counts
        .then(|| historical_counts_with_pending(session, &by_target, pending));
    let updates = by_target
        .iter()
        .map(|(uri, rows)| {
            let refs = rows.to_vec();
            let (earliest, latest) = resolved_timestamps(&refs).unwrap_or_default();
            HistoryUpdate {
                uri: uri.clone(),
                play_count: historical_counts
                    .as_ref()
                    .and_then(|counts| counts.get(uri).copied()),
                earliest: (earliest > 0).then_some(earliest),
                latest: options.include_historical_play_counts.then_some(latest),
            }
        })
        .collect::<Vec<_>>();
    let committed_ids = rows.iter().map(|row| row.stable_id.clone()).collect();
    let mappings = rows
        .iter()
        .filter_map(|row| {
            let target_uri = target_by_source.get(&row.stable_id)?.clone();
            let result = session.matches.get(&row.stable_id);
            let album_uri = if collection_shaped {
                full_albums
                    .iter()
                    .find(|album| album.matching.track_uris.contains(&target_uri))
                    .map(|album| album.matching.uri.clone())
                    .or_else(|| {
                        if options.whole_album {
                            selected_collection_album_for_rows(
                                session,
                                batch_id,
                                &rows.iter().collect::<Vec<_>>(),
                            )
                            .map(|album| album.matching.uri)
                        } else {
                            None
                        }
                    })
            } else if converted_collection || (album.is_empty() && !options.whole_album) {
                None
            } else if album.is_empty() && options.whole_album {
                selected_collection_album(session, batch_id)
                    .map(|candidate| candidate.matching.uri.clone())
                    .or_else(|| {
                        result
                            .and_then(|result| result.selected_uri.as_deref())
                            .filter(|uri| uri.starts_with("spotify:album:"))
                            .map(ToOwned::to_owned)
                    })
            } else {
                result
                    .and_then(|result| result.selected_uri.as_deref())
                    .filter(|uri| uri.starts_with("spotify:album:"))
                    .map(ToOwned::to_owned)
            };
            Some(ApplyMapping {
                source_key: session
                    .incremental_source_keys
                    .get(&row.stable_id)
                    .cloned()
                    .unwrap_or_else(|| row.stable_id.clone()),
                artist: row.artist.clone(),
                album: row.album.clone(),
                track: row.track.clone(),
                target_uri,
                album_uri,
            })
        })
        .collect();

    Ok(ApplyPlan {
        session_id: session.cache_id.clone(),
        lastfm_username: session.lastfm_username.clone(),
        spotify_account_id: spotify_account_id.to_owned(),
        batch_id,
        artist: artist.to_owned(),
        album: album.to_owned(),
        batch_source_ids: batch.source_ids,
        committed_ids,
        archive_batch,
        archive_remainder: false,
        options,
        membership,
        updates,
        metadata_uris: metadata_uris.into_iter().collect(),
        mappings,
    })
}

pub fn membership_uris_for_import(
    import_content: bool,
    whole_album: bool,
    album_uri: Option<&str>,
    track_uris: &[String],
) -> Option<Vec<String>> {
    if !import_content {
        return None;
    }
    if whole_album {
        return album_uri
            .filter(|uri| uri.starts_with("spotify:album:"))
            .map(|uri| vec![uri.to_owned()]);
    }
    let mut seen = BTreeSet::new();
    Some(
        track_uris
            .iter()
            .filter(|uri| uri.starts_with("spotify:track:") && seen.insert((*uri).clone()))
            .cloned()
            .collect(),
    )
}

pub fn historical_counts_for_targets(
    session: &LastFmImportSessionV2,
    current_by_target: &BTreeMap<String, Vec<&SourceRow>>,
) -> BTreeMap<String, u64> {
    historical_counts_with_pending(session, current_by_target, &PendingHistory::default())
}

fn historical_counts_with_pending(
    session: &LastFmImportSessionV2,
    current_by_target: &BTreeMap<String, Vec<&SourceRow>>,
    pending: &PendingHistory<'_>,
) -> BTreeMap<String, u64> {
    if current_by_target.is_empty() {
        return BTreeMap::new();
    }
    let current_ids = current_by_target
        .values()
        .flat_map(|rows| rows.iter().map(|row| row.stable_id.as_str()))
        .collect::<BTreeSet<_>>();
    let batches = review_batches_for_read(session);
    // Only current rows and previously selected history can contribute.
    // This is a candidate filter. Check the owning batch's actual options
    // below, including precedence over legacy artist/album settings.
    let mut candidates = current_ids.iter().copied().collect::<HashSet<_>>();
    for options in session
        .page_options
        .iter()
        .filter(|(key, _)| !pending.options.contains_key(*key))
        .map(|(_, options)| options)
        .chain(pending.options.values().copied())
        .filter(|o| o.include_historical_play_counts)
    {
        for id in &options.selected_track_ids {
            let Some(result) = session.matches.get(id) else {
                continue;
            };
            // Keep unresolved album matches for shape-dependent title fallback.
            if matched_track_uri(result, id).is_none_or(|uri| current_by_target.contains_key(&uri))
            {
                candidates.insert(id.as_str());
            }
        }
    }
    // Modern batches carry shape. Only legacy batches require rebuilding row membership.
    let mut legacy_rows = None;
    let mut source_batches = HashMap::with_capacity(candidates.len());
    for batch in batches.iter() {
        let mut wanted = batch
            .source_ids
            .iter()
            .filter(|id| candidates.contains(id.as_str()))
            .peekable();
        if wanted.peek().is_none() {
            continue;
        }
        let collection = session.collection_album_matches.contains_key(&batch.page)
            || batch.collection_shaped.unwrap_or_else(|| {
                let rows = legacy_rows.get_or_insert_with(|| source_row_map(session));
                derived_batch_projection(&batch_rows(batch, rows)).collection_shaped
            });
        for id in wanted {
            source_batches.insert(id.as_str(), (batch.page, collection));
        }
    }
    let mut relevant = BTreeMap::<String, Vec<&SourceRow>>::new();
    for row in &session.rows {
        if !candidates.contains(row.stable_id.as_str()) {
            continue;
        }
        let decision = default_decision(session, &row.stable_id);
        let included = current_ids.contains(row.stable_id.as_str())
            || ((decision.status == RowStatus::Done
                || pending.done.contains(row.stable_id.as_str()))
                && source_batches
                    .get(row.stable_id.as_str())
                    .and_then(|(batch_id, _)| {
                        let key = batch_options_key(*batch_id);
                        pending
                            .options
                            .get(&key)
                            .copied()
                            .or_else(|| session.page_options.get(&key))
                    })
                    .or_else(|| {
                        session
                            .page_options
                            .get(&format!("{}\u{1f}{}", row.artist, row.album))
                    })
                    .is_some_and(|options| {
                        options.include_historical_play_counts
                            && options.selected_track_ids.contains(&row.stable_id)
                    }));
        if !included {
            continue;
        }
        let Some(target) = session.matches.get(&row.stable_id).and_then(|result| {
            matched_track_uri_for_row(
                result,
                row,
                source_batches
                    .get(row.stable_id.as_str())
                    .is_some_and(|(_, collection)| *collection),
            )
        }) else {
            continue;
        };
        if current_by_target.contains_key(&target) {
            relevant.entry(target).or_default().push(row);
        }
    }
    current_by_target
        .keys()
        .map(|target| {
            let count = resolved_play_count(
                relevant.get(target).map(Vec::as_slice).unwrap_or_default(),
                session
                    .count_modes
                    .get(target)
                    .copied()
                    .unwrap_or(session.default_count_mode),
            );
            (target.clone(), count)
        })
        .collect()
}

// Page numbers can be recycled by clustering. A moved legacy job only
// identifies the selected rows, so never infer a larger archive scope.
pub fn decision_batch(
    session: &LastFmImportSessionV2,
    plan: &ApplyPlan,
) -> Option<super::ImportBatch> {
    locate_plan_batch(session, plan, false)
}

/// A failed legacy decision can be located by its selected rows for an
/// explicit retry. This weaker lookup never authorizes batch-wide effects.
pub(super) fn failed_scope(
    session: &LastFmImportSessionV2,
    job: &ReviewApplyJob,
) -> Option<(u32, bool)> {
    if job.status != ApplyJobStatus::Failed {
        return None;
    }
    let plan = &job.plan;
    let batch = locate_plan_batch(session, plan, true)?;
    let selected_only = plan.batch_source_ids.is_empty()
        && (plan.archive_batch || plan.archive_remainder)
        && batch
            .source_ids
            .iter()
            .any(|id| !plan.committed_ids.contains(id));
    Some((batch.page, selected_only))
}

fn locate_plan_batch(
    session: &LastFmImportSessionV2,
    plan: &ApplyPlan,
    allow_partial: bool,
) -> Option<ImportBatch> {
    if plan.session_id != session.cache_id || plan.committed_ids.is_empty() {
        return None;
    }
    let batches = super::review_batches_for_read(session);
    resolve_batch(
        session,
        plan,
        allow_partial,
        batches.iter().enumerate(),
        None,
    )
    .cloned()
}

/// Every valid candidate must contain the first committed source. For a
/// backlog, narrow the input once and keep every candidate so ambiguity
/// checks, recycled page IDs and moved batches retain identical semantics.
pub(super) fn pending_batches<'a>(
    session: &LastFmImportSessionV2,
    jobs: &'a [ReviewApplyJob],
    hints: Option<&QueueRowHints>,
    wanted: impl Fn(&ReviewApplyJob) -> bool,
) -> Vec<(&'a ApplyPlan, Option<u32>)> {
    let plans = jobs
        .iter()
        .filter(|job| job.plan.session_id == session.cache_id && wanted(job))
        .map(|job| &job.plan)
        .collect::<Vec<_>>();
    if plans.is_empty() {
        return Vec::new();
    }
    let batches = review_batches_for_read(session);
    let candidates = (plans.len() >= 4).then(|| {
        let mut wanted = plans
            .iter()
            .filter_map(|plan| plan.committed_ids.first())
            .map(|id| (id.as_str(), Vec::new()))
            .collect::<HashMap<_, _>>();
        for (index, batch) in batches.iter().enumerate() {
            for id in &batch.source_ids {
                if let Some(found) = wanted.get_mut(id.as_str()) {
                    if found.last().is_none_or(|(last, _)| *last != index) {
                        found.push((index, batch));
                    }
                }
            }
        }
        wanted
    });
    plans
        .into_iter()
        .map(|plan| {
            let page = plan
                .committed_ids
                .first()
                .and_then(|first| {
                    if let Some(wanted) = &candidates {
                        resolve_batch(
                            session,
                            plan,
                            false,
                            wanted.get(first.as_str())?.iter().copied(),
                            hints,
                        )
                    } else {
                        resolve_batch(session, plan, false, batches.iter().enumerate(), hints)
                    }
                })
                .map(|b| b.page);
            (plan, page)
        })
        .collect()
}

fn resolve_batch<'a>(
    session: &LastFmImportSessionV2,
    plan: &ApplyPlan,
    allow_partial: bool,
    batches: impl Iterator<Item = (usize, &'a ImportBatch)>,
    hints: Option<&QueueRowHints>,
) -> Option<&'a ImportBatch> {
    let committed = plan.committed_ids.iter().collect::<BTreeSet<_>>();
    let frozen = plan.batch_source_ids.iter().collect::<BTreeSet<_>>();
    let mut candidates = batches.filter(|(_, batch)| {
        if batch.source_ids.len() < committed.len()
            || !batch.source_ids.contains(&plan.committed_ids[0])
        {
            return false;
        }
        let ids = batch.source_ids.iter().collect::<BTreeSet<_>>();
        committed.is_subset(&ids)
            && if frozen.is_empty() {
                ids == committed
                    || (batch.page == plan.batch_id
                        && (allow_partial || (!plan.archive_batch && !plan.archive_remainder)))
            } else {
                ids == frozen
            }
    });
    let (index, batch) = candidates.next()?;
    if candidates.next().is_some() {
        return None;
    }
    if let Some(rows) = hints.and_then(|h| h.lookup(session, index, batch)) {
        preview::validate_detail(batch, &rows, &plan.artist, &plan.album)?;
    } else {
        detail_rows(session, batch, &plan.artist, &plan.album)?;
    }
    Some(batch)
}

pub fn apply_frozen_mappings(mappings: &mut LastFmMappings, plan: &ApplyPlan) {
    for mapping in &plan.mappings {
        mappings
            .track_mappings
            .insert(mapping.source_key.clone(), mapping.target_uri.clone());
        if let Some(album_uri) = mapping.album_uri.as_deref() {
            let album = mappings
                .album_mappings
                .entry(source_album_key(&mapping.artist, &mapping.album))
                .or_default();
            album.spotify_album_uri = album_uri.to_owned();
            album.track_uris_by_name.insert(
                normalize_for_match(&mapping.track),
                mapping.target_uri.clone(),
            );
        }
    }
}

#[cfg(test)]
pub fn finish_decision(
    current: Option<LastFmImportSessionV2>,
    plan: &ApplyPlan,
) -> Result<LastFmImportSessionV2, UserMessage> {
    finish_decision_with_page(current, plan).map(|(session, _)| session)
}

/// The frozen plan may have moved. Return the page actually changed.
pub fn finish_decision_with_page(
    current: Option<LastFmImportSessionV2>,
    plan: &ApplyPlan,
) -> Result<(LastFmImportSessionV2, u32), UserMessage> {
    let Some(mut session) = current else {
        return Err(MessageCode::ImportNotActive.into());
    };
    if session.cache_id != plan.session_id
        || session.lastfm_username != plan.lastfm_username
        || session
            .spotify_account_id
            .as_deref()
            .is_some_and(|account| account != plan.spotify_account_id)
        || !review_phase_allowed(session.phase)
    {
        return Err("The Last.fm import changed before its apply job completed.".into());
    }
    let batch = decision_batch(&session, plan).ok_or(MessageCode::ImportBatchNotFound)?;
    session.spotify_account_id = Some(plan.spotify_account_id.clone());
    session
        .page_options
        .insert(batch_options_key(batch.page), plan.options.clone());
    let committed_ids = plan.committed_ids.iter().cloned().collect::<BTreeSet<_>>();
    let deferred_ids = if plan.archive_batch {
        let rows_by_id = source_row_map(&session);
        batch_rows(&batch, &rows_by_id)
            .into_iter()
            .filter(|row| {
                is_actionable(&session, &row.stable_id) && !committed_ids.contains(&row.stable_id)
            })
            .map(|row| row.stable_id.clone())
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let default_count_mode = session.default_count_mode;
    for id in &plan.committed_ids {
        if plan.options.include_historical_play_counts
            && plan.options.selected_track_ids.contains(id)
        {
            if let Some(target) = session
                .matches
                .get(id)
                .and_then(|result| matched_track_uri(result, id))
            {
                session
                    .count_modes
                    .entry(target)
                    .or_insert(default_count_mode);
            }
        }
        session.decisions.insert(
            id.clone(),
            RowDecision {
                status: RowStatus::Done,
            },
        );
    }
    for id in deferred_ids {
        session.decisions.insert(
            id,
            RowDecision {
                status: RowStatus::Skipped,
            },
        );
    }
    if plan.archive_remainder {
        session
            .archived_source_ids
            .extend(batch.source_ids.iter().cloned());
    }
    update_review_phase(&mut session);
    Ok((session, batch.page))
}

pub enum PreparedApply {
    Enqueue(ApplyPlan),
    Retry(RetryPlan),
}

#[allow(clippy::too_many_arguments)]
pub fn prepare_apply(
    session: &LastFmImportSessionV2,
    jobs: &[ReviewApplyJob],
    batch_id: u32,
    (artist, album): (&str, &str),
    selected_ids: &[String],
    archive_batch: bool,
    archive_remainder: bool,
    options: PageOptions,
) -> Result<PreparedApply, UserMessage> {
    let spotify_account_id = session.spotify_account_id.clone().ok_or_else(|| {
        MessageCode::ImportMatchNeeded.saying("Choose a supported Spotify match before accepting.")
    })?;
    let plan = if let Some(failed) = jobs.iter().find(|job| {
        job.status == ApplyJobStatus::Failed
            && job.plan.session_id == session.cache_id
            && decision_batch(session, &job.plan).is_some_and(|batch| batch.page == batch_id)
    }) {
        if failed.plan.lastfm_username != session.lastfm_username
            || !retry_plan_matches_request(
                &failed.plan,
                &spotify_account_id,
                failed.plan.batch_id,
                artist,
                album,
                selected_ids,
                archive_batch,
                archive_remainder,
                &options,
            )
        {
            return Err(MessageCode::ImportChoicesFrozen.into());
        }
        PreparedApply::Retry(RetryPlan::new(session, jobs, failed, false))
    } else {
        let mut plan = plan_with_pending(
            session,
            &spotify_account_id,
            batch_id,
            artist,
            album,
            selected_ids,
            archive_batch,
            options,
            &PendingHistory::capture(session, jobs),
        )?;
        plan.archive_remainder = archive_remainder;
        PreparedApply::Enqueue(plan)
    };
    Ok(plan)
}

/// A cursor can span a long run of already reviewed batches. Only the next
/// actionable batch needs a checkpoint and a visit to the matching service.
pub struct BulkTarget {
    pub index: usize,
    pub batch: ImportBatch,
    pub artist: String,
    pub album: String,
}

pub fn next_bulk_target(
    session: &LastFmImportSessionV2,
    jobs: &[ReviewApplyJob],
    cursor: &AcceptAllCursor,
) -> Result<Option<BulkTarget>, UserMessage> {
    if session.cache_id != cursor.session_id
        || session.lastfm_username != cursor.lastfm_username
        || session.spotify_account_id.as_deref() != Some(cursor.spotify_account_id.as_str())
    {
        return Err(MessageCode::ImportReviewChanged
            .saying("The Last.fm review changed while Accept All was queued."));
    }
    let batches = review_batches_for_read(session);
    // A failed batch keeps its choices for its own retry.
    let failed = jobs
        .iter()
        .filter(|job| {
            job.status == ApplyJobStatus::Failed && job.plan.session_id == session.cache_id
        })
        .flat_map(|job| {
            job.plan
                .batch_source_ids
                .iter()
                .chain(&job.plan.committed_ids)
        })
        .collect::<HashSet<_>>();
    let mut by_id = None;
    for (index, batch) in batches.iter().enumerate().skip(cursor.next_batch_index) {
        if batch.source_ids.iter().any(|id| failed.contains(id)) {
            continue;
        }
        if !batch.source_ids.iter().any(|id| is_actionable(session, id)) {
            continue;
        }
        let rows = batch_rows(batch, by_id.get_or_insert_with(|| source_row_map(session)));
        if !rows
            .iter()
            .any(|row| is_actionable(session, &row.stable_id))
        {
            continue;
        }
        // A combined batch may have a different label from its first row.
        let projection = batch_projection(batch, &rows);
        return Ok(Some(BulkTarget {
            index,
            batch: batch.clone(),
            artist: projection.representative_artist,
            album: projection.representative_album,
        }));
    }
    Ok(None)
}

pub fn plan_bulk_target(
    session: &LastFmImportSessionV2,
    jobs: &[ReviewApplyJob],
    cursor: &AcceptAllCursor,
    target: &BulkTarget,
) -> Result<Option<ApplyPlan>, UserMessage> {
    if session.cache_id != cursor.session_id
        || session.lastfm_username != cursor.lastfm_username
        || session.spotify_account_id.as_deref() != Some(cursor.spotify_account_id.as_str())
        || review_batches_for_read(session).get(target.index) != Some(&target.batch)
    {
        return Err(MessageCode::ImportReviewChanged
            .saying("The Last.fm review changed while Accept All was queued."));
    }
    let rows = batch_rows(&target.batch, &source_row_map(session));
    let options =
        session.options_for_page_batch(&target.batch, &target.artist, &target.album, &rows);
    let selected = options
        .selected_track_ids
        .iter()
        .filter(|id| is_actionable(session, id))
        .cloned()
        .collect::<Vec<_>>();
    if selected.is_empty() {
        return Ok(None);
    }
    plan_with_pending(
        session,
        &cursor.spotify_account_id,
        target.batch.page,
        &target.artist,
        &target.album,
        &selected,
        true,
        options,
        &PendingHistory::capture(session, jobs),
    )
    .map(Some)
}
