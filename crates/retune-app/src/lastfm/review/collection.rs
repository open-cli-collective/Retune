//! Collection coverage for a review page, independent of the desktop host.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CollectionRowStatus {
    Matched,
    Ambiguous,
    Unresolved,
}

// A collection track has one title. Normalize it once for all source
// spellings and reuse the selected albums' evidence across previews.
struct Title {
    compact: String,
    words: BTreeSet<String>,
    significant: BTreeSet<String>,
}

impl Title {
    fn new(value: &str) -> Self {
        Self {
            compact: normalize_catalog_text(value),
            words: normalized_word_sequences(value).into_iter().collect(),
            significant: significant_title_tokens(value),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Tier {
    Significant((usize, usize)),
    Compatible,
    Exact,
}

fn tier(source: &Title, target: &Title) -> Option<Tier> {
    if !target.compact.is_empty() && source.compact == target.compact {
        Some(Tier::Exact)
    } else if share_tokens(&source.words, &target.words) {
        Some(Tier::Compatible)
    } else if source.significant.len() >= 2 && target.significant.len() >= 2 {
        token_score(&source.significant, &target.significant).map(Tier::Significant)
    } else {
        None
    }
}

struct Track<'a> {
    uri: &'a str,
    title: Title,
}

fn tracks(candidates: &[AlbumCandidate]) -> Vec<Track<'_>> {
    candidates
        .iter()
        .map(|candidate| Track {
            uri: &candidate.uri,
            title: Title::new(&candidate.name),
        })
        .collect()
}

#[derive(Default, Clone)]
struct Evidence<'a> {
    best: Option<Tier>,
    count: usize,
    exact: Vec<&'a str>,
}

impl<'a> Evidence<'a> {
    // collection_track_candidates deduplicates by URI. Previews add
    // only tracks absent from the selected set.
    fn extend(&mut self, titles: &[Title], tracks: &[Track<'a>]) {
        for track in tracks {
            let best = titles
                .iter()
                .filter_map(|title| tier(title, &track.title))
                .max();
            if best.is_none() || best < self.best {
                continue;
            }
            if best > self.best {
                self.best = best;
                self.count = 0;
            }
            self.count += 1;
            if best == Some(Tier::Exact) {
                self.exact.push(track.uri);
            }
        }
    }
    fn status(&self, row: &CoverageRow) -> CollectionRowStatus {
        if row.resolved.is_some() || self.count == 1 {
            CollectionRowStatus::Matched
        } else if self.count > 1 || row.fallback_ambiguous {
            CollectionRowStatus::Ambiguous
        } else {
            CollectionRowStatus::Unresolved
        }
    }
}

struct CoverageRow<'a> {
    titles: Vec<Title>,
    resolved: Option<String>,
    fallback_ambiguous: bool,
    evidence: Evidence<'a>,
}

