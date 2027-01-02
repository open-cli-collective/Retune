//! Window-local Spotify history. Hosts supply the state retained for each
//! detail page (for example a scroll position, or just a route identifier).
use super::{SearchResults, SpotifySearch};
use crate::message::UserMessage;
use std::sync::Arc;

const HISTORY: usize = 8;

pub struct SpotifyHistory<Page = crate::services::SpotifyNavigation> {
    pages: Vec<Page>,
    recent: Vec<String>,
    pending: Option<Arc<str>>,
}

impl<Page> Default for SpotifyHistory<Page> {
    fn default() -> Self {
        Self {
            pages: vec![],
            recent: vec![],
            pending: None,
        }
    }
}

pub struct SpotifyQuery(Arc<str>);

impl SpotifyQuery {
    pub fn text(&self) -> &str {
        &self.0
    }
}

impl<Page> SpotifyHistory<Page> {
    pub(super) fn from_pages(pages: Vec<Page>) -> Self {
        Self {
            pages,
            ..Self::default()
        }
    }
    pub(super) fn into_pages(self) -> Vec<Page> {
        self.pages
    }

    pub fn pages(&self) -> &[Page] {
        &self.pages
    }
    pub fn pages_mut(&mut self) -> &mut [Page] {
        &mut self.pages
    }
    pub fn recent(&self) -> &[String] {
        &self.recent
    }
    pub fn searching(&self) -> bool {
        self.pending.is_some()
    }

    /// Keep the previous view until success. Repeated submits join the
    /// existing request. A different query supersedes it.
    pub fn begin(&mut self, text: &str) -> Option<SpotifyQuery> {
        let text = text.trim();
        if text.is_empty() || self.pending.as_deref() == Some(text) {
            return None;
        }
        let query: Arc<str> = text.into();
        self.pending = Some(query.clone());
        Some(SpotifyQuery(query))
    }

    /// None means the user has navigated away, including A → B → A.
    pub fn finish(
        &mut self,
        query: SpotifyQuery,
        result: Result<SearchResults, UserMessage>,
    ) -> Option<Result<SpotifySearch, UserMessage>> {
        if !Arc::ptr_eq(self.pending.as_ref()?, &query.0) {
            return None;
        }
        self.pending = None;
        Some(result.map(|results| {
            self.pages.clear();
            self.recent.retain(|text| text != query.text());
            self.recent.insert(0, query.text().to_owned());
            self.recent.truncate(HISTORY);
            SpotifySearch::new(query.text().to_owned(), results)
        }))
    }

    pub fn open(&mut self, page: Page) {
        self.pending = None;
        self.pages.push(page);
    }

    pub fn back(&mut self) -> Option<Page> {
        self.pending = None;
        self.pages.pop()
    }

    pub fn home(&mut self) {
        self.pending = None;
        self.pages.clear();
    }

    pub fn disconnect(&mut self) {
        self.home();
        self.recent.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn results() -> SearchResults {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("search-pages.json")).unwrap();
        serde_json::from_value(fixture["head"].clone()).unwrap()
    }

    #[test]
    fn navigation_and_newer_queries_win_over_late_success_and_failure() {
        let mut nav = SpotifyHistory::default();
        let a = nav.begin(" a ").unwrap();
        for _ in 1..32 {
            assert!(nav.begin("a").is_none());
        }
        let b = nav.begin("b").unwrap();
        let current = nav.begin("a").unwrap();
        assert!(nav.finish(a, Ok(results())).is_none());
        assert!(nav.finish(b, Err("late".to_string().into())).is_none());
        let search = nav.finish(current, Ok(results())).unwrap().unwrap();
        assert_eq!(search.query(), "a");
        let stale = nav.begin("elsewhere").unwrap();
        nav.open(("artist", 3));
        nav.open(("album", 4));
        assert!(nav.finish(stale, Ok(results())).is_none());
        let pending = nav.begin("other").unwrap();
        assert_eq!(nav.back(), Some(("album", 4)));
        assert!(nav.finish(pending, Ok(results())).is_none());
        assert_eq!(nav.pages(), &[("artist", 3)]);
        let failed = nav.begin("failed").unwrap();
        assert!(nav
            .finish(failed, Err("offline".to_string().into()))
            .unwrap()
            .is_err());
        assert_eq!(nav.pages(), &[("artist", 3)]);
        assert_eq!(nav.recent(), &["a"]);
        let pending = nav.begin("other").unwrap();
        nav.disconnect();
        assert!(nav.finish(pending, Ok(results())).is_none());
        assert!(nav.pages().is_empty() && nav.recent().is_empty());
    }

    #[test]
    fn successful_searches_return_to_root_and_reuse_bounded_history_slots() {
        let mut nav = SpotifyHistory::default();
        for text in ["a", "b", "c", "d", "e", "f", "g", "h", "i", "b"] {
            nav.open("detail");
            let query = nav.begin(text).unwrap();
            nav.finish(query, Ok(results())).unwrap().unwrap();
            assert!(nav.pages().is_empty());
        }
        assert_eq!(nav.recent(), &["b", "i", "h", "g", "f", "e", "d", "c"]);
    }
}
