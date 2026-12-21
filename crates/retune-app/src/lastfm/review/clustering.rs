use super::*;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceGroup {
    pub artist: String,
    pub album: String,
    pub row_indices: Vec<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceCluster {
    group_indices: Vec<usize>,
    row_indices: Vec<usize>,
    collection_shaped: bool,
    representative_artist: String,
    representative_album: String,
    album_labels: Vec<String>,
}

pub fn source_album_support(left: &str, right: &str) -> bool {
    let left_compact = normalize_for_match(left);
    let right_compact = normalize_for_match(right);
    if left_compact.is_empty() || right_compact.is_empty() {
        return false;
    }
    if left_compact == right_compact {
        return true;
    }
    let left_numbers = numbered_title_tokens(left);
    let right_numbers = numbered_title_tokens(right);
    if !left_numbers.is_empty() && !right_numbers.is_empty() && left_numbers != right_numbers {
        return false;
    }
    if has_series_number(left) != has_series_number(right) {
        let (numbered, unnumbered) = if has_series_number(left) {
            (left, right)
        } else {
            (right, left)
        };
        if !significant_title_tokens(unnumbered).is_subset(&significant_title_tokens(numbered)) {
            return false;
        }
    }
    let left_words = normalized_word_sequences(left);
    let right_words = normalized_word_sequences(right);
    if left_words == right_words || titles_share_contained_words(left, right) {
        return true;
    }
    let left_tokens = significant_title_tokens(left);
    let right_tokens = significant_title_tokens(right);
    let shorter = left_tokens.len().min(right_tokens.len());
    shorter > 0 && left_tokens.intersection(&right_tokens).count() * 5 >= shorter * 4
}

fn numbered_title_tokens(value: &str) -> BTreeSet<String> {
    let words = normalized_word_sequences(value);
    words
        .iter()
        .enumerate()
        .filter_map(|(index, word)| {
            if word.chars().all(|character| character.is_ascii_digit()) {
                return word.parse::<u64>().ok().map(|number| number.to_string());
            }
            index
                .checked_sub(1)
                .and_then(|previous| series_number_marker(&words[previous]).then_some(()))
                .and_then(|_| small_roman_numeral(word))
                .map(|number| number.to_string())
        })
        .collect()
}

fn series_number_marker(word: &str) -> bool {
    matches!(
        word,
        "episode"
            | "part"
            | "volume"
            | "vol"
            | "chapter"
            | "book"
            | "season"
            | "symphony"
            | "disc"
            | "disk"
    )
}

fn has_series_number(value: &str) -> bool {
    normalized_word_sequences(value).windows(2).any(|pair| {
        series_number_marker(&pair[0])
            && (pair[1].chars().all(|character| character.is_ascii_digit())
                || small_roman_numeral(&pair[1]).is_some())
    })
}

fn small_roman_numeral(word: &str) -> Option<u8> {
    [
        "i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi", "xii", "xiii", "xiv",
        "xv", "xvi", "xvii", "xviii", "xix", "xx",
    ]
    .iter()
    .position(|candidate| candidate == &word)
    .map(|index| index as u8 + 1)
}

pub fn source_artists_compatible(left: &str, right: &str) -> bool {
    if left == right {
        return left
            .nfd()
            .any(|c| !is_combining_mark(c) && c.is_alphanumeric());
    }
    let left_compact = normalize_catalog_text(left);
    let right_compact = normalize_catalog_text(right);
    !left_compact.is_empty()
        && !right_compact.is_empty()
        && (left_compact == right_compact || titles_share_contained_words(left, right))
}

struct ClusterRows<'a> {
    rows: &'a [SourceRow],
    titles: Vec<std::cell::OnceCell<PreparedTitle>>,
}

impl<'a> ClusterRows<'a> {
    fn new(rows: &'a [SourceRow]) -> Self {
        Self {
            rows,
            titles: (0..rows.len())
                .map(|_| std::cell::OnceCell::new())
                .collect(),
        }
    }
    fn title(&self, index: usize) -> &PreparedTitle {
        self.titles[index].get_or_init(|| PreparedTitle::new(&self.rows[index].track))
    }
}

fn source_track_match_count(
    left: &SourceGroup,
    right: &SourceGroup,
    rows: &ClusterRows<'_>,
) -> usize {
    let (source, target) = match left.row_indices.len().cmp(&right.row_indices.len()) {
        std::cmp::Ordering::Less => (left, right),
        std::cmp::Ordering::Greater => (right, left),
        std::cmp::Ordering::Equal => {
            if source_group_sort_key(left) <= source_group_sort_key(right) {
                (left, right)
            } else {
                (right, left)
            }
        }
    };
    let targets = target
        .row_indices
        .iter()
        .map(|index| rows.title(*index))
        .collect::<Vec<_>>();
    source
        .row_indices
        .iter()
        .filter_map(|index| prepared_release_match(&rows.rows[*index], &targets))
        .collect::<BTreeSet<_>>()
        .len()
}

fn source_groups_support(left: &SourceGroup, right: &SourceGroup, rows: &ClusterRows<'_>) -> bool {
    let album_support = source_album_support(&left.album, &right.album);
    let artist_support = source_artists_compatible(&left.artist, &right.artist);
    if artist_support && album_support {
        return true;
    }
    if !artist_support && !album_support {
        return false;
    }
    let smaller = left.row_indices.len().min(right.row_indices.len());
    let minimum = if artist_support { 2 } else { 3 };
    // Every source row can contribute at most one distinct match.
    if smaller < minimum {
        return false;
    }
    let matches = source_track_match_count(left, right, rows);
    matches >= minimum && matches * 5 >= smaller * 4
}

/// Prefer a named release, then its total plays and finally its label.
pub(crate) fn representative_label<'a>(
    rows: impl Iterator<Item = &'a SourceRow>,
) -> (&'a str, &'a str) {
    let mut totals = BTreeMap::<(&str, &str), u64>::new();
    for row in rows {
        let count = totals.entry((&row.artist, &row.album)).or_default();
        *count = count.saturating_add(row.play_count);
    }
    totals
        .into_iter()
        .max_by_key(|(label, count)| (!label.1.is_empty(), *count, *label))
        .expect("source clusters always contain a row")
        .0
}

fn source_group_sort_key(group: &SourceGroup) -> (&str, &str) {
    (group.artist.as_str(), group.album.as_str())
}

#[derive(Default)]
struct SourceCandidateIndex {
    artist_buckets: BTreeMap<String, Vec<usize>>,
    track_buckets: HashMap<usize, Vec<usize>>,
    artist_query_keys: Vec<Vec<String>>,
    album_keys: Vec<Vec<usize>>,
    album_query_keys: Vec<Vec<usize>>,
    track_keys: Vec<Vec<usize>>,
    track_query_keys: Vec<Vec<usize>>,
    typo_availability: SourceTypoAvailability,
}

/// Only tokens with an actual one-edit partner need typo index keys.
type SourceTypoAvailability = HashMap<String, Vec<usize>>;

impl SourceCandidateIndex {
    fn new(groups: &[SourceGroup], named: &[usize], rows: &[SourceRow]) -> Self {
        let typo_availability = source_typo_availability(groups, named, rows);
        // Intern only for this build. Key equality is exact, and the strings
        // can be released before the pairwise scans begin.
        let mut ids = HashMap::new();
        let mut intern = |keys: Vec<String>| {
            let mut keys = keys
                .into_iter()
                .map(|key| {
                    let next = ids.len();
                    *ids.entry(key).or_insert(next)
                })
                .collect::<Vec<_>>();
            keys.sort_unstable();
            keys
        };
        let mut index = Self {
            artist_query_keys: vec![Vec::new(); groups.len()],
            album_keys: vec![Vec::new(); groups.len()],
            album_query_keys: vec![Vec::new(); groups.len()],
            track_keys: vec![Vec::new(); groups.len()],
            track_query_keys: vec![Vec::new(); groups.len()],
            ..Self::default()
        };
        for &group_index in named {
            let group = &groups[group_index];
            let (artist_keys, artist_query_keys) =
                source_artist_index_data(&group.artist, &typo_availability);
            let (album_keys, album_query_keys) =
                source_album_index_data(&group.album, &typo_availability);
            let (track_keys, track_query_keys) =
                source_group_track_index_data(group, rows, &typo_availability);
            let track_keys = intern(track_keys);
            for key in artist_keys {
                index
                    .artist_buckets
                    .entry(key)
                    .or_default()
                    .push(group_index);
            }
            if group.row_indices.len() >= 3 {
                for key in &track_keys {
                    index
                        .track_buckets
                        .entry(*key)
                        .or_default()
                        .push(group_index);
                }
            }
            index.artist_query_keys[group_index] = artist_query_keys;
            index.album_keys[group_index] = intern(album_keys);
            index.album_query_keys[group_index] = intern(album_query_keys);
            index.track_keys[group_index] = track_keys;
            index.track_query_keys[group_index] = intern(track_query_keys);
        }
        index.typo_availability = typo_availability;
        index
    }

