//! Spotify sync scheduling and publication policy shared by desktop hosts.
use crate::settings::Settings;
mod flow;
mod membership;
mod session;
pub use session::{MembershipSession, MembershipStore, MembershipWriter};
mod orchestrator;
pub use orchestrator::{SyncOrchestrator, SyncRun};
mod publication;
pub use flow::*;
pub use publication::*;
mod snapshot;
pub use membership::*;
pub use snapshot::*;

const SPOTIFY_SYNC_INTERVAL_SECS: u64 = 24 * 60 * 60;

pub fn scheduled_sync_deadline(next_sync: Option<u64>, last_full_sync: Option<u64>) -> Option<u64> {
    next_sync.or_else(|| last_full_sync.map(|last| last.saturating_add(SPOTIFY_SYNC_INTERVAL_SECS)))
}

pub fn record_sync_schedule(
    settings: &mut Settings,
    partial: bool,
    now: u64,
    cooldown_deadline: Option<u64>,
) -> bool {
    let completed = !partial;
    schedule_next_sync(settings, now, cooldown_deadline);
    settings.last_full_sync = Some(now);
    if completed {
        settings.spotify_sync_completed = true;
    }
    completed
}

pub fn schedule_next_sync(settings: &mut Settings, now: u64, cooldown_deadline: Option<u64>) {
    settings.next_spotify_sync = Some(now.saturating_add(SPOTIFY_SYNC_INTERVAL_SECS));
    if let Some(deadline) = cooldown_deadline.filter(|deadline| *deadline > now) {
        settings.next_spotify_sync = Some(deadline);
    }
}

/// A repeat sync may publish just the schedule when both data snapshots
/// already match their durable owners. A first sync still seeds all files.
pub fn schedule_only(
    settings: &Settings,
    library_changed: bool,
    membership_unchanged: impl FnOnce() -> bool,
) -> bool {
    settings.spotify_sync_completed && !library_changed && membership_unchanged()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_repeat_syncs_with_both_snapshots_unchanged_can_skip_the_journal() {
        let mut settings = Settings::default();
        assert!(!schedule_only(&settings, false, || true));
        settings.spotify_sync_completed = true;
        assert!(!schedule_only(&settings, true, || panic!(
            "unnecessary membership comparison"
        )));
        assert!(!schedule_only(&settings, false, || false));
        assert!(schedule_only(&settings, false, || true));
    }
}

#[cfg(test)]
mod reconcile_tests;
