//! A native client borrows display fields from one list, even for a playlist
//! that mixes repeated library tracks and external recordings.
use super::{Services, Sort, Track, TrackFilter, TrackList, TrackRef, UserMessage};
use crate::api::MessageCode;
use std::sync::Arc;

#[derive(Default)]
pub struct Song<'a> {
    pub id: Option<u64>,
    pub uri: &'a str,
    pub name: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    pub genre: &'a str,
    pub year: Option<&'a str>,
    pub disc: Option<u32>,
    pub track: Option<u32>,
    pub added: Option<u64>,
    pub kind: &'a str,
    pub kbps: Option<u32>,
    pub secs: u64,
    pub enabled: bool,
    pub plays: u32,
    pub stars: u8,
    pub last_played: Option<u64>,
}

impl Song<'_> {
    pub fn reference(&self) -> TrackRef {
        match self.id {
            Some(id) => TrackRef::Id(id),
            None => TrackRef::Uri(self.uri.to_owned()),
        }
    }
}

enum Storage {
    Pinned(Box<TrackList>),
    // The scan-only fallback for libraries too large for a browse index.
    Scan(Vec<Track>),
}

pub struct SongList(Storage);

impl Default for SongList {
    fn default() -> Self {
        Self(Storage::Scan(Vec::new()))
    }
}

impl Services {
    pub async fn library_songs(
        self: &Arc<Self>,
        filter: TrackFilter,
        sort: Sort,
    ) -> Result<SongList, UserMessage> {
        match self.library_list(filter.clone(), sort).await {
            Ok(list) => Ok(SongList(Storage::Pinned(Box::new(list)))),
            Err(error) if error.reason == MessageCode::LibraryChanged => {
                let page = self.tracks(filter, sort).await?;
                Ok(SongList(Storage::Scan(page.tracks)))
            }
            Err(error) => Err(error),
        }
    }

    pub async fn playlist_songs(
        self: &Arc<Self>,
        id: String,
        sort: Sort,
    ) -> Result<SongList, UserMessage> {
        let list = self.playlist_list(id, sort).await?;
        Ok(SongList(Storage::Pinned(Box::new(list))))
    }
}

impl SongList {
    /// None requires a fresh list. An activity-only snapshot preserves
    /// storage positions, including every duplicate occurrence. No history
    /// is needed, so even a long-suspended client can catch up in one swap.
    pub fn refresh(&mut self, services: &Services) -> Option<bool> {
        let Storage::Pinned(list) = &mut self.0 else {
            return None;
        };
        let next = services.library.browse_snapshot(None);
        if next.identity() != list.snapshot.identity() {
            return None;
        }
        if next.stats == list.snapshot.stats {
            return Some(false);
        }
        if list.follows_activity {
            return None;
        }
        list.snapshot = next;
        Some(true)
    }

    pub fn len(&self) -> usize {
        match &self.0 {
            Storage::Pinned(list) => list.len(),
            Storage::Scan(tracks) => tracks.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, at: usize) -> Option<Song<'_>> {
        fn year(date: &str) -> Option<&str> {
            date.get(..4)
        }
        let list = match &self.0 {
            Storage::Pinned(list) => list,
            Storage::Scan(tracks) => {
                let t = tracks.get(at)?;
                return Some(Song {
                    id: Some(t.id),
                    uri: &t.uri,
                    name: &t.name,
                    artist: &t.artist,
                    album: &t.album,
                    genre: &t.genre,
                    year: t.release_date.as_deref().and_then(year),
                    disc: t.disc,
                    track: t.track,
                    added: t.added_at,
                    kind: t.kind.as_deref().unwrap_or_default(),
                    kbps: t.bitrate_kbps,
                    secs: t.duration_secs,
                    enabled: t.enabled,
                    plays: t.play_count,
                    stars: t.rating.map_or(0, |r| r.stars),
                    last_played: t.last_played_at,
                });
            }
        };
        if let Some(t) = list.library_view(at) {
            return Some(Song {
                id: Some(t.id),
                uri: t.uri,
                name: t.name,
                artist: t.art.unwrap_or_default(),
                album: t.alb.unwrap_or_default(),
                genre: t.cat.unwrap_or_default(),
                year: t.release_date.and_then(year),
                disc: t.disc_no,
                track: t.track_no,
                added: t.added_at,
                kind: t.kind.unwrap_or_default(),
                kbps: t.bitrate_kbps,
                secs: t.duration_secs,
                enabled: t.enabled,
                plays: t.play_count,
                stars: t.rating.map_or(0, |r| r.stars),
                last_played: t.last_played_at,
            });
        }
        let t = list.get(at)?;
        Some(Song {
            uri: t.uri,
            name: t.name,
            artist: t.art,
            album: t.alb,
            genre: retune_core::UNCATEGORIZED,
            secs: t.duration_secs,
            enabled: t.enabled,
            ..Song::default()
        })
    }
}
