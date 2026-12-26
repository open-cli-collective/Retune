use super::{batch_is_collection_shaped, model::LastFmImportSessionV2};
use std::collections::HashMap;
use std::{
    borrow::Cow,
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

use super::model::{
    AlbumCandidate, AlbumRelation, CollectionAlbumCandidate, Confidence, LastFmMappings,
    MatchResult, SourceRow,
};
use super::normalize_catalog_text;
use super::source_album_key;
use super::{normalize_for_match, source_id};

pub fn album_search_term(artist: &str, album: &str) -> String {
    let artist = artist.replace('"', " ");
    let simplified = without_parenthetical_text(album);
    let album = if simplified.trim().is_empty() {
        album
    } else {
        simplified.trim()
    }
    .replace('"', " ");
    format!("album:\"{album}\" artist:\"{artist}\"")
}

pub fn track_search_term(artist: &str, track: &str) -> String {
    let artist = artist.replace('"', " ");
    let simplified = without_parenthetical_text(track);
    let track = if simplified.trim().is_empty() {
        track
    } else {
        simplified.trim()
    }
    .replace(['/', '"'], " ");
    let track = track.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("track:\"{track}\" artist:\"{artist}\"")
}

pub fn collection_album_search_term(query: &str) -> String {
    query.trim().to_owned()
}

pub fn is_album_search_term(search_term: &str) -> bool {
    search_term
        .trim_start()
        .get(.."album:".len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("album:"))
}

pub fn classify_album_candidates_by_name(
    source_track_names: &[String],
    candidates: &mut [AlbumCandidate],
) {
    classify_album_candidates_with(source_track_names, candidates, |source, targets| {
        album_track_match_index(source, targets)
    });
}

pub fn classify_album_candidates_for_rows(rows: &[SourceRow], candidates: &mut [AlbumCandidate]) {
    classify_album_candidates_with(rows, candidates, release_track_match_index);
}

fn classify_album_candidates_with<T>(
    source: &[T],
    candidates: &mut [AlbumCandidate],
    match_index: impl Fn(&T, &[String]) -> Option<usize>,
) {
    for candidate in candidates.iter_mut() {
        let matched = source
            .iter()
            .filter_map(|source| match_index(source, &candidate.track_names))
            .collect::<Vec<_>>();
        let unique_targets = matched.iter().copied().collect::<BTreeSet<_>>().len();
        candidate.relation = if matched.len() == source.len()
            && unique_targets == candidate.track_names.len()
            && candidate.track_names.len() == source.len()
        {
            Some(AlbumRelation::BestMatch)
        } else if matched.len() == source.len() && candidate.track_names.len() > source.len() {
            Some(AlbumRelation::Superset)
        } else if !matched.is_empty() && matched.len() * 2 >= source.len().max(1) {
            Some(AlbumRelation::SameSongs)
        } else {
            None
        };
    }
}

// Keep one matching policy for occasional provider results and the many
// repeated comparisons against the same titles during clustering.
trait MatchTarget {
    fn compact(&self) -> Cow<'_, str>;
    fn words(&self) -> Cow<'_, [String]>;
    fn tokens(&self) -> Cow<'_, BTreeSet<String>>;
    fn significant(&self) -> Cow<'_, BTreeSet<String>>;
}
impl MatchTarget for String {
    fn compact(&self) -> Cow<'_, str> {
        Cow::Owned(normalize_catalog_text(self))
    }
    fn words(&self) -> Cow<'_, [String]> {
        Cow::Owned(normalized_word_sequences(self))
    }
    fn tokens(&self) -> Cow<'_, BTreeSet<String>> {
        Cow::Owned(normalized_word_sequences(self).into_iter().collect())
    }
    fn significant(&self) -> Cow<'_, BTreeSet<String>> {
        Cow::Owned(significant_title_tokens(self))
    }
}

pub(super) struct PreparedTitle {
    compact: String,
    words: Vec<String>,
    tokens: BTreeSet<String>,
    significant: BTreeSet<String>,
}
impl PreparedTitle {
    pub(super) fn new(title: &str) -> Self {
        let words = normalized_word_sequences(title);
        Self {
            compact: normalize_catalog_text(title),
            tokens: words.iter().cloned().collect(),
            words,
            significant: significant_title_tokens(title),
        }
    }
}
impl MatchTarget for &PreparedTitle {
    fn compact(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.compact)
    }
    fn words(&self) -> Cow<'_, [String]> {
        Cow::Borrowed(&self.words)
    }
    fn tokens(&self) -> Cow<'_, BTreeSet<String>> {
        Cow::Borrowed(&self.tokens)
    }
    fn significant(&self) -> Cow<'_, BTreeSet<String>> {
        Cow::Borrowed(&self.significant)
    }
}

pub fn album_track_match_index(source: &str, targets: &[String]) -> Option<usize> {
    album_match(source, targets)
}

fn album_match(source: &str, targets: &[impl MatchTarget]) -> Option<usize> {
    let exact = normalize_catalog_text(source);
    if exact.is_empty() {
        return None;
    }
    if let Some(index) = targets.iter().position(|target| target.compact() == exact) {
        return Some(index);
    }
    let source_words = normalized_word_sequences(source);
    let mut equivalent = targets
        .iter()
        .enumerate()
        .filter(|(_, target)| target.words().as_ref() == source_words);
    if let Some((index, _)) = equivalent.next() {
        if equivalent.next().is_none() {
            return Some(index);
        }
    }
    let mut prefixed = targets
        .iter()
        .enumerate()
        .filter(|(_, target)| target.compact().starts_with(&exact));
    if let Some((index, _)) = prefixed.next() {
        if prefixed.next().is_none() {
            return Some(index);
        }
    }
    let tokens = source_words.into_iter().collect();
    let mut compatible = targets
        .iter()
        .enumerate()
        .filter(|(_, target)| share_tokens(&tokens, &target.tokens()));
    let (index, _) = compatible.next()?;
    compatible.next().is_none().then_some(index)
}

pub fn release_track_match_index(source: &SourceRow, targets: &[String]) -> Option<usize> {
    release_match(source, targets)
}

