//! Absolute structural changes produced by replacing the unresolved backlog.
//! No provider matches, decisions or historical rows are duplicated here.
use super::review::{
    model::{ImportBatch, ImportPhase, LastFmImportSessionV2, SourceRow},
    review_phase_allowed,
};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewLayout<'a> {
    cache_id: Cow<'a, str>,
    username: Cow<'a, str>,
    account: Option<Cow<'a, str>>,
    phase: ImportPhase,
    rows: Cow<'a, [SourceRow]>,
    keys: Cow<'a, BTreeMap<String, String>>,
    batches: Cow<'a, [ImportBatch]>,
    archived: Cow<'a, BTreeSet<String>>,
    decisions: Vec<Cow<'a, str>>,
    matches: Vec<Cow<'a, str>>,
    options: Vec<Cow<'a, str>>,
    collections: Vec<u32>,
}

impl<'a> ReviewLayout<'a> {
    /// Called only on the output of ReviewBacklog::replace_cached. The
    /// historical prefix is unchanged and the four maps can only lose keys.
    pub fn capture(s: &'a LastFmImportSessionV2) -> Option<Self> {
        let start = s.rows.len().checked_sub(s.incremental_source_keys.len())?;
        let rows = &s.rows[start..];
        if !review_phase_allowed(s.phase)
            || rows
                .iter()
                .any(|r| !s.incremental_source_keys.contains_key(&r.stable_id))
        {
            return None;
        }
        Some(Self {
            cache_id: Cow::Borrowed(&s.cache_id),
            username: Cow::Borrowed(&s.lastfm_username),
            account: s.spotify_account_id.as_deref().map(Cow::Borrowed),
            phase: s.phase,
            rows: Cow::Borrowed(rows),
            keys: Cow::Borrowed(&s.incremental_source_keys),
            batches: Cow::Borrowed(&s.batches),
            archived: Cow::Borrowed(&s.archived_source_ids),
            decisions: s
                .decisions
                .keys()
                .map(|k| Cow::Borrowed(k.as_str()))
                .collect(),
            matches: s
                .matches
                .keys()
                .map(|k| Cow::Borrowed(k.as_str()))
                .collect(),
            options: s
                .page_options
                .keys()
                .map(|k| Cow::Borrowed(k.as_str()))
                .collect(),
            collections: s.collection_album_matches.keys().copied().collect(),
        })
    }

    pub fn restore(self, s: &mut LastFmImportSessionV2) -> Result<(), String> {
        if self.cache_id != s.cache_id
            || self.username != s.lastfm_username
            || self.account.as_deref() != s.spotify_account_id.as_deref()
            || !review_phase_allowed(s.phase)
            || !review_phase_allowed(self.phase)
            || self.rows.len() != self.keys.len()
            || self
                .rows
                .iter()
                .any(|r| !self.keys.contains_key(&r.stable_id))
        {
            return Err("The Last.fm review layout does not match its checkpoint.".into());
        }
        s.rows
            .retain(|r| !s.incremental_source_keys.contains_key(&r.stable_id));
        s.rows.extend(self.rows.into_owned());
        s.incremental_source_keys = self.keys.into_owned();
        s.phase = self.phase;
        s.batches = self.batches.into_owned();
        s.archived_source_ids = self.archived.into_owned();
        s.matches.retain(|id, _| {
            self.matches
                .binary_search_by(|k| k.as_ref().cmp(id))
                .is_ok()
        });
        s.decisions.retain(|id, _| {
            self.decisions
                .binary_search_by(|k| k.as_ref().cmp(id))
                .is_ok()
        });
        s.page_options.retain(|id, _| {
            self.options
                .binary_search_by(|k| k.as_ref().cmp(id))
                .is_ok()
        });
        s.collection_album_matches
            .retain(|page, _| self.collections.binary_search(page).is_ok());
        if s.matches.len() != self.matches.len()
            || s.decisions.len() != self.decisions.len()
            || s.page_options.len() != self.options.len()
            || s.collection_album_matches.len() != self.collections.len()
        {
            return Err("The Last.fm review layout refers to unavailable choices.".into());
        }
        Ok(())
    }
}
