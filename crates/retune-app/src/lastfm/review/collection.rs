//! Collection coverage for a review page, independent of the desktop host.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CollectionRowStatus {
    Matched,
    Ambiguous,
    Unresolved,
}

fn collection_row_status(
    row: &SourceRow,
    result: Option<&MatchResult>,
    selected_tracks: &[AlbumCandidate],
) -> CollectionRowStatus {
    if result
        .and_then(|result| matched_track_uri(result, &row.stable_id))
        .is_some()
    {
        return CollectionRowStatus::Matched;
    }
    let supported = collection_best_title_matches(row, selected_tracks)
        .into_iter()
        .map(|candidate| candidate.uri.as_str())
        .collect::<BTreeSet<_>>();
    if supported.len() > 1 {
        CollectionRowStatus::Ambiguous
    } else if supported.len() == 1 {
        CollectionRowStatus::Matched
    } else if result
        .is_some_and(|result| collection_best_title_matches(row, &result.candidates).len() > 1)
    {
        CollectionRowStatus::Ambiguous
    } else {
        CollectionRowStatus::Unresolved
    }
}

fn collection_album_preview_coverage(
    candidate: &CollectionAlbumCandidate,
    eligible: &[&SourceRow],
    selected_tracks: &[AlbumCandidate],
    session: &LastFmImportSessionV2,
) -> (usize, usize, usize, usize, Vec<CollectionTrackStatus>) {
    let candidate_tracks =
        collection_track_candidates(&[candidate], &CollectionMembership::default());
    let candidate_uris = candidate_tracks
        .iter()
        .map(|track| track.uri.clone())
        .collect::<BTreeSet<_>>();
    let mut union = selected_tracks.to_vec();
    let mut union_uris = union
        .iter()
        .map(|track| track.uri.clone())
        .collect::<BTreeSet<_>>();
    union.extend(
        candidate_tracks
            .into_iter()
            .filter(|track| union_uris.insert(track.uri.clone())),
    );
    let mut matched = 0;
    let mut unique_coverage = 0;
    let mut projected_matched = 0;
    let mut projected_ambiguous = 0;
    let mut track_flags = candidate
        .matching
        .track_uris
        .iter()
        .map(|uri| (uri.as_str(), (false, false, false)))
        .collect::<BTreeMap<_, _>>();
    for row in eligible {
        let result = session.matches.get(&row.stable_id);
        let resolved = result.and_then(|result| matched_track_uri(result, &row.stable_id));
        let exact = union
            .iter()
            .filter(|track| collection_candidate_matches_title(row, track))
            .map(|track| track.uri.as_str())
            .collect::<BTreeSet<_>>();
        let unique_candidate = exact.len() == 1
            && exact
                .first()
                .is_some_and(|uri| candidate_uris.contains(*uri));
        unique_coverage += usize::from(unique_candidate);
        if resolved
            .as_deref()
            .is_some_and(|uri| candidate_uris.contains(uri))
            || (resolved.is_none() && unique_candidate)
        {
            matched += 1;
        }
        let projected = if resolved.is_some() {
            CollectionRowStatus::Matched
        } else if exact.len() > 1 {
            CollectionRowStatus::Ambiguous
        } else if exact.len() == 1 {
            CollectionRowStatus::Matched
        } else {
            collection_row_status(row, result, &union)
        };
        match projected {
            CollectionRowStatus::Matched => projected_matched += 1,
            CollectionRowStatus::Ambiguous => projected_ambiguous += 1,
            CollectionRowStatus::Unresolved => {}
        }
        if let Some(uri) = resolved.as_deref() {
            if let Some(flags) = track_flags.get_mut(uri) {
                flags.0 = true;
            }
        } else {
            for uri in exact.iter().filter(|uri| candidate_uris.contains(**uri)) {
                if let Some(flags) = track_flags.get_mut(uri) {
                    if exact.len() > 1 {
                        flags.1 = true;
                    } else {
                        flags.2 = true;
                    }
                }
            }
        }
    }
    let statuses = candidate
        .matching
        .track_uris
        .iter()
        .map(|uri| {
            let (matched, ambiguous, unique) =
                track_flags.get(uri.as_str()).copied().unwrap_or_default();
            CollectionTrackStatus {
                uri: uri.clone(),
                status: if matched {
                    CollectionTrackMatchStatus::Matched
                } else if ambiguous {
                    CollectionTrackMatchStatus::Ambiguous
                } else if unique {
                    CollectionTrackMatchStatus::Matched
                } else {
                    CollectionTrackMatchStatus::Unmatched
                },
            }
        })
        .collect();
    (
        matched,
        projected_matched,
        projected_ambiguous,
        unique_coverage,
        statuses,
    )
}