pub(super) fn prepared_release_match(
    source: &SourceRow,
    targets: &[&PreparedTitle],
) -> Option<usize> {
    release_match(source, targets)
}

fn release_match(source: &SourceRow, targets: &[impl MatchTarget]) -> Option<usize> {
    album_match(&source.track, targets).or_else(|| {
        let title = without_known_source_suffix(&source.track, &source.artist, &source.album);
        (title != source.track)
            .then(|| album_match(&title, targets))
            .flatten()
            .or_else(|| unique_significant_token_match(&title, targets))
    })
}

pub fn without_known_source_suffix(track: &str, artist: &str, album: &str) -> String {
    for separator in [" - ", " – ", " — "] {
        let Some((title, suffix)) = track.rsplit_once(separator) else {
            continue;
        };
        let suffix = normalize_catalog_text(suffix);
        if !suffix.is_empty()
            && (suffix == normalize_catalog_text(artist)
                || (!album.is_empty() && suffix == normalize_catalog_text(album)))
        {
            return title.trim().to_owned();
        }
    }
    track.to_owned()
}

pub fn significant_title_tokens(value: &str) -> BTreeSet<String> {
    value
        .split(|character: char| !character.is_alphanumeric())
        .map(normalize_catalog_text)
        .filter(|word| word.chars().count() > 3)
        .collect()
}

fn unique_significant_token_match(source: &str, targets: &[impl MatchTarget]) -> Option<usize> {
    let source = significant_title_tokens(source);
    if source.len() < 2 {
        return None;
    }
    let mut scored = targets.iter().enumerate().filter_map(|(index, target)| {
        token_score(&source, &target.significant()).map(|score| (index, score))
    });
    let best = scored.next()?;
    let mut tied = false;
    let best = scored.fold(best, |best, candidate| {
        if candidate.1 > best.1 {
            tied = false;
            candidate
        } else {
            if candidate.1 == best.1 {
                tied = true;
            }
            best
        }
    });
    (!tied).then_some(best.0)
}

fn significant_token_match_score(source: &str, target: &str) -> Option<(usize, usize)> {
    let source = significant_title_tokens(source);
    let target = significant_title_tokens(target);
    token_score(&source, &target)
}

pub(super) fn token_score(
    source: &BTreeSet<String>,
    target: &BTreeSet<String>,
) -> Option<(usize, usize)> {
    let overlap = source.intersection(target).count();
    let shorter = source.len().min(target.len());
    (overlap >= 2 && overlap * 2 >= shorter).then(|| (overlap * 100 / shorter, overlap))
}

#[cfg(test)]
#[doc(hidden)]
pub fn automatic_album_candidate<'a>(
    album: &str,
    source_track_names: &[String],
    candidates: &'a [AlbumCandidate],
) -> Option<&'a AlbumCandidate> {
    automatic_album_candidate_with(album, source_track_names, candidates, |source, targets| {
        album_track_match_index(source, targets)
    })
}

pub fn automatic_album_candidate_for_rows<'a>(
    album: &str,
    rows: &[SourceRow],
    candidates: &'a [AlbumCandidate],
) -> Option<&'a AlbumCandidate> {
    automatic_album_candidate_with(album, rows, candidates, release_track_match_index)
}

pub fn refresh_cached_album_matches(session: &mut LastFmImportSessionV2) -> bool {
    if session.matches.is_empty() {
        return false;
    }
    let rows_by_id = session
        .rows
        .iter()
        .map(|row| (row.stable_id.as_str(), row))
        .collect::<HashMap<_, _>>();
    let mut changed = false;
    'batches: for batch in &session.batches {
        let mut selected = None;
        let mut has_tracks = false;
        let mut rows = Vec::with_capacity(batch.source_ids.len());
        for id in &batch.source_ids {
            let Some(result) = session.matches.get(id) else {
                continue 'batches;
            };
            if let Some(uri) = result.selected_uri.as_deref() {
                if !uri.starts_with("spotify:album:")
                    || selected.is_some_and(|previous| previous != uri)
                {
                    continue 'batches;
                }
                selected = Some(uri);
            }
            has_tracks |= !result.track_matches.is_empty();
            if let Some(row) = rows_by_id.get(id.as_str()) {
                rows.push(*row);
            }
        }
        if selected.is_none() && has_tracks {
            continue;
        }
        let Some(first) = rows.first() else {
            continue;
        };
        if first.album.is_empty() || batch_is_collection_shaped(session, batch, &rows) {
            continue;
        }
        let mut candidates = session.matches[&batch.source_ids[0]]
            .candidates
            .as_ref()
            .clone();
        classify_album_candidates_with(&rows, &mut candidates, |row, titles| {
            release_track_match_index(row, titles)
        });
        let Some(selected_uri) = selected.map(str::to_owned).or_else(|| {
            automatic_album_candidate_with(&first.album, &rows, &candidates, |row, titles| {
                release_track_match_index(row, titles)
            })
            .map(|candidate| candidate.uri.clone())
        }) else {
            continue;
        };
        let relations = candidates
            .iter()
            .map(|candidate| (candidate.uri.as_str(), candidate.relation))
            .collect::<HashMap<_, _>>();
        for row in rows {
            let Some(result) = session.matches.get_mut(&row.stable_id) else {
                continue;
            };

            for index in 0..result.candidates.len() {
                let candidate = &result.candidates[index];
                if let Some(&relation) = relations.get(candidate.uri.as_str()) {
                    if candidate.relation != relation {
                        result.candidates_mut()[index].relation = relation;
                        changed = true;
                    }
                }
            }
            let Some(candidate) = result
                .candidates
                .iter()
                .find(|candidate| candidate.uri == selected_uri)
            else {
                continue;
            };
            if result.selected_uri.is_none() {
                let candidate = candidate.clone();
                update_selected_release_match(result, row, &candidate);
                changed = true;
            } else {
                let source_track = without_known_source_suffix(&row.track, &row.artist, &row.album);
                let confidence = Some(selected_match_confidence(&source_track, candidate));
                changed |= result.confidence != confidence;
                result.confidence = confidence;
                if !result.track_matches.contains_key(&row.stable_id) {
                    if let Some(index) = release_track_match_index(row, &candidate.track_names) {
                        if let Some(uri) = candidate.track_uris.get(index) {
                            changed = true;
                            result
                                .track_matches
                                .insert(row.stable_id.clone(), uri.clone());
                        }
                    }
                }
            }
        }
    }
    changed
}

