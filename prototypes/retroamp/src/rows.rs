//! A list that shows a whole number of rows and scrolls by rows.
use crate::{
    art,
    player::{place, Area, SCALE, THUMB},
};
use gpui::{prelude::*, Div, ScrollStrategy, UniformListScrollHandle};

pub struct Rows {
    pub selected: Option<usize>,
    pub scroll: UniformListScrollHandle,
    /// How many rows are in view, and how high each is.
    pub shown: usize,
    pub height: f32,
}

impl Rows {
    pub fn new(shown: usize, height: f32) -> Self {
        Self {
            selected: None,
            scroll: UniformListScrollHandle::new(),
            shown,
            height,
        }
    }

    /// Shows as many rows as fit in that height.
    pub fn fit(&mut self, height: f32) {
        self.shown = (height / self.height) as usize;
    }

    /// The last row that can be at the top.
    pub fn last_top(&self, len: usize) -> usize {
        len.saturating_sub(self.shown)
    }

    /// The row at the top, also if the window has yet to be drawn that way.
    pub fn top(&self, len: usize) -> usize {
        let scroll = self.scroll.0.borrow();
        let top = match &scroll.deferred_scroll_to_item {
            Some(next) => next.item_index,
            None => {
                let above = -f32::from(scroll.base_handle.offset().y);
                (above / (self.height * SCALE)).round() as usize
            }
        };
        top.min(self.last_top(len))
    }

    pub fn set_top(&self, row: usize, len: usize) {
        self.scroll
            .scroll_to_item_strict(row.min(self.last_top(len)), ScrollStrategy::Top);
    }

    /// Moves no further than needed.
    pub fn show(&self, row: usize, len: usize) {
        let top = self.top(len);
        self.set_top(top.clamp((row + 1).saturating_sub(self.shown), row), len);
    }

    /// From 0 to 1.
    pub fn scroll_to(&self, at: f32, len: usize) {
        self.set_top((at * self.last_top(len) as f32).round() as usize, len);
    }

    /// The row that a key selects.
    pub fn key(&self, key: &str, len: usize) -> Option<usize> {
        let last = len.checked_sub(1)?;
        let row = match (key, self.selected) {
            ("home", _) => 0,
            ("end", _) => last,
            ("up" | "down" | "pageup" | "pagedown", None) => 0,
            ("up", Some(row)) => row.saturating_sub(1),
            ("down", Some(row)) => row + 1,
            ("pageup", Some(row)) => row.saturating_sub(self.shown),
            ("pagedown", Some(row)) => row + self.shown,
            _ => return None,
        };
        Some(row.min(last))
    }

    pub fn bar(&self, area: Area, len: usize) -> Div {
        let last_top = self.last_top(len);
        let at = self.top(len) as f32 / last_top.max(1) as f32;
        let (_, _, width, height) = area;
        place(area)
            .child(place(((width - 3.) / 2., 0., 3., height)).child(art::bevel(false, art::DARK)))
            .when(last_top > 0, |bar| {
                bar.child(
                    place((0., at * (height - THUMB), width, THUMB))
                        .child(art::bevel(true, art::LIGHT)),
                )
            })
    }
}

/// Where a click lands on a bar, from 0 to 1.
pub fn along(at: f32, start: f32, length: f32) -> f32 {
    ((at - start - THUMB / 2.) / (length - THUMB)).clamp(0., 1.)
}