    fn artist_candidates(
        &self,
        query_keys: &[String],
        candidate_bucket_visits: &mut usize,
    ) -> BTreeSet<usize> {
        let mut candidates = BTreeSet::new();
        for key in query_keys {
            if let Some(bucket) = self.artist_buckets.get(key) {
                *candidate_bucket_visits = candidate_bucket_visits.saturating_add(bucket.len());
                candidates.extend(bucket.iter().copied());
            }
        }
        candidates
    }

    fn group_neighbors(
        &self,
        group_index: usize,
        groups: &[SourceGroup],
        candidate_bucket_visits: &mut usize,
    ) -> BTreeSet<usize> {
        let mut neighbors = self
            .artist_candidates(
                &self.artist_query_keys[group_index],
                candidate_bucket_visits,
            )
            .into_iter()
            .filter(|candidate| {
                *candidate != group_index
                    && (source_index_keys_intersect(
                        &self.album_query_keys[group_index],
                        &self.album_keys[*candidate],
                    ) || source_index_keys_intersect(
                        &self.track_query_keys[group_index],
                        &self.track_keys[*candidate],
                    ))
                    && source_artists_compatible(
                        &groups[group_index].artist,
                        &groups[*candidate].artist,
                    )
            })
            .collect::<BTreeSet<_>>();
        if groups[group_index].row_indices.len() >= 3 {
            for key in &self.track_query_keys[group_index] {
                let Some(bucket) = self.track_buckets.get(key) else {
                    continue;
                };
                *candidate_bucket_visits = candidate_bucket_visits.saturating_add(bucket.len());
                neighbors.extend(bucket.iter().copied().filter(|candidate| {
                    *candidate != group_index
                        && source_index_keys_intersect(
                            &self.album_query_keys[group_index],
                            &self.album_keys[*candidate],
                        )
                        && !source_artists_compatible(
                            &groups[group_index].artist,
                            &groups[*candidate].artist,
                        )
                }));
            }
        }
        neighbors
    }
}

fn source_index_keys_intersect(query: &[usize], indexed: &[usize]) -> bool {
    let (small, large) = if query.len() < indexed.len() {
        (query, indexed)
    } else {
        (indexed, query)
    };
    small.iter().any(|key| large.binary_search(key).is_ok())
}

fn source_typo_availability(
    groups: &[SourceGroup],
    named: &[usize],
    rows: &[SourceRow],
) -> SourceTypoAvailability {
    let mut indexed = HashSet::new();
    let mut add = |title: &str| {
        indexed.extend(
            normalized_word_sequences(title)
                .into_iter()
                .filter(|word| word.chars().count() >= 5),
        )
    };
    for &group_index in named {
        let group = &groups[group_index];
        add(&group.artist);
        add(&group.album);
        for &row_index in &group.row_indices {
            let row = &rows[row_index];
            add(&row.track);
            let title = without_known_source_suffix(&row.track, &row.artist, &row.album);
            if title != row.track {
                add(&title);
            }
        }
    }

    // Albumless artists query the named index but never supply partners.
    let query_only = groups
        .iter()
        .filter(|group| group.album.is_empty())
        .flat_map(|group| normalized_word_sequences(&group.artist))
        .filter(|word| word.chars().count() >= 5 && !indexed.contains(word))
        .collect::<HashSet<_>>();
    // Give each actual pair a shared key. The key includes the other words
    // at lookup time, so two edits in one title still cannot form a match.
    let mut pairs = SourceTypoAvailability::new();
    let mut next = 0;
    let mut connect = |a: &str, b: &str| {
        if indexed.contains(a) || indexed.contains(b) {
            pairs.entry(a.to_owned()).or_default().push(next);
            pairs.entry(b.to_owned()).or_default().push(next);
            next += 1;
        }
    };
    // Ordinary words have a small, bounded edit neighborhood. For long
    // strings compare actual words of compatible lengths in a linear pass
    // per pair instead of materializing O(length²) bytes of possible edits.
    const LIMIT: usize = 32;
    let mut long = HashMap::<usize, Vec<&str>>::new();
    for word in indexed.iter().chain(&query_only) {
        let len = word.chars().count();
        if len >= LIMIT && indexed.contains(word) {
            long.entry(len).or_default().push(word);
        }
        if len > LIMIT {
            continue;
        }
        let mut edit = String::with_capacity(word.len());
        if len > 5 {
            let mut previous = None;
            for (start, ch) in word.char_indices() {
                if previous == Some(ch) {
                    continue;
                }
                previous = Some(ch);
                edit.clear();
                edit.push_str(&word[..start]);
                edit.push_str(&word[start + ch.len_utf8()..]);
                if indexed.contains(&edit) || query_only.contains(&edit) {
                    connect(word, &edit);
                }
            }
        }
        let mut characters = word.chars().collect::<Vec<_>>();
        for i in 1..characters.len() {
            // Visit a transposed pair only in descending character order.
            if characters[i - 1] <= characters[i] {
                continue;
            }
            characters.swap(i - 1, i);
            edit.clear();
            edit.extend(&characters);
            characters.swap(i - 1, i);
            if indexed.contains(&edit) || query_only.contains(&edit) {
                connect(word, &edit);
            }
        }
    }
    for (a, b) in long_typo_candidates(&long, &query_only, LIMIT) {
        if differs_by_one_adjacent_transposition(a, b) || differs_by_one_inserted_character(a, b) {
            connect(a, b);
        }
    }
    pairs
}

// Only named words can supply matches. Query-only words probe both
// insertion directions, but never scan one another.
fn long_typo_candidates<'a>(
    indexed: &'a HashMap<usize, Vec<&'a str>>,
    queries: &'a HashSet<String>,
    limit: usize,
) -> impl Iterator<Item = (&'a str, &'a str)> {
    let named = indexed
        .iter()
        .filter(move |&(&len, _)| len > limit)
        .flat_map(|(&len, words)| {
            let shorter = indexed.get(&(len - 1)).into_iter().flatten();
            words.iter().enumerate().flat_map(move |(i, &word)| {
                words[..i]
                    .iter()
                    .chain(shorter.clone())
                    .map(move |&other| (word, other))
            })
        });
    let singles = queries.iter().flat_map(move |word| {
        let len = word.chars().count();
        (len.saturating_sub(1)..=len + 1)
            .filter(move |&n| n.max(len) > limit)
            .flat_map(|n| indexed.get(&n).into_iter().flatten())
            .map(move |&other| (word.as_str(), other))
    });
    named.chain(singles)
}

fn source_index_pair_keys(prefix: &str, tokens: &BTreeSet<String>) -> BTreeSet<String> {
    let tokens = tokens.iter().collect::<Vec<_>>();
    let mut keys = BTreeSet::new();
    for left in 0..tokens.len() {
        for right in (left + 1)..tokens.len() {
            keys.insert(format!("{prefix}:{}|{}", tokens[left], tokens[right]));
        }
    }
    keys
}

fn source_title_index_data(
    title: &str,
    typo_availability: &SourceTypoAvailability,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut index_keys = BTreeSet::new();
    let mut query_keys = BTreeSet::new();
    let words = normalized_word_sequences(title)
        .into_iter()
        .collect::<BTreeSet<_>>();
    if words.len() == 1 {
        index_keys.extend(words.iter().map(|word| format!("word-single:{word}")));
        query_keys.extend(words.iter().map(|word| format!("word-single:{word}")));
        query_keys.extend(words.iter().map(|word| format!("word-contains:{word}")));
    } else if words.len() >= 2 {
        index_keys.extend(words.iter().map(|word| format!("word-contains:{word}")));
        index_keys.extend(source_index_pair_keys("word-pair", &words));
        query_keys.extend(source_index_pair_keys("word-pair", &words));
    }

    let significant = significant_title_tokens(title);
    if significant.len() == 1 {
        index_keys.extend(
            significant
                .iter()
                .map(|token| format!("significant-single:{token}")),
        );
        query_keys.extend(
            significant
                .iter()
                .map(|token| format!("significant-single:{token}")),
        );
        query_keys.extend(
            significant
                .iter()
                .map(|token| format!("significant-contains:{token}")),
        );
    } else if significant.len() >= 2 {
        index_keys.extend(
            significant
                .iter()
                .map(|token| format!("significant-contains:{token}")),
        );
        index_keys.extend(source_index_pair_keys("significant-pair", &significant));
        query_keys.extend(source_index_pair_keys("significant-pair", &significant));
    }

    for word in &words {
        if let Some(pairs) = typo_availability.get(word) {
            let context = words
                .iter()
                .filter(|other| *other != word)
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("|");
            for pair in pairs {
                let key = format!("typo:{pair}|context:{context}");
                index_keys.insert(key.clone());
                query_keys.insert(key);
            }
        }
    }
    (index_keys, query_keys)
}