fn automatic_album_candidate_with<'a, T>(
    album: &str,
    source: &[T],
    candidates: &'a [AlbumCandidate],
    match_index: impl Fn(&T, &[String]) -> Option<usize>,
) -> Option<&'a AlbumCandidate> {
    let source_count = source.len();
    let mut supported = candidates
        .iter()
        .filter_map(|candidate| {
            if candidate.relation.is_none()
                || !titles_share_contained_words(album, &candidate.name)
                || source_count == 0
                || candidate.track_names.is_empty()
            {
                return None;
            }
            let matched = source
                .iter()
                .filter_map(|source| match_index(source, &candidate.track_names))
                .collect::<Vec<_>>();
            let unique_targets = matched.iter().copied().collect::<BTreeSet<_>>().len();
            ((matched.len() == source_count && unique_targets == source_count)
                || (matched.len() * 5 >= source_count * 4
                    && unique_targets * 5 >= candidate.track_names.len() * 4))
                .then_some((candidate, matched.len(), candidate.track_names.len()))
        })
        .collect::<Vec<_>>();
    supported.sort_by_key(|(_, matched, tracks)| (std::cmp::Reverse(*matched), *tracks));
    let (candidate, matched, tracks) = *supported.first()?;
    supported
        .get(1)
        .is_none_or(|next| (matched, tracks) != (next.1, next.2))
        .then_some(candidate)
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CollectionMembership {
    pub track_uris: BTreeSet<String>,
    pub album_uris: BTreeSet<String>,
}

/// The host supplies a consistent read view for one matching operation.
pub trait CollectionLookup: Sync {
    fn contains(&self, uri: &str) -> bool;
    fn contains_album(&self, uri: &str) -> bool;
}

impl CollectionLookup for CollectionMembership {
    fn contains(&self, uri: &str) -> bool {
        self.contains(uri)
    }
    fn contains_album(&self, uri: &str) -> bool {
        self.contains_album(uri)
    }
}
impl CollectionMembership {
    pub fn contains(&self, uri: &str) -> bool {
        self.track_uris.contains(uri)
    }

    pub fn contains_album(&self, uri: &str) -> bool {
        self.album_uris.contains(uri)
    }
}

pub fn collection_track_candidates(
    albums: &[&CollectionAlbumCandidate],
    membership: &dyn CollectionLookup,
) -> Vec<AlbumCandidate> {
    let mut candidates = Vec::new();
    let mut seen = BTreeSet::new();
    for album in albums {
        let matching = &album.matching;
        for (index, uri) in matching.track_uris.iter().enumerate() {
            if seen.insert(uri.as_str()) {
                candidates.push(album_track_at(matching, index, membership.contains(uri)));
            }
        }
    }
    candidates
}

pub fn album_track_candidate(
    album: &AlbumCandidate,
    uri: &str,
    in_library: bool,
) -> Option<AlbumCandidate> {
    let index = album.track_uris.iter().position(|track| track == uri)?;
    Some(album_track_at(album, index, in_library))
}

fn album_track_at(album: &AlbumCandidate, index: usize, in_library: bool) -> AlbumCandidate {
    let uri = album.track_uris[index].as_str();
    let name = album
        .track_names
        .get(index)
        .cloned()
        .unwrap_or_else(|| album.name.clone());
    let artist = album
        .track_artists
        .get(index)
        .cloned()
        .filter(|artist| !artist.trim().is_empty())
        .unwrap_or_else(|| album.artist.clone());
    let album_name = album
        .track_albums
        .get(index)
        .cloned()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| album.name.clone());
    AlbumCandidate {
        uri: uri.to_owned(),
        name: name.clone(),
        artist: artist.clone(),
        in_library,
        track_uris: vec![uri.to_owned()],
        track_names: vec![name],
        track_artists: vec![artist],
        track_albums: vec![album_name],
        track_durations: vec![album
            .track_durations
            .get(index)
            .copied()
            .unwrap_or_default()],
        relation: None,
    }
}

pub fn remove_injected_collection_candidates(
    mut result: MatchResult,
    injected_candidate_uris: &BTreeSet<String>,
) -> MatchResult {
    if injected_candidate_uris.is_empty() {
        return result;
    }
    let selected_uri = result.selected_uri.as_deref();
    let explicit_track_uris = result
        .track_matches
        .values()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    std::sync::Arc::make_mut(&mut result.candidates).retain(|candidate| {
        !injected_candidate_uris.contains(&candidate.uri)
            || selected_uri == Some(candidate.uri.as_str())
            || (selected_uri.is_some() && explicit_track_uris.contains(candidate.uri.as_str()))
    });
    result
        .track_matches
        .retain(|_, uri| !injected_candidate_uris.contains(uri) || selected_uri.is_some());
    result
}

pub fn collection_album_candidate_from_release(
    candidate: AlbumCandidate,
) -> CollectionAlbumCandidate {
    CollectionAlbumCandidate {
        total_tracks: candidate.track_uris.len() as u32,
        matching: candidate,
        ..CollectionAlbumCandidate::default()
    }
}

fn candidate_primary_artist(candidate: &AlbumCandidate) -> &str {
    if !candidate.artist.is_empty() {
        &candidate.artist
    } else {
        candidate
            .track_artists
            .first()
            .map(String::as_str)
            .unwrap_or_default()
    }
}

fn collection_candidate_matches_artist(row: &SourceRow, candidate: &AlbumCandidate) -> bool {
    let candidate_artist = normalize_catalog_text(candidate_primary_artist(candidate));
    !candidate_artist.is_empty()
        && (normalize_catalog_text(&row.artist) == candidate_artist
            || row
                .variants
                .iter()
                .any(|variant| normalize_catalog_text(&variant.artist) == candidate_artist))
}

