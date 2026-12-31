use super::*;

/// Neighbors are computed against the same revision as the display rows.
/// Keep the requested anchor even if a filter temporarily hides it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct ReviewCursor {
    pub selected: Option<u32>,
    pub next: Option<u32>,
    pub previous: Option<u32>,
}

pub(super) struct ReviewFocus {
    revision: u64,
    sort: QueueSort,
    search: Search,
    archived: bool,
    anchor: Option<u32>,
    cursor: ReviewCursor,
}

/// Identify the active view without sending its index back to the host.
#[derive(Deserialize, schemars::JsonSchema)]
pub struct ReviewView {
    pub revision: u64,
    pub sort: QueueSort,
    pub query: String,
    pub states: Option<StateWords>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ReviewAdvance {
    pub revision: u64,
    pub applied: u32,
    pub next: Option<ImportQueueItem>,
}

impl ReviewSession {
    /// Reuse the cursor only for the exact visible selection. Never sort or
    /// scan the queue on the path to a durable enqueue.
    pub(crate) fn advance_hint(
        &self,
        session: &LastFmImportSessionV2,
        page: u32,
        artist: &str,
        album: &str,
        view: ReviewView,
    ) -> Option<ReviewAdvance> {
        let focus = self.focus.as_ref()?;
        let row = &self.items[*self.positions.get(&page)?];
        if self.revision != view.revision
            || focus.revision != view.revision
            || !self.owns(session)
            || session.phase == ImportPhase::Suspended
            || focus.archived
            || focus.sort != view.sort
            || focus.cursor.selected != Some(page)
            || focus.anchor.is_some_and(|id| id != page)
            || row.artist != artist
            || row.album != album
            || focus.search != Search::new(&view.query, view.states)
        {
            return None;
        }
        let next = match focus.cursor.next {
            Some(id) => Some(display(&self.items[*self.positions.get(&id)?])),
            None => None,
        };
        Some(ReviewAdvance {
            revision: self.revision,
            applied: page,
            next,
        })
    }

    pub(super) fn focus(
        &mut self,
        sort: QueueSort,
        search: Search,
        archived: bool,
        anchor: Option<u32>,
    ) -> ReviewCursor {
        if let Some(focus) = &self.focus {
            if focus.revision == self.revision
                && focus.sort == sort
                && focus.search == search
                && focus.archived == archived
                && focus.anchor == anchor
            {
                return focus.cursor;
            }
        }
        let cursor = self.resolve_cursor(sort, archived, anchor, |row| search.matches(row));
        self.focus = Some(ReviewFocus {
            revision: self.revision,
            sort,
            search,
            archived,
            anchor,
            cursor,
        });
        cursor
    }

    pub(super) fn resolve_cursor(
        &self,
        sort: QueueSort,
        archived: bool,
        anchor: Option<u32>,
        matches_query: impl Fn(&ImportQueueItem) -> bool,
    ) -> ReviewCursor {
        let order = self.order(sort);
        let visible = |i: usize| {
            let row = &self.items[i];
            row.archived == archived
                && (archived || row.remaining || row.status == Some(QueueStatus::Failed))
                && !self.hidden.contains(&row.page)
                && matches_query(row)
        };
        let anchor = anchor
            .and_then(|id| self.positions.get(&id))
            .and_then(|index| order.iter().position(|i| i == index));
        let selected = anchor
            .filter(|&pos| visible(order[pos]))
            .or_else(|| order.iter().position(|&i| visible(i)));
        let Some(selected) = selected else {
            return ReviewCursor {
                selected: None,
                next: None,
                previous: None,
            };
        };
        let at = anchor.unwrap_or(selected);
        let eligible = |&i: &usize| (archived || self.items[i].remaining) && visible(i);
        let before = &order[..at];
        let after = &order[at + 1..];
        let next = after.iter().copied().find(eligible).or_else(|| {
            if archived {
                None
            } else {
                before.iter().copied().find(eligible)
            }
        });
        let previous = before.iter().rev().copied().find(eligible).or_else(|| {
            if archived {
                None
            } else {
                after.iter().rev().copied().find(eligible)
            }
        });
        ReviewCursor {
            selected: Some(self.items[order[selected]].page),
            next: next.map(|i| self.items[i].page),
            previous: previous.map(|i| self.items[i].page),
        }
    }
}
