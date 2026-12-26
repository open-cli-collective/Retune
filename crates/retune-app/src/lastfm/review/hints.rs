//! Page-local picker hints. Indices address the original candidates and
//! cached albums even when a client sorts the source rows for display.
use super::*;
use serde::Serialize;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AlbumChoice {
    pub album: usize,
    pub track: usize,
    pub projected_matches: usize,
    pub recommended: bool,
}

// Picker identity preserves accents, unlike the broad catalog search.
fn artist_key(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        // Keep Unicode letters and numbers. Alphabetic also includes
        // combining marks and four ranges of enclosed Latin symbols.
        .filter(|&c| c.is_alphanumeric() && !is_combining_mark(c)
        && !matches!(c as u32, 0x24b6..=0x24e9 | 0x1f130..=0x1f149 | 0x1f150..=0x1f169 | 0x1f170..=0x1f189))
        .collect()
}

fn suggestion(row: &SourceRow, result: &MatchResult, selected: &HashSet<String>) -> Option<usize> {
    let mut unique: Option<usize> = None;
    for (i, candidate) in result.candidates.iter().enumerate() {
        if !candidate.uri.starts_with("spotify:track:") {
            continue;
        }
        if candidate.relation == Some(AlbumRelation::BestMatch) {
            return None;
        }
        if candidate.relation != Some(AlbumRelation::SameSongs)
            || !(candidate.in_library || selected.contains(&candidate.uri))
        {
            continue;
        }
        let artist = artist_key(&candidate.artist);
        if artist != artist_key(&row.artist)
            && !row.variants.iter().any(|v| artist_key(&v.artist) == artist)
        {
            continue;
        }
        if unique.is_some_and(|j| result.candidates[j].uri != candidate.uri) {
            return None;
        }
        unique = Some(i);
    }
    unique
}

#[derive(Clone, Copy)]
struct Placement {
    album: usize,
    track: usize,
    score: (usize, usize),
}

pub fn project_picker_hints(
    items: &mut [ImportPageItem],
    collection: Option<&CollectionMatchView>,
) {
    let mut selected = HashSet::new();
    for item in items.iter() {
        if let Some(result) = &item.match_result {
            if let Some(uri) = result.selected_uri.as_ref().filter(|s| !s.is_empty()) {
                if uri.starts_with("spotify:track:") {
                    selected.insert(uri.clone());
                } else if let Some(track) = result.track_matches.get(&item.source.stable_id) {
                    selected.insert(track.clone());
                }
            }
        }
    }
    let mut placements: HashMap<&str, Vec<Placement>> = HashMap::new();
    if let Some(view) = collection {
        for (album, cached) in view.cached_albums.iter().enumerate() {
            let release = &cached.matching;
            if !view.selected_album_uris.contains(&release.uri) {
                continue;
            }
            let coverage = view
                .coverage
                .selected_albums
                .iter()
                .find(|c| c.uri == release.uri);
            let score = (
                coverage
                    .map_or(0, |c| c.matched)
                    .saturating_add(1)
                    .min(release.track_uris.len()),
                coverage.map_or(0, |c| c.unique_coverage),
            );
            for (track, uri) in release.track_uris.iter().enumerate() {
                selected.insert(uri.clone());
                placements.entry(uri).or_default().push(Placement {
                    album,
                    track,
                    score,
                });
            }
        }
    }
    for item in items {
        item.suggestion = None;
        item.ambiguous_choices.clear();
        let Some(result) = &item.match_result else {
            continue;
        };
        let chosen = result.selected_uri.as_deref().unwrap_or_default();
        if chosen.starts_with("spotify:track:")
            || result
                .track_matches
                .get(&item.source.stable_id)
                .is_some_and(|s| !s.is_empty())
        {
            continue;
        }
        item.suggestion = suggestion(&item.source, result, &selected);
        if !chosen.is_empty() || placements.is_empty() {
            continue;
        }
        let mut choices = Vec::new();
        let mut seen = HashSet::new();
        for candidate in result.candidates.iter() {
            if matches!(
                candidate.relation,
                Some(AlbumRelation::BestMatch | AlbumRelation::SameSongs)
            ) && candidate.uri.starts_with("spotify:track:")
                && seen.insert(&candidate.uri)
            {
                if let Some(entries) = placements.get(candidate.uri.as_str()) {
                    choices.extend_from_slice(entries);
                }
            }
        }
        if choices.len() < 2 {
            continue;
        }
        choices.sort_unstable_by_key(|p| (std::cmp::Reverse(p.score), p.album, p.track));
        let distinct = choices[0].score != choices[1].score;
        item.ambiguous_choices = choices
            .into_iter()
            .enumerate()
            .map(|(i, p)| AlbumChoice {
                album: p.album,
                track: p.track,
                projected_matches: p.score.0,
                recommended: i == 0 && distinct,
            })
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::artist_key;

    #[test]
    fn picker_artist_keys_keep_only_letters_and_numbers() {
        assert_eq!(artist_key("काⓐ🅰"), artist_key("क"));
        assert_eq!(artist_key("Écho Ⅲ²"), "échoⅲ²");
    }
}
