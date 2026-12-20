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
