//! The one place that turns a message of the services into what the user reads.
use crate::language::{region, t};
use chrono::{DateTime, Local};
use gpui::SharedString;
use retune_app::api::{LibraryKind, MessageCode, SectionProgress, UserMessage};

/// In the language of the user, or as Retune says it when that has no code yet.
pub fn words(message: UserMessage) -> SharedString {
    match message.reason {
        MessageCode::NothingToReview => t!("nothing-to-review"),
        MessageCode::ImportQueueExpired => t!("review-expired"),
        MessageCode::SpotifySyncFailed => t!("sync-failed"),
        MessageCode::SyncingSaved { section } => match section {
            LibraryKind::Tracks => t!("syncing-tracks"),
            LibraryKind::Albums => t!("syncing-albums"),
            LibraryKind::Shows => t!("syncing-shows"),
            LibraryKind::Episodes => t!("syncing-episodes"),
            LibraryKind::Audiobooks => t!("syncing-audiobooks"),
        },
        MessageCode::SavingLibrary => t!("saving-library"),
        MessageCode::SyncPartial {
            progress,
            quota_exhausted,
            resume_at,
        } => partial(&progress, quota_exhausted, resume_at),
        MessageCode::SyncedWithoutGenres => t!("synced-without-genres"),
        _ => message.message,
    }
    .into()
}

fn partial(progress: &[SectionProgress], quota_exhausted: bool, resume_at: Option<u64>) -> String {
    let resume_at = resume_at.and_then(|at| DateTime::from_timestamp(at as i64, 0));
    let next = match resume_at {
        Some(at) => t!("partial-goes-on", time = time(at.into(), Local::now())),
        None if quota_exhausted => t!("partial-quota"),
        None => t!("partial-later"),
    };
    if progress.is_empty() {
        return t!("sync-partial", next = next);
    }
    let progress: Vec<_> = progress.iter().map(part).collect();
    t!(
        "sync-partial-progress",
        progress = progress.join(", "),
        next = next
    )
}

fn part(part: &SectionProgress) -> String {
    let section = match part.section {
        LibraryKind::Tracks => "tracks",
        LibraryKind::Albums => "albums",
        LibraryKind::Shows => "shows",
        LibraryKind::Episodes => "episodes",
        LibraryKind::Audiobooks => "audiobooks",
    };
    match part.total {
        Some(total) => t!(
            "progress-of",
            done = part.done,
            total = total,
            section = section
        ),
        None => t!("progress-pending", section = section),
    }
}

fn time(at: DateTime<Local>, now: DateTime<Local>) -> String {
    match at.date_naive() == now.date_naive() {
        true => region().time(at),
        false => region().moment(at),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language;
    use chrono::{TimeDelta, TimeZone};

    #[test]
    fn what_has_a_code_is_worded_here_and_the_rest_as_it_came() {
        language::choose(Some("en"));
        assert_eq!(words("Disk full.".into()), "Disk full.");
        assert_eq!(words(MessageCode::SavingLibrary.into()), "Saving library…");
        let part = |section, done, total| SectionProgress {
            section,
            done,
            total,
        };
        let partial = MessageCode::SyncPartial {
            progress: vec![
                part(LibraryKind::Albums, 2, Some(5)),
                part(LibraryKind::Shows, 0, None),
            ],
            quota_exhausted: false,
            resume_at: None,
        };
        assert_eq!(
            words(partial.into()),
            "Partial import (2 of 5 albums, podcasts pending). \
             Choose File > Sync from Spotify later to finish."
        );
    }

    #[test]
    fn a_time_has_its_date_unless_that_is_today() {
        language::choose(Some("en"));
        let now = Local.with_ymd_and_hms(2026, 3, 2, 14, 5, 0).unwrap();
        assert_eq!(time(now, now), "2:05 PM");
        let tomorrow = now + TimeDelta::days(1);
        assert_eq!(time(tomorrow, now), "Mar 3, 2026, 2:05 PM");
    }
}
