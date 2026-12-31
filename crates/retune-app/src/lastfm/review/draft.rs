use super::*;
use crate::message::{MessageCode, UserMessage};
use serde::Serialize;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportPageItem {
    pub source: SourceRow,
    pub decision: RowDecision,
    pub match_result: Option<MatchResult>,
    /// How sure this row's own match is, which can differ from its album's.
    pub confidence: Option<Confidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<usize>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ambiguous_choices: Vec<AlbumChoice>,
}

/// Indices refer to the authoritative page order, before any host sorting.
/// A completed row can participate in history without being accepted again.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDraft {
    /// Explicit picks in gesture order. Absence means use mapped rows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected: Option<Vec<usize>>,
    pub mapped: Vec<usize>,
    pub missing: Vec<usize>,
    pub album_row: Option<usize>,
    pub toggle: Option<ReviewAction>,
}

/// Transient input from one editor. Never stored in the importer or shared
/// with other views. Only a matching account, batch and source set may resume.
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewEdits {
    pub controls: ReviewControls,
    pub genre_edited: bool,
    pub selected_ids: Option<Vec<String>>,
}

impl ReviewEdits {
    fn resume(
        self,
        controls: &mut ReviewControls,
        draft: &mut ReviewDraft,
        rows: &[ImportPageItem],
    ) {
        if self.controls.scope != controls.scope {
            return;
        }
        let mut local = self.controls;
        if !self.genre_edited {
            local.genre = std::mem::take(&mut controls.genre);
        }
        local.whole_album &= local.import_content && draft.album_row.is_some();
        *controls = local;
        draft.selected = self.selected_ids.map(|ids| {
            if ids.is_empty() {
                return Vec::new();
            }
            let mut eligible: HashMap<_, _> = draft
                .mapped
                .iter()
                .chain(&draft.missing)
                .map(|&i| (rows[i].source.stable_id.as_str(), i))
                .collect();
            ids.iter()
                .filter_map(|id| eligible.remove(id.as_str()))
                .collect()
        });
    }
}

impl ImportPageView {
    /// Rebase editor input on this projection without changing saved options.
    pub fn resume_edits(&mut self, edits: ReviewEdits) {
        edits.resume(&mut self.controls, &mut self.draft, &self.rows);
    }

    /// Accept only mapped rows, in page order, even if explicit picks include
    /// unmapped rows a user is still correcting.
    pub fn review_selection(&self) -> impl Iterator<Item = &str> {
        let selected = self
            .draft
            .selected
            .as_ref()
            .map(|indices| indices.iter().copied().collect::<HashSet<_>>());
        self.draft
            .mapped
            .iter()
            .filter(move |i| selected.as_ref().is_none_or(|s| s.contains(*i)))
            .map(|&i| self.rows[i].source.stable_id.as_str())
    }
}

impl ReviewDraft {
    pub(crate) fn project(rows: &[ImportPageItem], archived: bool) -> Self {
        let mut draft = Self::default();
        for (index, row) in rows.iter().enumerate() {
            let result = row.match_result.as_ref();
            if draft.album_row.is_none()
                && result
                    .and_then(|r| r.selected_uri.as_deref())
                    .is_some_and(|uri| uri.starts_with("spotify:album:"))
            {
                draft.album_row = Some(index);
            }
            let id = &row.source.stable_id;
            match row.decision.status {
                RowStatus::Pending | RowStatus::Skipped if !archived => {
                    if row.decision.status == RowStatus::Pending {
                        draft.toggle = Some(ReviewAction::SkipAlbum);
                    } else {
                        draft.toggle.get_or_insert(ReviewAction::Restore);
                    }
                    let mapped = draft_mapping(result, id);
                    if mapped {
                        draft.mapped.push(index);
                    } else {
                        draft.missing.push(index);
                    }
                }
                _ => {}
            }
        }
        draft
    }
}

/// Returned only once the host durably queues the frozen decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ReviewStep {
    Stay,
    Advance,
    ArchiveRemainder,
}

/// Only the step is authoritative. A host may attach an already matched
/// neighbor after enqueue, without making acceptance depend on that read.
#[derive(Serialize, schemars::JsonSchema)]
pub struct ReviewReceipt {
    pub step: ReviewStep,
    pub prepared: Option<ImportPageView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub advance: Option<ReviewAdvance>,
}

