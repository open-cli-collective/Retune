//! Results for a person or a script go to the output, and everything else to
//! the error output, as JSON.
use retune_app::api::{AppEvent, PlayerStateEvent, UserMessage};
use serde_json::{json, Value};
use std::{
    io::{IsTerminal, Write},
    sync::{mpsc, LazyLock, Mutex},
    time::{Duration, Instant},
};

/// Why something failed: the text as `error`, next to its `code` and `args`.
pub fn failure(UserMessage { reason, message }: &UserMessage) -> Value {
    let mut line = json!(reason);
    line["error"] = message.as_str().into();
    line
}

/// A closed output, such as `| head`, must not lose the work already done.
pub fn print(value: &Value) {
    let mut out = std::io::stdout();
    let text = if out.is_terminal() {
        format!("{value:#}\n")
    } else {
        format!("{value}\n")
    };
    let _ = out.write_all(text.as_bytes());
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
pub fn report(value: Value) -> bool {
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

/// Reports an event, unless only the position in the track has changed.
pub fn report_event(event: &AppEvent) {
    static LAST: Mutex<Option<PlayerStateEvent>> = Mutex::new(None);
    if let AppEvent::Player(state) = event {
        if !is_news(&mut LAST.lock().unwrap(), state) {
            return;
        }
    }
    if let Ok(event) = serde_json::to_value(event) {
        report(event);
    }
}

fn is_news(last: &mut Option<PlayerStateEvent>, state: &PlayerStateEvent) -> bool {
    let now = Some(PlayerStateEvent {
        elapsed: 0,
        ..state.clone()
    });
    let news = *last != now;
    *last = now;
    news
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_new_position_is_not_news() {
        let mut last = None;
        let mut state = PlayerStateEvent {
            uri: Some("a".into()),
            is_playing: true,
            queue_index: Some(0),
            queue_length: 2,
            ..Default::default()
        };
        assert!(is_news(&mut last, &state));
        let mut after = |change: fn(&mut PlayerStateEvent)| {
            change(&mut state);
            is_news(&mut last, &state)
        };
        assert!(!after(|state| state.elapsed = 1));
        assert!(after(|state| state.queue_index = Some(1)), "same track");
        assert!(after(|state| state.queue_revision += 1), "longer queue");
        assert!(after(|state| state.is_playing = false), "paused");
        assert!(!after(|state| state.elapsed = 2));
        assert!(after(|state| state.stopped = true), "stopped");
    }
}
