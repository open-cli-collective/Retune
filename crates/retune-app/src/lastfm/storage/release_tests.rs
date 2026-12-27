use super::*;
use crate::lastfm::review::{model::MatchResult, release_fixture, release_matches};
use std::{collections::BTreeMap, sync::Arc};

fn shared_session(count: usize) -> LastFmImportSessionV2 {
    let (mut session, candidates) = release_fixture(count);
    session.matches = release_matches("Release", &session.rows, "query".into(), candidates)
        .into_iter()
        .map(|m| (m.source_id.clone(), m))
        .collect();
    session
}

#[test]
fn compact_transaction_replays_and_old_checkpoints_still_load() {
    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    let session = shared_session(6);
    let mut legacy = serde_json::to_value(&session).unwrap();
    assert!(
        serde_json::from_value::<BTreeMap<String, MatchResult>>(legacy["matches"].clone()).is_err()
    );
    legacy["matches"] = serde_json::to_value(&session.matches).unwrap();
    std::fs::write(&store.path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let restored = store.load().unwrap().unwrap();
    assert_eq!(session, restored);
    assert!(Arc::ptr_eq(
        &restored.matches["row-0"].candidates,
        &restored.matches["row-1"].candidates
    ));
    let transaction = ReviewTransaction::new(
        Some(restored),
        PersistedLastFmMappings {
            version: LASTFM_MAPPINGS_VERSION,
            ..Default::default()
        },
    );
    let journal = ReviewTransactionStore::new(dir.path());
    journal.save(&transaction).unwrap();
    let replay = journal
        .recover(
            &store,
            &IncrementalStore::new(dir.path()),
            &MappingsStore::new(dir.path()),
        )
        .unwrap()
        .unwrap();
    assert_eq!(replay.session, transaction.session);
    let mut loaded = store.load().unwrap().unwrap();
    assert_eq!(loaded, session);
    loaded
        .matches
        .get_mut("row-0")
        .unwrap()
        .candidates_mut()
        .clear();
    assert_eq!(loaded.matches["row-1"], session.matches["row-1"]);
}

#[test]
fn broken_references_and_ambiguous_records_fail_closed() {
    let json = serde_json::to_value(shared_session(5)).unwrap();
    let read = |value| serde_json::from_value::<LastFmImportSessionV2>(value);
    for (index, owner) in [(0usize, 1), (1, 999), (2, 1)] {
        let mut bad = json.clone();
        bad["matches"][0]["sharedV1"][index][0] = serde_json::json!(owner);
        assert!(read(bad).is_err());
    }
    for key in ["sourceId", "candidates"] {
        let mut bad = json.clone();
        let rows = &mut bad["matches"][0]["sharedV1"];
        rows[1][1][key] = rows[0][1][key].clone();
        assert!(read(bad).is_err());
    }
    let mut positional = json.clone();
    positional["matches"] = serde_json::json!([[[]]]);
    assert!(read(positional.clone()).is_err());
    assert!(checkpoint::decode(&serde_json::to_vec(&positional).unwrap()).is_err());
    let mut unknown = json;
    unknown["matches"][0]["sharedV2"] = serde_json::json!([]);
    assert!(read(unknown).is_err());
}

#[test]
fn sparse_matches_keep_the_parallel_map_shape() {
    let mut session = shared_session(12);
    for row in session.matches.values_mut().skip(2) {
        row.candidates_mut().clear();
    }
    assert!(serde_json::to_value(&session).unwrap()["matches"].is_object());
}

/// An import with matches in both the layout and the journal.
fn with_journal(store: &ImportSessionStore) -> LastFmImportSessionV2 {
    let mut session = shared_session(16);
    let template = session.matches["row-0"].clone();
    for n in 16..256 {
        let mut row = session.rows[0].clone();
        row.stable_id = format!("row-{n}");
        let mut result = template.clone();
        result.source_id = row.stable_id.clone();
        session.batches[0].source_ids.push(row.stable_id.clone());
        session.matches.insert(row.stable_id.clone(), result);
        session.rows.push(row);
    }
    store.save(&session).unwrap();
    assert!(store.save_matches(&session, &session.matches).unwrap());
    let mut updates = session
        .matches
        .iter()
        .take(3)
        .map(|(id, m)| (id.clone(), m.clone()))
        .collect::<BTreeMap<_, _>>();
    for m in updates.values_mut() {
        m.search_term = "pending".into();
    }
    assert!(store.save_matches(&session, &updates).unwrap());
    session.matches.extend(updates);
    assert_eq!(store.load().unwrap().unwrap(), session);
    session
}

#[test]
fn compacted_and_pending_edits_only_reference_their_own_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    with_journal(&store);
    let path = store.match_journal_path();
    let mut tail: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    tail["results"]["sharedV1"][1][0] = 200.into();
    std::fs::write(&path, serde_json::to_vec(&tail).unwrap()).unwrap();
    let mut problems = Vec::new();
    assert!(store.load_reporting(&mut problems).unwrap().is_some());
    assert_eq!(problems.len(), 1);
    assert!(!path.exists());
    assert!(store.layout_path().exists(), "its matches are still good");
}

