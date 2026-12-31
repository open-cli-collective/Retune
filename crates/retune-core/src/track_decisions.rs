use super::{Library, NewTrack, Rating, TrackEdit, TrackId, TrackRecord};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

/// User decisions are library data, not provider membership. Archived records
/// preserve overlays and identity while staying outside every normal projection.
/// Why tracks cannot be removed, merged or separated again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecisionError {
    NotInLibrary,
    TooFewTracks,
    MixedMedia,
    TargetGone,
    TargetNotNew,
    /// The merged track was removed from the library.
    Removed,
    NotMerged,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct TrackDecisions {
    #[serde(default)]
    pub removed: Vec<TrackRecord>,
    #[serde(default)]
    pub merges: Vec<TrackMerge>,
    #[serde(default)]
    pub retained: BTreeSet<String>,
    #[serde(skip)]
    pub aliases: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct TrackMerge {
    pub before: Vec<TrackRecord>,
    pub after: TrackRecord,
    pub target_was_retained: bool,
    pub merged_at: u64,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", tag = "mode", content = "value")]
pub enum MergePlayCount {
    Highest,
    Sum,
    Custom(u32),
}

/// A resolved merge for ordered replay against the same checkpoint.
/// Original rows already exist there. The final row also captures any new
/// provider recording, so replay needs neither a clock nor a provider.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeRecord {
    originals: Vec<TrackId>,
    after: TrackRecord,
    merged_at: u64,
}

impl MergeRecord {
    pub fn target(&self) -> TrackId {
        self.after.id
    }

    pub fn replay(self, library: &mut Library) -> Result<(), String> {
        let (positions, before) = library
            .merge_inputs(&self.originals)
            .map_err(|error| format!("Invalid merge recording: {error:?}"))?;
        let after = self.after;
        if after.uri.is_empty() || after.source != before[0].source {
            return Err("Invalid merge recording".into());
        }
        if let Some(i) = self.originals.iter().position(|id| *id == after.id) {
            if before[i].uri != after.uri {
                return Err("Merge target identity changed".into());
            }
            library.tracks[positions[i]] = after.clone();
        } else {
            // Loading a checkpoint recomputes the next ID, which may leave
            // gaps after undo. A newly allocated ID must still be fresh.
            if after.id.0 < library.next_id || library.known_tracks().any(|t| t.uri == after.uri) {
                return Err("Conflicting new merge recording".into());
            }
            library.next_id = after
                .id
                .0
                .checked_add(1)
                .ok_or("Merge identity exhausted")?;
            library.tracks.push(after.clone());
        }
        library.finish_merge(positions, before, after, self.merged_at);
        Ok(())
    }
}

pub struct TrackMergeOptions {
    pub edit: TrackEdit,
    pub rating: Option<Rating>,
    pub play_count: MergePlayCount,
    pub merged_at: u64,
}

pub enum TrackMergeTarget {
    Existing(TrackId),
    New(Box<NewTrack>),
}

impl TrackDecisions {
    pub fn is_empty(&self) -> bool {
        self.removed.is_empty() && self.merges.is_empty() && self.retained.is_empty()
    }

    pub fn rebuild_aliases(&mut self) -> Result<(), String> {
        let mut aliases = BTreeMap::new();
        for merge in &self.merges {
            if merge.before.len() < 2 {
                return Err("A track merge must have at least two original entries.".into());
            }
            let mut ids = HashSet::new();
            for track in &merge.before {
                if !ids.insert(track.id) {
                    return Err("Duplicate source in a track merge.".into());
                }
                if track.uri != merge.after.uri {
                    aliases.insert(track.uri.clone(), merge.after.uri.clone());
                }
            }
        }
        let mut resolved = BTreeMap::new();
        for (source, target) in &aliases {
            let mut target = target;
            let mut seen = HashSet::from([source]);
            while let Some(next) = aliases.get(target) {
                if !seen.insert(target) {
                    return Err("Track merge aliases contain a cycle.".into());
                }
                target = next;
            }
            resolved.insert(source.clone(), target.clone());
        }
        self.aliases = resolved;
        Ok(())
    }
}

impl Library {
    /// Existing identities win as a complete merge group; importing only part
    /// of a journal would make a later undo overwrite unrelated local edits.
    pub(super) fn merge_imported(&mut self, other: Library) {
        let existing = self
            .known_tracks()
            .map(|track| track.uri.as_str())
            .collect::<HashSet<_>>();
        let blocked = other
            .known_tracks()
            .filter(|track| existing.contains(track.uri.as_str()))
            .map(|track| other.canonical_uri(&track.uri).to_owned())
            .collect::<HashSet<_>>();
        let accepted = other
            .known_tracks()
            .filter(|track| !blocked.contains(other.canonical_uri(&track.uri)))
            .map(|track| track.uri.clone())
            .collect::<BTreeSet<_>>();
        let ids = accepted
            .iter()
            .map(|uri| (uri.clone(), self.fresh_id()))
            .collect::<HashMap<_, _>>();
        let remap = |track: &mut TrackRecord| track.id = ids[&track.uri];
        for mut track in other.tracks.into_records() {
            if accepted.contains(&track.uri) {
                remap(&mut track);
                self.tracks.push(track);
            }
        }
        let incoming = Arc::unwrap_or_clone(other.decisions);
        let decisions = Arc::make_mut(&mut self.decisions);
        for mut track in incoming.removed {
            if accepted.contains(&track.uri) {
                remap(&mut track);
                decisions.removed.push(track);
            }
        }
        for mut merge in incoming.merges {
            if accepted.contains(&merge.after.uri) {
                merge.before.iter_mut().for_each(&remap);
                remap(&mut merge.after);
                decisions.merges.push(merge);
            }
        }
        decisions.retained.extend(
            incoming
                .retained
                .into_iter()
                .filter(|uri| accepted.contains(uri)),
        );
        decisions
            .rebuild_aliases()
            .expect("imported merge groups have disjoint identities");
        for (key, rating) in Arc::unwrap_or_clone(other.album_ratings) {
            Arc::make_mut(&mut self.album_ratings)
                .entry(key)
                .or_insert(rating);
        }
    }

    /// Rename local identities as a single edit. History and merge undo refer
    /// to the same URI, including at earlier stages of a chain of merges.
    pub fn relink_files(&mut self, changes: &BTreeMap<String, String>) -> Result<(), String> {
        let mut targets = HashSet::new();
        if changes.iter().any(|(from, to)| {
            !from.starts_with("file:") || !to.starts_with("file:") || !targets.insert(to.as_str())
        }) || self
            .known_tracks()
            .any(|t| targets.contains(t.uri.as_str()))
            || self
                .decisions
                .retained
                .iter()
                .any(|uri| targets.contains(uri.as_str()))
        {
            return Err("A destination is already associated with another track.".into());
        }
        let positions: Vec<_> = self
            .tracks
            .iter()
            .enumerate()
            .filter_map(|(i, t)| changes.contains_key(&t.uri).then_some(i))
            .collect();
        if positions.len() != changes.len() {
            return Err("The library changed. Locate the folder again.".into());
        }
        let replace = |track: &mut TrackRecord| {
            if let Some(to) = changes.get(&track.uri) {
                track.uri = to.clone();
            }
        };
        let mut next = self.clone();
        for i in positions {
            replace(&mut next.tracks[i]);
        }
        let decisions = Arc::make_mut(&mut next.decisions);
        for merge in &mut decisions.merges {
            for track in &mut merge.before {
                replace(track)
            }
            replace(&mut merge.after);
        }
        for (from, to) in changes {
            if decisions.retained.remove(from) {
                decisions.retained.insert(to.clone());
            }
        }
        decisions.rebuild_aliases()?;
        *self = next;
        Ok(())
    }

    /// Includes archived identities for sync matching and diagnostics only.
    pub fn known_tracks(&self) -> impl Iterator<Item = &TrackRecord> {
        self.tracks.iter().chain(self.archived_tracks())
    }

    /// Historical identities absent from the active catalog index.
    pub fn archived_tracks(&self) -> impl Iterator<Item = &TrackRecord> {
        self.decisions
            .removed
            .iter()
            .chain(self.decisions.merges.iter().flat_map(|merge| &merge.before))
    }

    pub fn canonical_uri<'a>(&'a self, uri: &'a str) -> &'a str {
        self.decisions
            .aliases
            .get(uri)
            .map(String::as_str)
            .unwrap_or(uri)
    }

    pub fn track_aliases(&self) -> &BTreeMap<String, String> {
        &self.decisions.aliases
    }

    pub fn get_by_uri(&self, uri: &str) -> Option<&TrackRecord> {
        let canonical = self.canonical_uri(uri);
        self.tracks.iter().find(|track| track.uri == canonical)
    }

    /// One borrowed index also resolves merged source URIs to their live target.
    pub fn tracks_by_uri(&self) -> HashMap<&str, &TrackRecord> {
        let mut tracks = self
            .tracks
            .iter()
            .map(|track| (track.uri.as_str(), track))
            .collect::<HashMap<_, _>>();
        for (source, target) in &self.decisions.aliases {
            if let Some(&track) = tracks.get(target.as_str()) {
                tracks.insert(source.as_str(), track);
            }
        }
        tracks
    }

    pub fn removed_tracks(&self) -> &[TrackRecord] {
        &self.decisions.removed
    }

    pub fn is_retained(&self, uri: &str) -> bool {
        self.decisions.retained.contains(uri)
    }

    // Single insertions need just one ID. Never refresh the survivor with
    // metadata from a merged-away recording, or resurrect a removed track.
    pub(super) fn inactive_uri_id(&self, uri: &str) -> Option<TrackId> {
        let target = self.canonical_uri(uri);
        if target != uri
            && let Some(track) = self.tracks.iter().find(|track| track.uri == target)
        {
            return Some(track.id);
        }
        self.decisions
            .removed
            .iter()
            .find(|track| track.uri == target)
            .map(|track| track.id)
    }

    pub(super) fn inactive_uris(&self) -> impl Iterator<Item = &String> {
        self.decisions
            .removed
            .iter()
            .map(|track| &track.uri)
            .chain(self.decisions.aliases.keys())
    }

    /// Match only active IDs. An archived ID that resolves to a merge
    /// target is not a valid selection for another destructive operation.
    pub fn active_positions(&self, ids: &[TrackId]) -> Option<Vec<usize>> {
        self.resolve_active_positions(ids).ok()
    }

    pub(super) fn resolve_active_positions(
        &self,
        ids: &[TrackId],
    ) -> Result<Vec<usize>, super::UnknownTrack> {
        let mut positions = Vec::with_capacity(ids.len());
        for id in ids {
            if let Ok(i) = usize::try_from(id.0)
                && self.tracks.get(i).is_some_and(|t| t.id == *id)
            {
                positions.push(i);
            } else if ids.len() <= 8 {
                positions.push(
                    self.tracks
                        .iter()
                        .position(|t| t.id == *id)
                        .ok_or(super::UnknownTrack(*id))?,
                );
            } else {
                let mut wanted = ids.iter().map(|id| (*id, None)).collect::<HashMap<_, _>>();
                for (pos, track) in self.tracks.iter().enumerate() {
                    if let Some(slot) = wanted.get_mut(&track.id) {
                        *slot = Some(pos);
                    }
                }
                return ids
                    .iter()
                    .map(|id| wanted[id].ok_or(super::UnknownTrack(*id)))
                    .collect();
            }
        }
        Ok(positions)
    }

    /// Local removal never writes to the provider or deletes a source file.
    pub fn remove_tracks(&mut self, ids: &[TrackId]) -> Result<(), DecisionError> {
        let unique = ids.iter().copied().collect::<HashSet<_>>();
        let positions = self
            .active_positions(&unique.into_iter().collect::<Vec<_>>())
            .filter(|v| !v.is_empty())
            .ok_or(DecisionError::NotInLibrary)?;
        Arc::make_mut(&mut self.decisions)
            .removed
            .extend(self.tracks.extract(positions));
        Ok(())
    }

    pub fn restore_track(&mut self, uri: &str) -> Option<TrackId> {
        let uri = self.canonical_uri(uri).to_owned();
        let index = self
            .decisions
            .removed
            .iter()
            .position(|track| track.uri == uri)?;
        let decisions = Arc::make_mut(&mut self.decisions);
        let track = decisions.removed.remove(index);
        let id = track.id;
        decisions.retained.insert(track.uri.clone());
        self.tracks.push(track);
        Some(id)
    }

    /// Adds an explicitly chosen local library entry without saving it upstream.
    pub fn add_retune_track(&mut self, track: NewTrack) -> TrackId {
        let uri = self.canonical_uri(&track.uri).to_owned();
        if let Some(id) = self.restore_track(&uri) {
            return id;
        }
        let id = self.add(track);
        Arc::make_mut(&mut self.decisions).retained.insert(uri);
        id
    }

    pub fn merge_sources(&self, id: TrackId) -> Vec<&TrackRecord> {
        let Some(target) = self.get(id) else {
            return vec![];
        };
        let mut seen = HashSet::new();
        self.decisions
            .merges
            .iter()
            .flat_map(|merge| &merge.before)
            .filter(|track| {
                self.canonical_uri(&track.uri) == target.uri && seen.insert(track.uri.as_str())
            })
            .collect()
    }

    pub fn latest_merge_at(&self, id: TrackId) -> Option<u64> {
        let target = self.get(id)?;
        self.decisions
            .merges
            .iter()
            .rev()
            .find(|merge| merge.after.id == target.id)
            .map(|merge| merge.merged_at)
    }

    pub fn merge_tracks(
        &mut self,
        ids: &[TrackId],
        target: TrackMergeTarget,
        options: TrackMergeOptions,
    ) -> Result<TrackId, DecisionError> {
        self.merge_recorded(ids, target, options)
            .map(|record| record.target())
    }

    fn merge_inputs(
        &self,
        ids: &[TrackId],
    ) -> Result<(Vec<usize>, Vec<TrackRecord>), DecisionError> {
        let unique = ids.iter().copied().collect::<HashSet<_>>();
        if unique.len() < 2 || unique.len() != ids.len() {
            return Err(DecisionError::TooFewTracks);
        }
        let positions = self
            .active_positions(ids)
            .ok_or(DecisionError::NotInLibrary)?;
        let before = positions
            .iter()
            .map(|&pos| self.tracks[pos].clone())
            .collect::<Vec<_>>();
        let source = before[0].source;
        if before.iter().any(|track| track.source != source) {
            return Err(DecisionError::MixedMedia);
        }
        Ok((positions, before))
    }

    pub fn merge_recorded(
        &mut self,
        ids: &[TrackId],
        target: TrackMergeTarget,
        options: TrackMergeOptions,
    ) -> Result<MergeRecord, DecisionError> {
        let (positions, mut before) = self.merge_inputs(ids)?;
        let source = before[0].source;
        let target_id = match target {
            TrackMergeTarget::Existing(id) => {
                let pos = self
                    .active_positions(&[id])
                    .ok_or(DecisionError::TargetGone)?[0];
                let track = &self.tracks[pos];
                if track.source != source {
                    return Err(DecisionError::MixedMedia);
                }
                if !ids.contains(&id) {
                    before.push(track.clone());
                }
                id
            }
            TrackMergeTarget::New(track) => {
                if track.source != source
                    || track.uri.is_empty()
                    || self.known_tracks().any(|known| known.uri == track.uri)
                {
                    return Err(DecisionError::TargetNotNew);
                }
                self.push(*track)
            }
        };
        let target = self.track_mut(target_id).expect("validated target");
        Self::apply_edit(target, &options.edit);
        target.rating = options.rating;
        target.play_count = match options.play_count {
            MergePlayCount::Highest => before
                .iter()
                .map(|track| track.play_count)
                .max()
                .unwrap_or(0),
            MergePlayCount::Sum => before
                .iter()
                .fold(0u32, |sum, track| sum.saturating_add(track.play_count)),
            MergePlayCount::Custom(value) => value,
        };
        target.added_at = before.iter().filter_map(|track| track.added_at).min();
        target.last_played_at = before.iter().filter_map(|track| track.last_played_at).max();
        let record = MergeRecord {
            originals: before.iter().map(|t| t.id).collect(),
            after: target.clone(),
            merged_at: options.merged_at,
        };
        self.finish_merge(positions, before, record.after.clone(), record.merged_at);
        Ok(record)
    }

    fn finish_merge(
        &mut self,
        mut positions: Vec<usize>,
        before: Vec<TrackRecord>,
        after: TrackRecord,
        merged_at: u64,
    ) {
        let target_id = after.id;
        let decisions = Arc::make_mut(&mut self.decisions);
        let target_was_retained = !decisions.retained.insert(after.uri.clone());
        positions.retain(|&pos| self.tracks[pos].id != target_id);
        self.tracks.extract(positions);
        decisions.merges.push(TrackMerge {
            before,
            after,
            target_was_retained,
            merged_at,
        });
        decisions
            .rebuild_aliases()
            .expect("merging live identities cannot create cycles");
    }

    /// Undo the latest merge of this live entry. Later overlay edits and added
    /// plays remain on the chosen recording; the other originals are restored.
    pub fn undo_track_merge(&mut self, id: TrackId) -> Result<Vec<TrackId>, DecisionError> {
        let pos = self.active_positions(&[id]).ok_or(DecisionError::Removed)?[0];
        let current = self.tracks[pos].clone();
        let index = self
            .decisions
            .merges
            .iter()
            .rposition(|merge| merge.after.id == id)
            .ok_or(DecisionError::NotMerged)?;
        let decisions = Arc::make_mut(&mut self.decisions);
        let merge = decisions.merges.remove(index);
        let previous = merge.before.iter().find(|track| track.id == id);
        let mut restored = merge.before.clone();
        let added_plays = current.play_count.saturating_sub(merge.after.play_count);
        if let Some(previous) = previous {
            let mut target = current.clone();
            macro_rules! restore_unchanged {
                ($($field:ident),+ $(,)?) => { $(if target.$field == merge.after.$field { target.$field = previous.$field.clone(); })+ };
            }
            restore_unchanged!(
                name,
                art,
                alb,
                cat,
                orig_cat,
                rating,
                enabled,
                added_at,
                last_played_at
            );
            target.play_count = previous.play_count.saturating_add(added_plays);
            *restored
                .iter_mut()
                .find(|track| track.id == id)
                .expect("previous target") = target;
        } else if current != merge.after {
            let mut target = current;
            target.play_count = added_plays;
            restored.push(target);
        }
        if !merge.target_was_retained && previous.is_some() {
            decisions.retained.remove(&merge.after.uri);
        }
        self.tracks.extract(vec![pos]);
        let ids = restored.iter().map(|track| track.id).collect::<Vec<_>>();
        self.tracks.extend(restored);
        if !ids.contains(&id) {
            decisions.retained.remove(&merge.after.uri);
        }
        decisions
            .rebuild_aliases()
            .expect("undoing a live target preserves the merge graph");
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::{export_json, import};
    use std::time::Duration;

    fn source(uri: &str, name: &str) -> NewTrack {
        NewTrack {
            uri: uri.into(),
            name: name.into(),
            art: "Artist".into(),
            alb: "Album".into(),
            cat: "Pop".into(),
            duration: Duration::from_secs(162),
            ..NewTrack::default()
        }
    }

    fn options(play_count: MergePlayCount) -> TrackMergeOptions {
        TrackMergeOptions {
            edit: TrackEdit {
                cat: Some("Rock".into()),
                ..TrackEdit::default()
            },
            rating: Rating::new(4),
            play_count,
            merged_at: 100,
        }
    }

    #[test]
    fn removed_tracks_survive_refresh_restart_and_explicit_restore_with_original_identity() {
        let mut library = Library::new();
        let id = library.add(source("one", "Original"));
        library
            .edit(
                id,
                TrackEdit {
                    name: Some("My title".into()),
                    ..TrackEdit::default()
                },
            )
            .unwrap();
        library.set_track_rating(id, Rating::new(5)).unwrap();
        library.record_play("one", 42);
        let mut original = library.get(id).unwrap().clone();
        library.remove_tracks(&[id]).unwrap();
        assert_eq!(library.upsert(source("one", "Provider title")), id);
        assert_eq!(library.add_all([source("one", "Provider title")]), 0);
        library.upsert_all([source("one", "Provider title")]);
        assert!(library.tracks().is_empty());
        assert!(library.record_play("one", 50));
        original.play_count += 1;
        original.last_played_at = Some(50);
        let mut reopened = import(&export_json(&library)).unwrap();
        assert_eq!(reopened.restore_track("one"), Some(id));
        assert_eq!(reopened.get(id), Some(&original));
        assert!(reopened.is_retained("one"));
        assert!(reopened.add(source("two", "New")).0 > id.0);
    }

    #[test]
    fn relinking_survives_merge_undo_and_rejects_reserved_files() {
        let mut library = Library::new();
        let ids = ["file:///one", "file:///two"].map(|uri| library.add(source(uri, uri)));
        library
            .merge_tracks(
                &ids,
                TrackMergeTarget::Existing(ids[0]),
                options(MergePlayCount::Highest),
            )
            .unwrap();
        let before = library.clone();
        let change = |to: &str| BTreeMap::from([("file:///one".to_string(), to.to_string())]);
        assert!(library.relink_files(&change("file:///two")).is_err());
        assert_eq!(library, before);
        library.relink_files(&change("file:///moved")).unwrap();
        let mut library = import(&export_json(&library)).unwrap();
        assert_eq!(library.canonical_uri("file:///two"), "file:///moved");
        library.undo_track_merge(ids[0]).unwrap();
        assert_eq!(library.get(ids[0]).unwrap().uri, "file:///moved");
        assert_eq!(library.get(ids[1]).unwrap().uri, "file:///two");
    }

    #[test]
    fn three_way_merge_routes_future_plays_and_undo_preserves_later_edits_and_plays() {
        let mut library = Library::new();
        let ids = ["one", "two", "three"].map(|uri| library.add(source(uri, uri)));
        for (uri, plays) in [("one", 114), ("two", 0), ("three", 18)] {
            library.merge_history_absolute(uri, Some(plays), Some(10), Some(50));
        }
        library
            .merge_tracks(
                &ids,
                TrackMergeTarget::Existing(ids[0]),
                options(MergePlayCount::Highest),
            )
            .unwrap();
        assert_eq!(library.tracks().len(), 1);
        assert_eq!(library.get(ids[1]).unwrap().id, ids[0]);
        assert_eq!(library.tracks_by_uri()["three"].play_count, 114);
        library.upsert_all([
            source("two", "Must not replace target"),
            source("three", "Must not reappear"),
        ]);
        assert_eq!(library.get(ids[0]).unwrap().name, "one");
        assert_eq!(library.tracks().len(), 1);
        let mut library = import(&export_json(&library)).unwrap();
        assert!(library.record_play("two", 200));
        assert!(library.record_play("three", 201));
        library
            .edit(
                ids[0],
                TrackEdit {
                    name: Some("Later edit".into()),
                    ..TrackEdit::default()
                },
            )
            .unwrap();
        library.undo_track_merge(ids[0]).unwrap();
        assert_eq!(library.tracks().len(), 3);
        assert_eq!(library.get(ids[0]).unwrap().play_count, 116);
        assert_eq!(library.get(ids[0]).unwrap().name, "Later edit");
        assert_eq!(library.get(ids[0]).unwrap().cat, "Pop");
        assert_eq!(library.get(ids[0]).unwrap().last_played_at, Some(201));
        assert_eq!(library.get(ids[2]).unwrap().play_count, 18);
        assert!(library.track_aliases().is_empty());
        assert_eq!(import(&export_json(&library)).unwrap(), library);
    }

    #[test]
    fn nested_merges_and_a_new_target_can_be_undone_in_order() {
        let mut library = Library::new();
        let ids = ["one", "two", "three"].map(|uri| library.add(source(uri, uri)));
        library.merge_history_absolute("one", Some(10), None, None);
        library.merge_history_absolute("two", Some(20), None, None);
        library
            .merge_tracks(
                &ids[..2],
                TrackMergeTarget::Existing(ids[0]),
                options(MergePlayCount::Sum),
            )
            .unwrap();
        let new = library
            .merge_tracks(
                &[ids[0], ids[2]],
                TrackMergeTarget::New(Box::new(source("new", "Chosen"))),
                options(MergePlayCount::Custom(25)),
            )
            .unwrap();
        assert_eq!(library.canonical_uri("two"), "new");
        assert_eq!(library.get(new).unwrap().play_count, 25);
        let mut library = import(&export_json(&library)).unwrap();
        library.undo_track_merge(new).unwrap();
        assert!(library.get(new).is_none());
        assert_eq!(library.canonical_uri("two"), "one");
        assert_eq!(library.get(ids[0]).unwrap().play_count, 30);
        library.undo_track_merge(ids[0]).unwrap();
        assert_eq!(library.get(ids[0]).unwrap().play_count, 10);
        assert_eq!(library.get(ids[1]).unwrap().play_count, 20);
        assert_eq!(library.tracks().len(), 3);
    }

    #[test]
    fn additive_backup_preserves_disjoint_decisions_and_existing_conflicting_groups() {
        let mut incoming = Library::new();
        let ids = ["one", "two", "hidden"].map(|uri| incoming.add(source(uri, uri)));
        incoming
            .merge_tracks(
                &ids[..2],
                TrackMergeTarget::Existing(ids[0]),
                options(MergePlayCount::Sum),
            )
            .unwrap();
        incoming.remove_tracks(&[ids[2]]).unwrap();
        let mut target = Library::new();
        let existing = target.add(source("unrelated", "Keep"));
        target.merge(incoming.clone());
        let merged = target.get_by_uri("two").unwrap().id;
        assert_ne!(merged, existing);
        assert_eq!(target.removed_tracks().len(), 1);
        assert_eq!(target.remove_uris(&["one".into()]), 0);
        let mut target = import(&export_json(&target)).unwrap();
        target.undo_track_merge(merged).unwrap();
        assert_eq!(target.tracks().len(), 3);
        assert!(target.restore_track("hidden").is_some());
        assert_eq!(import(&export_json(&target)).unwrap(), target);

        let mut conflicting = Library::new();
        let existing = conflicting.add(source("two", "Local edit"));
        conflicting.merge(incoming);
        assert_eq!(conflicting.get(existing).unwrap().name, "Local edit");
        assert!(conflicting.get_by_uri("one").is_none());
        assert!(conflicting.track_aliases().is_empty());
        assert_eq!(conflicting.removed_tracks().len(), 1);
        assert_eq!(import(&export_json(&conflicting)).unwrap(), conflicting);
    }

    #[test]
    fn invalid_decisions_and_stale_selections_do_not_lose_records() {
        let mut library = Library::new();
        let ids = ["one", "two"].map(|uri| library.add(source(uri, uri)));
        let before = library.clone();
        assert!(
            library
                .merge_tracks(
                    &[ids[0], TrackId(999)],
                    TrackMergeTarget::Existing(ids[0]),
                    options(MergePlayCount::Sum)
                )
                .is_err()
        );
        assert!(library.remove_tracks(&[ids[0], TrackId(999)]).is_err());
        assert_eq!(library, before);
        library
            .merge_tracks(
                &ids,
                TrackMergeTarget::Existing(ids[0]),
                options(MergePlayCount::Sum),
            )
            .unwrap();
        let mut data = serde_json::to_value(&library).unwrap();
        data["tracks"] = serde_json::json!([]);
        assert!(serde_json::from_value::<Library>(data).is_err());
        let mut data = serde_json::to_value(&library).unwrap();
        let duplicate = data["decisions"]["merges"][0].clone();
        data["decisions"]["merges"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        assert!(serde_json::from_value::<Library>(data).is_err());
        library.remove_tracks(&[ids[0]]).unwrap();
        let mut library = import(&export_json(&library)).unwrap();
        library.upsert_all([source("two", "Still merged")]);
        assert!(library.tracks().is_empty());
        assert_eq!(library.restore_track("two"), Some(ids[0]));
        assert_eq!(library.tracks().len(), 1);
    }
}