impl<'a> CoverageRow<'a> {
    fn new(row: &SourceRow, result: Option<&MatchResult>, selected: &[Track<'a>]) -> Self {
        let titles = source_titles(row);
        let resolved = result.and_then(|result| matched_track_uri(result, &row.stable_id));
        let mut evidence = Evidence::default();
        evidence.extend(&titles, selected);
        let fallback_ambiguous = resolved.is_none()
            && evidence.count == 0
            && result.is_some_and(|r| collection_best_title_matches(row, &r.candidates).len() > 1);
        Self {
            titles,
            resolved,
            fallback_ambiguous,
            evidence,
        }
    }
}

fn collection_album_preview_coverage(
    candidate: &CollectionAlbumCandidate,
    eligible: &[CoverageRow],
    selected_uris: &HashSet<&str>,
) -> (usize, usize, usize, usize, Vec<CollectionTrackStatus>) {
    let mut candidate_tracks =
        collection_track_candidates(&[candidate], &CollectionMembership::default());
    let candidate_uris = candidate
        .matching
        .track_uris
        .iter()
        .map(String::as_str)
        .collect::<HashSet<_>>();
    candidate_tracks.retain(|track| !selected_uris.contains(track.uri.as_str()));
    let additional = tracks(&candidate_tracks);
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
        let resolved = &row.resolved;
        let mut evidence = row.evidence.clone();
        evidence.extend(&row.titles, &additional);
        let exact = &evidence.exact;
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
        let projected = evidence.status(row);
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
    let selected_titles = tracks(&selected_tracks);
    let selected_uris = selected_titles
        .iter()
        .map(|t| t.uri)
        .collect::<HashSet<_>>();
    let prepared = eligible
        .iter()
        .map(|row| CoverageRow::new(row, session.matches.get(&row.stable_id), &selected_titles))
        .collect::<Vec<_>>();
    let base_statuses = prepared.iter().map(|row| row.evidence.status(row));
    let (matched, ambiguous, unresolved) = count_collection_statuses(base_statuses);
    let preview_coverage = state
        .cached_candidates
        .iter()
        .map(|candidate| collection_album_preview_coverage(candidate, &prepared, &selected_uris))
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

#[test]
fn extending_coverage_matches_full_title_ranking() {
    let titles = [
        "Björk — Aurora",
        "bjork aurora",
        "Aurora (Live)",
        "aurroa",
        "Blue Moon Lights",
        "Moon Blue Lights Stars",
        "Lights Blue Ocean",
        "Ocean Lights Blue",
        "One",
        "Two",
        "∞",
        "",
    ];
    let candidates = titles
        .iter()
        .enumerate()
        .map(|(i, t)| AlbumCandidate {
            name: t.to_string(),
            track_names: vec![t.to_string()],
            uri: format!("spotify:track:{i}"),
            ..Default::default()
        })
        .collect::<Vec<_>>();
    let prepared = tracks(&candidates);
    for title in titles {
        let mut row = SourceRow {
            stable_id: "source".into(),
            artist: "artist".into(),
            album: String::new(),
            track: title.into(),
            variants: vec![],
            earliest: 0,
            latest: 0,
            play_count: 1,
        };
        for variant in [None, Some("One"), Some("Blue Ocean Stars")] {
            row.variants = variant
                .into_iter()
                .map(|track| SourceVariant {
                    artist: "artist".into(),
                    album: String::new(),
                    track: track.into(),
                    earliest: 0,
                    latest: 0,
                    play_count: 1,
                })
                .collect();
            for end in 0..=candidates.len() {
                let expected = collection_best_title_matches(&row, &candidates[..end]);
                let exact = candidates[..end]
                    .iter()
                    .filter(|c| collection_candidate_matches_title(&row, c))
                    .map(|c| c.uri.as_str())
                    .collect::<Vec<_>>();
                for split in 0..=end {
                    let base = CoverageRow::new(&row, None, &prepared[..split]);
                    let mut result = base.evidence;
                    result.extend(&base.titles, &prepared[split..end]);
                    assert_eq!(
                        result.count,
                        expected.len(),
                        "{title:?} {variant:?} {split}/{end}"
                    );
                    assert_eq!(result.exact, exact);
                }
            }
        }
    }
}

fn source_titles(row: &SourceRow) -> Vec<Title> {
    let mut titles = vec![Title::new(&row.track)];
    for variant in &row.variants {
        if variant.track != row.track {
            titles.push(Title::new(&variant.track));
        }
    }
    titles
}

// The selected album union has one title and artist per URI. Prepare them
// once per edit, independent of the number of source rows being reranked.
struct SelectedTrack<'a> {
    candidate: &'a AlbumCandidate,
    title: Title,
    artist: String,
    sort_name: String,
}

pub(super) struct SelectedTracks<'a>(Vec<SelectedTrack<'a>>);

impl<'a> SelectedTracks<'a> {
    pub(super) fn new(tracks: &'a [AlbumCandidate]) -> Self {
        Self(
            tracks
                .iter()
                .map(|candidate| SelectedTrack {
                    candidate,
                    title: Title::new(&candidate.name),
                    artist: normalize_catalog_text(&candidate.artist),
                    sort_name: normalize_for_match(&candidate.name),
                })
                .collect(),
        )
    }