impl PreparedApply {
    pub fn next_step(&self, session: &LastFmImportSessionV2) -> ReviewStep {
        let plan = match self {
            Self::Enqueue(plan) => plan,
            Self::Retry(retry) => &retry.original,
        };
        // A legacy plan may cover only part of its original page. Use the
        // same verified membership as retry validation, never a page ID alone.
        let legacy;
        let members = if plan.batch_source_ids.is_empty() {
            legacy = decision_batch(session, plan);
            legacy
                .as_ref()
                .map_or(&[][..], |batch| batch.source_ids.as_slice())
        } else {
            &plan.batch_source_ids
        };
        let has_remainder = if members.len() == plan.committed_ids.len() {
            false
        } else {
            let committed = plan.committed_ids.iter().collect::<HashSet<_>>();
            members
                .iter()
                .any(|id| !committed.contains(id) && is_actionable(session, id))
        };
        match (has_remainder, plan.archive_remainder) {
            (false, _) => ReviewStep::Advance,
            (true, false) => ReviewStep::Stay,
            (true, true) => ReviewStep::ArchiveRemainder,
        }
    }
}

#[derive(Default, Debug, Eq, PartialEq)]
pub struct ReviewCounts {
    pub fuzzy_groups: BTreeMap<String, Vec<String>>,
    pub count_modes: BTreeMap<String, CountMode>,
    pub resolved_counts: BTreeMap<String, u64>,
    pub locked_count_modes: BTreeSet<String>,
}