pub fn collection_candidate_matches_title(row: &SourceRow, candidate: &AlbumCandidate) -> bool {
    let candidate_title = normalize_catalog_text(&candidate.name);
    if candidate_title.is_empty() {
        return false;
    }
    row.variants
        .iter()
        .map(|variant| variant.track.as_str())
        .chain(std::iter::once(row.track.as_str()))
        .any(|track| normalize_catalog_text(track) == candidate_title)
        || candidate.track_names.iter().any(|track| {
            row.variants
                .iter()
                .map(|variant| variant.track.as_str())
                .chain(std::iter::once(row.track.as_str()))
                .any(|source| normalize_catalog_text(source) == normalize_catalog_text(track))
        })
}

fn without_parenthetical_text(value: &str) -> String {
    let mut parenthesis_depth = 0_u32;
    value
        .chars()
        .filter(|character| match character {
            '(' => {
                parenthesis_depth += 1;
                false
            }
            ')' => {
                parenthesis_depth = parenthesis_depth.saturating_sub(1);
                false
            }
            _ => parenthesis_depth == 0,
        })
        .collect::<String>()
}

pub fn normalized_word_sequences(value: &str) -> Vec<String> {
    without_parenthetical_text(value)
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(normalize_catalog_text)
        .filter(|word| !word.is_empty())
        .collect()
}

fn title_token_overlap(left: &str, right: &str) -> usize {
    let left = normalized_word_sequences(left)
        .into_iter()
        .collect::<BTreeSet<_>>();
    let right = normalized_word_sequences(right)
        .into_iter()
        .collect::<BTreeSet<_>>();
    left.intersection(&right).count()
}

pub(super) fn differs_by_one_inserted_character(left: &str, right: &str) -> bool {
    let (shorter, longer) = if left.chars().count() < right.chars().count() {
        (left, right)
    } else {
        (right, left)
    };
    if shorter.chars().count() + 1 != longer.chars().count() {
        return false;
    }
    let mut shorter = shorter.chars();
    let mut expected = shorter.next();
    let mut skipped = false;
    for character in longer.chars() {
        if expected == Some(character) {
            expected = shorter.next();
        } else if skipped {
            return false;
        } else {
            skipped = true;
        }
    }
    expected.is_none()
}

pub(super) fn differs_by_one_adjacent_transposition(left: &str, right: &str) -> bool {
    if left.chars().count() != right.chars().count() {
        return false;
    }
    let mut differences = left
        .chars()
        .zip(right.chars())
        .enumerate()
        .filter(|(_, (left, right))| left != right);
    let Some((first_index, (first_left, first_right))) = differences.next() else {
        return false;
    };
    let Some((second_index, (second_left, second_right))) = differences.next() else {
        return false;
    };
    differences.next().is_none()
        && second_index == first_index + 1
        && first_left == second_right
        && first_right == second_left
}

fn titles_differ_by_one_token_typo(left: &BTreeSet<String>, right: &BTreeSet<String>) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut unmatched = left.difference(right);
    let Some(a) = unmatched.next() else {
        return false;
    };
    if unmatched.next().is_some() || a.chars().nth(4).is_none() {
        return false;
    }
    // Equal set sizes and exactly one left-only token imply a single
    // right-only token. Avoid allocating the two full differences.
    let b = right.difference(left).next().expect("one right-only token");
    b.chars().nth(4).is_some()
        && (differs_by_one_inserted_character(a, b) || differs_by_one_adjacent_transposition(a, b))
}

pub fn titles_share_contained_words(left: &str, right: &str) -> bool {
    let left = normalized_word_sequences(left)
        .into_iter()
        .collect::<BTreeSet<_>>();
    let right = normalized_word_sequences(right)
        .into_iter()
        .collect::<BTreeSet<_>>();
    share_tokens(&left, &right)
}

pub(super) fn share_tokens(left: &BTreeSet<String>, right: &BTreeSet<String>) -> bool {
    !left.is_empty()
        && !right.is_empty()
        && (left.is_subset(right)
            || right.is_subset(left)
            || titles_differ_by_one_token_typo(left, right))
}

fn collection_candidate_title_overlap(row: &SourceRow, candidate: &AlbumCandidate) -> usize {
    std::iter::once(row.track.as_str())
        .chain(row.variants.iter().map(|variant| variant.track.as_str()))
        .flat_map(|source| {
            std::iter::once(candidate.name.as_str())
                .chain(candidate.track_names.iter().map(String::as_str))
                .map(move |target| title_token_overlap(source, target))
        })
        .max()
        .unwrap_or(0)
}

fn collection_candidate_is_same_songs_title(row: &SourceRow, candidate: &AlbumCandidate) -> bool {
    let source_titles = std::iter::once(row.track.as_str())
        .chain(row.variants.iter().map(|variant| variant.track.as_str()));
    let candidate_titles = std::iter::once(candidate.name.as_str())
        .chain(candidate.track_names.iter().map(String::as_str));
    source_titles.clone().any(|source| {
        candidate_titles
            .clone()
            .any(|candidate_title| titles_share_contained_words(source, candidate_title))
    })
}

fn collection_candidate_is_exact(row: &SourceRow, candidate: &AlbumCandidate) -> bool {
    collection_candidate_matches_title(row, candidate)
}

fn collection_candidate_is_same_songs(row: &SourceRow, candidate: &AlbumCandidate) -> bool {
    collection_candidate_is_same_songs_title(row, candidate)
}

pub fn collection_best_title_matches<'a>(
    row: &SourceRow,
    candidates: &'a [AlbumCandidate],
) -> Vec<&'a AlbumCandidate> {
    let exact = candidates
        .iter()
        .filter(|candidate| collection_candidate_is_exact(row, candidate))
        .collect::<Vec<_>>();
    if !exact.is_empty() {
        return exact;
    }
    let compatible = candidates
        .iter()
        .filter(|candidate| collection_candidate_is_same_songs(row, candidate))
        .collect::<Vec<_>>();
    if !compatible.is_empty() {
        return compatible;
    }
    let source_titles = std::iter::once(row.track.as_str())
        .chain(row.variants.iter().map(|variant| variant.track.as_str()));
    let scored = candidates
        .iter()
        .filter_map(|candidate| {
            source_titles
                .clone()
                .flat_map(|source| {
                    std::iter::once(candidate.name.as_str())
                        .chain(candidate.track_names.iter().map(String::as_str))
                        .filter_map(move |target| significant_token_match_score(source, target))
                })
                .max()
                .map(|score| (candidate, score))
        })
        .collect::<Vec<_>>();
    let Some(best) = scored.iter().map(|(_, score)| *score).max() else {
        return Vec::new();
    };
    scored
        .into_iter()
        .filter_map(|(candidate, score)| (score == best).then_some(candidate))
        .collect()
}

