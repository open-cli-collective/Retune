//! One immutable projection per importer refresh. Navigation spans the whole
//! queue, but only the requested window needs labels or failure details.
use super::*;
use crate::message::{MessageCode, UserMessage};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum QueueSort {
    Plays,
    Artist,
    Batch,
    LastPlayed,
}

impl QueueSort {
    /// Accepted batches that have not been saved yet lead every order.
    fn numbers(self, item: &ImportQueueItem) -> std::cmp::Reverse<(bool, u64, usize)> {
        let (first, second) = match self {
            Self::Plays => (item.remaining_play_count, item.source_count),
            Self::LastPlayed => (item.latest, 0),
            Self::Batch => (0, item.source_count),
            Self::Artist => (0, 0),
        };
        std::cmp::Reverse((item.status == Some(QueueStatus::Failed), first, second))
    }
    fn labels(self, item: &ImportQueueItem) -> (String, Option<String>) {
        (
            item.artist.to_lowercase(),
            (self == Self::Artist).then(|| item.album.to_lowercase()),
        )
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum QueueRequest {
    Open {
        base: Option<u64>,
        sort: QueueSort,
        query: String,
        archived: bool,
        selected: Option<u32>,
    },
    Focus {
        revision: u64,
        sort: QueueSort,
        query: String,
        archived: bool,
        selected: u32,
    },
    Sort {
        revision: u64,
        sort: QueueSort,
    },
    Filter {
        selected: Option<u32>,
        sort: QueueSort,
        archived: bool,
        revision: u64,
        query: String,
    },
    Rows {
        revision: u64,
        pages: Vec<u32>,
    },
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QueueWindow {
    pub revision: u64,
    pub items: Vec<ImportQueueItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<ReviewCursor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<Vec<QueueEntry>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patch: Option<QueuePatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matches: Option<Vec<u32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<Vec<u32>>,
}

/// Remove all touched pages from the prior order, then insert replacements
/// at their final ranks in ascending order. The flag carries filter membership.
#[derive(Serialize, schemars::JsonSchema)]
pub struct QueuePatch {
    pub base: u64,
    pub removed: Vec<u32>,
    pub entries: Vec<(usize, QueueEntry, bool)>,
}

/// Page, total plays, imported plays, remaining plays, status, archived,
/// remaining. Only the first two if nothing was imported or decided yet.
#[derive(Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[schemars(with = "QueueEntrySchema")]
pub struct QueueEntry(pub u32, u64, u64, u64, Option<QueueStatus>, bool, bool);

#[derive(schemars::JsonSchema)]
#[schemars(untagged)]
#[allow(dead_code)]
enum QueueEntrySchema {
    Untouched(u32, u64),
    Full(u32, u64, u64, u64, Option<QueueStatus>, bool, bool),
}

impl From<&ImportQueueItem> for QueueEntry {
    fn from(row: &ImportQueueItem) -> Self {
        QueueEntry(
            row.page,
            row.play_count,
            row.imported_play_count,
            row.remaining_play_count,
            row.status,
            row.archived,
            row.remaining,
        )
    }
}

// Most batches are pending with every play still outstanding.
impl Serialize for QueueEntry {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self(page, total, imported, remaining, status, archived, pending) = *self;
        if imported == 0 && total == remaining && status.is_none() && !archived && pending {
            (page, total).serialize(serializer)
        } else {
            (page, total, imported, remaining, status, archived, pending).serialize(serializer)
        }
    }
}

fn folded(value: &str) -> String {
    let mut key = String::with_capacity(value.len());
    queue::append_label(&mut key, value);
    key
}
fn prepare(item: &mut ImportQueueItem) {
    if item.name != item.album {
        queue::append_label(&mut item.source_search, &item.name);
    }
    if let Some(status) = item.status {
        queue::append_label(
            &mut item.source_search,
            match status {
                QueueStatus::Done => "done",
                QueueStatus::Skipped => "skipped",
                QueueStatus::Failed => "failed",
                QueueStatus::IgnoredAlbum => "ignored-album",
                QueueStatus::IgnoredArtist => "ignored-artist",
            },
        );
    }
    if let Some(error) = &item.error {
        queue::append_label(&mut item.source_search, error);
    }
    if let Some(code) = item.error_code {
        queue::append_label(
            &mut item.source_search,
            match code {
                ApplyFailureCode::SpotifyQuotaExhausted => "spotify-quota-exhausted",
                ApplyFailureCode::SpotifyRateLimited => "spotify-rate-limited",
                ApplyFailureCode::ApplyFailed => "apply-failed",
            },
        );
    }
}
fn terms(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(folded)
        .filter(|term| !term.is_empty())
        .collect::<Vec<_>>()
}
fn matches(item: &ImportQueueItem, term: &str) -> bool {
    item.source_search.contains(term)
        || [
            item.custom_batch,
            item.collection_shaped,
            item.remaining,
            item.archived,
        ]
        .iter()
        .any(|&flag| (if flag { "true" } else { "false" }).contains(term))
        || (term.bytes().all(|c| c.is_ascii_digit())
            && [
                item.page as u64,
                item.album_label_count as u64,
                item.play_count,
                item.imported_play_count,
                item.remaining_play_count,
                item.latest,
                item.source_count as u64,
                item.album_entities as u64,
                item.track_entities as u64,
            ]
            .into_iter()
            .chain(item.retry_at)
            .any(|n| n.to_string().contains(term)))
}
/// A new or structurally replaced session always starts with a full rebuild.
/// Only callers that can prove stable membership may record narrower edits.
#[derive(Default)]
pub struct QueueChanges {
    pages: Option<BTreeSet<u32>>,
    progress: std::sync::OnceLock<ReviewProgress>,
}

impl QueueChanges {
    pub fn progress(
        &self,
        session: &LastFmImportSessionV2,
        pending: &PendingApplies,
    ) -> ReviewProgress {
        if pending.is_empty() {
            *self
                .progress
                .get_or_init(|| ReviewProgress::calculate(session, pending))
        } else {
            ReviewProgress::calculate(session, pending)
        }
    }
    pub fn changed(&mut self, page: u32) {
        self.progress.take();
        self.display_changed(page);
    }
    pub fn display_changed(&mut self, page: u32) {
        if let Some(pages) = &mut self.pages {
            pages.insert(page);
        }
    }
}

mod navigation;
pub use navigation::ReviewCursor;
use navigation::ReviewFocus;

#[derive(Default)]
pub struct ReviewSession {
    focus: Option<ReviewFocus>,
    revision: u64,
    owner: Option<(String, String, Option<String>)>,
    items: Vec<ImportQueueItem>,
    orders: [std::sync::OnceLock<Vec<usize>>; 4],
    positions: HashMap<u32, usize>,
    hidden: BTreeSet<u32>,
    failed: BTreeSet<u32>,
}
impl ReviewSession {
    pub fn clear(&mut self) {
        *self = Self {
            revision: self.revision,
            ..Self::default()
        };
    }
    #[cfg(test)]
    pub fn open(
        &mut self,
        session: &LastFmImportSessionV2,
        items: Vec<ImportQueueItem>,
        sort: QueueSort,
        query: &str,
        archived: bool,
        selected: Option<u32>,
    ) -> QueueWindow {
        self.hidden.clear();
        self.failed.clear();
        self.install(session, items);
        self.window(sort, query, archived, selected)
    }

    fn install(&mut self, session: &LastFmImportSessionV2, mut items: Vec<ImportQueueItem>) {
        self.owner = Some((
            session.cache_id.clone(),
            session.lastfm_username.clone(),
            session.spotify_account_id.clone(),
        ));
        for item in &mut items {
            prepare(item);
        }
        self.positions = items
            .iter()
            .enumerate()
            .map(|(i, row)| (row.page, i))
            .collect();
        self.items = items;
        self.orders = Default::default();
    }

    /// Reuse the projected rows under the resident session lock. Jobs and
    /// cooldowns have a separate lifetime from persisted batch changes.
    pub fn refresh(
        &mut self,
        session: &LastFmImportSessionV2,
        hints: &mut QueueRowHints,
        jobs: &[ReviewApplyJob],
        changes: &mut QueueChanges,
        retry_at: Option<u64>,
        request: QueueRequest,
    ) -> Result<QueueWindow, UserMessage> {
        let QueueRequest::Open {
            base,
            sort,
            query,
            archived,
            selected,
        } = request
        else {
            return self.read(session, request);
        };
        let failed = jobs
            .iter()
            .filter_map(|job| {
                plans::failed_scope(session, job).map(|(page, partial)| (page, (job, partial)))
            })
            .collect::<HashMap<_, _>>();
        let mut dirty = changes
            .pages
            .take()
            .filter(|_| self.owns(session) && self.items.len() == session.batches.len());
        if let Some(pages) = &mut dirty {
            pages.extend(&self.failed);
            pages.extend(failed.keys());
        }
        let updates = dirty.and_then(|pages| {
            pages
                .into_iter()
                .map(|page| {
                    let index = *self.positions.get(&page)?;
                    let batch = session
                        .batches
                        .get(index)
                        .filter(|batch| batch.page == page)?;
                    let rows = hints.lookup(session, index, batch)?;
                    let mut item = queue_item(session, batch, &rows, failed.get(&page).copied())?;
                    item.apply_cooldown(retry_at);
                    prepare(&mut item);
                    Some((index, item))
                })
                .collect::<Option<Vec<_>>>()
        });
        let hidden = hints.hidden(session, jobs);
        let mut delta = None;
        if let Some(updates) = updates {
            if base == Some(self.revision) {
                let mut pages = hidden
                    .symmetric_difference(&self.hidden)
                    .copied()
                    .collect::<BTreeSet<_>>();
                for (index, row) in &updates {
                    if !hidden.contains(&row.page) && self.items[*index] != *row {
                        pages.insert(row.page);
                    }
                }
                if pages.len() <= 64 {
                    delta = Some(pages);
                }
            }
            // Reinsert a handful of moved rows. Large edits rebuild affected
            // orders lazily instead of repeatedly shifting a long vector.
            let small = updates.len() <= 8;
            for (index, item) in updates {
                let old = &self.items[index];
                for sort in [
                    QueueSort::Plays,
                    QueueSort::Artist,
                    QueueSort::Batch,
                    QueueSort::LastPlayed,
                ] {
                    let cached = &mut self.orders[sort as usize];
                    let Some(order) = cached.get_mut() else {
                        continue;
                    };
                    if sort.numbers(old) == sort.numbers(&item)
                        && old.artist == item.artist
                        && (sort != QueueSort::Artist || old.album == item.album)
                    {
                        continue;
                    }
                    if !small {
                        cached.take();
                        continue;
                    }
                    let from = order
                        .iter()
                        .position(|&i| i == index)
                        .expect("complete queue order");
                    order.remove(from);
                    let labels = sort.labels(&item);
                    let to = order.partition_point(|&i| {
                        let other = &self.items[i];
                        sort.numbers(other)
                            .cmp(&sort.numbers(&item))
                            .then_with(|| sort.labels(other).cmp(&labels))
                            .then_with(|| other.page.cmp(&item.page))
                            .is_lt()
                    });
                    order.insert(to, index);
                }
                self.items[index] = item;
            }
        } else {
            // Keep even temporarily hidden batches so completed jobs can
            // reveal them without shifting positions in the projection.
            let failures = jobs
                .iter()
                .filter(|job| job.status == ApplyJobStatus::Failed)
                .cloned()
                .collect::<Vec<_>>();
            let mut page = hints.all(session, &failures)?;
            for item in &mut page.items {
                item.apply_cooldown(retry_at);
            }
            self.install(session, page.items);
        }
        self.hidden = hidden;
        self.failed = failed.into_keys().collect();
        if self.positions.len() == session.batches.len()
            && self.items.len() == session.batches.len()
            && !session.batches.is_empty()
        {
            changes.pages = Some(BTreeSet::new());
        }
        if let Some(pages) = delta {
            let mut window = self.patch(sort, &query, pages);
            window.cursor = Some(self.focus(sort, &query, archived, selected));
            return Ok(window);
        }
        Ok(self.window(sort, &query, archived, selected))
    }

    fn patch(&mut self, sort: QueueSort, query: &str, pages: BTreeSet<u32>) -> QueueWindow {
        let base = self.revision;
        let mut patch = QueuePatch {
            base,
            removed: vec![],
            entries: vec![],
        };
        if !pages.is_empty() {
            self.revision += 1;
        }
        let mut window = self.filter("");
        if !pages.is_empty() {
            let terms = terms(query);
            patch.removed = pages
                .iter()
                .filter(|id| self.hidden.contains(id))
                .copied()
                .collect();
            let wanted = pages.len() - patch.removed.len();
            if wanted > 0 {
                for (rank, row) in self
                    .order(sort)
                    .iter()
                    .map(|&i| &self.items[i])
                    .filter(|row| !self.hidden.contains(&row.page))
                    .enumerate()
                {
                    if pages.contains(&row.page) {
                        patch.entries.push((
                            rank,
                            QueueEntry::from(row),
                            terms.iter().all(|term| matches(row, term)),
                        ));
                        window.items.push(display(row));
                        if patch.entries.len() == wanted {
                            break;
                        }
                    }
                }
            }
        }
        window.patch = Some(patch);
        window
    }

    fn owns(&self, session: &LastFmImportSessionV2) -> bool {
        self.owner.as_ref().is_some_and(|(cache, user, account)| {
            cache == &session.cache_id
                && user == &session.lastfm_username
                && account == &session.spotify_account_id
        })
    }

    fn window(
        &mut self,
        sort: QueueSort,
        query: &str,
        archived: bool,
        selected: Option<u32>,
    ) -> QueueWindow {
        self.revision += 1;
        let order = self.order(sort);
        let mut result = self.filter(query);
        let mut index = Vec::with_capacity(order.len());
        let matching = result
            .matches
            .as_ref()
            .map(|ids| ids.iter().copied().collect::<HashSet<_>>());
        for &i in order {
            let row = &self.items[i];
            if self.hidden.contains(&row.page) {
                continue;
            }
            index.push(QueueEntry::from(row));
            if Some(row.page) == selected
                || (result.items.len() < 64
                    && row.archived == archived
                    && (archived || row.remaining || row.status == Some(QueueStatus::Failed))
                    && matching.as_ref().is_none_or(|ids| ids.contains(&row.page)))
            {
                result.items.push(display(row));
            }
        }

        result.index = Some(index);
        result.cursor = Some(self.focus(sort, query, archived, selected));
        result
    }
    fn order(&self, sort: QueueSort) -> &[usize] {
        self.orders[sort as usize].get_or_init(|| {
            let items = &self.items;
            let keys: Vec<_> = items.iter().map(|item| sort.labels(item)).collect();
            let mut order: Vec<_> = (0..items.len()).collect();
            order.sort_unstable_by_key(|&i| (sort.numbers(&items[i]), &keys[i], items[i].page));
            order
        })
    }
    fn filter(&self, query: &str) -> QueueWindow {
        let terms = terms(query);
        let matches = (!terms.is_empty()).then(|| {
            self.items
                .iter()
                .filter(|item| !self.hidden.contains(&item.page))
                .filter(|item| terms.iter().all(|term| matches(item, term)))
                .map(|item| item.page)
                .collect()
        });
        QueueWindow {
            revision: self.revision,
            items: vec![],
            cursor: None,
            matches,
            index: None,
            patch: None,
            order: None,
        }
    }
    pub fn read(
        &mut self,
        session: &LastFmImportSessionV2,
        request: QueueRequest,
    ) -> Result<QueueWindow, UserMessage> {
        let stale = || UserMessage::from(MessageCode::ImportQueueExpired);
        let revision = match &request {
            QueueRequest::Open { .. } => return Err(stale()),
            QueueRequest::Focus { revision, .. }
            | QueueRequest::Sort { revision, .. }
            | QueueRequest::Filter { revision, .. }
            | QueueRequest::Rows { revision, .. } => *revision,
        };
        if revision != self.revision
            || session.phase == ImportPhase::Suspended
            || !self.owns(session)
        {
            return Err(stale());
        }
        match request {
            QueueRequest::Focus {
                sort,
                query,
                archived,
                selected,
                ..
            } => {
                let mut window = self.filter("");
                window.cursor = Some(self.focus(sort, &query, archived, Some(selected)));
                Ok(window)
            }
            QueueRequest::Sort { sort, .. } => {
                let mut window = self.filter("");
                window.order = Some(
                    self.order(sort)
                        .iter()
                        .map(|&i| self.items[i].page)
                        .filter(|page| !self.hidden.contains(page))
                        .collect(),
                );
                Ok(window)
            }
            QueueRequest::Filter {
                selected,
                query,
                archived,
                sort,
                ..
            } => {
                let mut window = self.filter(&query);
                if let Some(ids) = &window.matches {
                    let matching = ids.iter().copied().collect::<HashSet<_>>();
                    window.cursor = selected.map(|id| {
                        self.resolve_cursor(sort, archived, Some(id), |row| {
                            matching.contains(&row.page)
                        })
                    });
                    window.items = self
                        .order(sort)
                        .iter()
                        .map(|&i| &self.items[i])
                        .filter(|row| {
                            row.archived == archived
                                && (archived
                                    || row.remaining
                                    || row.status == Some(QueueStatus::Failed))
                                && matching.contains(&row.page)
                        })
                        .take(64)
                        .map(display)
                        .collect();
                } else if selected.is_some() {
                    window.cursor = Some(self.focus(sort, &query, archived, selected));
                }
                Ok(window)
            }
            QueueRequest::Rows { pages, .. } if pages.len() <= LASTFM_QUEUE_PAGE_LIMIT => {
                let mut window = self.filter("");
                for page in pages {
                    if self.hidden.contains(&page) {
                        return Err(stale());
                    }
                    window.items.push(display(
                        &self.items[*self.positions.get(&page).ok_or_else(stale)?],
                    ));
                }
                Ok(window)
            }
            _ => Err("Invalid Last.fm queue window.".into()),
        }
    }
}
impl ImportQueueItem {
    pub(crate) fn apply_cooldown(&mut self, retry_at: Option<u64>) {
        if matches!(
            self.error_code,
            Some(ApplyFailureCode::SpotifyRateLimited | ApplyFailureCode::SpotifyQuotaExhausted)
        ) {
            self.retry_at = retry_at;
        }
    }
}
fn display(item: &ImportQueueItem) -> ImportQueueItem {
    let mut row = item.clone();
    row.source_search.clear();
    row
}
