//! Two generations of match data at most: a compacted set in the review
//! layout and an atomically replaced journal of subsequent absolute changes.
//! A new layout commits compaction and invalidates the previous journal in
//! one rename. Leave that stale file until the next journal or full save.
use super::*;
use std::{io::Read, sync::Arc};

pub(super) const COMPACT_AT: usize = 256;

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct MatchFile<M> {
    pub generation: String,
    pub results: M,
}

#[derive(Clone, PartialEq)]
pub(super) struct MatchJournal {
    pub generation: String,
    pub compacted: Arc<BTreeSet<String>>,
    pub pending: BTreeSet<String>,
}

pub(super) fn values<'a>(
    keys: &BTreeSet<String>,
    session: &'a LastFmImportSessionV2,
    updates: &'a BTreeMap<String, MatchResult>,
) -> Option<Vec<&'a MatchResult>> {
    keys.iter()
        .map(|key| updates.get(key).or_else(|| session.matches.get(key)))
        .collect()
}

fn validate_generation(generation: &str) -> Result<(), String> {
    if generation.len() != 32
        || !generation
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err("Invalid Last.fm match generation.".into());
    }
    Ok(())
}

impl ImportSessionStore {
    pub(in crate::lastfm::storage) fn match_journal_path(&self) -> PathBuf {
        self.path.with_file_name("lastfm-import-matches.json")
    }

    pub(super) fn restore_journal(
        &self,
        session: &mut LastFmImportSessionV2,
        file: MatchFile<Decoded>,
        base_size: usize,
    ) -> Result<MatchJournal, String> {
        let generation = file.generation;
        validate_generation(&generation)?;
        let mut journal = MatchJournal {
            generation,
            compacted: Arc::new(restore_matches(session, file.results.0)?),
            pending: BTreeSet::new(),
        };
        let data = match read_limited(&self.match_journal_path(), MAX_LAYOUT_BYTES as u64) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(journal),
            Err(_) => return Err("Could not read the Last.fm match journal.".into()),
        };
        let tail: MatchFile<Decoded> = serde_json::from_slice(&data)
            .map_err(|_| "Invalid Last.fm match journal.".to_string())?;
        validate_generation(&tail.generation)?;
        if tail.generation == journal.generation {
            let layout_size = fs::metadata(self.layout_path())
                .map_err(|e| e.to_string())?
                .len();
            if layout_size.saturating_add(data.len() as u64) > MAX_LAYOUT_BYTES as u64 {
                return Err("Oversized Last.fm match journal.".into());
            }
            validate_session_size(base_size + layout_size as usize + data.len())?;
            journal.pending = restore_matches(session, tail.results.0)?;
        }
        Ok(journal)
    }

    pub(super) fn save_journal(
        &self,
        id: u128,
        journal: &MatchJournal,
        session: &LastFmImportSessionV2,
        updates: &BTreeMap<String, MatchResult>,
    ) -> Result<bool, String> {
        let base = self.base_size(id)?;
        // The compact writer emits these generation fields first. Verify both
        // before replacing a journal, without decoding the entire layout.
        let prefix = format!(
            "{{\"checkpoint\":\"{id:032x}\",\"compacted\":{{\"generation\":\"{}\"",
            journal.generation
        );
        let mut file = fs::File::open(self.layout_path()).map_err(|e| e.to_string())?;
        let mut header = vec![0; prefix.len()];
        file.read_exact(&mut header).map_err(|e| e.to_string())?;
        if header != prefix.as_bytes() {
            return Err("The Last.fm match generation changed on disk.".into());
        }
        if journal.pending.len() >= COMPACT_AT {
            return Ok(false);
        }
        let Some(results) = values(&journal.pending, session, updates) else {
            return Err("Missing pending Last.fm match.".into());
        };
        let bytes = serde_json::to_vec(&MatchFile {
            generation: journal.generation.clone(),
            results: Records::pack(results),
        })
        .map_err(|e| e.to_string())?;
        let layout_size = file.metadata().map_err(|e| e.to_string())?.len();
        let total = layout_size.saturating_add(bytes.len() as u64);
        if total > MAX_LAYOUT_BYTES as u64 || !fits(base, total as usize) {
            return Ok(false);
        }
        self.commit_overlay(
            id,
            Overlay::Journal(journal.clone()),
            &self.match_journal_path(),
            &bytes,
        )
    }
}