fn source_artist_index_data(
    artist: &str,
    typo_availability: &SourceTypoAvailability,
) -> (Vec<String>, Vec<String>) {
    let (mut index_keys, mut query_keys) = source_title_index_data(artist, typo_availability);
    let compact = normalize_catalog_text(artist);
    if !compact.is_empty() {
        let key = format!("compact:{compact}");
        index_keys.insert(key.clone());
        query_keys.insert(key);
    }
    (
        index_keys.into_iter().collect(),
        query_keys.into_iter().collect(),
    )
}

fn source_album_index_data(
    album: &str,
    typo_availability: &SourceTypoAvailability,
) -> (Vec<String>, Vec<String>) {
    let (mut index_keys, mut query_keys) = source_title_index_data(album, typo_availability);
    let numbers = numbered_title_tokens(album);
    if !numbers.is_empty() {
        let suffix = numbers.into_iter().collect::<Vec<_>>().join("|");
        index_keys.extend(
            index_keys
                .iter()
                .map(|key| format!("{key}|numbers:{suffix}"))
                .collect::<Vec<_>>(),
        );
        query_keys = query_keys
            .into_iter()
            .map(|key| format!("{key}|numbers:{suffix}"))
            .collect();
    }
    let compact = normalize_for_match(album);
    if !compact.is_empty() {
        let key = format!("compact:{compact}");
        index_keys.insert(key.clone());
        query_keys.insert(key);
    }
    (
        index_keys.into_iter().collect(),
        query_keys.into_iter().collect(),
    )
}

fn source_track_index_data(
    row: &SourceRow,
    typo_availability: &SourceTypoAvailability,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut index_keys = BTreeSet::new();
    let mut query_keys = BTreeSet::new();
    let mut titles = vec![row.track.clone()];
    let title = without_known_source_suffix(&row.track, &row.artist, &row.album);
    if title != row.track {
        titles.push(title);
    }
    for title in titles {
        let (title_index_keys, title_query_keys) =
            source_title_index_data(&title, typo_availability);
        index_keys.extend(title_index_keys);
        query_keys.extend(title_query_keys);
        let compact = normalize_catalog_text(&title);
        if !compact.is_empty() {
            let key = format!("compact:{compact}");
            index_keys.insert(key.clone());
            query_keys.insert(key);
        }
    }
    (index_keys, query_keys)
}

fn source_group_track_index_data(
    group: &SourceGroup,
    rows: &[SourceRow],
    typo_availability: &SourceTypoAvailability,
) -> (Vec<String>, Vec<String>) {
    let (index_keys, query_keys) = group
        .row_indices
        .iter()
        .map(|index| source_track_index_data(&rows[*index], typo_availability))
        .fold(
            (BTreeSet::new(), BTreeSet::new()),
            |(mut index_keys, mut query_keys), (row_index_keys, row_query_keys)| {
                index_keys.extend(row_index_keys);
                query_keys.extend(row_query_keys);
                (index_keys, query_keys)
            },
        );
    (
        index_keys.into_iter().collect(),
        query_keys.into_iter().collect(),
    )
}

fn source_cluster_rows(cluster: &SourceCluster, groups: &[SourceGroup]) -> Vec<usize> {
    let mut indices = cluster
        .group_indices
        .iter()
        .flat_map(|index| groups[*index].row_indices.iter().copied())
        .collect::<Vec<_>>();
    indices.sort_unstable();
    indices
}

fn source_row_matches_cluster(
    row: &SourceRow,
    cluster: &SourceCluster,
    groups: &[SourceGroup],
    rows: &ClusterRows<'_>,
) -> bool {
    let targets = cluster
        .group_indices
        .iter()
        .flat_map(|index| groups[*index].row_indices.iter())
        .map(|index| rows.title(*index))
        .collect::<Vec<_>>();
    prepared_release_match(row, &targets).is_some()
}

/// A single review's candidate graph and ordered Singles attachments.
/// The ordered named-cluster merge always runs before replaying attachments.
#[derive(Default, serde::Serialize)]
pub struct ReviewClusterCache {
    #[serde(skip)]
    drift: SnapshotDrift,
    named: Vec<usize>,
    targets: Vec<Option<usize>>,
    labels: Vec<GroupLabels>,
    edges: Vec<(usize, usize)>,
    support: Vec<((usize, usize), bool)>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct GroupLabels {
    artist: String,
    album: String,
    tracks: Vec<String>,
}

// Persisted graphs are disposable. Never let serialized indices reach
// clustering unless they satisfy the same bounds as a captured graph.
impl<'de> serde::Deserialize<'de> for ReviewClusterCache {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct Snapshot {
            named: Vec<usize>,
            targets: Vec<Option<usize>>,
            labels: Vec<GroupLabels>,
            edges: Vec<(usize, usize)>,
            support: Vec<((usize, usize), bool)>,
        }
        let Snapshot {
            named,
            targets,
            labels,
            edges,
            support,
        } = Snapshot::deserialize(deserializer)?;
        let mut singles = 0;
        let mut cluster_count = 0;
        let mut bytes = std::mem::size_of_val(named.as_slice())
            + std::mem::size_of_val(targets.as_slice())
            + std::mem::size_of_val(edges.as_slice())
            + std::mem::size_of_val(support.as_slice())
            + std::mem::size_of_val(labels.as_slice());
        let invalid = || serde::de::Error::custom("invalid Last.fm cluster cache");
        if labels.is_empty() || named.len() != labels.len() {
            return Err(invalid());
        }
        let mut previous = None;
        for (group, &cluster) in labels.iter().zip(&named) {
            let key = (&group.artist, &group.album);
            if previous.is_some_and(|prev| prev >= key) || group.tracks.is_empty() {
                return Err(invalid());
            }
            previous = Some(key);
            bytes += group.artist.len()
                + group.album.len()
                + std::mem::size_of_val(group.tracks.as_slice())
                + group.tracks.iter().map(String::len).sum::<usize>();
            if group.album.is_empty() {
                if cluster != usize::MAX {
                    return Err(invalid());
                }
                singles += group.tracks.len();
            } else if cluster == cluster_count {
                cluster_count += 1;
            } else if cluster > cluster_count {
                return Err(invalid());
            }
        }
        let is_named = |i: usize| named.get(i).is_some_and(|&v| v != usize::MAX);
        if bytes > CLUSTER_BUDGET
            || singles != targets.len()
            || targets.iter().flatten().any(|&v| v >= cluster_count)
            || edges
                .iter()
                .any(|&(a, b)| a >= named.len() || !is_named(b) || (is_named(a) && a >= b))
            || support
                .iter()
                .any(|&((a, b), _)| a >= b || !is_named(a) || !is_named(b))
        {
            return Err(invalid());
        }
        Ok(Self {
            drift: SnapshotDrift::Current,
            named,
            targets,
            labels,
            edges,
            support,
        })
    }
}

const CLUSTER_BUDGET: usize = 8 * 1024 * 1024;

// One changed group's tracks are cheap to reindex on restart. Keep the
// previous snapshot until a second group changes or group identities shift.
#[derive(Default)]
enum SnapshotDrift {
    Current,
    One(usize),
    #[default]
    Refresh,
}

impl ReviewClusterCache {
    pub fn build_batches(&mut self, rows: &[SourceRow]) -> Vec<ImportBatch> {
        batches_with_cache(rows, Some(self))
    }

    pub fn needs_snapshot(&self) -> bool {
        !self.is_empty() && matches!(self.drift, SnapshotDrift::Refresh)
    }

    pub fn snapshot_saved(&mut self) {
        self.drift = SnapshotDrift::Current;
    }

