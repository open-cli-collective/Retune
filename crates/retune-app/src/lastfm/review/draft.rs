use super::*;
use serde::Serialize;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPageItem {
    pub source: SourceRow,
    pub decision: RowDecision,
    pub match_result: Option<MatchResult>,
}

/// Indices refer to the authoritative page order, before any host sorting.
/// A completed row can participate in history without being accepted again.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDraft {
    pub mapped: Vec<usize>,
    pub missing: Vec<usize>,
    pub retained: Vec<usize>,
    pub album_row: Option<usize>,
    pub toggle: Option<ReviewAction>,
}

impl ReviewDraft {
    pub fn project(rows: &[ImportPageItem], options: &PageOptions, archived: bool) -> Self {
        let mut draft = Self::default();
        for (index, row) in rows.iter().enumerate() {
            let result = row.match_result.as_ref();
            if draft.album_row.is_none()
                && result
                    .and_then(|r| r.selected_uri.as_deref())
                    .is_some_and(|uri| uri.starts_with("spotify:album:"))
            {
                draft.album_row = Some(index);
            }
            let id = &row.source.stable_id;
            match row.decision.status {
                RowStatus::Done if options.selected_track_ids.contains(id) => {
                    draft.retained.push(index)
                }
                RowStatus::Pending | RowStatus::Skipped if !archived => {
                    if row.decision.status == RowStatus::Pending {
                        draft.toggle = Some(ReviewAction::SkipAlbum);
                    } else {
                        draft.toggle.get_or_insert(ReviewAction::Restore);
                    }
                    let mapped = result.is_some_and(|r| {
                        let uri = r.track_matches.get(id).or_else(|| {
                            r.selected_uri
                                .as_ref()
                                .filter(|u| u.starts_with("spotify:track:"))
                        });
                        uri.is_some_and(|uri| {
                            r.candidates.iter().any(|c| c.track_uris.contains(uri))
                        })
                    });
                    if mapped {
                        draft.mapped.push(index);
                    } else {
                        draft.missing.push(index);
                    }
                }
                _ => {}
            }
        }
        draft
    }
}

/// Returned only once the host durably queues the frozen decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReviewStep {
    Stay,
    Advance,
    ArchiveRemainder,
}

impl PreparedApply {
    pub fn next_step(&self, session: &LastFmImportSessionV2) -> ReviewStep {
        let plan = match self {
            Self::Enqueue(plan) | Self::Retry(plan) => plan,
        };
        // A legacy plan may cover only part of its original page. Use the
        // same verified membership as retry validation, never a page ID alone.
        let legacy;
        let members = if plan.batch_source_ids.is_empty() {
            legacy = decision_batch(session, plan);
            legacy
                .as_ref()
                .map_or(&[][..], |batch| batch.source_ids.as_slice())
        } else {
            &plan.batch_source_ids
        };
        let has_remainder = if members.len() == plan.committed_ids.len() {
            false
        } else {
            let committed = plan.committed_ids.iter().collect::<HashSet<_>>();
            members
                .iter()
                .any(|id| !committed.contains(id) && is_actionable(session, id))
        };
        match (has_remainder, plan.archive_remainder) {
            (false, _) => ReviewStep::Advance,
            (true, false) => ReviewStep::Stay,
            (true, true) => ReviewStep::ArchiveRemainder,
        }
    }
}

#[derive(Default, Debug, Eq, PartialEq)]
pub struct ReviewCounts {
    pub fuzzy_groups: BTreeMap<String, Vec<String>>,
    pub count_modes: BTreeMap<String, CountMode>,
    pub resolved_counts: BTreeMap<String, u64>,
    pub locked_count_modes: BTreeSet<String>,
}

