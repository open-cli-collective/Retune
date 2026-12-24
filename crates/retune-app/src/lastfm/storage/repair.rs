//! Salvage saved Last.fm files one entry at a time. A record Retune cannot
//! read is logged and left out; everything else is kept.
use super::{model::LastFmSyncState, LASTFM_SYNC_VERSION};
use crate::lastfm::{
    reconciliation::ExternalScrobble,
    review::{
        model::{
            AcceptAllCursor, ApplyPlan, CollectionAlbumMatchState, CountMode, ImportBatch,
            ImportDefaults, LastFmAlbumMapping, LastFmImportSessionV2, MatchResult, PageOptions,
            PersistedLastFmMappings, RetryableError, ReviewApplyJob, RowDecision, SourceRow,
        },
        LASTFM_MAPPINGS_VERSION, SESSION_VERSION,
    },
    sync::IncrementalRange,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use std::collections::BTreeSet;

type Fields = Map<String, Value>;

/// What a repair left out, for the log and the user.
#[derive(Default)]
pub(super) struct Lost {
    counts: Vec<(&'static str, usize)>,
}

impl Lost {
    pub(super) fn note(&mut self, what: &'static str, entry: &str, reason: impl std::fmt::Display) {
        log::warn!("Left out unreadable Last.fm {what} {entry} and kept the rest: {reason}");
        match self.counts.iter_mut().find(|(name, _)| *name == what) {
            Some((_, count)) => *count += 1,
            None => self.counts.push((what, 1)),
        }
    }

    pub(super) fn summary(&self) -> Option<String> {
        (!self.counts.is_empty()).then(|| {
            self.counts
                .iter()
                .map(|(what, count)| format!("{count} {what}"))
                .collect::<Vec<_>>()
                .join(", ")
        })
    }
}

fn check<T: DeserializeOwned>(value: &Value) -> Result<(), String> {
    T::deserialize(value)
        .map(drop)
        .map_err(|error| error.to_string())
}

fn keep_list<T: DeserializeOwned>(
    fields: &mut Fields,
    key: &str,
    what: &'static str,
    lost: &mut Lost,
) {
    let list = fields.entry(key).or_insert_with(|| Value::Array(vec![]));
    let Some(entries) = list.as_array_mut() else {
        lost.note(what, "list", "it is not a list");
        *list = Value::Array(vec![]);
        return;
    };
    let mut index = 0;
    entries.retain(|entry| {
        index += 1;
        check::<T>(entry)
            .map_err(|reason| lost.note(what, &format!("#{index}"), reason))
            .is_ok()
    });
}

fn keep_map<T: DeserializeOwned>(
    fields: &mut Fields,
    key: &str,
    what: &'static str,
    lost: &mut Lost,
) {
    let map = fields
        .entry(key)
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(entries) = map.as_object_mut() else {
        lost.note(what, "list", "it is not keyed by ID");
        *map = Value::Object(Map::new());
        return;
    };
    entries.retain(|id, entry| {
        check::<T>(entry)
            .map_err(|reason| lost.note(what, &format!("{id:?}"), reason))
            .is_ok()
    });
}

fn keep_value<T: DeserializeOwned>(
    fields: &mut Fields,
    key: &str,
    what: &'static str,
    fallback: Value,
    lost: &mut Lost,
) {
    let problem = match fields.get(key) {
        Some(value) => check::<T>(value).err(),
        None if check::<T>(&Value::Null).is_ok() => None,
        None => Some("it is missing".into()),
    };
    if let Some(reason) = problem {
        lost.note(what, key, reason);
        fields.insert(key.into(), fallback);
    }
}

fn fields(bytes: &[u8], version: u8) -> Result<Fields, String> {
    let fields = match serde_json::from_slice(bytes) {
        Ok(Value::Object(fields)) => fields,
        Ok(_) => return Err("the file does not hold a saved record".into()),
        Err(error) => return Err(error.to_string()),
    };
    match fields.get("version").and_then(Value::as_u64) {
        Some(found) if found == u64::from(version) => Ok(fields),
        found => Err(format!(
            "it has format version {}, and this Retune reads version {version}",
            found.map_or("unknown".into(), |found| found.to_string())
        )),
    }
}

/// Matches that share a release are stored as `[{"sharedV1": [[owner, match]]}]`.
/// Give each readable match its own copy of the release list instead.
fn unshare_matches(fields: &mut Fields, lost: &mut Lost) {
    let Some(Value::Array(packed)) = fields.get("matches") else {
        return;
    };
    let rows = packed
        .first()
        .and_then(|shared| shared["sharedV1"].as_array())
        .cloned()
        .unwrap_or_default();
    let mut matches = Map::new();
    for (index, row) in rows.iter().enumerate() {
        let mut value = row[1].clone();
        let owner = row[0]
            .as_u64()
            .and_then(|owner| usize::try_from(owner).ok());
        if let Some(source) = owner.filter(|owner| *owner != index) {
            if let Some(candidates) = rows.get(source).and_then(|row| row[1].get("candidates")) {
                value["candidates"] = candidates.clone();
            }
        }
        match value["sourceId"].as_str().map(str::to_owned) {
            Some(id) => {
                matches.insert(id, value);
            }
            None => lost.note("matches", &format!("#{}", index + 1), "it has no source ID"),
        }
    }
    fields.insert("matches".into(), Value::Object(matches));
}

pub(super) fn session(bytes: &[u8]) -> Result<(LastFmImportSessionV2, Lost), String> {
    let mut fields = fields(bytes, SESSION_VERSION)?;
    let lost = &mut Lost::default();
    unshare_matches(&mut fields, lost);
    keep_list::<SourceRow>(&mut fields, "rows", "history entries", lost);
    keep_list::<ImportBatch>(&mut fields, "batches", "review groups", lost);
    keep_map::<MatchResult>(&mut fields, "matches", "matches", lost);
    keep_map::<RowDecision>(&mut fields, "decisions", "decisions", lost);
    keep_map::<PageOptions>(&mut fields, "pageOptions", "import options", lost);
    keep_map::<CountMode>(&mut fields, "countModes", "play count choices", lost);
    keep_map::<CollectionAlbumMatchState>(
        &mut fields,
        "collectionAlbumMatches",
        "album choices",
        lost,
    );
    keep_map::<String>(&mut fields, "incrementalSourceKeys", "sync links", lost);
    if fields.contains_key("archivedSourceIds") {
        keep_list::<String>(&mut fields, "archivedSourceIds", "archived entries", lost);
    }
    let defaults = serde_json::to_value(ImportDefaults::default()).map_err(|e| e.to_string())?;
    keep_value::<ImportDefaults>(&mut fields, "defaults", "import options", defaults, lost);
    keep_value::<Option<RetryableError>>(
        &mut fields,
        "retryableError",
        "retry details",
        Value::Null,
        lost,
    );
    keep_value::<bool>(
        &mut fields,
        "searchTerms",
        "import options",
        Value::Bool(true),
        lost,
    );
    let mut session: LastFmImportSessionV2 =
        serde_json::from_value(Value::Object(fields)).map_err(|error| error.to_string())?;
    let rows = session
        .rows
        .iter()
        .map(|row| row.stable_id.as_str())
        .collect::<BTreeSet<_>>();
    for batch in &mut session.batches {
        batch.source_ids.retain(|id| rows.contains(id.as_str()));
    }
    session.batches.retain(|batch| !batch.source_ids.is_empty());
    Ok((session, std::mem::take(lost)))
}

/// Replace options that contradict each other with their defaults.
pub(super) fn options(session: &mut LastFmImportSessionV2, lost: &mut Lost) {
    if let Err(reason) = session.defaults.validate() {
        lost.note("import options", "defaults", reason);
        session.defaults = ImportDefaults::default();
    }
    session.page_options.retain(|id, options| {
        options
            .validate()
            .map_err(|reason| lost.note("import options", &format!("{id:?}"), reason))
            .is_ok()
    });
}

pub(super) fn sync_state(bytes: &[u8]) -> Result<(LastFmSyncState, Lost), String> {
    let mut fields = fields(bytes, LASTFM_SYNC_VERSION)?;
    let lost = &mut Lost::default();
    keep_list::<ExternalScrobble>(&mut fields, "backlog", "plays waiting for review", lost);
    keep_list::<ReviewApplyJob>(&mut fields, "applyQueue", "queued imports", lost);
    keep_list::<ApplyPlan>(&mut fields, "deferredSaves", "waiting Spotify saves", lost);
    keep_value::<Option<IncrementalRange>>(
        &mut fields,
        "active",
        "sync progress",
        Value::Null,
        lost,
    );
    keep_value::<Option<AcceptAllCursor>>(
        &mut fields,
        "acceptAll",
        "Accept All progress",
        Value::Null,
        lost,
    );
    serde_json::from_value(Value::Object(fields))
        .map(|state| (state, std::mem::take(lost)))
        .map_err(|error| error.to_string())
}

pub(super) fn mappings(bytes: &[u8]) -> Result<(PersistedLastFmMappings, Lost), String> {
    let mut fields = fields(bytes, LASTFM_MAPPINGS_VERSION)?;
    let lost = &mut Lost::default();
    if let Some(Value::Object(inner)) = fields.get_mut("mappings") {
        keep_map::<String>(inner, "trackMappings", "track matches", lost);
        keep_map::<LastFmAlbumMapping>(inner, "albumMappings", "album matches", lost);
        keep_list::<String>(inner, "ignoredAlbums", "ignored albums", lost);
        keep_list::<String>(inner, "ignoredArtists", "ignored artists", lost);
    }
    serde_json::from_value(Value::Object(fields))
        .map(|mappings| (mappings, std::mem::take(lost)))
        .map_err(|error| error.to_string())
}