    pub(super) fn rank(
        &self,
        row: &SourceRow,
        baseline: &[AlbumCandidate],
        membership: &dyn CollectionLookup,
    ) -> (Vec<AlbumCandidate>, Vec<&'a AlbumCandidate>) {
        let titles = source_titles(row);
        let artists = std::iter::once(&row.artist)
            .chain(row.variants.iter().map(|v| &v.artist))
            .map(|artist| normalize_catalog_text(artist))
            .collect::<Vec<_>>();
        let mut best = None;
        let mut supported = Vec::new();
        let mut ranked = Vec::with_capacity(self.0.len());
        for (index, track) in self.0.iter().enumerate() {
            let candidate = track.candidate;
            let strength = titles
                .iter()
                .filter_map(|title| tier(title, &track.title))
                .max();
            if strength.is_some() && strength >= best {
                if strength > best {
                    supported.clear();
                    best = strength;
                }
                supported.push(candidate);
            }
            // Baseline metadata wins a URI collision. Keep its selected
            // edition in the evidence above, including ties outside the ten.
            if baseline.iter().any(|c| c.uri == candidate.uri) {
                continue;
            }
            let relation = match strength {
                Some(Tier::Exact) => Some(AlbumRelation::BestMatch),
                Some(Tier::Compatible) => Some(AlbumRelation::SameSongs),
                _ => None,
            };
            let overlap = titles
                .iter()
                .map(|title| title.words.intersection(&track.title.words).count())
                .max()
                .unwrap_or_default();
            let key = (
                relation_rank(relation, candidate.in_library),
                track.artist.is_empty() || !artists.contains(&track.artist),
                std::cmp::Reverse(overlap),
                &track.sort_name,
                &candidate.uri,
                index,
            );
            ranked.push((key, index, relation));
        }
        // Only ten selected tracks can survive the final merge. Restore
        // provider order before appending them to the baseline.
        if ranked.len() > 10 {
            ranked.select_nth_unstable_by_key(10, |entry| entry.0);
            ranked.truncate(10);
            ranked.sort_unstable_by_key(|entry| entry.1);
        }
        let mut candidates = baseline.to_vec();
        candidates.extend(ranked.into_iter().map(|(_, i, relation)| {
            let mut candidate = self.0[i].candidate.clone();
            candidate.relation = relation;
            candidate
        }));
        if !baseline.is_empty() {
            rank_collection_candidates(row, &mut candidates, membership);
        }
        (candidates, supported)
    }
}

#[test]
fn prepared_selection_matches_full_ranking_before_and_after_cutoff() {
    let titles = [
        "Björk — Aurora",
        "bjork aurora",
        "Aurora (Live)",
        "aurroa",
        "Blue Moon Lights",
        "Moon Blue Lights Stars",
        "Lights Blue Ocean",
        "Ocean Lights Blue",
        "One",
        "Two",
        "∞",
        "",
    ];
    let mut membership = CollectionMembership::default();
    let candidates = titles
        .iter()
        .cycle()
        .take(36)
        .enumerate()
        .map(|(i, title)| {
            let uri = format!("spotify:track:{i}");
            if i % 3 == 0 {
                membership.track_uris.insert(uri.clone());
            }
            AlbumCandidate {
                in_library: membership.contains(&uri),
                uri,
                name: title.to_string(),
                track_names: vec![title.to_string()],
                artist: if i % 2 == 0 { "artist" } else { "other" }.into(),
                ..Default::default()
            }
        })
        .collect::<Vec<_>>();
    for title in titles {
        let row = SourceRow {
            stable_id: "id".into(),
            artist: "artist".into(),
            album: String::new(),
            track: title.into(),
            variants: vec![SourceVariant {
                artist: "alias".into(),
                track: "Moon".into(),
                album: String::new(),
                earliest: 0,
                latest: 1,
                play_count: 1,
            }],
            earliest: 0,
            latest: 1,
            play_count: 2,
        };
        for end in [0, 1, 9, 10, 11, 24, 36] {
            let tracks = &candidates[..end];
            let prepared = SelectedTracks::new(tracks);
            for n in [0, 1, 5] {
                let mut baseline = candidates[..n].to_vec();
                if let Some(first) = baseline.first_mut() {
                    first.name = "Different title".into();
                    first.track_names = vec!["Other".into()];
                }
                let mut expected = baseline.clone();
                expected.extend(tracks.iter().skip(n).cloned());
                rank_collection_candidates(&row, &mut expected, &membership);
                let (ranked, best) = prepared.rank(&row, &baseline, &membership);
                assert_eq!(ranked, expected, "{title} {end} {n}");
                assert_eq!(best, collection_best_title_matches(&row, tracks));
            }
        }
    }
}
