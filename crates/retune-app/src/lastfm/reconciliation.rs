//! Incremental Last.fm play attribution and unresolved review rows.
use super::review::{
    add_variant,
    model::{LastFmMappings, ParsedScrobble, SourceRow},
    normalize_for_match, source_album_key, source_id,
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

/// Compare the entire derived projection, including timestamps and spelling
/// variants. A crash between the checkpoint and review writes may leave old rows.
pub fn backlog_matches_review(
    session: &super::review::model::LastFmImportSessionV2,
    backlog: &[ExternalScrobble],
) -> bool {
    if backlog.is_empty() {
        return session.incremental_source_keys.is_empty();
    }
    let mut rows = Vec::new();
    let mut keys = BTreeMap::new();
    aggregate_incremental_scrobbles(&mut rows, &mut keys, backlog);
    keys == session.incremental_source_keys
        && session
            .rows
            .iter()
            .filter(|row| keys.contains_key(&row.stable_id))
            .eq(rows.iter())
}

/// Preserve manual groups and choices when unresolved plays actually change.
pub fn rebuild_backlog(
    session: &mut super::review::model::LastFmImportSessionV2,
    backlog: &[ExternalScrobble],
) {
    use super::review::{build_review_batches_preserving_names, model::ImportPhase};
    let existing_incremental_keys = std::mem::take(&mut session.incremental_source_keys);
    session
        .rows
        .retain(|row| !existing_incremental_keys.contains_key(&row.stable_id));

    aggregate_incremental_scrobbles(
        &mut session.rows,
        &mut session.incremental_source_keys,
        backlog,
    );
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
    let mut next_batches = build_review_batches_preserving_names(&regular_rows, &previous_batches);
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
    for change in ["replace", "repeat", "new title"] {
        match change {
            "repeat" => backlog.push(play(800)),
            "new title" => backlog.push(ExternalScrobble {
                track: "New title".into(),
                ..play(801)
            }),
            _ => {}
        }
        let start = std::time::Instant::now();
        rebuild_backlog(&mut session, &backlog);
        let elapsed = start.elapsed();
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
