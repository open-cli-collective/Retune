use std::{collections::VecDeque, sync::Mutex};

use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;

use crate::spotify_commands::{spotify_item_link, SpotifyOpenTarget};
use retune_app::api::{ImportSummary, PlaybackAuthorizationPrompt, PlayerStateEvent, UserMessage};

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", content = "payload", rename_all = "camelCase")]
pub(crate) enum MainEvent {
    SpotifyChanged(retune_app::api::SpotifyChange),
    SpotifyPlayRequested(SpotifyPlayRequest),
    PlayerState(PlayerStateEvent),
    PlaybackAuthorizationRequired(PlaybackAuthorizationPrompt),
    OperationError(UserMessage),
    SpotifySyncError,
    OperationRecovered,
    LocalImportComplete(LocalImportCounts),
    StartupNotice(UserMessage),
}

/// What the window shows of an import. The summary itself lists every track,
/// which can be the whole library.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalImportCounts {
    added: usize,
    duplicates: usize,
    failure_count: usize,
}

impl From<ImportSummary> for LocalImportCounts {
    fn from(summary: ImportSummary) -> Self {
        Self {
            added: summary.added.len(),
            duplicates: summary.duplicates,
            failure_count: summary.failure_count,
        }
    }
}

impl MainEvent {
    fn kind(&self) -> Option<MainEventKind> {
        match self {
            Self::SpotifyPlayRequested(_) => Some(MainEventKind::SpotifyPlayRequested),
            Self::PlayerState(_) => Some(MainEventKind::PlayerState),
            Self::PlaybackAuthorizationRequired(_) => {
                Some(MainEventKind::PlaybackAuthorizationRequired)
            }
            Self::OperationError(_) => Some(MainEventKind::OperationError),
            Self::SpotifySyncError => Some(MainEventKind::OperationError),
            Self::OperationRecovered | Self::SpotifyChanged(_) => None,
            Self::LocalImportComplete(_) => Some(MainEventKind::LocalImportComplete),
            Self::StartupNotice(_) => Some(MainEventKind::StartupNotice),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MainEventKind {
    SpotifyPlayRequested,
    PlayerState,
    PlaybackAuthorizationRequired,
    OperationError,
    LocalImportComplete,
    StartupNotice,
}

const MAX_PENDING_MAIN_EVENTS: usize = 6;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SpotifyPlayRequest {
    pub uri: String,
    pub name: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: u64,
}

impl SpotifyPlayRequest {
    /// The importer may only play tracks of Spotify.
    pub(crate) fn check(&self) -> Result<(), String> {
        let id = self
            .uri
            .strip_prefix("spotify:track:")
            .ok_or("Invalid Spotify track URI.")?;
        spotify_item_link("track", id, SpotifyOpenTarget::App).map(drop)
    }
}

#[tauri::command]
pub(crate) fn lastfm_import_play_track(
    state: tauri::State<'_, crate::AppState>,
    track: SpotifyPlayRequest,
) -> Result<(), String> {
    state.main_events.request_spotify_play(track)
}

#[derive(Clone, Default, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImporterPlayback {
    pub uri: Option<String>,
    is_playing: bool,
}

impl ImporterPlayback {
    /// The importer only plays Spotify tracks, in this program.
    pub(crate) fn of(player: &PlayerStateEvent) -> Self {
        let uri = player
            .uri
            .as_ref()
            .filter(|uri| !player.external && uri.starts_with("spotify:track:"))
            .cloned();
        Self {
            is_playing: uri.is_some() && player.is_playing,
            uri,
        }
    }
}

#[tauri::command]
pub(crate) fn lastfm_import_playback(state: tauri::State<'_, crate::AppState>) -> ImporterPlayback {
    state
        .main_events
        .0
        .lock()
        .expect("main event sink mutex poisoned")
        .importer_playback
        .clone()
}

#[derive(Default)]
struct Subscription {
    generation: u64,
    channel: Option<(u64, Channel<MainEvent>)>,
    pending: VecDeque<MainEvent>,
    last_player: Option<PlayerStateEvent>,
    progress_hidden: bool,
    progress_pending: bool,
    importer_playback: ImporterPlayback,
}

#[derive(Default)]
pub(crate) struct MainEventSink(Mutex<Subscription>);

impl MainEventSink {
    pub(crate) fn update_importer_playback(
        &self,
        player: &PlayerStateEvent,
    ) -> Option<ImporterPlayback> {
        let next = ImporterPlayback::of(player);
        let mut subscription = self.0.lock().expect("main event sink mutex poisoned");
        if subscription.importer_playback == next {
            return None;
        }
        subscription.importer_playback = next.clone();
        Some(next)
    }

    fn request_spotify_play(&self, track: SpotifyPlayRequest) -> Result<(), String> {
        track.check()?;
        self.send(MainEvent::SpotifyPlayRequested(track))
            .map_err(|error| error.to_string())
    }

    pub(crate) fn subscribe(&self, channel: Channel<MainEvent>) -> Result<u64, String> {
        let mut subscription = self.0.lock().expect("main event sink mutex poisoned");
        subscription.generation = subscription
            .generation
            .checked_add(1)
            .ok_or("main event subscription generation exhausted")?;
        let generation = subscription.generation;
        subscription.channel = Some((generation, channel));
        subscription.progress_hidden = false;
        subscription.progress_pending = false;
        let mut pending = std::mem::take(&mut subscription.pending);
        // Reattach even to a paused session. A queued update supersedes the
        // last successful delivery and keeps its original event ordering.
        if !pending
            .iter()
            .any(|event| matches!(event, MainEvent::PlayerState(_)))
        {
            if let Some(player) = subscription.last_player.take() {
                pending.push_front(MainEvent::PlayerState(player));
            }
        }
        while let Some(event) = pending.pop_front() {
            if let Err(error) = Self::send_locked(&mut subscription, event.clone()) {
                Self::retain_locked(&mut subscription, event);
                while let Some(remaining) = pending.pop_front() {
                    Self::retain_locked(&mut subscription, remaining);
                }
                return Err(error.to_string());
            }
        }
        Ok(generation)
    }

    pub(crate) fn unsubscribe(&self, generation: u64) {
        let mut subscription = self.0.lock().expect("main event sink mutex poisoned");
        if subscription
            .channel
            .as_ref()
            .is_some_and(|(active, _)| *active == generation)
        {
            subscription.channel = None;
        }
    }

    fn set_progress_visible(&self, generation: u64, visible: bool) -> tauri::Result<()> {
        let mut subscription = self.0.lock().expect("main event sink mutex poisoned");
        if subscription.channel.as_ref().map(|(id, _)| *id) != Some(generation) {
            return Ok(());
        }
        subscription.progress_hidden = !visible;
        if visible && subscription.progress_pending {
            if let Some(player) = subscription.last_player.take() {
                Self::send_locked(&mut subscription, MainEvent::PlayerState(player))?;
            }
        }
        Ok(())
    }

    pub(crate) fn send(&self, event: MainEvent) -> tauri::Result<()> {
        let mut subscription = self.0.lock().expect("main event sink mutex poisoned");
        Self::send_locked(&mut subscription, event)
    }

    fn send_locked(subscription: &mut Subscription, event: MainEvent) -> tauri::Result<()> {
        let Some((_, channel)) = &subscription.channel else {
            Self::retain_locked(subscription, event);
            return Ok(());
        };
        if subscription.progress_hidden {
            if let (MainEvent::PlayerState(next), Some(last)) =
                (&event, &mut subscription.last_player)
            {
                // Keep the latest position for replay. Equality includes all other
                // fields, including future additions to the playback session.
                last.elapsed = next.elapsed;
                if last == next {
                    subscription.progress_pending = true;
                    return Ok(());
                }
            }
        }
        if let Err(error) = channel.send(event.clone()) {
            subscription.channel = None;
            Self::retain_locked(subscription, event);
            return Err(error);
        }
        if let MainEvent::PlayerState(player) = event {
            subscription.last_player = Some(player);
            subscription.progress_pending = false;
        }
        Ok(())
    }

    fn retain_locked(subscription: &mut Subscription, event: MainEvent) {
        // Browse deltas describe an already open view. A new subscriber
        // requests a fresh projection and must not replay an isolated delta.
        if matches!(event, MainEvent::SpotifyChanged(_)) {
            return;
        }
        let Some(kind) = event.kind() else {
            subscription
                .pending
                .retain(|pending| pending.kind() != Some(MainEventKind::OperationError));
            return;
        };
        subscription
            .pending
            .retain(|pending| pending.kind() != Some(kind));
        subscription.pending.push_back(event);
        debug_assert!(subscription.pending.len() <= MAX_PENDING_MAIN_EVENTS);
    }
}

#[tauri::command]
pub(crate) fn subscribe_main_events(
    state: tauri::State<'_, crate::AppState>,
    channel: Channel<MainEvent>,
) -> Result<u64, String> {
    state.main_events.subscribe(channel)
}

#[tauri::command]
pub(crate) fn unsubscribe_main_events(state: tauri::State<'_, crate::AppState>, generation: u64) {
    state.main_events.unsubscribe(generation);
}

#[tauri::command]
pub(crate) fn set_main_progress_visible(
    state: tauri::State<'_, crate::AppState>,
    generation: u64,
    visible: bool,
) -> Result<(), String> {
    state
        .main_events
        .set_progress_visible(generation, visible)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    use super::*;

    fn counting_channel(count: Arc<AtomicUsize>) -> Channel<MainEvent> {
        Channel::new(move |_| {
            count.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
    }

    #[test]
    fn hidden_progress_replays_once_and_semantic_changes_supersede_it() {
        let sink = MainEventSink::default();
        let count = Arc::new(AtomicUsize::new(0));
        let generation = sink.subscribe(counting_channel(count.clone())).unwrap();
        let send = |elapsed, is_playing| {
            sink.send(MainEvent::PlayerState(PlayerStateEvent {
                elapsed,
                is_playing,
                ..PlayerStateEvent::default()
            }))
            .unwrap()
        };
        sink.set_progress_visible(generation, false).unwrap();
        send(1, true);
        send(2, true);
        send(3, true);
        assert_eq!(count.load(Ordering::Relaxed), 1);
        sink.set_progress_visible(generation, true).unwrap();
        sink.set_progress_visible(generation, true).unwrap();
        assert_eq!(count.load(Ordering::Relaxed), 2);
        assert_eq!(
            sink.0.lock().unwrap().last_player.as_ref().unwrap().elapsed,
            3
        );
        sink.set_progress_visible(generation, false).unwrap();
        send(4, true);
        send(5, false);
        assert_eq!(count.load(Ordering::Relaxed), 3);
        sink.set_progress_visible(generation, true).unwrap();
        assert_eq!(count.load(Ordering::Relaxed), 3);
        sink.set_progress_visible(generation, false).unwrap();
        send(6, false);
        sink.subscribe(counting_channel(count.clone())).unwrap();
        sink.set_progress_visible(generation, false).unwrap();
        send(7, false);
        assert_eq!(count.load(Ordering::Relaxed), 5);
    }

    #[test]
    fn subscription_replays_paused_session_once_unless_superseded() {
        let sink = MainEventSink::default();
        let count = Arc::new(AtomicUsize::new(0));
        sink.subscribe(counting_channel(count.clone())).unwrap();
        let mut paused = PlayerStateEvent {
            name: Some("Paused".into()),
            track_id: Some(42),
            queue_index: Some(1),
            queue_length: 3,
            ..PlayerStateEvent::default()
        };
        sink.send(MainEvent::PlayerState(paused.clone())).unwrap();
        paused.queue_index = Some(0);
        paused.queue_length = 2;
        sink.send(MainEvent::PlayerState(paused.clone())).unwrap();
        let generation = sink.subscribe(counting_channel(count.clone())).unwrap();
        assert_eq!(count.load(Ordering::Relaxed), 3);
        assert_eq!(sink.0.lock().unwrap().last_player, Some(paused));
        sink.unsubscribe(generation);
        let stopped = PlayerStateEvent::default();
        sink.send(MainEvent::PlayerState(stopped.clone())).unwrap();
        sink.subscribe(counting_channel(count.clone())).unwrap();
        assert_eq!(count.load(Ordering::Relaxed), 4);
        assert_eq!(sink.0.lock().unwrap().last_player, Some(stopped));
    }

    #[test]
    fn main_events_are_externally_tagged() {
        assert_eq!(
            serde_json::to_value(MainEvent::OperationError("nope".into())).unwrap(),
            serde_json::json!({
                "type": "operationError",
                "payload": { "code": "other", "message": "nope" },
            })
        );
        assert_eq!(
            serde_json::to_value(MainEvent::OperationRecovered).unwrap(),
            serde_json::json!({ "type": "operationRecovered" })
        );
        assert_eq!(
            serde_json::to_value(MainEvent::SpotifySyncError).unwrap(),
            serde_json::json!({ "type": "spotifySyncError" })
        );
        let summary = ImportSummary {
            tracks: vec![1, 2, 3],
            added: vec![2, 3],
            duplicates: 1,
            failure_count: 4,
            ..ImportSummary::default()
        };
        assert_eq!(
            serde_json::to_value(MainEvent::LocalImportComplete(summary.into())).unwrap(),
            serde_json::json!({
                "type": "localImportComplete",
                "payload": { "added": 2, "duplicates": 1, "failureCount": 4 },
            })
        );
    }

    #[test]
    fn importer_playback_reports_only_controlled_spotify_track_and_transport_changes() {
        let sink = MainEventSink::default();
        let mut player = PlayerStateEvent::default();
        assert_eq!(sink.update_importer_playback(&player), None);
        player.uri = Some("spotify:track:first".into());
        player.is_playing = true;
        let playing = sink.update_importer_playback(&player).unwrap();
        assert_eq!(
            serde_json::to_value(playing).unwrap(),
            serde_json::json!({
                "uri": "spotify:track:first", "isPlaying": true,
            })
        );
        player.elapsed = 30;
        assert_eq!(sink.update_importer_playback(&player), None);
        player.is_playing = false;
        assert!(!sink.update_importer_playback(&player).unwrap().is_playing);
        player.uri = Some("spotify:track:second".into());
        player.is_playing = true;
        assert_eq!(
            sink.update_importer_playback(&player).unwrap().uri,
            player.uri
        );
        player.uri = Some("file:///private/music.mp3".into());
        assert_eq!(
            sink.update_importer_playback(&player),
            Some(ImporterPlayback::default())
        );
        player.uri = Some("spotify:track:external".into());
        player.external = true;
        assert_eq!(sink.update_importer_playback(&player), None);
        assert_eq!(
            sink.0.lock().unwrap().importer_playback,
            ImporterPlayback::default()
        );
    }

    #[test]
    fn importer_play_requests_validate_track_uris_and_retain_only_the_latest_request() {
        let sink = MainEventSink::default();
        let mut track: SpotifyPlayRequest = serde_json::from_value(serde_json::json!({
            "uri": "spotify:track:first",
            "name": "Track",
            "artist": "Artist",
            "album": "Album",
            "durationSecs": 180,
        }))
        .unwrap();
        sink.request_spotify_play(track.clone()).unwrap();
        for uri in [
            "file:///music.mp3",
            "spotify:album:first",
            "first",
            "spotify:track:../bad",
        ] {
            track.uri = uri.into();
            assert!(sink.request_spotify_play(track.clone()).is_err());
        }
        track.uri = "spotify:track:latest".into();
        sink.request_spotify_play(track.clone()).unwrap();
        let expected = serde_json::json!({
            "type": "spotifyPlayRequested",
            "payload": {
                "uri": "spotify:track:latest",
                "name": "Track",
                "artist": "Artist",
                "album": "Album",
                "durationSecs": 180,
            },
        });
        assert_eq!(sink.0.lock().unwrap().pending.len(), 1);
        sink.subscribe(Channel::new(move |body| {
            let tauri::ipc::InvokeResponseBody::Json(json) = body else {
                panic!("expected JSON")
            };
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&json).unwrap(),
                expected
            );
            Ok(())
        }))
        .unwrap();
        assert!(sink.0.lock().unwrap().pending.is_empty());
    }

    #[test]
    fn stale_unsubscribe_does_not_clear_replacement_channel() {
        let sink = MainEventSink::default();
        let first = Arc::new(AtomicUsize::new(0));
        let second = Arc::new(AtomicUsize::new(0));
        let stale_generation = sink
            .subscribe(counting_channel(Arc::clone(&first)))
            .unwrap();
        let active_generation = sink
            .subscribe(counting_channel(Arc::clone(&second)))
            .unwrap();

        sink.unsubscribe(stale_generation);
        sink.send(MainEvent::OperationError("current".into()))
            .unwrap();

        assert_eq!(first.load(Ordering::Relaxed), 0);
        assert_eq!(second.load(Ordering::Relaxed), 1);
        sink.unsubscribe(active_generation);
        sink.send(MainEvent::OperationError("dropped".into()))
            .unwrap();
        assert_eq!(second.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn pending_events_keep_only_the_latest_value_per_closed_variant() {
        let sink = MainEventSink::default();
        sink.send(MainEvent::StartupNotice("recovery".into()))
            .unwrap();
        for index in 0..100 {
            sink.send(MainEvent::StartupNotice(format!("notice {index}").into()))
                .unwrap();
            sink.send(MainEvent::OperationError(format!("error {index}").into()))
                .unwrap();
        }
        assert_eq!(sink.0.lock().unwrap().pending.len(), 2);
        // Six payload-bearing variants are the only retainable keys;
        // recovery is an action that removes the pending error.
        assert_eq!(MAX_PENDING_MAIN_EVENTS, 6);
        assert!(sink.0.lock().unwrap().pending.len() <= MAX_PENDING_MAIN_EVENTS);
        let count = Arc::new(AtomicUsize::new(0));

        sink.subscribe(counting_channel(Arc::clone(&count)))
            .unwrap();

        assert_eq!(count.load(Ordering::Relaxed), 2);
        assert!(sink.0.lock().unwrap().pending.is_empty());
    }

    #[test]
    fn spotify_sync_error_uses_operation_error_retention() {
        let sink = MainEventSink::default();
        sink.send(MainEvent::OperationError("stale".into()))
            .unwrap();
        sink.send(MainEvent::SpotifySyncError).unwrap();
        assert_eq!(
            sink.0.lock().unwrap().pending,
            vec![MainEvent::SpotifySyncError]
        );

        sink.send(MainEvent::OperationError("latest".into()))
            .unwrap();
        assert_eq!(
            sink.0.lock().unwrap().pending,
            vec![MainEvent::OperationError("latest".into())]
        );
    }

    #[test]
    fn recovery_clears_an_error_that_was_never_observed() {
        let sink = MainEventSink::default();
        sink.send(MainEvent::OperationError("temporary".into()))
            .unwrap();
        sink.send(MainEvent::SpotifySyncError).unwrap();

        sink.send(MainEvent::OperationRecovered).unwrap();

        assert!(sink.0.lock().unwrap().pending.is_empty());
    }
}
