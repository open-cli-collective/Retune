//! Absolute review changes relative to one full session checkpoint.
//! No provider matches, decisions or historical rows are duplicated here.
use super::reconciliation::{history_ids, replayed_id};
use super::review::{
    batch_options_key, batches_preserving_names,
    model::{ImportBatch, ImportPhase, LastFmImportSessionV2, PageOptions, SourceRow},
    review_phase_allowed, validated_batch_name, ReviewClusterCache,
};
use crate::message::UserMessage;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A draft never changes membership. Page numbers are stable within the
/// exact checkpoint generation selected by the host.
#[derive(Serialize, Deserialize)]
pub struct ReviewDrafts {
    options: BTreeMap<String, PageOptions>,
    names: BTreeMap<u32, String>,
    // Older overlays have no choices and inherit them from the checkpoint.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    album_choices: BTreeMap<u32, BTreeMap<String, bool>>,
}

impl ReviewDrafts {
    pub fn capture(s: &LastFmImportSessionV2) -> Self {
        Self {
            options: s.page_options.clone(),
            album_choices: s
                .collection_album_matches
                .iter()
                .filter(|(_, state)| !state.full_album_choices.is_empty())
                .map(|(&page, state)| (page, state.full_album_choices.clone()))
                .collect(),
            names: s
                .batches
                .iter()
                .filter_map(|b| Some((b.page, b.presentation_name.clone()?)))
                .collect(),
        }
    }

