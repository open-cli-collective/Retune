//! Reports what the services announce, and remembers what is playing.
use retune_app::{
    lastfm::importer::model::ImportApplyFinished,
    playback::PlayerStateEvent,
    services::{AppEvent, EventSink},
};
use serde_json::{json, Value};
use std::{
    io::Write,
    sync::{mpsc, Arc, LazyLock},
    time::{Duration, Instant},
};
use tokio::sync::watch;

#[derive(Clone, Default)]
pub struct Player {
    pub state: PlayerStateEvent,
    /// The last problem since a command began.
    pub problem: Option<String>,
    /// A play request was made, but nothing is reported as playing yet.
    pub starting: bool,
    /// Loading from disk announces every part. That is only news to a window.
    pub loaded: bool,
}

impl Player {
    /// A problem leaves the failed track selected but not playing.
    pub fn is_finished(&self) -> bool {
        if self.problem.is_some() {
            return !self.state.is_playing;
        }
        !self.starting && (self.state.uri.is_none() || self.state.stopped)
    }
}

enum Line {
    Text(String),
    /// Everything before this was written.
    Flush(mpsc::Sender<()>),
}

/// The lines waiting to be written, on a thread of their own.
static LINES: LazyLock<mpsc::SyncSender<Line>> = LazyLock::new(|| {
    let (send, lines) = mpsc::sync_channel(1_024);
    std::thread::spawn(move || {
        for line in lines {
            match line {
                // In one piece, so that it cannot mix with a result on the same
                // terminal.
                Line::Text(text) => {
                    let _ = std::io::stderr().write_all(text.as_bytes());
                }
                Line::Flush(done) => {
                    let _ = done.send(());
                }
            }
        }
    });
    send
});

/// One line on the error output. The services report from the thread that
/// drives playback, so this never waits. If nobody reads what is written, new
/// lines are dropped, and `status` still tells the current state. Returns
/// whether the line will be written.
pub fn write(value: Value) -> bool {
    LINES.try_send(Line::Text(format!("{value}\n"))).is_ok()
}

/// Gives what was reported a moment to be written before the program ends.
pub fn flush() {
    let deadline = Instant::now() + Duration::from_secs(1);
    let (done, written) = mpsc::channel();
    while LINES.try_send(Line::Flush(done.clone())).is_err() {
        if Instant::now() >= deadline {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = written.recv_timeout(deadline.saturating_duration_since(Instant::now()));
}

pub fn channel() -> (EventSink, Arc<watch::Sender<Player>>) {
    let player = Arc::new(watch::Sender::new(Player::default()));
    let send = Arc::clone(&player);
    let events = Arc::new(move |event: AppEvent| {
        let problem = match &event {
            AppEvent::OperationError(error) => Some(error.clone()),
            AppEvent::ImportApplyFinished(ImportApplyFinished::Failed { message, .. }) => {
                Some(message.clone())
            }
            _ => None,
        };
        if problem.is_some() {
            send.send_modify(|player| player.problem = problem);
        }
        if let AppEvent::Player(state) = &event {
            let mut changed = false;
            send.send_modify(|player| {
                let before = &player.state;
                changed = (&before.uri, before.is_playing) != (&state.uri, state.is_playing);
                player.starting &= !state.is_playing;
                player.state = state.clone();
            });
            // The position changes every second. Only report the rest.
            if !changed {
                return Ok(());
            }
        }
        let event = describe(event);
        if send.borrow().loaded || event.get("data").is_some() {
            write(event);
        }
        Ok(())
    });
    (events, player)
}

fn describe(event: AppEvent) -> Value {
    let (name, data) = match event {
        AppEvent::LibraryChanged => ("library-changed", Value::Null),
        AppEvent::PlaylistsChanged => ("playlists-changed", Value::Null),
        AppEvent::SettingsChanged(_) => ("settings-changed", Value::Null),
        AppEvent::ConnectionChanged(state) => ("connection-changed", json!(state)),
        AppEvent::SyncStatusChanged => ("sync-status-changed", Value::Null),
        AppEvent::SyncProgress(message) => ("sync-progress", json!(message)),
        AppEvent::SyncProgressCount(count) => ("sync-progress-count", json!(count)),
        AppEvent::SyncFailed => ("sync-failed", Value::Null),
        AppEvent::LastfmChanged => ("lastfm-changed", Value::Null),
        AppEvent::ImportChanged => ("import-changed", Value::Null),
        AppEvent::ImportApplyFinished(result) => ("import-apply-finished", json!(result)),
        AppEvent::Player(state) => ("player", json!(state)),
        AppEvent::PlaybackAuthorizationRequired(prompt) => {
            ("playback-authorization-required", json!(prompt))
        }
        AppEvent::LocalImportStarted => ("local-import-started", Value::Null),
        AppEvent::LocalImportFailed => ("local-import-failed", Value::Null),
        AppEvent::LocalImportComplete(summary) => ("local-import-complete", json!(summary)),
        AppEvent::Notice(message) => ("notice", json!(message)),
        AppEvent::OperationError(message) => ("operation-error", json!(message)),
        AppEvent::OperationRecovered => ("operation-recovered", Value::Null),
    };
    match data {
        Value::Null => json!({ "event": name }),
        data => json!({ "event": name, "data": data }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(uri: Option<&str>, is_playing: bool) -> AppEvent {
        AppEvent::Player(PlayerStateEvent {
            uri: uri.map(Into::into),
            is_playing,
            ..PlayerStateEvent::default()
        })
    }

    #[test]
    fn a_track_that_is_still_starting_is_not_finished() {
        let (events, player) = channel();
        assert!(player.borrow().is_finished(), "nothing was played");

        player.send_modify(|player| player.starting = true);
        events(report(None, false)).unwrap();
        assert!(!player.borrow().is_finished(), "still starting");
        events(report(Some("a"), true)).unwrap();
        assert!(!player.borrow().is_finished(), "playing");
        events(report(None, false)).unwrap();
        assert!(player.borrow().is_finished(), "played to the end");

        player.send_modify(|player| player.starting = true);
        events(AppEvent::OperationError("no device".into())).unwrap();
        assert!(player.borrow().is_finished(), "never started");
    }
}
