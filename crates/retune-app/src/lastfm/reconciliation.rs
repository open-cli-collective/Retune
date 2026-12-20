//! Incremental Last.fm play attribution and unresolved review rows.
use super::review::{
    add_variant,
    model::{LastFmImportSessionV2, LastFmMappings, ParsedScrobble, SourceRow},
    normalize_for_match, source_album_key, source_id, ReviewClusterCache,
};
use retune_core::model::Library;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrobbleMetadata {
    pub artist: String,
    pub album: String,
    pub track: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptedScrobbleReceipt {
    pub corrected: ScrobbleMetadata,
    pub submitted: ScrobbleMetadata,
    pub timestamp: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalScrobble {
    pub artist: String,
    pub album: String,
    pub track: String,
    pub timestamp: u64,
    #[serde(default)]
    pub submitted: Option<ScrobbleMetadata>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReconciliationResult {
    pub increments: BTreeMap<String, u64>,
    pub latest: BTreeMap<String, u64>,
    pub unresolved: Vec<ExternalScrobble>,
    pub consumed_receipts: Vec<AcceptedScrobbleReceipt>,
}
fn metadata_matches_event(metadata: &ScrobbleMetadata, event: &ExternalScrobble) -> bool {
    let matches = |candidate: &ScrobbleMetadata| {
        normalize_for_match(&metadata.artist) == normalize_for_match(&candidate.artist)
            && normalize_for_match(&metadata.album) == normalize_for_match(&candidate.album)
            && normalize_for_match(&metadata.track) == normalize_for_match(&candidate.track)
    };
    matches(&ScrobbleMetadata {
        artist: event.artist.clone(),
        album: event.album.clone(),
        track: event.track.clone(),
    }) || event.submitted.as_ref().is_some_and(matches)
}

fn mapped_target(event: &ExternalScrobble, mappings: &LastFmMappings) -> Option<Option<String>> {
    let track_key = source_id(&event.artist, &event.album, &event.track);
    if mappings
        .ignored_albums
        .contains(&source_album_key(&event.artist, &event.album))
        || mappings
            .ignored_artists
            .contains(&normalize_for_match(&event.artist))
    {
        return Some(None);
    }
    if let Some(uri) = mappings.track_mappings.get(&track_key) {
        return Some(Some(uri.clone()));
    }
    mappings
        .album_mappings
        .get(&source_album_key(&event.artist, &event.album))
        .and_then(|mapping| {
            mapping
                .track_uris_by_name
                .get(&normalize_for_match(&event.track))
                .cloned()
        })
        .map(Some)
}

pub fn reconcile_incremental(
    events: &[ExternalScrobble],
    receipts: &[AcceptedScrobbleReceipt],
    mappings: &LastFmMappings,
    available_library_uris: &BTreeSet<String>,
    from: u64,
    to: u64,
) -> ReconciliationResult {
    let mut result = ReconciliationResult::default();
    let mut consumed = vec![false; receipts.len()];
    for event in events
        .iter()
        .filter(|event| event.timestamp >= from && event.timestamp < to)
    {
        if let Some(index) = receipts.iter().enumerate().find_map(|(index, receipt)| {
            (!consumed[index]
                && receipt.timestamp == event.timestamp
                && (metadata_matches_event(&receipt.corrected, event)
                    || metadata_matches_event(&receipt.submitted, event)))
            .then_some(index)
        }) {
            consumed[index] = true;
            result.consumed_receipts.push(receipts[index].clone());
            continue;
        }
        let Some(target) = mapped_target(event, mappings) else {
            result.unresolved.push(event.clone());
            continue;
        };
        let Some(target) = target else {
            continue;
        };
        if !available_library_uris.contains(&target) {
            result.unresolved.push(event.clone());
            continue;
        }
        result
            .increments
            .entry(target.clone())
            .and_modify(|count| *count = count.saturating_add(1))
            .or_insert(1);
        result
            .latest
            .entry(target)
            .and_modify(|latest| *latest = (*latest).max(event.timestamp))
            .or_insert(event.timestamp);
    }
    result
}

pub fn apply_incremental_updates(
    library: &mut Library,
    increments: &BTreeMap<String, u64>,
    latest: &BTreeMap<String, u64>,
) {
    for (uri, increment) in increments {
        library.merge_history_additive(uri, *increment, None, latest.get(uri).copied());
    }
}

fn incremental_source_id(source_key: &str) -> String {
    format!("incremental:{source_key}")
}

pub fn aggregate_incremental_scrobbles(
    rows: &mut Vec<SourceRow>,
    source_keys: &mut BTreeMap<String, String>,
    scrobbles: &[ExternalScrobble],
) {
    let mut row_indices = rows
        .iter()
        .enumerate()
        .filter_map(|(index, row)| {
            source_keys
                .get(&row.stable_id)
                .map(|source_key| (source_key.clone(), index))
        })
        .collect::<HashMap<_, _>>();
    for scrobble in scrobbles {
        let source_key = source_id(&scrobble.artist, &scrobble.album, &scrobble.track);
        let stable_id = incremental_source_id(&source_key);
        let index = if let Some(index) = row_indices.get(&source_key).copied() {
            index
        } else {
            let index = rows.len();
            rows.push(SourceRow {
                stable_id: stable_id.clone(),
                artist: scrobble.artist.clone(),
                album: scrobble.album.clone(),
                track: scrobble.track.clone(),
                variants: Vec::new(),
                play_count: 0,
                earliest: scrobble.timestamp,
                latest: scrobble.timestamp,
            });
            source_keys.insert(stable_id, source_key.clone());
            row_indices.insert(source_key, index);
            index
        };
        add_variant(
            &mut rows[index],
            &ParsedScrobble {
                artist: scrobble.artist.clone(),
                album: scrobble.album.clone(),
                track: scrobble.track.clone(),
                timestamp: scrobble.timestamp,
            },
        );
    }
}

/// The committed backlog is the durable source of repeat counts, timestamps
/// and spelling variants. Structural edits still require a session checkpoint.
pub struct ReviewBacklog {
    rows: Vec<SourceRow>,
    keys: BTreeMap<String, String>,
}

impl ReviewBacklog {
    pub fn aggregate(events: &[ExternalScrobble]) -> Self {
        let mut rows = Vec::new();
        let mut keys = BTreeMap::new();
        aggregate_incremental_scrobbles(&mut rows, &mut keys, events);
        Self { rows, keys }
    }

    pub fn matches(&self, session: &LastFmImportSessionV2) -> bool {
        self.keys == session.incremental_source_keys
            && (self.keys.is_empty()
                || session
                    .rows
                    .iter()
                    .filter(|row| self.keys.contains_key(&row.stable_id))
                    .eq(self.rows.iter()))
    }

    /// On failure neither the session nor the incoming rows have changed.
    pub fn refresh(mut self, session: &mut LastFmImportSessionV2) -> Result<(), Self> {
        if self.keys == session.incremental_source_keys
            && refresh_play_totals(session, &mut self.rows)
        {
            Ok(())
        } else {
            Err(self)
        }
    }

    pub fn replace(self, session: &mut LastFmImportSessionV2) {
        replace_rows(session, self.rows, self.keys, None);
    }

    pub fn replace_cached(
        self,
        session: &mut LastFmImportSessionV2,
        cache: &mut ReviewClusterCache,
    ) {
        replace_rows(session, self.rows, self.keys, Some(cache));
    }
}

pub fn rebuild_backlog(session: &mut LastFmImportSessionV2, backlog: &[ExternalScrobble]) {
    if let Err(projection) = ReviewBacklog::aggregate(backlog).refresh(session) {
        projection.replace(session);
    }
}

/// Membership depends on the ordered source labels, never the play totals.
/// Only the representative of a merged release can change on a repeat play.
fn refresh_play_totals(session: &mut LastFmImportSessionV2, updated: &mut Vec<SourceRow>) -> bool {
    let Some(labels) = updated_labels(session, updated) else {
        return false;
    };
    let start = session.rows.len() - updated.len();
    for (index, artist, album) in labels {
        session.batches[index].representative_artist = Some(artist);
        session.batches[index].representative_album = Some(album);
    }
    session.rows.truncate(start);
    session.rows.append(updated);
    true
}

fn updated_labels(
    session: &LastFmImportSessionV2,
    updated: &[SourceRow],
) -> Option<Vec<(usize, String, String)>> {
    let start = session.rows.len().checked_sub(updated.len())?;
    if updated.is_empty()
        || updated.len() != session.incremental_source_keys.len()
        || session.rows[start..]
            .iter()
            .zip(updated.iter())
            .any(|(old, new)| {
                old.stable_id != new.stable_id
                    || old.artist != new.artist
                    || old.album != new.album
                    || old.track != new.track
            })
    {
        return None;
    }

    // Reject incomplete or legacy membership before touching the live rows.
    let mut positions = session
        .rows
        .iter()
        .enumerate()
        .map(|(i, row)| (row.stable_id.as_str(), i))
        .collect::<HashMap<_, _>>();
    if positions.len() != session.rows.len() {
        return None;
    }
    let mut indices = Vec::new();
    let mut labels = Vec::new();
    for (index, batch) in session.batches.iter().enumerate() {
        if batch.page == 0
            || batch.source_ids.is_empty()
            || batch.collection_shaped.is_none()
            || batch.representative_album.is_none()
            || batch.representative_artist.is_none()
        {
            return None;
        }
        indices.clear();
        let mut changed = false;
        for id in &batch.source_ids {
            let i = positions.remove(id.as_str())?;
            indices.push(i);
            if i >= start && session.rows[i].play_count != updated[i - start].play_count {
                changed = true;
            }
        }
        if changed && !batch.custom && batch.collection_shaped == Some(true) {
            let (artist, album) = super::review::representative_label(indices.iter().map(|&i| {
                if i < start {
                    &session.rows[i]
                } else {
                    &updated[i - start]
                }
            }));
            labels.push((index, artist.to_owned(), album.to_owned()));
        }
    }
    if !positions.is_empty() {
        return None;
    }
    Some(labels)
}

struct ParkedSource {
    artist: String,
    album: String,
    track: String,
    done: bool,
}

/// Enough information to refresh the closed importer's summary. The actual
/// rows and automatic labels are reconstructed on demand from the sync file.
pub struct ParkedReview {
    sources: Vec<ParkedSource>,
    historical_matches: u64,
}

impl ParkedReview {
    pub fn capture(session: &LastFmImportSessionV2, matched: u64) -> Option<Self> {
        use super::review::model::RowStatus;
        let count = session.incremental_source_keys.len();
        let start = session.rows.len().checked_sub(count)?;
        let rows = &session.rows[start..];
        // A very large backlog should not keep the review resident by proxy.
        let bytes = count * std::mem::size_of::<ParkedSource>();
        if bytes
            + rows
                .iter()
                .map(|row| row.artist.len() + row.album.len() + row.track.len())
                .sum::<usize>()
            > 1024 * 1024
        {
            return None;
        }
        if count > 0 {
            updated_labels(session, rows)?;
        }
        let mut historical_matches = matched;
        let mut sources = Vec::with_capacity(count);
        for row in rows {
            let key = source_id(&row.artist, &row.album, &row.track);
            if session.incremental_source_keys.get(&row.stable_id) != Some(&key)
                || row.stable_id != incremental_source_id(&key)
            {
                return None;
            }
            let done = session
                .decisions
                .get(&row.stable_id)
                .is_some_and(|d| d.status == RowStatus::Done);
            if done {
                historical_matches = historical_matches.checked_sub(row.play_count)?;
            }
            sources.push(ParkedSource {
                artist: row.artist.clone(),
                album: row.album.clone(),
                track: row.track.clone(),
                done,
            });
        }
        Some(Self {
            sources,
            historical_matches,
        })
    }

    pub fn matched_plays(&self, backlog: &ReviewBacklog) -> Option<u64> {
        if self.sources.len() != backlog.rows.len() {
            return None;
        }
        let mut total = self.historical_matches;
        for (source, row) in self.sources.iter().zip(&backlog.rows) {
            if source.artist != row.artist || source.album != row.album || source.track != row.track
            {
                return None;
            }
            if source.done {
                total = total.checked_add(row.play_count)?;
            }
        }
        Some(total)
    }
}

fn replace_rows(
    session: &mut LastFmImportSessionV2,
    rows: Vec<SourceRow>,
    keys: BTreeMap<String, String>,
    cache: Option<&mut ReviewClusterCache>,
) {
    use super::review::{batches_preserving_names, model::ImportPhase};
    let existing_incremental_keys = std::mem::take(&mut session.incremental_source_keys);
    session
        .rows
        .retain(|row| !existing_incremental_keys.contains_key(&row.stable_id));

    session.rows.extend(rows);
    session.incremental_source_keys = keys;
    let row_ids = session
        .rows
        .iter()
        .map(|row| row.stable_id.as_str())
        .collect::<BTreeSet<_>>();
    session
        .decisions
        .retain(|id, _| row_ids.contains(id.as_str()));
    session
        .matches
        .retain(|id, _| row_ids.contains(id.as_str()));
    session
        .archived_source_ids
        .retain(|id| row_ids.contains(id.as_str()));
    let previous_batches = std::mem::take(&mut session.batches);
    let mut custom_batches = previous_batches
        .iter()
        .filter(|batch| batch.custom)
        .cloned()
        .collect::<Vec<_>>();
    for batch in &mut custom_batches {
        batch
            .source_ids
            .retain(|source_id| row_ids.contains(source_id.as_str()));
    }
    custom_batches.retain(|batch| !batch.source_ids.is_empty());
    let custom_source_ids = custom_batches
        .iter()
        .flat_map(|batch| batch.source_ids.iter().cloned())
        .collect::<BTreeSet<_>>();
    let regular_rows = session
        .rows
        .iter()
        .filter(|row| !custom_source_ids.contains(&row.stable_id))
        .cloned()
        .collect::<Vec<_>>();
    let reserved_pages = custom_batches
        .iter()
        .map(|batch| batch.page)
        .collect::<BTreeSet<_>>();
    let mut next_page = 1;
    let mut next_batches = batches_preserving_names(&regular_rows, &previous_batches, cache);
    for batch in &mut next_batches {
        while reserved_pages.contains(&next_page) {
            next_page += 1;
        }
        batch.page = next_page;
        next_page += 1;
    }
    next_batches.extend(custom_batches);
    next_batches.sort_by_key(|batch| batch.page);
    for batch in &next_batches {
        if batch
            .source_ids
            .iter()
            .any(|id| !session.archived_source_ids.contains(id))
        {
            for id in &batch.source_ids {
                session.archived_source_ids.remove(id);
            }
        }
    }
    session.page_options.retain(|key, _| {
        let Some(batch_id) = key
            .strip_prefix("batch:")
            .and_then(|value| value.parse::<u32>().ok())
        else {
            return true;
        };
        let previous = previous_batches.iter().find(|batch| batch.page == batch_id);
        let next = next_batches.iter().find(|batch| batch.page == batch_id);
        previous
            .zip(next)
            .is_some_and(|(previous, next)| previous.source_ids == next.source_ids)
    });
    session.collection_album_matches.retain(|batch_id, _| {
        let Some(previous) = previous_batches
            .iter()
            .find(|batch| batch.page == *batch_id)
        else {
            return false;
        };
        next_batches
            .iter()
            .find(|batch| batch.page == *batch_id)
            .is_some_and(|next| next.source_ids == previous.source_ids)
    });
    session.batches = next_batches;
    session.phase = if session.rows.is_empty() {
        ImportPhase::Done
    } else {
        ImportPhase::Review
    };
}

/// Scrobbles carry the start time, but players usually submit them later.
/// Keep a short open tail so polling mid-song does not seal its start time.
pub const POLL_SECONDS: u64 = 300;
pub fn settled_through(now: u64) -> u64 {
    now.saturating_sub(600)
}

#[test]
fn a_play_submitted_after_the_next_poll_remains_in_the_following_window() {
    let start = 1000;
    let first = settled_through(start + 30);
    let second = settled_through(start + 30 + POLL_SECONDS);
    let third = settled_through(start + 30 + POLL_SECONDS * 2);
    assert!(!(first..second).contains(&start));
    assert!((second..third).contains(&start));
    assert_eq!(settled_through(30), 0);
}

#[test]
#[ignore = "release benchmark with RETUNE_APPLY_FIXTURE pointing at a copied session"]
fn audit_cluster_changes() {
    use super::review::model::LastFmImportSessionV2;
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut session: LastFmImportSessionV2 = serde_json::from_slice(
        &std::fs::read(std::env::var("RETUNE_APPLY_FIXTURE").unwrap()).unwrap(),
    )
    .unwrap();
    let play = |i: u64| ExternalScrobble {
        artist: "Artist".into(),
        album: "Album".into(),
        track: format!("Song {}", i % 400),
        timestamp: i + 1,
        submitted: None,
    };
    let mut backlog = (0..800).map(play).collect::<Vec<_>>();
    let mut cache = ReviewClusterCache::default();
    for change in ["replace", "repeat", "new title", "new album"] {
        match change {
            "repeat" => backlog.push(play(800)),
            "new album" => backlog.push(ExternalScrobble {
                album: "Different Album".into(),
                ..play(803)
            }),
            "new title" => backlog.push(ExternalScrobble {
                track: "New title".into(),
                ..play(801)
            }),
            _ => {}
        }
        let mut rebuilt = session.clone();
        let start = std::time::Instant::now();
        if let Err(p) = ReviewBacklog::aggregate(&backlog).refresh(&mut session) {
            p.replace_cached(&mut session, &mut cache);
        }
        let elapsed = start.elapsed();
        ReviewBacklog::aggregate(&backlog).replace(&mut rebuilt);
        assert!(rebuilt == session, "{change} differs from full rebuild");
        let mut hash = DefaultHasher::new();
        serde_json::to_vec(&session).unwrap().hash(&mut hash);
        eprintln!(
            "CLUSTER {change} {elapsed:?} rows={} batches={} digest={}",
            session.rows.len(),
            session.batches.len(),
            hash.finish()
        );
    }
}

#[test]
fn repeats_match_full_reclustering_when_the_representative_changes() {
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 1);
    let play = |album: &str| ExternalScrobble {
        artist: "Artist".into(),
        album: album.into(),
        track: "Theme".into(),
        timestamp: 1,
        submitted: None,
    };
    let mut events = vec![play("Greatest Hits"), play("Greatest Hits Live"), play("")];
    rebuild_backlog(&mut session, &events);
    assert_eq!(session.batches.len(), 1);
    session.batches[0].presentation_name = Some("Keep me".into());
    assert_eq!(
        session.batches[0].representative_album.as_deref(),
        Some("Greatest Hits Live")
    );
    events.extend([play("Greatest Hits"), play(""), play("")]);
    let mut full = session.clone();
    let mut rows = Vec::new();
    let mut keys = BTreeMap::new();
    aggregate_incremental_scrobbles(&mut rows, &mut keys, &events);
    replace_rows(&mut full, rows.clone(), keys, None);
    assert!(refresh_play_totals(&mut session, &mut rows));
    assert_eq!(session, full);
    assert_eq!(
        session.batches[0].representative_album.as_deref(),
        Some("Greatest Hits")
    );
}

#[test]
fn repeat_refresh_preserves_custom_labels_and_falls_back_on_changed_inputs() {
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 1);
    let play = ExternalScrobble {
        artist: "Artist".into(),
        album: "Album".into(),
        track: "Song".into(),
        timestamp: 1,
        submitted: None,
    };
    rebuild_backlog(&mut session, std::slice::from_ref(&play));
    session.batches[0].custom = true;
    session.batches[0].collection_shaped = Some(true);
    session.batches[0].representative_artist = Some("Various Artists".into());
    let before = session.batches.clone();
    rebuild_backlog(&mut session, &[play.clone(), play]);
    assert_eq!(session.batches, before);
    assert_eq!(session.rows[0].play_count, 2);
    let mut rows = session.rows.clone();
    rows[0].track = "SONG".into();
    assert!(!refresh_play_totals(&mut session, &mut rows));
    session.batches[0].source_ids.clear();
    let mut rows = session.rows.clone();
    assert!(!refresh_play_totals(&mut session, &mut rows));
}
