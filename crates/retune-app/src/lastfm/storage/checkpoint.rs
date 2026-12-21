//! Parallel decoding of the existing compact V2 checkpoint. Splits are
//! hints only. Serde validates every section and any miss retries the normal
//! whole-document decoder, which owns compatibility and error reporting.
use crate::lastfm::review::model::{LastFmImportSessionV2, MatchResult};
use std::{collections::BTreeMap, thread};

pub fn decode(bytes: &[u8]) -> serde_json::Result<LastFmImportSessionV2> {
    if bytes.len() >= 8 * 1024 * 1024 && thread::available_parallelism().is_ok_and(|n| n.get() >= 4)
    {
        if let Some(session) = parallel(bytes) {
            return Ok(session);
        }
    }
    serde_json::from_slice(bytes)
}

fn parallel(bytes: &[u8]) -> Option<LastFmImportSessionV2> {
    let text = std::str::from_utf8(bytes).ok()?;
    let (head, rest) = text.split_once(r#","batches":"#)?;
    // The cut must be at the root, including when unknown fields are present.
    if head.len() > 64 * 1024 || !head.starts_with('{') {
        return None;
    }
    serde_json::from_str::<serde::de::IgnoredAny>(&format!("{head}}}")).ok()?;
    let (batches, rest) = rest.split_once(r#","rows":"#)?;
    let (rows, rest) = rest.split_once(r#","matches":"#)?;
    let (matches, tail) = rest.rsplit_once(r#","decisions":"#)?;
    let matches = matches.strip_prefix('{')?.strip_suffix('}')?;
    // Bound the temporary shell even for unusual field distributions.
    if tail.len() > 8 * 1024 * 1024 {
        return None;
    }
    let shell = format!(r#"{head},"batches":[],"rows":[],"matches":{{}},"decisions":{tail}"#);
    let mut session: LastFmImportSessionV2 = serde_json::from_str(&shell).ok()?;

    // Require enough match entries to divide work before starting any threads.
    let mut rest = matches;
    let mut parts = Vec::new();
    for remaining in (2..=3).rev() {
        let mid = rest.floor_char_boundary(rest.len() / remaining);
        let key = mid + rest[mid..].find(r#"":{"sourceId":"#)?;
        let end = rest[..key].rfind(r#"},""#)? + 1;
        parts.push(&rest[..end]);
        rest = &rest[end + 1..];
    }
    thread::scope(|scope| {
        let batches = thread::Builder::new()
            .spawn_scoped(scope, || serde_json::from_str(batches))
            .ok()?;
        let rows = thread::Builder::new()
            .spawn_scoped(scope, || serde_json::from_str(rows))
            .ok()?;
        let mut workers = Vec::new();
        for part in parts {
            workers.push(
                thread::Builder::new()
                    .spawn_scoped(scope, move || decode_matches(part))
                    .ok()?,
            );
        }
        let last = decode_matches(rest)?;
        session.batches = batches.join().ok()?.ok()?;
        session.rows = rows.join().ok()?.ok()?;
        for worker in workers {
            session.matches.append(&mut worker.join().ok()??);
        }
        session.matches.extend(last);
        Some(session)
    })
}

fn decode_matches(part: &str) -> Option<BTreeMap<String, MatchResult>> {
    // Each shard starts at a key and ends after a value. Decode both
    // directly from the original buffer instead of copying a map per worker.
    let mut results = BTreeMap::new();
    let mut rest = part;
    loop {
        let mut keys = serde_json::Deserializer::from_str(rest).into_iter::<String>();
        let key = keys.next()?.ok()?;
        rest = rest[keys.byte_offset()..].strip_prefix(':')?;
        let mut values = serde_json::Deserializer::from_str(rest).into_iter::<MatchResult>();
        let value = values.next()?.ok()?;
        results.insert(key, value);
        rest = &rest[values.byte_offset()..];
        if rest.is_empty() {
            return Some(results);
        }
        rest = rest.strip_prefix(',')?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> LastFmImportSessionV2 {
        let mut s = LastFmImportSessionV2::new("user".into(), "spotify".into(), 42);
        for i in 0..40 {
            let key = format!("artist-{i}-音楽");
            let result = MatchResult {
                source_id: key.clone(),
                search_term: r#"Αθήνα },"test":{"sourceId": "ä" "#.into(),
                selected_uri: None,
                confidence: None,
                candidates: Default::default(),
                track_matches: BTreeMap::new(),
            };
            s.matches.insert(key, result);
        }
        s
    }

    #[test]
    fn match_chunks_require_complete_entries_and_separators() {
        let session = fixture();
        let map = serde_json::to_string(&session.matches).unwrap();
        let entries = &map[1..map.len() - 1];
        assert_eq!(decode_matches(entries).unwrap(), session.matches);
        assert!(decode_matches(&format!("{entries},")).is_none());
        assert!(decode_matches(&entries.replacen("}},", "}}", 1)).is_none());
        assert!(decode_matches(&entries[..entries.len() - 1]).is_none());
    }

    #[test]
    fn compact_checkpoint_reassembles_identical_matches() {
        let session = fixture();
        let json = serde_json::to_string(&session).unwrap();
        let tagged = json.replacen('{', r#"{"reviewCheckpoint":"id","#, 1);
        assert_eq!(parallel(tagged.as_bytes()).unwrap(), session);
        let pretty = serde_json::to_vec_pretty(&session).unwrap();
        assert!(parallel(&pretty).is_none());
        assert_eq!(decode(&pretty).unwrap(), session);
    }

    #[test]
    fn invalid_sections_cannot_be_hidden_by_splits() {
        let json = serde_json::to_string(&fixture()).unwrap();
        for broken in [
            json.replacen(r#""batches":[]"#, r#""batches":null"#, 1),
            json.replacen(r#""rows":[]"#, r#""rows":[1]"#, 1),
            json.replacen(r#""sourceId":"#, r#""bad":"#, 1),
            json.replacen(r#"},"decisions":"#, r#",},"decisions":"#, 1),
            json.replacen(r#""matches":"#, r#""matches":{},"matches":"#, 1),
            json.replacen(r#""batches":"#, r#""other":{"batches":"#, 1),
            format!("{json}x"),
        ] {
            assert!(parallel(broken.as_bytes()).is_none());
            assert!(serde_json::from_str::<LastFmImportSessionV2>(&broken).is_err());
        }
    }
}
