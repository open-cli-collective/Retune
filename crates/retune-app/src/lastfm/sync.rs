//! Incremental import policy. The host owns I/O, checkpoints and worker lifetimes.
use super::reconciliation::settled_through;
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Eq)]
pub enum SyncPlan {
    Initialize,
    Pause(&'static str),
    Continue { bind_spotify: bool, window: Window },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Window {
    Current,
    Resume,
    Start(IncrementalRange),
}

impl SyncPlan {
    /// Plan only after the host has recovered or switched the Last.fm account.
    pub fn prepare(
        username: &str,
        now: u64,
        through: Option<u64>,
        active: bool,
        bound: Option<&str>,
        connected: Option<&str>,
    ) -> Self {
        let Some(from) = through else {
            return Self::Initialize;
        };
        if bound.is_some() && bound != connected {
            return Self::Pause(if connected.is_none() {
                "Last.fm sync is paused until Spotify account identity is available. Connect Spotify and sync your library, then retry here."
            } else {
                "Last.fm sync is paused because a different Spotify account is connected. Reconnect the Spotify account used for this import, then retry. Your saved progress is preserved."
            });
        }
        let to = settled_through(now);
        let window = if active {
            Window::Resume
        } else if from >= to {
            Window::Current
        } else {
            Window::Start(IncrementalRange {
                from,
                to,
                query_from: from.saturating_sub(1),
                query_to: to.saturating_add(1),
                cache_id: incremental_cache_id(username, from, to),
                next_page: 1,
                ..Default::default()
            })
        };
        Self::Continue {
            bind_spotify: bound.is_none() && connected.is_some(),
            window,
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncrementalRange {
    pub from: u64,
    pub to: u64,
    pub query_from: u64,
    pub query_to: u64,
    pub cache_id: String,
    pub next_page: u32,
    pub total_pages: Option<u32>,
    pub downloaded_pages: u32,
    pub total_scrobbles: u64,
}

pub fn incremental_cache_id(username: &str, from: u64, to: u64) -> String {
    format!(
        "incremental-{}-{from}-{to}",
        username
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}

#[test]
fn resume_preserves_the_fixed_window_and_checks_owner_before_work() {
    let plan = |through, active, bound, connected| {
        SyncPlan::prepare("me", 1700, through, active, bound, connected)
    };
    assert_eq!(plan(None, false, None, None), SyncPlan::Initialize);
    assert!(matches!(
        plan(Some(100), true, Some("one"), Some("two")),
        SyncPlan::Pause(_)
    ));
    assert!(matches!(
        plan(Some(100), true, Some("one"), None),
        SyncPlan::Pause(_)
    ));
    assert_eq!(
        plan(Some(1100), true, None, Some("one")),
        SyncPlan::Continue {
            bind_spotify: true,
            window: Window::Resume
        }
    );
    assert_eq!(
        plan(Some(1100), false, None, None),
        SyncPlan::Continue {
            bind_spotify: false,
            window: Window::Current
        }
    );
    let SyncPlan::Continue {
        window: Window::Start(range),
        ..
    } = plan(Some(0), false, None, None)
    else {
        panic!()
    };
    assert_eq!(
        (range.from, range.to, range.query_from, range.query_to),
        (0, 1100, 0, 1101)
    );
}
