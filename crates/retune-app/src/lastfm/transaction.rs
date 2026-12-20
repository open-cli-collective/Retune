//! Application and recovery of completed Last.fm sync windows.
use super::{
    reconciliation::ExternalScrobble,
    review::normalize_for_match,
    storage::{incremental_cache_session, model::LastFmSyncState, ImportSessionStore},
};

/// Validate and filter the same committed range used to stage the transaction.
/// Keep sorting and normalization off the async executor along with disk I/O.
pub async fn read_incremental_events(
    store: &ImportSessionStore,
    state: &LastFmSyncState,
    username: &str,
) -> Result<Vec<ExternalScrobble>, String> {
    let Some(range) = &state.active else {
        return Ok(Vec::new());
    };
    let (from, to) = (range.from, range.to);
    let session = incremental_cache_session(state, username)?;
    let store = store.clone();
    tokio::task::spawn_blocking(move || {
        let parsed = store.read_pages(&session)?;
        let mut events = parsed
            .into_iter()
            .filter(|scrobble| scrobble.timestamp >= from && scrobble.timestamp < to)
            .map(|scrobble| ExternalScrobble {
                artist: scrobble.artist,
                album: scrobble.album,
                track: scrobble.track,
                timestamp: scrobble.timestamp,
                submitted: None,
            })
            .collect::<Vec<_>>();
        events.sort_by(|left, right| {
            left.timestamp
                .cmp(&right.timestamp)
                .then_with(|| {
                    normalize_for_match(&left.artist).cmp(&normalize_for_match(&right.artist))
                })
                .then_with(|| {
                    normalize_for_match(&left.album).cmp(&normalize_for_match(&right.album))
                })
                .then_with(|| {
                    normalize_for_match(&left.track).cmp(&normalize_for_match(&right.track))
                })
        });
        Ok(events)
    })
    .await
    .map_err(|_| "Last.fm incremental aggregation task stopped.".to_string())?
}