#[test]
fn a_bad_journal_costs_only_itself_when_the_import_needs_a_repair_too() {
    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    let expected = with_journal(&store);
    // The base has no matches, so all of them are from the layout.
    let mut base: serde_json::Value =
        serde_json::from_slice(&std::fs::read(store.path()).unwrap()).unwrap();
    base["matches"] = serde_json::json!({});
    base["decisions"]["row-0"] = 7.into();
    let tag = base["reviewCheckpoint"].as_str().unwrap().to_owned();
    base.as_object_mut().unwrap().remove("reviewCheckpoint");
    let rest = serde_json::to_string(&base).unwrap();
    let tagged = format!("{{\"reviewCheckpoint\":\"{tag}\",{}", &rest[1..]);
    std::fs::write(store.path(), tagged).unwrap();
    std::fs::write(store.match_journal_path(), "{").unwrap();
    for _ in 0..2 {
        // The second time it comes from the repaired file.
        let loaded = store.load().unwrap().unwrap();
        assert!(loaded.matches.keys().eq(expected.matches.keys()));
        assert!(!store.match_journal_path().exists());
    }
}

#[test]
fn a_bad_layout_does_not_cost_the_journal() {
    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    with_journal(&store);
    std::fs::write(store.layout_path(), "{").unwrap();
    assert!(store.load().unwrap().is_some());
    assert!(!store.layout_path().exists());
    assert!(store.match_journal_path().exists());
}

#[test]
fn edits_that_cannot_be_read_stop_the_load_and_stay() {
    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    let session = with_journal(&store);
    for unread in [store.layout_path(), store.match_journal_path()] {
        // Reading a folder fails, as a broken disk does.
        let kept = std::fs::read(&unread).unwrap();
        std::fs::remove_file(&unread).unwrap();
        std::fs::create_dir(&unread).unwrap();
        store.load().unwrap_err();
        assert!(store.layout_path().exists());
        assert!(store.match_journal_path().exists());
        std::fs::remove_dir(&unread).unwrap();
        std::fs::write(&unread, kept).unwrap();
        assert_eq!(store.load().unwrap().unwrap(), session);
    }
}

#[test]
#[ignore = "sparse release audit"]
fn audit_sparse_storage() {
    let (mut session, candidates) = release_fixture(12);
    session.matches = release_matches("Release", &session.rows, "query".into(), candidates)
        .into_iter()
        .map(|m| (m.source_id.clone(), m))
        .collect();
    let mut single = session.matches["row-0"].clone();
    single.candidates_mut().truncate(1);
    single.candidates_mut()[0].uri = "spotify:track:solo".into();
    for n in 0..12000 {
        let mut m = single.clone();
        m.source_id = format!("single-{n}");
        session.matches.insert(m.source_id.clone(), m);
    }
    for legacy in [false, true] {
        if legacy {
            for m in session.matches.values_mut() {
                m.candidates_mut();
            }
        }
        let bytes = serde_json::to_vec(&session).unwrap();
        let mut elapsed = vec![];
        for _ in 0..7 {
            let start = std::time::Instant::now();
            let decoded = crate::lastfm::storage::checkpoint::decode(&bytes).unwrap();
            elapsed.push(start.elapsed());
            assert_eq!(decoded.matches.len(), session.matches.len());
        }
        elapsed.sort();
        eprintln!(
            "median legacy={legacy} bytes={} decode={:?}",
            bytes.len(),
            elapsed[3]
        );
    }
}

#[test]
#[ignore = "durable release storage audit"]
fn audit_release_storage() {
    use std::time::Instant;
    for (count, editions, batches) in [(12, 3, 1), (30, 10, 1), (30, 10, 10)] {
        let dir = tempfile::tempdir().unwrap();
        let store = ImportSessionStore::new(dir.path());
        let (mut session, mut candidates) = release_fixture(count);
        candidates.truncate(editions);
        let template = session.rows.clone();
        session.rows.clear();
        for i in 0..batches {
            let mut rows = template.clone();
            for row in &mut rows {
                row.stable_id = format!("{i}-{}", row.stable_id);
                row.album = format!("Release {i}");
            }
            let mut batch = session.batches[0].clone();
            batch.page = i + 1;
            batch.source_ids = rows.iter().map(|r| r.stable_id.clone()).collect();
            batch.representative_album = Some(rows[0].album.clone());
            let results =
                release_matches(&rows[0].album, &rows, "query".into(), candidates.clone());
            session
                .matches
                .extend(results.into_iter().map(|m| (m.source_id.clone(), m)));
            session.rows.extend(rows);
            if i == 0 {
                session.batches.clear();
            }
            session.batches.push(batch);
        }
        let mut times = [vec![], vec![], vec![], vec![]];
        let mut sizes = (0, 0);
        let updates = session
            .matches
            .iter()
            .map(|(id, m)| {
                let mut next = m.clone();
                next.search_term = "edit".into();
                (id.clone(), next)
            })
            .collect::<BTreeMap<_, _>>();
        for _ in 0..11 {
            let start = Instant::now();
            store.save(&session).unwrap();
            times[0].push(start.elapsed());
            let start = Instant::now();
            let restored = store.load().unwrap().unwrap();
            times[1].push(start.elapsed());
            assert_eq!(restored, session);
            drop(restored);
            let start = Instant::now();
            assert!(store.save_matches(&session, &updates).unwrap());
            times[2].push(start.elapsed());
            let start = Instant::now();
            let restored = store.load().unwrap().unwrap();
            times[3].push(start.elapsed());
            assert_eq!(restored.matches, updates);
            sizes = (
                std::fs::metadata(dir.path().join("lastfm-import.json"))
                    .unwrap()
                    .len(),
                std::fs::metadata(store.layout_path()).unwrap().len(),
            );
        }
        eprintln!(
            "median {count}x{editions}x{batches} {:?} bytes {sizes:?}",
            times.map(|mut t| {
                t.sort();
                t[5]
            })
        );
    }
}