    pub fn restore(mut self, s: &mut LastFmImportSessionV2) -> Result<(), UserMessage> {
        if !review_phase_allowed(s.phase)
            || s.spotify_account_id.is_none()
            || self.options.values().any(|o| o.validate().is_err())
            || !s.page_options.keys().all(|k| self.options.contains_key(k))
        {
            return Err("Invalid Last.fm review draft options.".into());
        }
        // Earlier sessions can contain legacy keys and presentation names.
        // New values must be reachable through the same edits as live drafts.
        let mut added = HashSet::new();
        for key in self
            .options
            .keys()
            .filter(|key| !s.page_options.contains_key(*key))
        {
            let page = option_page(key)
                .filter(|&page| batch_options_key(page) == *key)
                .ok_or("Invalid Last.fm review draft key.")?;
            added.insert(page);
        }
        let mut matched = 0;
        for batch in &s.batches {
            added.remove(&batch.page);
            if let Some(name) = self.names.get(&batch.page) {
                if batch.presentation_name.as_ref() != Some(name)
                    && validated_batch_name(name)? != name
                {
                    return Err("Invalid Last.fm review draft name.".into());
                }
                matched += 1;
            } else if batch.presentation_name.is_some() {
                return Err("Missing Last.fm review draft name.".into());
            }
        }
        if !added.is_empty() || matched != self.names.len() {
            return Err("Unknown Last.fm review draft batch.".into());
        }
        for (page, choices) in &self.album_choices {
            let state = s
                .collection_album_matches
                .get(page)
                .ok_or("Unknown Last.fm album draft batch.")?;
            if choices.iter().any(|(uri, enabled)| {
                state.full_album_choices.get(uri) != Some(enabled)
                    && !state.selected_album_uris.contains(uri)
            }) {
                return Err("Invalid Last.fm album draft choice.".into());
            }
        }
        for (page, choices) in self.album_choices {
            s.collection_album_matches
                .get_mut(&page)
                .expect("validated collection")
                .full_album_choices
                .extend(choices);
        }
        for batch in &mut s.batches {
            batch.presentation_name = self.names.remove(&batch.page);
        }
        s.page_options = self.options;
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewLayout {
    cache_id: String,
    username: String,
    account: Option<String>,
    phase: ImportPhase,
    rows: Vec<SourceRow>,
    keys: BTreeMap<String, String>,
    batches: Vec<ImportBatch>,
    archived: BTreeSet<String>,
    decisions: Vec<String>,
    matches: Vec<String>,
    options: Vec<String>,
    collections: Vec<u32>,
}

/// Owned inputs for the blocking cluster pass. Provider results and historical
/// spelling variants stay in the live session, available to concurrent readers.
pub struct LayoutPlan {
    layout: ReviewLayout,
    historical: Vec<SourceRow>,
    previous: Vec<ImportBatch>,
}

impl LayoutPlan {
    pub(crate) fn new(
        s: &LastFmImportSessionV2,
        rows: Vec<SourceRow>,
        keys: BTreeMap<String, String>,
    ) -> Self {
        let historical = s
            .rows
            .iter()
            .filter(|row| !s.incremental_source_keys.contains_key(&row.stable_id))
            .map(|row| SourceRow {
                stable_id: row.stable_id.clone(),
                artist: row.artist.clone(),
                album: row.album.clone(),
                track: row.track.clone(),
                play_count: row.play_count,
                variants: Vec::new(),
                earliest: row.earliest,
                latest: row.latest,
            })
            .collect::<Vec<_>>();
        let pages = s
            .page_options
            .keys()
            .filter_map(|key| option_page(key))
            .chain(s.collection_album_matches.keys().copied())
            .collect::<BTreeSet<_>>();
        let previous = s
            .batches
            .iter()
            .filter(|b| b.custom || b.presentation_name.is_some() || pages.contains(&b.page))
            .cloned()
            .collect();
        let layout = ReviewLayout {
            cache_id: s.cache_id.clone(),
            username: s.lastfm_username.clone(),
            account: s.spotify_account_id.clone(),
            phase: if historical.is_empty() && rows.is_empty() {
                ImportPhase::Done
            } else {
                ImportPhase::Review
            },
            rows,
            keys,
            batches: Vec::new(),
            archived: s.archived_source_ids.clone(),
            decisions: s.decisions.keys().cloned().collect(),
            matches: s.matches.keys().cloned().collect(),
            options: s.page_options.keys().cloned().collect(),
            collections: s.collection_album_matches.keys().copied().collect(),
        };
        Self {
            layout,
            historical,
            previous,
        }
    }

    pub fn build(self, cache: Option<&mut ReviewClusterCache>) -> ReviewLayout {
        let Self {
            mut layout,
            mut historical,
            previous,
        } = self;
        historical.extend(layout.rows.iter().cloned());
        let row_ids = historical
            .iter()
            .map(|r| r.stable_id.as_str())
            .collect::<HashSet<_>>();
        layout.decisions.retain(|id| row_ids.contains(id.as_str()));
        layout.matches.retain(|id| row_ids.contains(id.as_str()));
        layout.archived.retain(|id| row_ids.contains(id.as_str()));
        let mut custom = previous
            .iter()
            .filter(|batch| batch.custom)
            .cloned()
            .collect::<Vec<_>>();
        for batch in &mut custom {
            batch.source_ids.retain(|id| row_ids.contains(id.as_str()));
        }
        custom.retain(|batch| !batch.source_ids.is_empty());
        drop(row_ids);
        let custom_ids = custom
            .iter()
            .flat_map(|b| b.source_ids.iter())
            .collect::<HashSet<_>>();
        historical.retain(|r| !custom_ids.contains(&r.stable_id));
        let reserved = custom.iter().map(|b| b.page).collect::<BTreeSet<_>>();
        let mut next = batches_preserving_names(&historical, &previous, cache);
        let mut page = 1;
        for batch in &mut next {
            while reserved.contains(&page) {
                page += 1;
            }
            batch.page = page;
            page += 1;
        }
        next.extend(custom);
        next.sort_by_key(|b| b.page);
        for batch in &next {
            if batch
                .source_ids
                .iter()
                .any(|id| !layout.archived.contains(id))
            {
                for id in &batch.source_ids {
                    layout.archived.remove(id);
                }
            }
        }
        let unchanged = |page: u32| {
            let old = previous.iter().find(|b| b.page == page);
            let new = next
                .binary_search_by_key(&page, |b| b.page)
                .ok()
                .map(|i| &next[i]);
            old.zip(new)
                .is_some_and(|(a, b)| a.source_ids == b.source_ids)
        };
        layout
            .options
            .retain(|k| option_page(k).is_none_or(unchanged));
        layout.collections.retain(|&page| unchanged(page));
        layout.batches = next;
        layout
    }
}

fn option_page(key: &str) -> Option<u32> {
    key.strip_prefix("batch:")?.parse().ok()
}

// Both key sequences follow BTreeMap order. Deletions stay deleted even
// when a later poll adds a previously removed source back into the queue.
fn keep<V>(map: &mut BTreeMap<String, V>, keys: &[String]) {
    let mut iter = keys.iter().peekable();
    map.retain(|key, _| iter.next_if(|next| *next == key).is_some());
}

impl ReviewLayout {
    /// Layouts saved before `replayed_id` can use one ID for both the history
    /// row and the new plays of a song. Give the new plays their own. Both are
    /// the same song, so either membership can be the new one. Choices stay
    /// with the history row.
    fn separate_replays(&mut self, s: &LastFmImportSessionV2) {
        let history = history_ids(s);
        if history.is_empty() {
            return;
        }
        let mut replays = HashMap::new();
        for row in &mut self.rows {
            if !history.contains(row.stable_id.as_str()) {
                continue;
            }
            let id = replayed_id(&row.stable_id, &history);
            if let Some(key) = self.keys.remove(&row.stable_id) {
                self.keys.insert(id.clone(), key);
            }
            let old = std::mem::replace(&mut row.stable_id, id.clone());
            replays.insert(old, (id, 0, 0));
        }
        if replays.is_empty() {
            return;
        }
        for id in self.batches.iter().flat_map(|batch| &batch.source_ids) {
            if let Some((_, places, _)) = replays.get_mut(id) {
                *places += 1;
            }
        }
        for batch in &mut self.batches {
            if !batch.source_ids.iter().any(|id| replays.contains_key(id)) {
                continue;
            }
            let mut members = Vec::with_capacity(batch.source_ids.len() + 1);
            for old in std::mem::take(&mut batch.source_ids) {
                let Some((new, places, seen)) = replays.get_mut(&old) else {
                    members.push(old);
                    continue;
                };
                *seen += 1;
                match (*places, *seen) {
                    // A group the user made lists an ID only once.
                    (1, _) => members.extend([old, new.clone()]),
                    (2, 2) => members.push(new.clone()),
                    _ => members.push(old),
                }
            }
            batch.source_ids = members;
        }
    }

    pub fn restore(mut self, s: &mut LastFmImportSessionV2) -> Result<(), UserMessage> {
        self.separate_replays(s);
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
        // Validate the full reconstructed partition before moving any data
        // into the session. A syntactically valid partial layout could hide
        // rows indefinitely because their backlog totals already match.
        let mut members = HashSet::new();
        let mut pages = HashSet::new();
        let historical = s
            .rows
            .iter()
            .filter(|r| !s.incremental_source_keys.contains_key(&r.stable_id));
        if historical
            .chain(&self.rows)
            .any(|r| !members.insert(r.stable_id.as_str()))
            || self.batches.iter().any(|batch| {
                batch.page == 0
                    || !pages.insert(batch.page)
                    || batch.source_ids.is_empty()
                    || batch
                        .source_ids
                        .iter()
                        .any(|id| !members.remove(id.as_str()))
            })
            || !members.is_empty()
        {
            return Err("The Last.fm review layout has invalid batch membership.".into());
        }
        let expected = (
            self.matches.len(),
            self.decisions.len(),
            self.options.len(),
            self.collections.len(),
        );
        self.apply(s);
        if (
            s.matches.len(),
            s.decisions.len(),
            s.page_options.len(),
            s.collection_album_matches.len(),
        ) != expected
        {
            return Err("The Last.fm review layout refers to unavailable choices.".into());
        }
        Ok(())
    }

    /// Publish only to the session from which this plan was built.
    pub fn apply(self, s: &mut LastFmImportSessionV2) {
        s.rows
            .retain(|r| !s.incremental_source_keys.contains_key(&r.stable_id));
        s.rows.extend(self.rows);
        s.incremental_source_keys = self.keys;
        s.phase = self.phase;
        s.batches = self.batches;
        s.archived_source_ids = self.archived;
        keep(&mut s.matches, &self.matches);
        keep(&mut s.decisions, &self.decisions);
        keep(&mut s.page_options, &self.options);
        s.collection_album_matches
            .retain(|page, _| self.collections.binary_search(page).is_ok());
    }
}
