use super::{SearchGroup, SearchResults};
use std::{collections::HashMap, sync::Arc};

/// One host's search. A provider offset counts raw rows, including duplicates.
pub struct SpotifySearch {
    query: Arc<str>,
    results: SearchResults,
    artists: HashMap<String, usize>,
    albums: HashMap<String, usize>,
    tracks: HashMap<String, usize>,
}

/// Bound to one search, even if the same text is submitted again.
pub struct SpotifySearchPage {
    query: Arc<str>,
    offset: u32,
}

impl SpotifySearchPage {
    pub fn query(&self) -> &str {
        &self.query
    }
    pub fn offset(&self) -> u32 {
        self.offset
    }
}

fn index<T>(group: &mut SearchGroup<T>, key: impl Fn(&T) -> &str) -> HashMap<String, usize> {
    let mut positions = HashMap::with_capacity(group.items.len());
    group.items.retain(|item| {
        let id = key(item);
        if positions.contains_key(id) {
            return false;
        }
        positions.insert(id.to_owned(), positions.len());
        true
    });
    positions
}

fn append<T>(
    group: &mut SearchGroup<T>,
    positions: &mut HashMap<String, usize>,
    offset: u32,
    page: SearchGroup<T>,
    key: impl Fn(&T) -> &str,
) {
    if group.next_offset != Some(offset) {
        return;
    }
    for item in page.items {
        let id = key(&item);
        if !positions.contains_key(id) {
            positions.insert(id.to_owned(), group.items.len());
            group.items.push(item);
        }
    }
    group.total = page.total;
    group.next_offset = page.next_offset.filter(|next| *next > offset);
}

impl SpotifySearch {
    pub fn new(query: String, mut results: SearchResults) -> Self {
        Self {
            query: query.into(),
            artists: index(&mut results.artists, |a| &a.id),
            albums: index(&mut results.albums, |a| &a.uri),
            tracks: index(&mut results.tracks, |t| &t.uri),
            results,
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }
    pub fn results(&self) -> &SearchResults {
        &self.results
    }

    pub fn page(&self, offset: u32) -> Option<SpotifySearchPage> {
        let r = &self.results;
        (offset > 0
            && [
                r.artists.next_offset,
                r.albums.next_offset,
                r.tracks.next_offset,
            ]
            .contains(&Some(offset)))
        .then(|| SpotifySearchPage {
            query: self.query.clone(),
            offset,
        })
    }

    pub fn receive(&mut self, request: SpotifySearchPage, page: SearchResults) {
        if !Arc::ptr_eq(&request.query, &self.query) {
            return;
        }
        let offset = request.offset;
        append(
            &mut self.results.artists,
            &mut self.artists,
            offset,
            page.artists,
            |a| &a.id,
        );
        append(
            &mut self.results.albums,
            &mut self.albums,
            offset,
            page.albums,
            |a| &a.uri,
        );
        append(
            &mut self.results.tracks,
            &mut self.tracks,
            offset,
            page.tracks,
            |t| &t.uri,
        );
    }

    pub fn mark_album(&mut self, uri: &str, saved: bool) {
        if let Some(&row) = self.albums.get(uri) {
            self.results.albums.items[row].in_library = saved;
        }
    }

    pub fn mark_track(&mut self, uri: &str, saved: bool) {
        if let Some(&row) = self.tracks.get(uri) {
            self.results.tracks.items[row].in_library = saved;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(serde::Deserialize)]
    struct Pages {
        head: SearchResults,
        more: SearchResults,
        expected: SearchResults,
    }

    #[test]
    fn search_pages_follow_independent_cursors_and_preserve_edits() {
        let Pages {
            head,
            more,
            expected,
        } = serde_json::from_str(include_str!("search-pages.json")).unwrap();
        let mut search = SpotifySearch::new("a".into(), head.clone());
        let stale = SpotifySearch::new("a".into(), head.clone())
            .page(2)
            .unwrap();
        search.receive(stale, more.clone());
        assert_eq!(search.results(), &head);
        let request = search.page(2).unwrap();
        let repeated = search.page(2).unwrap();
        search.mark_album("spotify:album:b", true);
        search.receive(request, more.clone());
        assert!(search.results().albums.items[1].in_library);
        search.mark_album("spotify:album:b", false);
        search.receive(repeated, more);
        assert_eq!(search.results(), &expected);
        assert!(search.page(2).is_none());
        assert!(search.page(1).is_some());
    }
}