pub fn shared_track_candidates(row: &SourceRow, chosen: &[AlbumCandidate]) -> Vec<AlbumCandidate> {
    let same_artist = chosen
        .iter()
        .filter(|candidate| {
            candidate.uri.starts_with("spotify:track:")
                && collection_candidate_matches_artist(row, candidate)
        })
        .cloned()
        .collect::<Vec<_>>();
    collection_best_title_matches(row, &same_artist)
        .into_iter()
        .map(|candidate| {
            let mut candidate = candidate.clone();
            candidate.relation = Some(if collection_candidate_is_exact(row, &candidate) {
                AlbumRelation::BestMatch
            } else {
                AlbumRelation::SameSongs
            });
            candidate
        })
        .collect()
}

fn collection_title_confidence(row: &SourceRow, candidate: &AlbumCandidate) -> Confidence {
    if collection_candidate_is_exact(row, candidate) {
        Confidence::Exact
    } else {
        Confidence::Likely
    }
}

pub(super) fn relation_rank(relation: Option<AlbumRelation>, owned: bool) -> u8 {
    match relation {
        Some(AlbumRelation::BestMatch) => u8::from(!owned),
        Some(AlbumRelation::SameSongs) => 2 + u8::from(!owned),
        _ => 4,
    }
}

fn collection_mapping_uri(row: &SourceRow, mappings: &LastFmMappings) -> Option<String> {
    let key = source_id(&row.artist, &row.album, &row.track);
    mappings
        .track_mappings
        .get(&key)
        .cloned()
        .or_else(|| {
            row.stable_id
                .strip_prefix("incremental:")
                .and_then(|source_key| mappings.track_mappings.get(source_key).cloned())
        })
        .or_else(|| {
            mappings
                .album_mappings
                .get(&source_album_key(&row.artist, &row.album))
                .and_then(|mapping| {
                    mapping
                        .track_uris_by_name
                        .get(&normalize_for_match(&row.track))
                        .cloned()
                })
        })
}

fn mapping_candidate(
    row: &SourceRow,
    uri: &str,
    membership: &dyn CollectionLookup,
) -> AlbumCandidate {
    AlbumCandidate {
        uri: uri.to_owned(),
        name: row.track.clone(),
        artist: row.artist.clone(),
        in_library: membership.contains(uri),
        track_uris: vec![uri.to_owned()],
        track_names: vec![row.track.clone()],
        track_artists: vec![row.artist.clone()],
        track_albums: vec![String::new()],
        track_durations: Vec::new(),
        relation: Some(AlbumRelation::BestMatch),
    }
}

pub fn rank_collection_candidates(
    row: &SourceRow,
    candidates: &mut Vec<AlbumCandidate>,
    membership: &dyn CollectionLookup,
) {
    for candidate in candidates.iter_mut() {
        candidate.in_library = membership.contains(&candidate.uri);
        candidate.relation = if collection_candidate_is_exact(row, candidate) {
            Some(AlbumRelation::BestMatch)
        } else if collection_candidate_is_same_songs(row, candidate) {
            Some(AlbumRelation::SameSongs)
        } else {
            None
        };
    }
    let mut ranked = std::mem::take(candidates)
        .into_iter()
        .enumerate()
        .collect::<Vec<_>>();
    ranked.sort_by_cached_key(|(_, candidate)| {
        (
            relation_rank(candidate.relation, candidate.in_library),
            !collection_candidate_matches_artist(row, candidate),
            Reverse(collection_candidate_title_overlap(row, candidate)),
            normalize_for_match(&candidate.name),
            candidate.uri.clone(),
        )
    });
    ranked.truncate(10);
    ranked.sort_by_key(|(position, _)| *position);
    *candidates = ranked.into_iter().map(|(_, candidate)| candidate).collect();
}

pub fn ratify_collection_result(
    row: &SourceRow,
    mut result: MatchResult,
    membership: &dyn CollectionLookup,
    mappings: &LastFmMappings,
) -> MatchResult {
    result
        .track_matches
        .retain(|_, uri| uri.starts_with("spotify:track:"));
    if result
        .selected_uri
        .as_deref()
        .is_some_and(|uri| !uri.starts_with("spotify:track:"))
    {
        result.selected_uri = None;
    }
    rank_collection_candidates(row, result.candidates_mut(), membership);
    if let Some(uri) =
        collection_mapping_uri(row, mappings).filter(|uri| uri.starts_with("spotify:track:"))
    {
        if !result
            .candidates
            .iter()
            .any(|candidate| candidate.uri == uri)
        {
            result
                .candidates_mut()
                .push(mapping_candidate(row, &uri, membership));
        }
        result.selected_uri = None;
        result.confidence = Some(Confidence::Exact);
        result.track_matches = BTreeMap::from([(row.stable_id.clone(), uri)]);
    } else if result.selected_uri.is_some() {
        // An explicit picker choice is durable session state and outranks fresh
        // collection heuristics.
    } else {
        result.selected_uri = None;
        result.track_matches.clear();
        result.confidence = None;
        let supported = collection_best_title_matches(row, &result.candidates);
        let owned = supported
            .iter()
            .copied()
            .filter(|candidate| candidate.in_library)
            .collect::<Vec<_>>();
        let selected = if owned.len() == 1 {
            owned.first().copied()
        } else if owned.is_empty() && supported.len() == 1 {
            supported.first().copied()
        } else {
            None
        };
        if let Some(candidate) = selected {
            result.confidence = Some(collection_title_confidence(row, candidate));
            if candidate.uri.starts_with("spotify:track:") {
                result
                    .track_matches
                    .insert(row.stable_id.clone(), candidate.uri.clone());
            }
        }
    }
    rank_collection_candidates(row, result.candidates_mut(), membership);
    if let Some(uri) =
        collection_mapping_uri(row, mappings).filter(|uri| uri.starts_with("spotify:track:"))
    {
        if !result
            .candidates
            .iter()
            .any(|candidate| candidate.uri == uri)
        {
            result
                .candidates_mut()
                .insert(0, mapping_candidate(row, &uri, membership));
            if result.candidates.len() > 10 {
                result.candidates_mut().truncate(10);
            }
        }
    }
    result
}

