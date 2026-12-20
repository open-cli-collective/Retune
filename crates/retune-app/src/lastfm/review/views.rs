//! One immutable projection per importer refresh. Navigation spans the whole
//! queue, but only the requested window needs labels or failure details.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum QueueSort {
    Plays,
    Artist,
    Batch,
    LastPlayed,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum QueueRequest {
    Open {
        sort: QueueSort,
        query: String,
        archived: bool,
        selected: Option<u32>,
    },
    Sort {
        revision: u64,
        sort: QueueSort,
    },
    Filter {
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueWindow {
    pub revision: u64,
    pub items: Vec<ImportQueueItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<Vec<QueueEntry>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matches: Option<Vec<u32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<Vec<u32>>,
}

// Page, total plays, imported plays, remaining plays, status, archived, remaining.
pub struct QueueEntry(pub u32, u64, u64, u64, Option<QueueStatus>, bool, bool);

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
#[derive(Default)]
pub struct QueueViews {
    revision: u64,
    owner: Option<(String, String, Option<String>)>,
    items: Vec<ImportQueueItem>,
    orders: [std::sync::OnceLock<Vec<usize>>; 4],
    positions: HashMap<u32, usize>,
}
impl QueueViews {
    pub fn clear(&mut self) {
        *self = Self {
            revision: self.revision,
            ..Self::default()
        };
    }
    pub fn open(
        &mut self,
        session: &LastFmImportSessionV2,
        mut items: Vec<ImportQueueItem>,
        sort: QueueSort,
        query: &str,
        archived: bool,
        selected: Option<u32>,
    ) -> QueueWindow {
        self.revision += 1;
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
        let order = self.order(sort);
        let mut result = self.filter(query);
        let mut index = Vec::with_capacity(order.len());
        let matching = result
            .matches
            .as_ref()
            .map(|ids| ids.iter().copied().collect::<HashSet<_>>());
        for &i in order {
            let row = &self.items[i];
            index.push(QueueEntry(
                row.page,
                row.play_count,
                row.imported_play_count,
                row.remaining_play_count,
                row.status,
                row.archived,
                row.remaining,
            ));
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
        result
    }
    fn order(&self, sort: QueueSort) -> &[usize] {
        self.orders[sort as usize].get_or_init(|| {
            let items = &self.items;
            let keys: Vec<_> = items
                .iter()
                .map(|item| {
                    (
                        item.artist.to_lowercase(),
                        (sort == QueueSort::Artist).then(|| item.album.to_lowercase()),
                    )
                })
                .collect();
            let mut order: Vec<_> = (0..items.len()).collect();
            order.sort_unstable_by_key(|&i| {
                let item = &items[i];
                let primary = match sort {
                    QueueSort::Plays => item.remaining_play_count,
                    QueueSort::LastPlayed => item.latest,
                    _ => 0,
                };
                let secondary = if matches!(sort, QueueSort::Batch | QueueSort::Plays) {
                    item.source_count
                } else {
                    0
                };
                (
                    std::cmp::Reverse(primary),
                    std::cmp::Reverse(secondary),
                    &keys[i],
                    item.page,
                )
            });
            order
        })
    }
    fn filter(&self, query: &str) -> QueueWindow {
        let terms = query
            .split_whitespace()
            .map(folded)
            .filter(|term| !term.is_empty())
            .collect::<Vec<_>>();
        let matches = (!terms.is_empty()).then(|| {
            self.items
                .iter()
                .filter(|item| terms.iter().all(|term| matches(item, term)))
                .map(|item| item.page)
                .collect()
        });
        QueueWindow {
            revision: self.revision,
            items: vec![],
            matches,
            index: None,
            order: None,
        }
    }
    pub fn read(
        &self,
        session: &LastFmImportSessionV2,
        request: QueueRequest,
    ) -> Result<QueueWindow, String> {
        let stale = "Last.fm queue snapshot expired.";
        let revision = match &request {
            QueueRequest::Open { .. } => return Err(stale.into()),
            QueueRequest::Sort { revision, .. }
            | QueueRequest::Filter { revision, .. }
            | QueueRequest::Rows { revision, .. } => *revision,
        };
        if revision != self.revision
            || session.phase == ImportPhase::Suspended
            || !self.owner.as_ref().is_some_and(|(cache, user, account)| {
                cache == &session.cache_id
                    && user == &session.lastfm_username
                    && account == &session.spotify_account_id
            })
        {
            return Err(stale.into());
        }
        match request {
            QueueRequest::Sort { sort, .. } => {
                let mut window = self.filter("");
                window.order = Some(
                    self.order(sort)
                        .iter()
                        .map(|&i| self.items[i].page)
                        .collect(),
                );
                Ok(window)
            }
            QueueRequest::Filter {
                query,
                archived,
                sort,
                ..
            } => {
                let mut window = self.filter(&query);
                if let Some(ids) = &window.matches {
                    let matching = ids.iter().copied().collect::<HashSet<_>>();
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
                }
                Ok(window)
            }
            QueueRequest::Rows { pages, .. } if pages.len() <= LASTFM_QUEUE_PAGE_LIMIT => {
                let mut window = self.filter("");
                for page in pages {
                    window.items.push(display(
                        &self.items[*self.positions.get(&page).ok_or(stale)?],
                    ));
                }
                Ok(window)
            }
            _ => Err("Invalid Last.fm queue window.".into()),
        }
    }
}
fn display(item: &ImportQueueItem) -> ImportQueueItem {
    let mut row = item.clone();
    row.source_search.clear();
    row
}