    fn observe_changes(&mut self, groups: &[SourceGroup], rows: &[SourceRow]) {
        if self.labels.len() != groups.len() {
            self.drift = SnapshotDrift::Refresh;
            return;
        }
        if matches!(self.drift, SnapshotDrift::Refresh) {
            return;
        }
        for (i, (old, group)) in self.labels.iter().zip(groups).enumerate() {
            if old.artist != group.artist || old.album != group.album {
                self.drift = SnapshotDrift::Refresh;
                return;
            }
            if !old.matches_tracks(group, rows) {
                if matches!(self.drift,SnapshotDrift::One(other) if i!=other) {
                    self.drift = SnapshotDrift::Refresh;
                    return;
                }
                self.drift = SnapshotDrift::One(i);
            }
        }
    }
}

// A Singles row can join a named cluster and become evidence for later
// rows. Invalidate every candidate of an affected artist before continuing.
struct SinglesReplay {
    dirty: HashSet<usize>,
    targets: std::vec::IntoIter<Option<usize>>,
}

impl ReviewClusterCache {
    pub fn is_empty(&self) -> bool {
        self.labels.is_empty()
    }

    fn take_singles(
        &mut self,
        groups: &[SourceGroup],
        rows: &[SourceRow],
        named: &[usize],
    ) -> Option<SinglesReplay> {
        if self.named != named || self.labels.len() != groups.len() {
            return None;
        }
        let mut dirty = HashSet::new();
        let mut count = 0;
        for ((group, label), &cluster) in groups.iter().zip(&self.labels).zip(named) {
            if group.artist != label.artist || group.album != label.album {
                return None;
            }
            if group.album.is_empty() {
                count += group.row_indices.len();
            }
            if !label.matches_tracks(group, rows) {
                if group.album.is_empty() {
                    return None;
                }
                dirty.insert(cluster);
            }
        }
        if self.targets.len() != count {
            return None;
        }
        Some(SinglesReplay {
            dirty,
            targets: std::mem::take(&mut self.targets).into_iter(),
        })
    }
}

impl GroupLabels {
    fn matches_tracks(&self, group: &SourceGroup, rows: &[SourceRow]) -> bool {
        self.tracks
            .iter()
            .map(String::as_str)
            .eq(group.row_indices.iter().map(|&j| rows[j].track.as_str()))
    }
}

impl ReviewClusterCache {
    fn reuse(
        &self,
        groups: &[SourceGroup],
        rows: &[SourceRow],
        neighbors: &mut [BTreeSet<usize>],
        support: &mut HashMap<(usize, usize), bool>,
    ) -> Option<Vec<usize>> {
        if self.labels.is_empty() {
            return None;
        }
        let mut changed = Vec::new();
        let mut remap = vec![None; self.labels.len()];
        for (i, group) in groups.iter().enumerate() {
            if let Ok(old) = self.labels.binary_search_by(|label| {
                (label.artist.as_str(), label.album.as_str()).cmp(&source_group_sort_key(group))
            }) {
                // Albumless queries only use the artist to find candidates.
                if group.album.is_empty() || self.labels[old].matches_tracks(group, rows) {
                    remap[old] = Some(i);
                    continue;
                }
            }
            changed.push(i);
            if changed.len() > 4 {
                return None;
            }
        }
        for &(a, b) in &self.edges {
            if let (Some(i), Some(j)) = (remap[a], remap[b]) {
                neighbors[i].insert(j);
                if !groups[i].album.is_empty() {
                    neighbors[j].insert(i);
                }
            }
        }
        for &((a, b), result) in &self.support {
            if let (Some(i), Some(j)) = (remap[a], remap[b]) {
                support.insert((i, j), result);
            }
        }
        Some(changed)
    }

    fn capture(
        &mut self,
        groups: &[SourceGroup],
        rows: &[SourceRow],
        neighbors: &[BTreeSet<usize>],
        support: HashMap<(usize, usize), bool>,
        named: &[usize],
    ) -> usize {
        // Retain only inputs and sparse edges, never title indexes or rows.
        // Skip retention entirely for dense graphs or unusually large labels.
        let singles = groups
            .iter()
            .filter(|g| g.album.is_empty())
            .map(|g| g.row_indices.len())
            .sum::<usize>();
        let bytes = std::mem::size_of_val(named)
            + singles * std::mem::size_of::<Option<usize>>()
            + support.len() * std::mem::size_of::<((usize, usize), bool)>()
            + groups.len() * std::mem::size_of::<GroupLabels>()
            + groups
                .iter()
                .map(|g| g.artist.len() + g.album.len())
                .sum::<usize>()
            + rows
                .iter()
                .map(|r| std::mem::size_of::<String>() + r.track.len())
                .sum::<usize>()
            + neighbors
                .iter()
                .zip(groups)
                .filter(|(_, g)| !g.album.is_empty())
                .map(|(set, _)| set.len() * std::mem::size_of::<(usize, usize)>())
                .sum::<usize>();
        if bytes > CLUSTER_BUDGET {
            *self = Self::default();
            return 0;
        }
        self.observe_changes(groups, rows);
        self.named = named.to_vec();
        self.targets = Vec::with_capacity(singles);
        self.support = support.into_iter().collect();
        self.labels = groups
            .iter()
            .map(|g| GroupLabels {
                artist: g.artist.clone(),
                album: g.album.clone(),
                tracks: g
                    .row_indices
                    .iter()
                    .map(|&j| rows[j].track.clone())
                    .collect(),
            })
            .collect();
        self.edges = neighbors
            .iter()
            .enumerate()
            .flat_map(|(i, set)| {
                set.iter()
                    .copied()
                    .filter(move |&j| !groups[i].album.is_empty() && i < j)
                    .map(move |j| (i, j))
            })
            .collect();
        (CLUSTER_BUDGET - bytes) / std::mem::size_of::<(usize, usize)>()
    }

    fn remember_singles(&mut self, i: usize, matches: &BTreeSet<usize>, remaining: &mut usize) {
        if self.labels.is_empty() {
            return;
        }
        if matches.len() > *remaining {
            // Never publish a partial cache as a complete candidate graph.
            *self = Self::default();
            return;
        }
        *remaining -= matches.len();
        self.edges.extend(matches.iter().map(|&j| (i, j)));
    }
}

struct ArtistQuery {
    compact: String,
    words: BTreeSet<String>,
}
impl ArtistQuery {
    fn new(label: &str) -> Self {
        Self {
            compact: normalize_catalog_text(label),
            words: normalized_word_sequences(label).into_iter().collect(),
        }
    }
    fn matches(&self, other: &Self) -> bool {
        !self.compact.is_empty()
            && !other.compact.is_empty()
            && (self.compact == other.compact || share_tokens(&self.words, &other.words))
    }
}

fn candidate_graph(
    groups: &[SourceGroup],
    named: &[usize],
    rows: &[SourceRow],
    cache: Option<&ReviewClusterCache>,
    support: &mut HashMap<(usize, usize), bool>,
    visits: &mut usize,
) -> (Vec<BTreeSet<usize>>, Option<SourceCandidateIndex>) {
    let mut neighbors = vec![BTreeSet::new(); groups.len()];
    let changed = cache.and_then(|c| c.reuse(groups, rows, &mut neighbors, support));
    // No pair involving the changed group can merge without artist support
    // or (for different artists) album support and three tracks on each side.
    let subset;
    let selected = if let Some(changed) = &changed {
        if changed.is_empty() {
            return (neighbors, None);
        }
        // Each changed artist is compared with the whole catalog. Normalize
        // that side once, and reuse the other side for adjacent releases.
        let queries = changed
            .iter()
            .map(|&j| ArtistQuery::new(&groups[j].artist))
            .collect::<Vec<_>>();
        let mut last_artist = None;
        let mut compatible = false;
        subset = named
            .iter()
            .copied()
            .filter(|&i| {
                let a = &groups[i];
                if last_artist != Some(a.artist.as_str()) {
                    let artist = ArtistQuery::new(&a.artist);
                    compatible = queries.iter().any(|q| q.matches(&artist));
                    last_artist = Some(a.artist.as_str());
                }
                compatible
                    || changed.iter().any(|&j| {
                        let b = &groups[j];
                        i == j
                            || (!b.album.is_empty()
                                && a.row_indices.len().min(b.row_indices.len()) >= 3
                                && source_album_support(&a.album, &b.album))
                    })
            })
            .collect::<Vec<_>>();
        &subset[..]
    } else {
        named
    };
    if !selected.is_empty() {
        let index = SourceCandidateIndex::new(groups, selected, rows);
        for &i in selected {
            for j in index.group_neighbors(i, groups, visits) {
                neighbors[i].insert(j);
                neighbors[j].insert(i);
            }
        }
        return (neighbors, Some(index));
    }
    (neighbors, None)
}