#[cfg(test)]
#[doc(hidden)]
pub fn ratify_collection_result_with_selected_albums(
    row: &SourceRow,
    result: MatchResult,
    albums: &[&CollectionAlbumCandidate],
    membership: &dyn CollectionLookup,
    mappings: &LastFmMappings,
) -> MatchResult {
    ratify_collection_result_with_selected_albums_and_injected(
        row,
        result,
        albums,
        &BTreeSet::new(),
        membership,
        mappings,
    )
}

#[cfg(test)]
pub fn ratify_collection_result_with_selected_albums_and_injected(
    row: &SourceRow,
    result: MatchResult,
    albums: &[&CollectionAlbumCandidate],
    injected_candidate_uris: &BTreeSet<String>,
    membership: &dyn CollectionLookup,
    mappings: &LastFmMappings,
) -> MatchResult {
    let tracks = collection_track_candidates(albums, membership);
    let selected = super::collection::SelectedTracks::new(&tracks);
    ratify_with_selection(
        row,
        result,
        (!albums.is_empty()).then_some(&selected),
        injected_candidate_uris,
        membership,
        mappings,
    )
}

pub(super) fn ratify_with_selection(
    row: &SourceRow,
    mut result: MatchResult,
    selected: Option<&super::collection::SelectedTracks<'_>>,
    injected_candidate_uris: &BTreeSet<String>,
    membership: &dyn CollectionLookup,
    mappings: &LastFmMappings,
) -> MatchResult {
    result
        .track_matches
        .retain(|_, uri| uri.starts_with("spotify:track:"));
    if result
        .selected_uri
        .as_deref()
        .is_some_and(|uri| !uri.starts_with("spotify:track:"))
    {
        result.selected_uri = None;
    }
    let Some(selected) = selected else {
        return ratify_collection_result(
            row,
            remove_injected_collection_candidates(result, injected_candidate_uris),
            membership,
            mappings,
        );
    };
    let previous = remove_injected_collection_candidates(result.clone(), injected_candidate_uris);
    let (candidates, supported_selected) = selected.rank(row, &previous.candidates, membership);
    result.candidates = candidates.into();
    if let Some(uri) =
        collection_mapping_uri(row, mappings).filter(|uri| uri.starts_with("spotify:track:"))
    {
        if !result
            .candidates
            .iter()
            .any(|candidate| candidate.uri == uri)
        {
            result
                .candidates_mut()
                .push(mapping_candidate(row, &uri, membership));
        }
        result.selected_uri = None;
        result.confidence = Some(Confidence::Exact);
        result.track_matches = BTreeMap::from([(row.stable_id.clone(), uri)]);
        return result;
    }
    let selected_candidate = (supported_selected.len() == 1)
        .then(|| supported_selected[0])
        .filter(|candidate| candidate.uri.starts_with("spotify:track:"));
    let selected_track_uri = selected_candidate.map(|candidate| candidate.uri.clone());
    if let Some(selected_uri) = result.selected_uri.clone() {
        // A track picker choice is durable session state and outranks a changed set.
        if selected_track_uri.as_deref() == Some(selected_uri.as_str()) {
            if let Some(candidate) = result
                .candidates_mut()
                .iter_mut()
                .find(|candidate| candidate.uri == selected_uri)
            {
                candidate.relation = Some(if collection_candidate_is_exact(row, candidate) {
                    AlbumRelation::BestMatch
                } else {
                    AlbumRelation::SameSongs
                });
            }
            result.confidence =
                selected_candidate.map(|candidate| collection_title_confidence(row, candidate));
        }
        return result;
    }

    result.selected_uri = None;
    result.track_matches.clear();
    result.confidence = None;
    if let Some(candidate) = selected_candidate {
        let uri = candidate.uri.clone();
        let confidence = collection_title_confidence(row, candidate);
        if let Some(candidate) = result
            .candidates_mut()
            .iter_mut()
            .find(|candidate| candidate.uri == uri)
        {
            candidate.relation = Some(if confidence == Confidence::Exact {
                AlbumRelation::BestMatch
            } else {
                AlbumRelation::SameSongs
            });
        }
        result.confidence = Some(confidence);
        result.track_matches.insert(row.stable_id.clone(), uri);
        return result;
    }
    if supported_selected.len() > 1 {
        // Distinct editions with the same strongest title relation stay ambiguous.
        return result;
    }

    // Keep the existing library-aware fallback for rows not covered by the set.
    let mut fallback = previous;
    rank_collection_candidates(row, fallback.candidates_mut(), membership);
    let supported = collection_best_title_matches(row, &fallback.candidates);
    let owned = supported
        .iter()
        .copied()
        .filter(|candidate| candidate.in_library)
        .collect::<Vec<_>>();
    let selected = if owned.len() == 1 {
        owned.first().copied()
    } else if owned.is_empty() && supported.len() == 1 {
        supported.first().copied()
    } else {
        None
    };
    if let Some(candidate) = selected {
        if candidate.uri.starts_with("spotify:track:") {
            result.confidence = Some(collection_title_confidence(row, candidate));
            result
                .track_matches
                .insert(row.stable_id.clone(), candidate.uri.clone());
        }
    }
    result
}

pub fn candidate_rank(relation: Option<AlbumRelation>) -> u8 {
    match relation {
        Some(AlbumRelation::BestMatch) => 0,
        Some(AlbumRelation::SameSongs) => 1,
        Some(AlbumRelation::Superset) => 2,
        None => 3,
    }
}

