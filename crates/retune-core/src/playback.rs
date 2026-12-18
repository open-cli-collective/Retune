//! The current playback session projected for subscribers. Queue storage,
//! transport, backend handles and view navigation stay outside this value.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotTrack {
    pub id: u64,
    pub uri: String,
    pub name: String,
    pub art: String,
    pub alb: String,
    pub duration_secs: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionState {
    /// Zero-based offset in the active (filtered and possibly shuffled) queue.
    pub queue_index: Option<usize>,
    pub queue_length: usize,
    pub track_id: Option<u64>,
    pub uri: Option<String>,
    pub elapsed: u64,
    pub is_playing: bool,
    pub external: bool,
    pub name: Option<String>,
    pub art: Option<String>,
    pub alb: Option<String>,
    pub duration_secs: Option<u64>,
    pub volume_supported: bool,
    pub shuffle: bool,
}

impl SessionState {
    pub fn active(
        queue_index: usize,
        queue_length: usize,
        track: &SnapshotTrack,
        elapsed: u64,
        is_playing: bool,
        volume_supported: bool,
        shuffle: bool,
    ) -> Self {
        Self {
            queue_index: Some(queue_index),
            queue_length,
            track_id: Some(track.id),
            uri: Some(track.uri.clone()),
            elapsed,
            is_playing,
            external: false,
            name: Some(track.name.clone()),
            art: Some(track.art.clone()),
            alb: Some(track.alb.clone()),
            duration_secs: Some(track.duration_secs),
            volume_supported,
            shuffle,
        }
    }
}