fn source_clusters_with_stats(
    rows: &[SourceRow],
    mut cache: Option<&mut ReviewClusterCache>,
) -> (Vec<SourceCluster>, usize, usize) {
    let mut grouped = BTreeMap::<(String, String), Vec<usize>>::new();
    for (index, row) in rows.iter().enumerate() {
        grouped
            .entry((row.artist.clone(), row.album.clone()))
            .or_default()
            .push(index);
    }
    let mut groups = grouped
        .into_iter()
        .map(|((artist, album), row_indices)| SourceGroup {
            artist,
            album,
            row_indices,
        })
        .collect::<Vec<_>>();
    let named = groups
        .iter()
        .enumerate()
        .filter_map(|(index, group)| (!group.album.is_empty()).then_some(index))
        .collect::<Vec<_>>();
    let mut candidate_bucket_visits = 0;
    let mut support_cache = HashMap::new();
    let (mut candidate_neighbors, index) = candidate_graph(
        &groups,
        &named,
        rows,
        cache.as_deref(),
        &mut support_cache,
        &mut candidate_bucket_visits,
    );
    let initial_clusters = named
        .iter()
        .copied()
        .map(|index| SourceCluster {
            group_indices: vec![index],
            row_indices: Vec::new(),
            collection_shaped: false,
            representative_artist: String::new(),
            representative_album: String::new(),
            album_labels: Vec::new(),
        })
        .collect::<Vec<_>>();
    let mut active = initial_clusters.into_iter().map(Some).collect::<Vec<_>>();
    let mut cluster_for_group = vec![usize::MAX; groups.len()];
    for (cluster_index, group_index) in groups
        .iter()
        .enumerate()
        .filter_map(|(index, group)| (!group.album.is_empty()).then_some(index))
        .enumerate()
    {
        cluster_for_group[group_index] = cluster_index;
    }

    let prepared = ClusterRows::new(rows);
    let mut comparisons = 0;
    for left in 0..active.len() {
        while active[left].is_some() {
            let candidate_clusters = active[left]
                .as_ref()
                .expect("left cluster is active")
                .group_indices
                .iter()
                .flat_map(|group_index| candidate_neighbors[*group_index].iter().copied())
                .filter_map(|group_index| {
                    let cluster_index = cluster_for_group[group_index];
                    (cluster_index > left && active[cluster_index].is_some())
                        .then_some(cluster_index)
                })
                .collect::<BTreeSet<_>>();
            let mut merged = false;
            for right in candidate_clusters {
                let can_merge = {
                    let left_cluster = active[left].as_ref().expect("left cluster is active");
                    let right_cluster = active[right].as_ref().expect("right cluster is active");
                    left_cluster.group_indices.iter().all(|left_group| {
                        right_cluster.group_indices.iter().all(|right_group| {
                            let pair = if left_group < right_group {
                                (*left_group, *right_group)
                            } else {
                                (*right_group, *left_group)
                            };
                            *support_cache.entry(pair).or_insert_with(|| {
                                comparisons += 1;
                                source_groups_support(
                                    &groups[*left_group],
                                    &groups[*right_group],
                                    &prepared,
                                )
                            })
                        })
                    })
                };
                if can_merge {
                    let right_groups = active[right]
                        .take()
                        .expect("right cluster is active")
                        .group_indices;
                    let left_cluster = active[left].as_mut().expect("left cluster is active");
                    left_cluster
                        .group_indices
                        .extend(right_groups.iter().copied());
                    left_cluster.group_indices.sort_unstable();
                    for group_index in right_groups {
                        cluster_for_group[group_index] = left;
                    }
                    merged = true;
                    break;
                }
            }
            if !merged {
                break;
            }
        }
    }

    let mut stable_to_compact = vec![usize::MAX; active.len()];
    let mut clusters = Vec::new();
    for (stable_index, cluster) in active.into_iter().enumerate() {
        let Some(cluster) = cluster else {
            continue;
        };
        stable_to_compact[stable_index] = clusters.len();
        clusters.push(cluster);
    }
    for stable_index in &mut cluster_for_group {
        if *stable_index != usize::MAX {
            *stable_index = stable_to_compact[*stable_index];
        }
    }

    let mut replay = cache
        .as_deref_mut()
        .and_then(|c| c.take_singles(&groups, rows, &cluster_for_group));
    let mut remaining = cache.as_deref_mut().map_or(0, |c| {
        c.capture(
            &groups,
            rows,
            &candidate_neighbors,
            support_cache,
            &cluster_for_group,
        )
    });
    let empty_group_indices = groups
        .iter()
        .enumerate()
        .filter_map(|(index, group)| group.album.is_empty().then_some(index))
        .collect::<Vec<_>>();
    for empty_group_index in empty_group_indices {
        let group = groups[empty_group_index].clone();

        // Artist compatibility and named membership are constant across
        // this artist's Singles. Track targets still evolve after each join.
        // Stream raw artist hits one Singles group at a time. A common
        // word pair can put almost every named artist in the same bucket.
        let mut compatible = std::mem::take(&mut candidate_neighbors[empty_group_index]);
        if let Some(index) = &index {
            let (_, keys) = source_artist_index_data(&group.artist, &index.typo_availability);
            compatible.extend(
                index
                    .artist_candidates(&keys, &mut candidate_bucket_visits)
                    .into_iter()
                    .filter(|&i| source_artists_compatible(&group.artist, &groups[i].artist)),
            );
        }
        if let Some(c) = cache.as_deref_mut() {
            c.remember_singles(empty_group_index, &compatible, &mut remaining);
        }
        let candidates = compatible
            .into_iter()
            .map(|i| cluster_for_group[i])
            .collect::<BTreeSet<_>>();
        let reuse = replay.as_mut().is_some_and(|prior| {
            if candidates.iter().any(|i| prior.dirty.contains(i)) {
                prior.dirty.extend(candidates.iter().copied());
                false
            } else {
                true
            }
        });
        let mut residual = Vec::new();
        for row_index in group.row_indices {
            let prior = replay.as_mut().and_then(|r| r.targets.next());
            let target = prior.filter(|_| reuse).unwrap_or_else(|| {
                let mut matches = candidates.iter().copied().filter(|&i| {
                    source_row_matches_cluster(&rows[row_index], &clusters[i], &groups, &prepared)
                });
                match (matches.next(), matches.next()) {
                    (Some(i), None) => Some(i),
                    _ => None,
                }
            });
            if let Some(c) = cache.as_deref_mut().filter(|c| !c.labels.is_empty()) {
                c.targets.push(target);
            }
            let Some(cluster_index) = target else {
                residual.push(row_index);
                continue;
            };
            let attached_group_index = groups.len();
            groups.push(SourceGroup {
                artist: group.artist.clone(),
                album: String::new(),
                row_indices: vec![row_index],
            });
            clusters[cluster_index]
                .group_indices
                .push(attached_group_index);
            clusters[cluster_index].group_indices.sort_unstable();
            clusters[cluster_index].collection_shaped = true;
        }
        if !residual.is_empty() {
            let residual_group_index = groups.len();
            groups.push(SourceGroup {
                artist: group.artist,
                album: String::new(),
                row_indices: residual,
            });
            clusters.push(SourceCluster {
                group_indices: vec![residual_group_index],
                row_indices: Vec::new(),
                collection_shaped: true,
                representative_artist: String::new(),
                representative_album: String::new(),
                album_labels: Vec::new(),
            });
        }
    }
    for cluster in &mut clusters {
        cluster.row_indices = source_cluster_rows(cluster, &groups);
        cluster.collection_shaped |= cluster.group_indices.len() > 1;
        let (artist, album) =
            representative_label(cluster.row_indices.iter().map(|&index| &rows[index]));
        cluster.representative_artist = artist.to_owned();
        cluster.representative_album = album.to_owned();
        cluster.album_labels = cluster
            .group_indices
            .iter()
            .map(|index| groups[*index].album.clone())
            .filter(|album| !album.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
    }
    (clusters, comparisons, candidate_bucket_visits)
}

pub fn build_review_batches(rows: &[SourceRow]) -> Vec<ImportBatch> {
    batches_with_cache(rows, None)
}

pub(super) fn batches_with_cache(
    rows: &[SourceRow],
    cache: Option<&mut ReviewClusterCache>,
) -> Vec<ImportBatch> {
    source_clusters_with_stats(rows, cache)
        .0
        .into_iter()
        .enumerate()
        .map(|(index, cluster)| ImportBatch {
            page: index as u32 + 1,
            source_ids: cluster
                .row_indices
                .iter()
                .map(|index| rows[*index].stable_id.clone())
                .collect(),
            custom: false,
            presentation_name: None,
            collection_shaped: Some(cluster.collection_shaped),
            representative_artist: Some(cluster.representative_artist),
            representative_album: Some(cluster.representative_album),
            album_labels: cluster.album_labels,
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;

    fn scrobble(artist: &str, album: &str, track: &str, timestamp: u64) -> ParsedScrobble {
        ParsedScrobble {
            artist: artist.into(),
            album: album.into(),
            track: track.into(),
            timestamp,
        }
    }

    fn batches_with_rows(rows: &[SourceRow]) -> Vec<(ImportBatch, Vec<&SourceRow>)> {
        let rows_by_id = rows
            .iter()
            .map(|row| (row.stable_id.as_str(), row))
            .collect::<HashMap<_, _>>();
        build_review_batches(rows)
            .into_iter()
            .map(|batch| {
                let batch_rows = batch_rows(&batch, &rows_by_id);
                (batch, batch_rows)
            })
            .collect()
    }

    #[test]
    fn source_batches_merge_album_aliases_with_the_highest_play_group_label() {
        let mut rows = Vec::new();
        aggregate_scrobbles(
            &mut rows,
            &[
                scrobble("John Williams", "Greatest Hits", "Theme One", 1),
                scrobble("John Williams", "Greatest Hits", "Theme One", 2),
                scrobble(
                    "John Williams",
                    "Greatest Hits: The Best Of John Williams",
                    "Theme One",
                    3,
                ),
                scrobble(
                    "John Williams",
                    "John Williams - Greatest Hits",
                    "Theme One",
                    4,
                ),
            ],
        );

        let batches = batches_with_rows(&rows);

        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].0.collection_shaped, Some(true));
        assert_eq!(
            batches[0].0.representative_artist.as_deref(),
            Some("John Williams")
        );
        assert_eq!(
            batches[0].0.representative_album.as_deref(),
            Some("Greatest Hits")
        );
        assert_eq!(batches[0].0.album_labels.len(), 3);
        assert_eq!(batches[0].1.len(), 3);
    }

    #[test]
    fn source_album_support_keeps_numbered_series_entries_separate() {
        assert!(source_album_support(
            "Star Wars Episode I",
            "Star Wars Episode 1"
        ));
        assert!(!source_album_support(
            "Star Wars Episode IV",
            "Star Wars Episode 1"
        ));
        assert!(source_album_support(
            "Star Wars Episode V: The Empire Strikes Back",
            "Star Wars: The Empire Strikes Back"
        ));
        assert!(!source_album_support(
            "Star Wars Episode I: The Phantom Menace",
            "Star Wars: A New Hope"
        ));
        assert!(!source_album_support(
            "A State of Trance Episode 652",
            "A State of Trance Episode 749"
        ));
        assert!(source_album_support(
            "A State of Trance Episode 652",
            "ASOT 652 - A State of Trance Episode 652"
        ));
        assert!(source_album_support(
            "Greatest Hits 1969-1999",
            "Greatest Hits: 1969–1999"
        ));
    }

    #[test]
    fn source_batches_require_pairwise_support_and_cross_artist_track_thresholds() {
        let mut rows = Vec::new();
        aggregate_scrobbles(
            &mut rows,
            &[
                scrobble("Artist A", "Shared Release", "One", 1),
                scrobble("Artist A", "Shared Release", "Two", 2),
                scrobble("Artist A", "Shared Release", "Three", 3),
                scrobble("Artist B", "Shared Release", "One", 4),
                scrobble("Artist B", "Shared Release", "Two", 5),
                scrobble("Artist B", "Shared Release", "Three", 6),
                scrobble("Artist C", "Shared Release", "One", 7),
                scrobble("Artist C", "Shared Release", "Two", 8),
                scrobble("Artist C", "Shared Release", "Four", 9),
            ],
        );

        let batches = batches_with_rows(&rows);

        assert_eq!(batches.len(), 2);
        assert_eq!(
            batches
                .iter()
                .map(|(batch, _)| batch.collection_shaped)
                .collect::<Vec<_>>(),
            vec![Some(true), Some(false)]
        );
        assert_eq!(
            batches
                .iter()
                .map(|(_, rows)| rows
                    .iter()
                    .map(|row| row.artist.as_str())
                    .collect::<BTreeSet<_>>())
                .collect::<Vec<_>>(),
            vec![
                BTreeSet::from(["Artist A", "Artist B"]),
                BTreeSet::from(["Artist C"]),
            ]
        );
    }

    #[test]
    fn dense_singles_stream_incompatible_hits_and_discard_partial_caches() {
        let mut rows = Vec::new();
        for i in 0..64 {
            aggregate_scrobbles(
                &mut rows,
                &[
                    scrobble(
                        &format!("Shared Words A{i}"),
                        &format!("Album{i}"),
                        "Song",
                        1,
                    ),
                    scrobble(&format!("Shared Words B{i}"), "", "Song", 2),
                ],
            );
        }
        let mut cache = ReviewClusterCache::default();
        let expected = build_review_batches(&rows);
        assert_eq!(expected.len(), 128);
        assert_eq!(batches_with_cache(&rows, Some(&mut cache)), expected);
        assert!(!cache.labels.is_empty());
        assert!(cache.edges.is_empty());
        let mut budget = 1;
        cache.remember_singles(0, &BTreeSet::from([1]), &mut budget);
        assert_eq!(budget, 0);
        cache.remember_singles(0, &BTreeSet::from([2]), &mut budget);
        assert!(cache.labels.is_empty() && cache.edges.is_empty());
        assert_eq!(batches_with_cache(&rows, Some(&mut cache)), expected);
    }

    #[test]
    fn unchanged_pairs_reuse_both_positive_and_negative_support() {
        let mut rows = Vec::new();
        aggregate_scrobbles(
            &mut rows,
            &[
                scrobble("Artist", "Concert", "Overture", 1),
                scrobble("Artist", "Concert Live", "Prelude", 2),
                scrobble("Artist", "Other", "Overture", 3),
            ],
        );
        let mut cache = ReviewClusterCache::default();
        let (original, comparisons, _) = source_clusters_with_stats(&rows, Some(&mut cache));
        assert!(comparisons >= 2);
        assert!(cache.support.iter().any(|(_, supported)| *supported));
        assert!(cache.support.iter().any(|(_, supported)| !supported));
        let (reused, comparisons, _) = source_clusters_with_stats(&rows, Some(&mut cache));
        assert_eq!(comparisons, 0);
        assert_eq!(original, reused);
    }

    #[test]
    fn one_changed_release_can_reuse_the_previous_disk_snapshot() {
        let mut rows = Vec::new();
        aggregate_scrobbles(
            &mut rows,
            &[
                scrobble("Artist", "First", "One", 1),
                scrobble("Artist", "Second", "Two", 2),
            ],
        );
        let mut cache = ReviewClusterCache::default();
        batches_with_cache(&rows, Some(&mut cache));
        assert!(cache.needs_snapshot());
        let saved = serde_json::to_vec(&cache).unwrap();
        cache.snapshot_saved();
        for i in 3..6 {
            aggregate_scrobbles(
                &mut rows,
                &[scrobble("Artist", "First", &format!("Song {i}"), i)],
            );
            let mut restored: ReviewClusterCache = serde_json::from_slice(&saved).unwrap();
            assert_eq!(
                batches_with_cache(&rows, Some(&mut restored)),
                build_review_batches(&rows)
            );
            batches_with_cache(&rows, Some(&mut cache));
            assert!(!cache.needs_snapshot() && !restored.needs_snapshot());
        }
        aggregate_scrobbles(&mut rows, &[scrobble("Artist", "Second", "Third", 6)]);
        batches_with_cache(&rows, Some(&mut cache));
        assert!(cache.needs_snapshot());
    }

    #[test]
    fn persisted_clustering_rejects_out_of_bounds_indices() {
        let mut rows = Vec::new();
        aggregate_scrobbles(
            &mut rows,
            &[
                scrobble("Artist", "Release", "First", 1),
                scrobble("Artist", "", "First", 2),
            ],
        );
        let mut cache = ReviewClusterCache::default();
        batches_with_cache(&rows, Some(&mut cache));
        for (field, bad) in [
            ("named", serde_json::json!([0, 42])),
            ("edges", serde_json::json!([[0, 42]])),
            ("support", serde_json::json!([[[1, 42], true]])),
            ("targets", serde_json::json!([42])),
        ] {
            let mut graph = serde_json::to_value(&cache).unwrap();
            graph[field] = bad;
            assert!(serde_json::from_value::<ReviewClusterCache>(graph).is_err());
        }
    }

    #[test]
    fn singles_replay_rechecks_a_newly_ambiguous_release() {
        let mut rows = Vec::new();
        aggregate_scrobbles(
            &mut rows,
            &[
                scrobble("Orchestra", "First", "Overture", 1),
                scrobble("Orchestra", "Second", "Finale", 2),
                scrobble("Orchestra", "", "Overture", 3),
                scrobble("Elsewhere", "Live", "Song", 4),
                scrobble("Elsewhere", "", "Song", 5),
            ],
        );
        let mut cache = ReviewClusterCache::default();
        let before = batches_with_cache(&rows, Some(&mut cache));
        assert_eq!(before.len(), 3);
        assert_eq!(cache.targets.len(), 2);
        aggregate_scrobbles(&mut rows, &[scrobble("Orchestra", "Second", "Overture", 6)]);
        let after = batches_with_cache(&rows, Some(&mut cache));
        assert_eq!(after, build_review_batches(&rows));
        assert_eq!(after.len(), 4);
        rows.pop();
        assert_eq!(batches_with_cache(&rows, Some(&mut cache)), before);
    }

    #[test]
    fn cached_candidates_follow_merges_splits_and_ambiguous_singles() {
        let mut cache = ReviewClusterCache::default();
        let mut rows = Vec::new();
        let check = |rows: &[SourceRow], cache: &mut ReviewClusterCache| {
            assert_eq!(
                batches_with_cache(rows, Some(cache)),
                build_review_batches(rows)
            );
        };
        for (artist, album, track) in [
            ("Orchestra", "Concert", "Overture"),
            ("Orchestra", "Concert", "Finale"),
            ("Orchestras", "", "Overture"),
            ("Orchestra", "Live", "Overture"),
            ("Orchestra", "Live", "Finale"),
            ("Orchestra", "Live", "Encore"),
            ("Ensemble", "Live", "Overture"),
            ("Ensemble", "Live", "Finale"),
            ("Ensemble", "Live", "Encore"),
            ("Ensemble", "", "Overture"),
            ("A", "B", "First"),
        ] {
            aggregate_scrobbles(&mut rows, &[scrobble(artist, album, track, 1)]);
            check(&rows, &mut cache);
        }
        rows.reverse();
        check(&rows, &mut cache);
        rows[2].track = "Other".into();
        check(&rows, &mut cache);
        while !rows.is_empty() {
            rows.pop();
            check(&rows, &mut cache);
        }
    }

    #[test]
    fn prepared_artist_queries_preserve_compatibility() {
        let cases = [
            "",
            "!!!",
            "Artist",
            "Ártist",
            "Artist (live)",
            "Artits",
            "Other Artist",
            "ArtistOther",
            "Δοκιμή",
        ];
        for a in cases {
            for b in cases {
                assert_eq!(
                    ArtistQuery::new(a).matches(&ArtistQuery::new(b)),
                    source_artists_compatible(a, b),
                    "{a} / {b}"
                );
            }
        }
    }

    #[test]
    fn source_artist_compatibility_preserves_word_boundaries() {
        assert!(source_artists_compatible(
            "Sarah Brightman",
            "Sarah Brightman & Steve Barton"
        ));
        assert!(!source_artists_compatible(
            "Sarah Brightman",
            "SarahBrightmanX"
        ));
    }

    #[test]
    fn source_track_support_orients_the_smaller_group_as_source() {
        let rows = vec![
            SourceRow {
                stable_id: source_id("Artist", "Larger", "Live Version"),
                artist: "Artist".into(),
                album: "Larger".into(),
                track: "Live Version".into(),
                variants: Vec::new(),
                play_count: 1,
                earliest: 1,
                latest: 1,
            },
            SourceRow {
                stable_id: source_id("Artist", "Larger", "Live Remix"),
                artist: "Artist".into(),
                album: "Larger".into(),
                track: "Live Remix".into(),
                variants: Vec::new(),
                play_count: 1,
                earliest: 1,
                latest: 1,
            },
            SourceRow {
                stable_id: source_id("Artist", "Smaller", "Live"),
                artist: "Artist".into(),
                album: "Smaller".into(),
                track: "Live".into(),
                variants: Vec::new(),
                play_count: 1,
                earliest: 1,
                latest: 1,
            },
        ];
        let larger = SourceGroup {
            artist: "Artist".into(),
            album: "Larger".into(),
            row_indices: vec![0, 1],
        };
        let smaller = SourceGroup {
            artist: "Artist".into(),
            album: "Smaller".into(),
            row_indices: vec![2],
        };

        assert_eq!(
            source_track_match_count(&larger, &smaller, &ClusterRows::new(&rows)),
            0
        );
    }

    #[test]
    #[ignore = "manual release timing for long typo partners"]
    fn audit_long_typo_words() {
        for len in [1024, 2048, 4096, 8192, 1024 * 1024] {
            let mut rows = Vec::new();
            let word = "ab".repeat(len / 2);
            aggregate_scrobbles(
                &mut rows,
                &[
                    scrobble(&word, "Album", "One", 1),
                    scrobble(&format!("{word}x"), "Album", "Two", 2),
                ],
            );
            let start = std::time::Instant::now();
            let batches = build_review_batches(&rows);
            eprintln!("TYPO {len} {:?}", start.elapsed());
            assert_eq!(batches.len(), 1);
        }
    }

    #[test]
    fn long_singles_only_probe_named_words_in_both_directions() {
        let queries = (0..2000)
            .map(|i| format!("{i:033}"))
            .collect::<HashSet<_>>();
        let short = "a".repeat(32);
        let long = "a".repeat(34);
        let named = HashMap::from([(32, vec![short.as_str()]), (34, vec![long.as_str()])]);
        assert_eq!(
            long_typo_candidates(&named, &queries, 32).count(),
            2 * queries.len()
        );
        assert_eq!(
            long_typo_candidates(&HashMap::new(), &queries, 32).count(),
            0
        );
    }

    #[test]
    fn typo_pairs_match_the_exact_predicate_across_the_length_boundary() {
        let mut words = vec![
            "hello".to_string(),
            "helol".to_string(),
            "helloo".to_string(),
            "holle".to_string(),
        ];
        for n in [29, 30, 31, 32, 100] {
            let prefix = "β".repeat(n);
            for suffix in ["αδ", "δα", "α", "ααδ", "εε"] {
                words.push(format!("{prefix}{suffix}"));
            }
        }
        let groups = words
            .iter()
            .map(|artist| SourceGroup {
                artist: artist.clone(),
                album: "Album".into(),
                row_indices: vec![],
            })
            .collect::<Vec<_>>();
        let pairs = source_typo_availability(&groups, &(0..groups.len()).collect::<Vec<_>>(), &[]);
        for (i, left) in words.iter().enumerate() {
            for right in &words[..i] {
                let linked = pairs
                    .get(left)
                    .zip(pairs.get(right))
                    .is_some_and(|(a, b)| a.iter().any(|key| b.contains(key)));
                assert_eq!(
                    linked,
                    titles_share_contained_words(left, right),
                    "{left} vs {right}"
                );
            }
        }
    }

    #[test]
    fn albumless_typo_can_find_its_only_named_partner() {
        let mut rows = Vec::new();
        aggregate_scrobbles(
            &mut rows,
            &[
                scrobble("Violin", "Album", "Song", 1),
                scrobble("Violins", "", "Song", 2),
            ],
        );
        assert_eq!(build_review_batches(&rows).len(), 1);
    }

    #[test]
    fn typo_partners_are_named_and_use_character_boundaries() {
        let group = |artist: &str, album: &str| SourceGroup {
            artist: artist.to_owned(),
            album: album.to_owned(),
            row_indices: vec![],
        };
        let groups = [
            group("Helios", "Heliso"),
            group("ΑΒΓΔΕΖ", "ΑΒΓΔΕ"),
            group("Violin", "Jazz"),
            group("Violins", ""),
            group("Violi", ""),
            group("Vioiln", ""),
            group("Jazzy", ""),
        ];
        let eligible = source_typo_availability(&groups, &[0, 1, 2], &[]);
        assert_eq!(
            eligible.into_keys().collect::<HashSet<_>>(),
            [
                "helios",
                "heliso",
                "αβγδεζ",
                "αβγδε",
                "violin",
                "violins",
                "violi",
                "vioiln"
            ]
            .map(String::from)
            .into_iter()
            .collect()
        );
    }

    #[test]
    fn source_clustering_bounds_comparisons_for_large_unique_input() {
        const GROUPS: usize = 23_166;
        let rows = (0..GROUPS)
            .map(|index| {
                let unique = format!("key{index:05}key{index:05}");
                SourceRow {
                    stable_id: source_id(
                        &format!("Artist {unique}"),
                        &format!("Album {unique}"),
                        &format!("Track {unique}"),
                    ),
                    artist: format!("Artist {unique}"),
                    album: format!("Album {unique}"),
                    track: format!("Track {unique}"),
                    variants: Vec::new(),
                    play_count: 1,
                    earliest: index as u64,
                    latest: index as u64,
                }
            })
            .collect::<Vec<_>>();

        let (clusters, comparisons, candidate_bucket_visits) =
            source_clusters_with_stats(&rows, None);

        assert_eq!(clusters.len(), GROUPS);
        assert!(comparisons <= GROUPS);
        assert!(candidate_bucket_visits <= GROUPS * 16);
    }

    #[test]
    fn source_batches_attach_only_uniquely_identifying_empty_album_rows() {
        let mut rows = Vec::new();
        aggregate_scrobbles(
            &mut rows,
            &[
                scrobble("Artist", "Named Album", "Unique Song", 1),
                scrobble("Artist", "Other Album", "Shared Song", 2),
                scrobble("Artist", "Second Album", "Shared Song", 3),
                scrobble("Artist", "", "Unique Song", 4),
                scrobble("Artist", "", "Shared Song", 5),
            ],
        );

        let batches = batches_with_rows(&rows);

        assert_eq!(batches.len(), 4);
        let attached = batches
            .iter()
            .find(|(_, rows)| {
                rows.iter()
                    .any(|row| row.album.is_empty() && row.track == "Unique Song")
            })
            .unwrap();
        assert_eq!(attached.0.collection_shaped, Some(true));
        assert_eq!(
            attached.0.representative_album.as_deref(),
            Some("Named Album")
        );
        assert_eq!(attached.0.album_labels, vec!["Named Album"]);
        let residual = batches
            .iter()
            .find(|(_, rows)| {
                rows.iter()
                    .any(|row| row.album.is_empty() && row.track == "Shared Song")
            })
            .unwrap();
        assert_eq!(residual.0.collection_shaped, Some(true));
        assert_eq!(residual.0.representative_album.as_deref(), Some(""));
        assert!(residual.0.album_labels.is_empty());
    }

    #[test]
    fn source_batches_keep_a_literal_singles_album_release_shaped() {
        let mut rows = Vec::new();
        aggregate_scrobbles(&mut rows, &[scrobble("Artist", "Singles", "Song", 1)]);

        let batches = batches_with_rows(&rows);

        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].0.collection_shaped, Some(false));
        assert_eq!(
            batches[0].0.representative_album.as_deref(),
            Some("Singles")
        );
    }

    #[test]
    fn legacy_upgrade_reclusters_only_untouched_batches() {
        let mut rows = Vec::new();
        aggregate_scrobbles(
            &mut rows,
            &[
                scrobble("Protected Artist", "Protected Release", "Keep", 1),
                scrobble("Artist", "Release", "One", 2),
                scrobble("Artist", "Release: Best", "Two", 3),
            ],
        );
        let protected_id = rows[0].stable_id.clone();
        let pending_ids = rows[1..]
            .iter()
            .map(|row| row.stable_id.clone())
            .collect::<Vec<_>>();
        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 100);
        session.phase = ImportPhase::Review;
        session.rows = rows;
        session.batches = vec![
            ImportBatch {
                page: 7,
                source_ids: vec![protected_id.clone()],
                custom: false,
                presentation_name: None,
                collection_shaped: None,
                representative_artist: None,
                representative_album: None,
                album_labels: Vec::new(),
            },
            ImportBatch {
                page: 9,
                source_ids: pending_ids.clone(),
                custom: false,
                presentation_name: None,
                collection_shaped: None,
                representative_artist: None,
                representative_album: None,
                album_labels: Vec::new(),
            },
        ];
        let protected_options = PageOptions {
            selected_track_ids: BTreeSet::from([protected_id.clone()]),
            ..PageOptions::default()
        };
        session
            .page_options
            .insert(batch_options_key(7), protected_options.clone());
        let protected_match = MatchResult {
            source_id: protected_id.clone(),
            search_term: "protected".into(),
            confidence: Some(Confidence::Exact),
            selected_uri: Some("spotify:track:protected".into()),
            candidates: Default::default(),
            track_matches: BTreeMap::new(),
        };
        session
            .matches
            .insert(protected_id.clone(), protected_match.clone());
        let protected_decision = RowDecision {
            status: RowStatus::Done,
        };
        session
            .decisions
            .insert(protected_id.clone(), protected_decision.clone());
        session
            .count_modes
            .insert("spotify:track:protected".into(), CountMode::Overwrite);
        assert!(upgrade_legacy_pending_batches(&mut session, &[]));

        let protected = session
            .batches
            .iter()
            .find(|batch| batch.page == 7)
            .unwrap();
        assert_eq!(protected.source_ids, vec![protected_id.clone()]);
        assert_eq!(protected.collection_shaped, Some(false));
        assert_eq!(
            session.page_options.get(&batch_options_key(7)),
            Some(&protected_options)
        );
        assert_eq!(session.matches.get(&protected_id), Some(&protected_match));
        assert_eq!(
            session.decisions.get(&protected_id),
            Some(&protected_decision)
        );
        assert_eq!(
            session.count_modes.get("spotify:track:protected"),
            Some(&CountMode::Overwrite)
        );

        let upgraded = session
            .batches
            .iter()
            .find(|batch| batch.source_ids.iter().any(|id| id == &pending_ids[0]))
            .unwrap();
        assert_eq!(upgraded.page, 1);
        assert_eq!(
            upgraded.source_ids.iter().collect::<BTreeSet<_>>(),
            pending_ids.iter().collect::<BTreeSet<_>>()
        );
        assert_eq!(upgraded.collection_shaped, Some(true));
        assert_eq!(
            upgraded.representative_album.as_deref(),
            Some("Release: Best")
        );
    }

    #[test]
    fn legacy_upgrade_keeps_row_state_without_freezing_old_batch_boundaries() {
        let mut rows = Vec::new();
        aggregate_scrobbles(
            &mut rows,
            &[
                scrobble("Artist", "Release", "One", 1),
                scrobble("Artist", "Release: Best", "Two", 2),
            ],
        );
        let first_id = rows[0].stable_id.clone();
        let second_id = rows[1].stable_id.clone();
        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 100);
        session.phase = ImportPhase::Review;
        session.rows = rows;
        session.batches = vec![
            ImportBatch {
                page: 7,
                source_ids: vec![first_id.clone()],
                custom: false,
                presentation_name: None,
                collection_shaped: None,
                representative_artist: None,
                representative_album: None,
                album_labels: Vec::new(),
            },
            ImportBatch {
                page: 9,
                source_ids: vec![second_id.clone()],
                custom: false,
                presentation_name: None,
                collection_shaped: None,
                representative_artist: None,
                representative_album: None,
                album_labels: Vec::new(),
            },
        ];
        session.matches.insert(
            first_id.clone(),
            MatchResult {
                source_id: first_id.clone(),
                search_term: "cached".into(),
                confidence: None,
                selected_uri: None,
                candidates: Default::default(),
                track_matches: BTreeMap::new(),
            },
        );

        assert!(upgrade_legacy_pending_batches(&mut session, &[]));

        assert_eq!(session.batches.len(), 1);
        assert_eq!(session.batches[0].page, 1);
        assert_eq!(
            session.batches[0]
                .source_ids
                .iter()
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([&first_id, &second_id])
        );
        assert!(session.matches.contains_key(&first_id));
    }
}