pub fn review_counts(
    session: &LastFmImportSessionV2,
    rows: &[&SourceRow],
    options: &PageOptions,
) -> ReviewCounts {
    let mut count_rows = BTreeMap::<String, Vec<&SourceRow>>::new();
    for row in rows {
        let decision = default_decision(session, &row.stable_id);
        let participates = match decision.status {
            RowStatus::Done => true,
            RowStatus::Pending | RowStatus::Skipped => {
                options.selected_track_ids.contains(&row.stable_id)
            }
            RowStatus::IgnoredAlbum | RowStatus::IgnoredArtist => false,
        };
        if !participates {
            continue;
        }
        let Some(target_uri) = session
            .matches
            .get(&row.stable_id)
            .and_then(|result| matched_track_uri(result, &row.stable_id))
        else {
            continue;
        };
        count_rows.entry(target_uri.clone()).or_default().push(*row);
    }
    // A single source with a single spelling never exposes a count control.
    count_rows.retain(|_, rows| rows.len() > 1 || rows.iter().any(|row| row.variants.len() > 1));
    if count_rows.is_empty() {
        return ReviewCounts::default();
    }
    let fuzzy_groups = count_rows
        .iter()
        .map(|(target, rows)| {
            (
                target.clone(),
                rows.iter().map(|row| row.stable_id.clone()).collect(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let visible_targets = fuzzy_groups.keys().cloned().collect::<BTreeSet<_>>();
    let count_modes = visible_targets
        .iter()
        .map(|target| {
            (
                target.clone(),
                session
                    .count_modes
                    .get(target)
                    .copied()
                    .unwrap_or(session.default_count_mode),
            )
        })
        .collect();
    let locked_count_modes = locked_count_modes(session)
        .into_iter()
        .filter(|target| visible_targets.contains(target))
        .collect();
    let resolved_counts = historical_counts_for_targets(session, &count_rows);
    ReviewCounts {
        fuzzy_groups,
        count_modes,
        resolved_counts,
        locked_count_modes,
    }
}

pub fn locked_count_modes(session: &LastFmImportSessionV2) -> BTreeSet<String> {
    let selected_ids = session
        .page_options
        .values()
        .filter(|options| options.include_historical_play_counts)
        .flat_map(|options| options.selected_track_ids.iter())
        .collect::<BTreeSet<_>>();
    session
        .rows
        .iter()
        .filter(|row| {
            default_decision(session, &row.stable_id).status == RowStatus::Done
                && selected_ids.contains(&row.stable_id)
        })
        .filter_map(|row| {
            session
                .matches
                .get(&row.stable_id)
                .and_then(|result| matched_track_uri(result, &row.stable_id))
        })
        .collect()
}

pub fn empty_track_match(row: &SourceRow) -> MatchResult {
    MatchResult {
        source_id: row.stable_id.clone(),
        search_term: track_search_term(&row.artist, &row.track),
        confidence: None,
        selected_uri: None,
        candidates: Vec::new(),
        track_matches: BTreeMap::new(),
    }
}

pub fn selected_batch_track_candidates(
    session: &LastFmImportSessionV2,
    batch: &ImportBatch,
) -> Vec<AlbumCandidate> {
    batch
        .source_ids
        .iter()
        .filter_map(|id| {
            let result = session.matches.get(id)?;
            let selected = result.selected_uri.as_deref()?;
            let uri = if selected.starts_with("spotify:track:") {
                selected
            } else {
                result.track_matches.get(id)?.as_str()
            };
            // A standalone candidate identifies a track choice, including a release override.
            let candidate = result
                .candidates
                .iter()
                .find(|candidate| candidate.uri == uri && uri.starts_with("spotify:track:"))?;
            Some((uri.to_owned(), candidate.clone()))
        })
        .collect::<BTreeMap<_, _>>()
        .into_values()
        .collect()
}

/// Missing matches lead the original batch order. Building shared suggestions
/// is only necessary when at least one active source lacks a track.
pub fn review_items(
    session: &LastFmImportSessionV2,
    batch: &ImportBatch,
    rows: &[&SourceRow],
) -> Vec<ImportPageItem> {
    let (missing, ready): (Vec<_>, Vec<_>) = rows.iter().copied().partition(|row| {
        is_actionable(session, &row.stable_id)
            && session
                .matches
                .get(&row.stable_id)
                .and_then(|result| matched_track_uri(result, &row.stable_id))
                .is_none()
    });
    let mut items = Vec::with_capacity(rows.len());
    if !missing.is_empty() {
        let chosen = selected_batch_track_candidates(session, batch);
        for row in missing {
            let mut item = page_item(session, row);
            for candidate in shared_track_candidates(row, &chosen) {
                let result = item
                    .match_result
                    .get_or_insert_with(|| empty_track_match(row));
                if let Some(existing) = result
                    .candidates
                    .iter_mut()
                    .find(|existing| existing.uri == candidate.uri)
                {
                    existing.relation = candidate.relation;
                } else {
                    result.candidates.push(candidate);
                }
            }
            items.push(item);
        }
    }
    items.extend(ready.into_iter().map(|row| page_item(session, row)));
    items
}

fn page_item(session: &LastFmImportSessionV2, row: &SourceRow) -> ImportPageItem {
    ImportPageItem {
        source: row.clone(),
        decision: default_decision(session, &row.stable_id),
        match_result: session.matches.get(&row.stable_id).cloned(),
    }
}