pub fn update_selected_match(
    result: &mut MatchResult,
    source_id: &str,
    source_track: &str,
    candidate: &AlbumCandidate,
) {
    result.selected_uri = Some(candidate.uri.clone());
    result.confidence = Some(selected_match_confidence(source_track, candidate));
    result.track_matches.remove(source_id);
    if let Some(index) = album_track_match_index(source_track, &candidate.track_names) {
        if let Some(track_uri) = candidate.track_uris.get(index) {
            result
                .track_matches
                .insert(source_id.to_owned(), track_uri.clone());
        }
    } else if candidate.uri.starts_with("spotify:track:") {
        result
            .track_matches
            .insert(source_id.to_owned(), candidate.uri.clone());
    }
}

pub fn update_selected_release_match(
    result: &mut MatchResult,
    source: &SourceRow,
    candidate: &AlbumCandidate,
) {
    let title = without_known_source_suffix(&source.track, &source.artist, &source.album);
    update_selected_match(result, &source.stable_id, &title, candidate);
    if !result.track_matches.contains_key(&source.stable_id) {
        if let Some(index) = release_track_match_index(source, &candidate.track_names) {
            if let Some(uri) = candidate.track_uris.get(index) {
                result
                    .track_matches
                    .insert(source.stable_id.clone(), uri.clone());
            }
        }
    }
}

pub fn selected_match_confidence(source_track: &str, candidate: &AlbumCandidate) -> Confidence {
    match candidate.relation {
        Some(AlbumRelation::BestMatch) => Confidence::Exact,
        Some(AlbumRelation::SameSongs | AlbumRelation::Superset) => Confidence::Likely,
        None if album_track_match_index(source_track, &candidate.track_names).is_some() => {
            Confidence::Likely
        }
        None => Confidence::Low,
    }
}

pub fn match_result_for(
    source_id: String,
    search_term: String,
    candidates: impl Into<std::sync::Arc<Vec<AlbumCandidate>>>,
    source_track: &str,
    selected_uri: Option<&str>,
) -> MatchResult {
    let mut candidates = candidates.into();
    let selected =
        selected_uri.and_then(|uri| candidates.iter().find(|candidate| candidate.uri == uri));
    let confidence = selected.map(|candidate| selected_match_confidence(source_track, candidate));
    let selected_uri = selected
        .filter(|candidate| candidate.relation.is_some())
        .map(|candidate| candidate.uri.clone());
    let mut track_matches = BTreeMap::new();
    if let Some(selected) = selected.filter(|candidate| candidate.relation.is_some()) {
        if let Some(index) = album_track_match_index(source_track, &selected.track_names) {
            if let Some(uri) = selected.track_uris.get(index) {
                track_matches.insert(source_id.clone(), uri.clone());
            }
        } else if selected.uri.starts_with("spotify:track:") {
            track_matches.insert(source_id.clone(), selected.uri.clone());
        }
    }
    // Keep the list bounded even if a future provider adapter returns more.
    if candidates.len() > 10 {
        std::sync::Arc::make_mut(&mut candidates).truncate(10);
    }
    MatchResult {
        source_id,
        search_term,
        confidence,
        selected_uri,
        candidates,
        track_matches,
    }
}

pub fn match_result_for_release(
    source: &SourceRow,
    search_term: String,
    candidates: impl Into<std::sync::Arc<Vec<AlbumCandidate>>>,
    selected_uri: Option<&str>,
) -> MatchResult {
    let title = without_known_source_suffix(&source.track, &source.artist, &source.album);
    let mut result = match_result_for(
        source.stable_id.clone(),
        search_term,
        candidates,
        &title,
        selected_uri,
    );
    let selected = result
        .selected_uri
        .as_deref()
        .and_then(|uri| {
            result
                .candidates
                .iter()
                .find(|candidate| candidate.uri == uri)
        })
        .cloned();
    if let Some(selected) = selected {
        update_selected_release_match(&mut result, source, &selected);
    }
    result
}