fn count_collection_statuses(
    statuses: impl IntoIterator<Item = CollectionRowStatus>,
) -> (usize, usize, usize) {
    statuses.into_iter().fold(
        (0, 0, 0),
        |(matched, ambiguous, unresolved), status| match status {
            CollectionRowStatus::Matched => (matched + 1, ambiguous, unresolved),
            CollectionRowStatus::Ambiguous => (matched, ambiguous + 1, unresolved),
            CollectionRowStatus::Unresolved => (matched, ambiguous, unresolved + 1),
        },
    )
}

pub fn collection_match_view(
    session: &LastFmImportSessionV2,
    batch_id: u32,
    rows: &[&SourceRow],
) -> CollectionMatchView {
    let state = session
        .collection_album_matches
        .get(&batch_id)
        .cloned()
        .unwrap_or_default();
    let selected = collection_selected_albums(session, batch_id);
    let full_album_uris = collection_full_albums(session, batch_id)
        .into_iter()
        .map(|album| album.matching.uri.clone())
        .collect();
    let membership = CollectionMembership::default();
    let selected_tracks = collection_track_candidates(&selected, &membership);
    let eligible = rows
        .iter()
        .filter(|row| {
            !matches!(
                default_decision(session, &row.stable_id).status,
                RowStatus::IgnoredAlbum | RowStatus::IgnoredArtist
            )
        })
        .copied()
        .collect::<Vec<_>>();
    let base_statuses = eligible.iter().map(|row| {
        collection_row_status(row, session.matches.get(&row.stable_id), &selected_tracks)
    });
    let (matched, ambiguous, unresolved) = count_collection_statuses(base_statuses);
    let preview_coverage = state
        .cached_candidates
        .iter()
        .map(|candidate| {
            collection_album_preview_coverage(candidate, &eligible, &selected_tracks, session)
        })
        .collect::<Vec<_>>();
    let selected_albums = selected
        .iter()
        .filter_map(|album| {
            let index = state
                .cached_candidates
                .iter()
                .position(|candidate| candidate.matching.uri == album.matching.uri)?;
            let (candidate_matched, _, _, unique_coverage, _) = &preview_coverage[index];
            Some(CollectionAlbumCoverage {
                uri: album.matching.uri.clone(),
                matched: *candidate_matched,
                unique_coverage: *unique_coverage,
            })
        })
        .collect::<Vec<_>>();
    let previews = state
        .cached_candidates
        .iter()
        .zip(preview_coverage)
        .map(
            |(
                candidate,
                (
                    candidate_matched,
                    after_matched,
                    after_ambiguous,
                    unique_coverage,
                    track_statuses,
                ),
            )| {
                let is_selected = state
                    .selected_album_uris
                    .iter()
                    .any(|uri| uri == &candidate.matching.uri);
                CollectionAlbumPreviewCoverage {
                    uri: candidate.matching.uri.clone(),
                    selected: is_selected,
                    matched: candidate_matched,
                    unique_coverage,
                    marginal_matches: if is_selected {
                        0
                    } else {
                        after_matched as i32 - matched as i32
                    },
                    ambiguity_changes: if is_selected {
                        0
                    } else {
                        after_ambiguous as i32 - ambiguous as i32
                    },
                    track_statuses,
                }
            },
        )
        .collect();
    CollectionMatchView {
        cached_albums: state.cached_candidates,
        selected_album_uris: state.selected_album_uris,
        full_album_uris,
        coverage: CollectionCoverage {
            matched,
            ambiguous,
            unresolved,
            selected_albums,
            previews,
        },
        whole_album_ready: exact_album_match_for_rows(session, batch_id, &eligible),
    }
}