pub fn review_counts(
    session: &LastFmImportSessionV2,
    rows: &[&SourceRow],
    options: &PageOptions,
) -> ReviewCounts {
    let mut count_rows = BTreeMap::<String, Vec<&SourceRow>>::new();
    for row in rows {
        let decision = default_decision(session, &row.stable_id);
        let participates = match decision.status {
            RowStatus::Done => true,
            RowStatus::Pending | RowStatus::Skipped => {
                options.selected_track_ids.contains(&row.stable_id)
            }
            RowStatus::IgnoredAlbum | RowStatus::IgnoredArtist => false,
        };
        if !participates {
            continue;
        }
        let Some(target_uri) = session
            .matches
            .get(&row.stable_id)
            .and_then(|result| matched_track_uri(result, &row.stable_id))
        else {
            continue;
        };
        count_rows.entry(target_uri.clone()).or_default().push(*row);
    }
    // A single source with a single spelling never exposes a count control.
    count_rows.retain(|_, rows| rows.len() > 1 || rows.iter().any(|row| row.variants.len() > 1));
    if count_rows.is_empty() {
        return ReviewCounts::default();
    }
    let fuzzy_groups = count_rows
        .iter()
        .map(|(target, rows)| {
            (
                target.clone(),
                rows.iter().map(|row| row.stable_id.clone()).collect(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let visible_targets = fuzzy_groups.keys().cloned().collect::<BTreeSet<_>>();
    let count_modes = visible_targets
        .iter()
        .map(|target| {
            (
                target.clone(),
                session
                    .count_modes
                    .get(target)
                    .copied()
                    .unwrap_or(session.default_count_mode),
            )
        })
        .collect();
    let locked_count_modes = locked_count_modes(session)
        .into_iter()
        .filter(|target| visible_targets.contains(target))
        .collect();
    let resolved_counts = historical_counts_for_targets(session, &count_rows);
    ReviewCounts {
        fuzzy_groups,
        count_modes,
        resolved_counts,
        locked_count_modes,
    }
}

pub fn locked_count_modes(session: &LastFmImportSessionV2) -> BTreeSet<String> {
    let selected_ids = session
        .page_options
        .values()
        .filter(|options| options.include_historical_play_counts)
        .flat_map(|options| options.selected_track_ids.iter())
        .collect::<BTreeSet<_>>();
    session
        .rows
        .iter()
        .filter(|row| {
            default_decision(session, &row.stable_id).status == RowStatus::Done
                && selected_ids.contains(&row.stable_id)
        })
        .filter_map(|row| {
            session
                .matches
                .get(&row.stable_id)
                .and_then(|result| matched_track_uri(result, &row.stable_id))
        })
        .collect()
}

pub fn empty_track_match(row: &SourceRow) -> MatchResult {
    MatchResult {
        source_id: row.stable_id.clone(),
        search_term: track_search_term(&row.artist, &row.track),
        confidence: None,
        selected_uri: None,
        candidates: Default::default(),
        track_matches: BTreeMap::new(),
    }
}

pub fn selected_batch_track_candidates(
    session: &LastFmImportSessionV2,
    batch: &ImportBatch,
) -> Vec<AlbumCandidate> {
    batch
        .source_ids
        .iter()
        .filter_map(|id| {
            let result = session.matches.get(id)?;
            let selected = result.selected_uri.as_deref()?;
            let uri = if selected.starts_with("spotify:track:") {
                selected
            } else {
                result.track_matches.get(id)?.as_str()
            };
            // A standalone candidate identifies a track choice, including a release override.
            let candidate = result
                .candidates
                .iter()
                .find(|candidate| candidate.uri == uri && uri.starts_with("spotify:track:"))?;
            Some((uri.to_owned(), candidate.clone()))
        })
        .collect::<BTreeMap<_, _>>()
        .into_values()
        .collect()
}

/// Missing matches lead the original batch order. Building shared suggestions
/// is only necessary when at least one active source lacks a track.
pub fn review_items(
    session: &LastFmImportSessionV2,
    batch: &ImportBatch,
    rows: &[&SourceRow],
) -> Vec<ImportPageItem> {
    let (missing, ready): (Vec<_>, Vec<_>) = rows.iter().copied().partition(|row| {
        is_actionable(session, &row.stable_id)
            && session
                .matches
                .get(&row.stable_id)
                .and_then(|result| matched_track_uri(result, &row.stable_id))
                .is_none()
    });
    let mut items = Vec::with_capacity(rows.len());
    if !missing.is_empty() {
        let chosen = selected_batch_track_candidates(session, batch);
        for row in missing {
            let mut item = page_item(session, row);
            for candidate in shared_track_candidates(row, &chosen) {
                let result = item
                    .match_result
                    .get_or_insert_with(|| empty_track_match(row));
                if let Some(existing) = result
                    .candidates_mut()
                    .iter_mut()
                    .find(|existing| existing.uri == candidate.uri)
                {
                    existing.relation = candidate.relation;
                } else {
                    result.candidates_mut().push(candidate);
                }
            }
            items.push(item);
        }
    }
    items.extend(ready.into_iter().map(|row| page_item(session, row)));
    for item in &mut items {
        let result = item.match_result.as_ref();
        item.confidence = result.and_then(|result| confidence(result, &item.source.stable_id));
    }
    items
}

/// A track chosen on its own is judged by its own relation to the source.
/// Every other row shares the confidence of its album.
fn confidence(result: &MatchResult, id: &str) -> Option<Confidence> {
    let target = matched_track_uri(result, id);
    let standalone = target.and_then(|uri| result.candidates.iter().find(|c| c.uri == uri));
    match standalone.map(|candidate| candidate.relation) {
        Some(Some(AlbumRelation::BestMatch)) => Some(Confidence::Exact),
        Some(Some(_)) => Some(Confidence::Likely),
        Some(None) if !selects_album(result) => Some(Confidence::Low),
        _ => result.confidence,
    }
}

fn selects_album(result: &MatchResult) -> bool {
    let selected = result.selected_uri.as_deref();
    selected.is_some_and(|uri| uri.starts_with("spotify:album:"))
}

/// Whether the chosen release can be accepted without looking at its rows.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AlbumMatch {
    pub strong: bool,
    /// Tracks on the release that Last.fm has no plays for.
    pub extra_track_count: usize,
}

impl AlbumMatch {
    /// Strong when the artist is the same and every row has a different track
    /// of a release that holds the whole source album.
    pub(crate) fn project(artist: &str, rows: &[ImportPageItem], draft: &ReviewDraft) -> Self {
        Self::strong(artist, rows, draft).unwrap_or_default()
    }

    fn strong(artist: &str, rows: &[ImportPageItem], draft: &ReviewDraft) -> Option<Self> {
        let chosen = rows[draft.album_row?].match_result.as_ref()?;
        let selected = chosen.selected_uri.as_ref()?;
        let album = chosen.candidates.iter().find(|c| &c.uri == selected)?;
        let superset = match album.relation? {
            AlbumRelation::BestMatch => false,
            AlbumRelation::Superset => true,
            AlbumRelation::SameSongs => return None,
        };
        if normalize_for_match(artist) != normalize_for_match(&album.artist) {
            return None;
        }
        let tracks: BTreeSet<_> = album.track_uris.iter().collect();
        let mut used = BTreeSet::new();
        for row in rows {
            let result = row.match_result.as_ref()?;
            let uri = matched_track_uri(result, &row.source.stable_id)?;
            let guessed = row.confidence == Some(Confidence::Low)
                && result
                    .candidates
                    .iter()
                    .any(|c| c.uri == uri && c.relation.is_none());
            if guessed || !tracks.contains(&uri) || !used.insert(uri) {
                return None;
            }
        }
        Some(Self {
            strong: true,
            extra_track_count: if superset {
                tracks.len() - used.len()
            } else {
                0
            },
        })
    }
}

fn page_item(session: &LastFmImportSessionV2, row: &SourceRow) -> ImportPageItem {
    ImportPageItem {
        source: row.clone(),
        decision: default_decision(session, &row.stable_id),
        confidence: None,
        suggestion: None,
        ambiguous_choices: vec![],
        match_result: session.matches.get(&row.stable_id).cloned(),
    }
}

fn draft_mapping(result: Option<&MatchResult>, id: &str) -> bool {
    result.is_some_and(|r| {
        let uri = r.track_matches.get(id).or_else(|| {
            r.selected_uri
                .as_ref()
                .filter(|u| u.starts_with("spotify:track:"))
        });
        uri.is_some_and(|uri| r.candidates.iter().any(|c| c.track_uris.contains(uri)))
    })
}

/// Only editable fields cross the host boundary. Membership and completed
/// history are resolved from the current review inside the write transition.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewControls {
    pub scope: String,
    pub import_content: bool,
    pub include_historical_play_counts: bool,
    pub whole_album: bool,
    pub genre: String,
    pub rating: Option<u8>,
}

impl ReviewControls {
    // Ephemeral equality check, never authorization or persistent identity.
    fn scope(session: &LastFmImportSessionV2, batch: &ImportBatch) -> String {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        (
            &session.cache_id,
            &session.lastfm_username,
            &session.spotify_account_id,
            batch.page,
            &batch.source_ids,
        )
            .hash(&mut hash);
        format!("{:016x}", hash.finish())
    }

    pub(crate) fn project(
        session: &LastFmImportSessionV2,
        batch: &ImportBatch,
        options: &PageOptions,
        draft: &ReviewDraft,
    ) -> Self {
        Self {
            scope: Self::scope(session, batch),
            import_content: options.import_content,
            include_historical_play_counts: options.include_historical_play_counts,
            whole_album: options.whole_album && draft.album_row.is_some(),
            genre: options.genre.clone().unwrap_or_default(),
            rating: options.rating,
        }
    }

    pub(crate) fn prefill_genre(&mut self, options: &PageOptions, suggestion: Option<&str>) {
        self.genre = options
            .genre
            .as_deref()
            .or(suggestion)
            .unwrap_or_default()
            .to_owned();
    }

    pub(crate) fn options(
        self,
        session: &LastFmImportSessionV2,
        batch_id: u32,
        artist: &str,
        album: &str,
        selection: Option<&[String]>,
    ) -> Result<PageOptions, UserMessage> {
        let batches = review_batches_for_read(session);
        let batch = batches
            .iter()
            .find(|b| b.page == batch_id)
            .filter(|b| self.scope == Self::scope(session, b))
            .ok_or(MessageCode::ImportReviewChanged)?;
        let previous = session
            .page_options
            .get(&batch_options_key(batch_id))
            .or_else(|| session.page_options.get(&format!("{artist}\u{1f}{album}")));
        let mut selected_track_ids = BTreeSet::new();
        let mut selected = selection.map(|ids| ids.iter().collect::<HashSet<_>>());
        if selected
            .as_ref()
            .zip(selection)
            .is_some_and(|(set, ids)| set.len() != ids.len())
        {
            return Err("Duplicate Last.fm selection.".into());
        }
        let archived = batch
            .source_ids
            .iter()
            .any(|id| session.archived_source_ids.contains(id) && is_reviewable(session, id));
        for id in &batch.source_ids {
            let keep = match default_decision(session, id).status {
                RowStatus::Done => previous.is_some_and(|o| o.selected_track_ids.contains(id)),
                RowStatus::Pending | RowStatus::Skipped => {
                    !archived
                        && draft_mapping(session.matches.get(id), id)
                        && selected.as_mut().is_none_or(|ids| ids.remove(id))
                }
                _ => false,
            };
            if keep {
                selected_track_ids.insert(id.clone());
            }
        }
        if selected.is_some_and(|ids| !ids.is_empty()) {
            return Err(MessageCode::ImportReviewChanged
                .saying("The selected Last.fm tracks changed. Refresh before accepting."));
        }
        Ok(PageOptions {
            import_content: self.import_content,
            include_historical_play_counts: self.include_historical_play_counts,
            whole_album: self.whole_album,
            genre: (!self.genre.is_empty()).then_some(self.genre),
            rating: self.rating,
            selected_track_ids,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(uri: &str, relation: Option<AlbumRelation>, tracks: &[&str]) -> AlbumCandidate {
        serde_json::from_value(serde_json::json!({
            "uri": uri, "name": "", "artist": "The Artist", "trackUris": tracks, "relation": relation,
        }))
        .unwrap()
    }

    fn row(id: &str, target: Option<&str>, candidates: Vec<AlbumCandidate>) -> ImportPageItem {
        let result = MatchResult {
            source_id: id.into(),
            search_term: String::new(),
            confidence: Some(Confidence::Likely),
            selected_uri: Some("spotify:album:release".into()),
            candidates: std::sync::Arc::new(candidates),
            track_matches: target
                .map(|uri| (id.into(), uri.into()))
                .into_iter()
                .collect(),
        };
        ImportPageItem {
            source: serde_json::from_value(serde_json::json!({
                "stableId": id, "artist": "", "album": "", "track": "",
                "playCount": 1, "earliest": 0, "latest": 0, "variants": [],
            }))
            .unwrap(),
            decision: RowDecision::default(),
            confidence: confidence(&result, id),
            match_result: Some(result),
            suggestion: None,
            ambiguous_choices: vec![],
        }
    }

    const ONE: &str = "spotify:track:one";
    const TWO: &str = "spotify:track:two";

    #[test]
    fn a_strong_album_has_the_artist_and_a_track_of_its_own_for_every_row() {
        let advise = |artist, relation, tracks: &[&str], targets: [Option<&str>; 2]| {
            let album = candidate("spotify:album:release", relation, tracks);
            let rows = targets.map(|target| {
                let id = target.unwrap_or("missing");
                row(id, target, vec![album.clone()])
            });
            let draft = ReviewDraft::project(&rows, false);
            let found = AlbumMatch::project(artist, &rows, &draft);
            (found.strong, found.extra_track_count)
        };
        let both = [Some(ONE), Some(TWO)];
        let best = Some(AlbumRelation::BestMatch);
        let superset = Some(AlbumRelation::Superset);
        let bonus = [ONE, TWO, "spotify:track:bonus"];
        assert_eq!(advise("the-artist", best, &[ONE, TWO], both), (true, 0));
        assert_eq!(advise("THE ARTIST", superset, &bonus, both), (true, 1));
        let refused = (false, 0);
        for relation in [Some(AlbumRelation::SameSongs), None] {
            assert_eq!(advise("The Artist", relation, &bonus, both), refused);
        }
        assert_eq!(advise("The Other Artist", best, &[ONE, TWO], both), refused);
        let twice = [Some(ONE), Some(ONE)];
        assert_eq!(advise("The Artist", best, &[ONE, TWO], twice), refused);
        assert_eq!(advise("The Artist", best, &[ONE], both), refused);
        let unmatched = [Some(ONE), None];
        assert_eq!(advise("The Artist", best, &[ONE, TWO], unmatched), refused);
        let none = AlbumMatch::project("The Artist", &[], &ReviewDraft::default());
        assert!(!none.strong);
    }

    #[test]
    fn a_track_chosen_on_its_own_has_its_own_confidence() {
        let album = candidate(
            "spotify:album:release",
            Some(AlbumRelation::BestMatch),
            &[ONE],
        );
        let with = |relation| {
            row(
                "a",
                Some(ONE),
                vec![album.clone(), candidate(ONE, relation, &[ONE])],
            )
        };
        assert_eq!(
            row("a", Some(ONE), vec![album.clone()]).confidence,
            Some(Confidence::Likely)
        );
        // An unrelated track inside a chosen album keeps the album's confidence.
        assert_eq!(with(None).confidence, Some(Confidence::Likely));
        assert_eq!(
            with(Some(AlbumRelation::BestMatch)).confidence,
            Some(Confidence::Exact)
        );
        assert_eq!(
            with(Some(AlbumRelation::Superset)).confidence,
            Some(Confidence::Likely)
        );

        let mut guessed = with(None);
        let result = guessed.match_result.as_mut().unwrap();
        result.confidence = Some(Confidence::Low);
        guessed.confidence = confidence(result, "a");
        let rows = [guessed];
        let draft = ReviewDraft::project(&rows, false);
        assert!(!AlbumMatch::project("The Artist", &rows, &draft).strong);

        let mut alone = with(None).match_result.unwrap();
        alone.selected_uri = Some(ONE.into());
        assert_eq!(confidence(&alone, "a"), Some(Confidence::Low));
    }
}