pub fn preserve_match_selection(
    mut result: MatchResult,
    previous: Option<&MatchResult>,
    source_id: &str,
    source_track: &str,
) -> MatchResult {
    let Some(previous) = previous else {
        return result;
    };
    if previous.selected_uri.is_none() && previous.track_matches.is_empty() {
        return result;
    }
    result.selected_uri = previous.selected_uri.clone();
    result.confidence = previous.confidence;
    result.track_matches = previous.track_matches.clone();
    let preserved = previous.candidates.iter().filter(|candidate| {
        previous
            .selected_uri
            .as_deref()
            .is_some_and(|uri| uri == candidate.uri)
            || previous.track_matches.get(source_id).is_some_and(|uri| {
                candidate
                    .track_uris
                    .iter()
                    .any(|track_uri| track_uri == uri)
            })
    });
    for candidate in preserved {
        if result.candidates.len() >= 10 {
            break;
        }
        if !result
            .candidates
            .iter()
            .any(|existing| existing.uri == candidate.uri)
        {
            result.candidates_mut().push(candidate.clone());
        }
    }
    if result
        .candidates
        .iter()
        .any(|c| c.uri.starts_with("spotify:track:"))
    {
        for candidate in result
            .candidates_mut()
            .iter_mut()
            .filter(|candidate| candidate.uri.starts_with("spotify:track:"))
        {
            classify_album_candidates_by_name(
                &[source_track.to_owned()],
                std::slice::from_mut(candidate),
            );
        }
    }
    if result.candidates.len() > 10 {
        result.candidates_mut().truncate(10);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_normalization_preserves_ascii_and_unicode_rules() {
        let ascii: String = (0..=127u8).map(char::from).collect();
        assert_eq!(
            normalize_catalog_text(&ascii),
            "0123456789abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz"
        );
        assert_eq!(normalize_catalog_text("Björk – ÁBC 東京"), "bjorkabc東京");
    }

    #[test]
    fn automatic_album_selection_prefers_coverage_then_tightest_release() {
        let candidate = |uri: &str, tracks: &[&str]| AlbumCandidate {
            uri: uri.into(),
            name: "Closer".into(),
            track_names: tracks.iter().map(|track| (*track).into()).collect(),
            ..AlbumCandidate::default()
        };

        let source = ["One", "Two", "Three", "Four", "Five"]
            .map(str::to_owned)
            .to_vec();
        let mut candidates = vec![
            candidate("four-of-five", &["One", "Two", "Three", "Four"]),
            candidate(
                "all-five",
                &["One", "Two", "Three", "Four", "Five", "Bonus"],
            ),
        ];
        classify_album_candidates_by_name(&source, &mut candidates);
        assert_eq!(
            automatic_album_candidate("Closer", &source, &candidates)
                .map(|album| album.uri.as_str()),
            Some("all-five")
        );

        let source = ["Briefly", "Rolling"].map(str::to_owned).to_vec();
        let mut candidates = vec![
            candidate("eleven-track", &["Briefly", "Rolling", "Extra"]),
            candidate("thirteen-track", &["Briefly", "Rolling", "Extra", "Bonus"]),
        ];
        classify_album_candidates_by_name(&source, &mut candidates);
        assert_eq!(
            automatic_album_candidate("Closer", &source, &candidates)
                .map(|album| album.uri.as_str()),
            Some("eleven-track")
        );
    }

    #[test]
    fn prepared_targets_preserve_match_priority_and_ambiguity() {
        let titles = [
            "Café",
            "Cafe",
            "Live (remix)",
            "Theme Song",
            "Theme Two",
            "Harry & Hermione",
            "One Wonderful Night",
        ]
        .map(String::from);
        let targets = titles
            .iter()
            .map(|t| PreparedTitle::new(t))
            .collect::<Vec<_>>();
        let prepared = targets.iter().collect::<Vec<_>>();
        for track in [
            "Cafe",
            "Live",
            "Theme",
            "Song - Artist",
            "Harry & Hermoine",
            "Wonderful Night",
            "",
            "Missing",
        ] {
            let row = SourceRow {
                stable_id: String::new(),
                artist: "Artist".into(),
                album: String::new(),
                track: track.into(),
                variants: vec![],
                play_count: 1,
                earliest: 1,
                latest: 1,
            };
            assert_eq!(
                prepared_release_match(&row, &prepared),
                release_track_match_index(&row, &titles),
                "{track}"
            );
        }
    }

    #[test]
    fn release_matching_uses_known_suffixes_and_unique_significant_tokens() {
        let row = |track: &str| SourceRow {
            stable_id: source_id("James Horner", "Back To Titanic", track),
            artist: "James Horner".into(),
            album: "Back To Titanic".into(),
            track: track.into(),
            variants: Vec::new(),
            play_count: 1,
            earliest: 1,
            latest: 1,
        };
        let rows = vec![
            row("The Portrait – James Horner"),
            row("Jack Dawson's Luck – Back To Titanic"),
            row("A Building Panic – Back To Titanic"),
        ];
        let mut candidates = vec![AlbumCandidate {
            uri: "spotify:album:titanic".into(),
            name: "Back To Titanic – More Music from the Motion Picture".into(),
            artist: "James Horner".into(),
            track_uris: vec![
                "spotify:track:portrait".into(),
                "spotify:track:luck".into(),
                "spotify:track:panic".into(),
            ],
            track_names: vec![
                "The Portrait – From 'Titanic' Soundtrack".into(),
                "Jack Dawson's Luck (includes 'John Ryan's Polka') – From 'Titanic' Soundtrack"
                    .into(),
                "A Building Panic (Album Suite) – From 'Titanic' Soundtrack".into(),
            ],
            track_artists: vec!["James Horner".into(); 3],
            track_albums: vec!["Back To Titanic".into(); 3],
            ..AlbumCandidate::default()
        }];

        classify_album_candidates_for_rows(&rows, &mut candidates);
        assert_eq!(candidates[0].relation, Some(AlbumRelation::BestMatch));
        assert_eq!(
            automatic_album_candidate_for_rows("Back To Titanic", &rows, &candidates)
                .map(|candidate| candidate.uri.as_str()),
            Some("spotify:album:titanic")
        );
        for (row, expected) in rows.iter().zip([
            "spotify:track:portrait",
            "spotify:track:luck",
            "spotify:track:panic",
        ]) {
            let result = match_result_for_release(
                row,
                "album search".into(),
                candidates.clone(),
                Some("spotify:album:titanic"),
            );
            assert_eq!(
                result.track_matches.get(&row.stable_id).map(String::as_str),
                Some(expected)
            );
        }

        let classical = SourceRow {
            track: "Un pochettino meno adagio – Vivacissimo – Adagio –".into(),
            ..row("placeholder")
        };
        assert_eq!(
            release_track_match_index(
                &classical,
                &[
                    "Symphony No. 7 in C Major, Op. 105: II. Vivacissimo – Adagio – Largamente molto"
                        .into(),
                    "Symphony No. 5: Adagio".into(),
                ],
            ),
            Some(0)
        );

        let generic = SourceRow {
            artist: "John Williams".into(),
            album: "Greatest Hits".into(),
            track: "Main Theme".into(),
            ..row("placeholder")
        };
        assert_eq!(
            release_track_match_index(
                &generic,
                &[
                    "Main Theme (From 'Jurassic Park')".into(),
                    "Main Theme (From 'Schindler's List')".into(),
                ],
            ),
            None
        );
    }

    #[test]
    fn album_search_ignores_parenthetical_annotations() {
        assert_eq!(
            album_search_term(
                "John Williams",
                "Jurassic Park (Original Motion Picture Soundtrack)",
            ),
            "album:\"Jurassic Park\" artist:\"John Williams\""
        );
        assert_eq!(
            album_track_match_index("Harry & Hermoine", &["Harry & Hermione".into()]),
            Some(0)
        );
        assert_eq!(
            selected_match_confidence(
                "Harry & Hermoine",
                &AlbumCandidate {
                    track_names: vec!["Harry & Hermione".into()],
                    ..AlbumCandidate::default()
                },
            ),
            Confidence::Likely
        );
        assert_eq!(
            album_track_match_index(
                "Raise Your Banner (feat. Anders Fridén) [Single Edit]",
                &[
                    "Raise Your Banner".into(),
                    "Raise Your Banner - Single Edit".into(),
                    "Raise Your Banner - Instrumental".into(),
                ],
            ),
            Some(1)
        );
    }
}
