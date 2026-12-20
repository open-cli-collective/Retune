//! Validate a history page before cache I/O and acknowledge only the same snapshot.
use super::review::model::{ImportPhase, LastFmImportSessionV2, ParsedScrobble};
use super::review::{
    aggregate_scrobbles,
    model::{ImportBatch, SourceRow},
    normalize_for_match, ReviewClusterCache,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedRecentTracksPage {
    pub page: u32,
    pub total_pages: Option<u32>,
    pub total: Option<u64>,
    pub tracks: Vec<ParsedScrobble>,
    pub skipped_now_playing: u64,
    pub skipped_undated: u64,
}

pub struct HistoryCheckpoint {
    owner: String,
    cache_id: String,
    cutoff: u64,
    cursor: u32,
    downloaded: u32,
    page: u32,
    total_pages: u32,
    previous_total: Option<u32>,
    total: Option<u64>,
    included: u64,
    skipped_now_playing: u64,
    skipped_undated: u64,
    latest: Option<u64>,
}
impl HistoryCheckpoint {
    pub fn prepare(
        before: &LastFmImportSessionV2,
        page: u32,
        parsed: &mut ParsedRecentTracksPage,
    ) -> Result<Option<Self>, String> {
        if before.phase != ImportPhase::Downloading {
            return Ok(None);
        }
        if parsed.page != page {
            return Err(format!(
                "Last.fm response was for page {}, expected page {page}.",
                parsed.page
            ));
        }
        let total_pages = before
            .total_pages
            .or(parsed.total_pages)
            .ok_or_else(|| "Last.fm import metadata is not available yet.".to_string())?;
        if parsed.total_pages.is_some_and(|n| n != total_pages) {
            return Err("Last.fm page metadata changed during the snapshot.".into());
        }
        if page == 0 || page > total_pages {
            return Err("Last.fm import page metadata is out of range.".into());
        }
        // Without metadata, next_page=1 denotes a probe. The first actual
        // history page is the last page of the newly discovered range.
        let expected = total_pages
            .checked_sub(before.downloaded_pages)
            .filter(|&n| {
                n > 0
                    && if before.total_pages.is_some() {
                        n == before.next_page
                    } else {
                        before.next_page == 1 && before.downloaded_pages == 0
                    }
            })
            .ok_or_else(|| "Invalid Last.fm import cursor.".to_string())?;
        if page < expected {
            return Err("Last.fm import pages must be checkpointed sequentially.".into());
        }
        if page > expected {
            return Ok(None);
        }
        parsed.tracks.retain(|s| s.timestamp < before.history_to);
        Ok(Some(Self {
            owner: before.lastfm_username.clone(),
            cache_id: before.cache_id.clone(),
            cutoff: before.history_to,
            cursor: before.next_page,
            downloaded: before.downloaded_pages,
            page,
            total_pages,
            previous_total: before.total_pages,
            total: parsed.total,
            included: parsed.tracks.len() as u64,
            skipped_now_playing: parsed.skipped_now_playing,
            skipped_undated: parsed.skipped_undated,
            latest: parsed
                .tracks
                .iter()
                .map(|s| s.timestamp)
                .filter(|&t| t > 0)
                .max(),
        }))
    }
    pub fn total_pages(&self) -> u32 {
        self.total_pages
    }
    pub fn acknowledge(self, session: &mut LastFmImportSessionV2) -> Result<(), String> {
        if session.phase != ImportPhase::Downloading {
            return Ok(());
        }
        if session.lastfm_username != self.owner
            || session.cache_id != self.cache_id
            || session.history_to != self.cutoff
            || session.next_page != self.cursor
            || session.downloaded_pages != self.downloaded
            || session.total_pages != self.previous_total
        {
            return Err("Last.fm import cursor changed before page acknowledgement.".into());
        }
        session.total_pages = Some(self.total_pages);
        session.total_scrobbles = self.total.unwrap_or(session.total_scrobbles);
        session.included_scrobbles = session.included_scrobbles.saturating_add(self.included);
        session.skipped_now_playing = session
            .skipped_now_playing
            .saturating_add(self.skipped_now_playing);
        session.skipped_undated = session.skipped_undated.saturating_add(self.skipped_undated);
        session.downloaded_through = session.downloaded_through.max(self.latest);
        session.downloaded_pages = session.downloaded_pages.saturating_add(1);
        session.next_page = self.page - 1;
        if session.downloaded_pages >= self.total_pages {
            session.next_page = 0;
            session.phase = ImportPhase::Aggregating;
        }
        session.retryable_error = None;
        Ok(())
    }
}

pub fn sort_scrobbles(scrobbles: &mut [ParsedScrobble]) {
    scrobbles.sort_by(|left, right| {
        left.timestamp
            .cmp(&right.timestamp)
            .then_with(|| {
                normalize_for_match(&left.artist).cmp(&normalize_for_match(&right.artist))
            })
            .then_with(|| normalize_for_match(&left.album).cmp(&normalize_for_match(&right.album)))
            .then_with(|| normalize_for_match(&left.track).cmp(&normalize_for_match(&right.track)))
            .then_with(|| left.artist.cmp(&right.artist))
            .then_with(|| left.album.cmp(&right.album))
            .then_with(|| left.track.cmp(&right.track))
    });
}

/// Build outside the session lock and publish only to the original snapshot.
pub struct HistoryAggregation {
    cache_id: String,
    owner: String,
    cutoff: u64,
    rows: Vec<SourceRow>,
    batches: Vec<ImportBatch>,
}

impl HistoryAggregation {
    pub fn build(
        session: &LastFmImportSessionV2,
        mut tracks: Vec<ParsedScrobble>,
    ) -> (Self, ReviewClusterCache) {
        sort_scrobbles(&mut tracks);
        let mut rows = Vec::new();
        aggregate_scrobbles(&mut rows, &tracks);
        drop(tracks);
        let mut graph = ReviewClusterCache::default();
        let batches = graph.build_batches(&rows);
        (
            Self {
                cache_id: session.cache_id.clone(),
                owner: session.lastfm_username.clone(),
                cutoff: session.history_to,
                rows,
                batches,
            },
            graph,
        )
    }
    pub fn publish(self, current: &mut LastFmImportSessionV2) -> Result<(), String> {
        if current.cache_id != self.cache_id
            || current.lastfm_username != self.owner
            || current.history_to != self.cutoff
            || current.phase != ImportPhase::Aggregating
        {
            return Err("Last.fm import changed while aggregation was running.".into());
        }
        current.rows = self.rows;
        current.batches = self.batches;
        current.incremental_source_keys.clear();
        current.phase = if current.rows.is_empty() {
            ImportPhase::Done
        } else {
            ImportPhase::Review
        };
        current.retryable_error = None;
        Ok(())
    }
}

#[test]
fn a_late_page_cannot_advance_a_replacement_at_the_same_cursor() {
    let session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 100);
    let mut page = ParsedRecentTracksPage {
        page: 1,
        total_pages: Some(1),
        ..Default::default()
    };
    for mut replacement in [
        LastFmImportSessionV2::new("other".into(), "spotify".into(), 100),
        LastFmImportSessionV2::new("user".into(), "spotify".into(), 200),
    ] {
        let before = replacement.clone();
        let checkpoint = HistoryCheckpoint::prepare(&session, 1, &mut page)
            .unwrap()
            .unwrap();
        assert!(checkpoint.acknowledge(&mut replacement).is_err());
        assert_eq!(replacement, before);
    }
}

#[test]
fn a_probe_cannot_skip_history_pages_before_metadata_is_recorded() {
    for recorded in [false, true] {
        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 100);
        if recorded {
            session.record_history_metadata(3, 3).unwrap();
        }
        let before = session.clone();
        let mut response = ParsedRecentTracksPage {
            page: 1,
            total_pages: Some(3),
            ..Default::default()
        };
        assert!(HistoryCheckpoint::prepare(&session, 1, &mut response).is_err());
        assert_eq!(session, before);
        for page in (1..=3).rev() {
            response.page = page;
            HistoryCheckpoint::prepare(&session, page, &mut response)
                .unwrap()
                .unwrap()
                .acknowledge(&mut session)
                .unwrap();
            assert_eq!(session.next_page, 3 - session.downloaded_pages);
            assert!(HistoryCheckpoint::prepare(&session, page, &mut response)
                .unwrap()
                .is_none());
        }
        assert_eq!(session.phase, ImportPhase::Aggregating);
    }
}
