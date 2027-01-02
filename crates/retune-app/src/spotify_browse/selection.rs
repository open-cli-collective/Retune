use super::{AlbumPageTrackView, SearchTrack};
use crate::services::TrackRef;

/// Borrow the currently displayed order. Only Play needs to materialize it.
#[derive(Clone, Copy)]
pub enum SpotifyTracks<'a> {
    Search(&'a [SearchTrack]),
    Album(&'a [AlbumPageTrackView]),
}

impl<'a> SpotifyTracks<'a> {
    pub fn uri(self, row: usize) -> Option<&'a str> {
        match self {
            Self::Search(rows) => Some(&rows.get(row)?.uri),
            Self::Album(rows) => Some(&rows.get(row)?.uri),
        }
    }

    /// Only album details distinguish a saved track from album membership.
    pub fn save_target(self, row: usize) -> Option<bool> {
        match self {
            Self::Search(rows) => (!rows.get(row)?.in_library).then_some(true),
            Self::Album(rows) => Some(!rows.get(row)?.saved_individually),
        }
    }

    pub fn play(self, row: usize) -> Option<(Vec<TrackRef>, usize)> {
        self.uri(row)?;
        let queue = match self {
            Self::Search(rows) => rows
                .iter()
                .map(|track| TrackRef::Uri(track.uri.clone()))
                .collect(),
            Self::Album(rows) => rows
                .iter()
                .map(|track| TrackRef::Uri(track.uri.clone()))
                .collect(),
        };
        Some((queue, row))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_row_actions_borrow_and_only_play_collects_display_order() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("search-pages.json")).unwrap();
        let page: super::super::SearchResults =
            serde_json::from_value(fixture["head"].clone()).unwrap();
        let mut rows = vec![page.tracks.items[0].clone(); 1000];
        rows[999].uri = "spotify:track:last".into();
        rows[999].in_library = true;
        let search = SpotifyTracks::Search(&rows);
        assert!(std::ptr::eq(
            search.uri(999).unwrap(),
            rows[999].uri.as_str()
        ));
        assert_eq!(search.save_target(999), None);
        assert_eq!(search.save_target(0), Some(true));
        assert!(search.play(1000).is_none());
        let (queue, start) = search.play(999).unwrap();
        assert_eq!(queue.len(), 1000);
        assert_eq!(start, 999);
        assert!(matches!(&queue[start], TrackRef::Uri(uri) if uri == "spotify:track:last"));
        let album = [AlbumPageTrackView {
            uri: rows[999].uri.clone(),
            name: String::new(),
            track_no: None,
            duration_secs: 1,
            enabled: true,
            track_id: None,
            saved_individually: true,
            rating: None,
        }];
        assert_eq!(SpotifyTracks::Album(&album).save_target(0), Some(false));
    }
}
