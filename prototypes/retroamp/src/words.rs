//! The one place that turns a message of the services into what the user reads.
use crate::language::{region, t};
use chrono::{DateTime, Local};
use gpui::SharedString;
use retune_app::api::{LibraryKind, MessageCode, SectionProgress, UserMessage};
use std::path::Path;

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
        MessageCode::SpotifyClientIdMissing => t!("client-id-missing"),
        MessageCode::SpotifyNotConnected => t!("says-connect-spotify-first"),
        MessageCode::SpotifyConnectionChanged => t!("connection-changed"),
        MessageCode::SpotifySignInRunning => t!("sign-in-running"),
        // Not a number to read, so without a sign for the thousands.
        MessageCode::SpotifySignInPortTaken { port } => {
            t!("sign-in-port-taken", port = port.to_string())
        }
        MessageCode::SpotifySignInTimedOut => t!("sign-in-timed-out"),
        MessageCode::SpotifySignInDenied => t!("sign-in-denied"),
        MessageCode::SpotifySignInFailed => t!("sign-in-failed"),
        MessageCode::SpotifySignInExpired => t!("sign-in-expired"),
        MessageCode::SpotifyAccountMismatch => t!("account-mismatch"),
        MessageCode::SpotifyPermissionsMissing => t!("permissions-missing"),
        MessageCode::BrowserNotOpened => t!("browser-not-opened"),
        MessageCode::SpotifyTokensInaccessible => t!("sign-in-inaccessible"),
        MessageCode::SpotifyUnreachable => t!("spotify-unreachable"),
        MessageCode::SpotifyUnavailable => t!("spotify-unavailable"),
        MessageCode::SpotifyLimited {
            quota_exhausted,
            resume_at,
        } => limited(quota_exhausted, resume_at),
        MessageCode::SpotifyRefused { status } => {
            t!("spotify-refused", status = status.to_string())
        }
        MessageCode::SpotifyChangeUncertain => t!("change-uncertain"),
        MessageCode::PlaybackNotAuthorized => t!("says-allow-playing"),
        MessageCode::PlaybackRejected => t!("playback-rejected"),
        MessageCode::PlaybackReauthorized => t!("playback-reauthorized"),
        MessageCode::BuiltInPlaybackUnavailable => t!("built-in-unavailable"),
        MessageCode::BuiltInPlaybackRestarting => t!("built-in-restarting"),
        MessageCode::BuiltInPlaybackStopped => t!("built-in-stopped"),
        MessageCode::FilePlaybackUnavailable => t!("file-playback-unavailable"),
        MessageCode::NoSpotifyDevice => t!("no-spotify-device"),
        MessageCode::NoAudioDevice => t!("no-audio-device"),
        MessageCode::AudiobooksUnsupported => t!("audiobooks-unsupported"),
        MessageCode::TrackUnavailable { name } => t!("track-unavailable", name = name),
        MessageCode::NothingPlaying => t!("nothing-playing"),
        MessageCode::NoTrackChosen => t!("no-track-chosen"),
        MessageCode::NothingToPlay => t!("nothing-to-play"),
        MessageCode::NoEnabledTrack => t!("no-enabled-track"),
        MessageCode::FileNotInLibrary => t!("file-not-in-library"),
        MessageCode::QueueChanged => t!("queue-changed"),
        MessageCode::PlaylistChanged => t!("playlist-changed"),
        MessageCode::LibraryChanged => t!("library-changed"),
        MessageCode::PlaylistNotFound => t!("playlist-not-found"),
        MessageCode::PlaybackReplaced => t!("playback-replaced"),
        MessageCode::PlaybackStopped => t!("playback-stopped"),
        MessageCode::SpotifyDisconnected => t!("spotify-was-disconnected"),
        MessageCode::PlaybackNotStarted => t!("playback-not-started"),
        MessageCode::VolumeNotApplied { cause } => {
            t!("volume-not-applied", cause = words(*cause).to_string())
        }
        MessageCode::RepeatNotApplied { cause } => {
            t!("repeat-not-applied", cause = words(*cause).to_string())
        }
        MessageCode::PlaybackNotResumed { cause } => {
            t!("playback-not-resumed", cause = words(*cause).to_string())
        }
        MessageCode::ChangeNotSaved => t!("change-not-saved"),
        MessageCode::RecoveryRequired => t!("recovery-required"),
        MessageCode::LibraryBusy => t!("library-busy"),
        MessageCode::TrackNotInLibrary => t!("track-not-in-library"),
        MessageCode::ImportRunning => t!("import-running"),
        MessageCode::FilesNotImported { count, paths } => {
            let first = paths.first().map_or(String::new(), |path| file_name(path));
            t!("files-not-added", count = count, file = first)
        }
        MessageCode::SpotifyNotSynced => t!("sync-before-removing"),
        MessageCode::LastfmLoading => t!("lastfm-loading"),
        MessageCode::LastfmNotConfigured => t!("lastfm-not-available"),
        MessageCode::LastfmAppRejected => t!("lastfm-rejected"),
        MessageCode::LastfmSessionExpired => t!("lastfm-signed-out"),
        MessageCode::LastfmUnavailable => t!("lastfm-unreachable"),
        MessageCode::LastfmStorageFailed => t!("lastfm-storage-failed"),
        MessageCode::LastfmRefused => t!("lastfm-refused"),
        MessageCode::LastfmSignInNotStarted => t!("says-connect-lastfm-first"),
        MessageCode::LastfmSignInNotAllowed => t!("lastfm-allow"),
        MessageCode::LastfmSignInExpired => t!("lastfm-sign-in-expired"),
        MessageCode::LastfmSignInReplaced => t!("lastfm-sign-in-replaced"),
        MessageCode::LastfmSignInFailed => t!("lastfm-sign-in-failed"),
        MessageCode::ImporterNotResponding => t!("importer-not-responding"),
        MessageCode::ImporterNotOpened => t!("importer-not-opened"),
        MessageCode::PlayerNotInstalled { program } => {
            t!("program-not-installed", program = program)
        }
        MessageCode::PlayerNotStarted { program } => t!("program-not-started", program = program),
        MessageCode::PlayerAlreadyOpening => t!("player-already-opening"),
        MessageCode::FolderInUse { folder } => t!("folder-in-use", folder = folder),
        MessageCode::DataNotLoaded => t!("data-not-loaded"),
        MessageCode::LibraryDamaged { moved_to } => {
            t!("library-damaged", file = file_name(&moved_to))
        }
        MessageCode::SpotifySignInDamaged { .. } => t!("spotify-sign-in-damaged"),
        MessageCode::SpotifyLibraryNotLoaded => t!("spotify-library-not-loaded"),
        MessageCode::BackupNotWritten => t!("backup-not-written"),
        MessageCode::BackupNotRead => t!("backup-not-read"),
        MessageCode::BackupInvalid => t!("backup-invalid"),
        MessageCode::BackupUnsupported => t!("backup-unsupported"),
        MessageCode::AudioCacheNotCleared | MessageCode::StreamingQualityChanged => {
            t!("cache-not-cleared")
        }
        // Left out on purpose: Retroamp cannot run into the other codes, such as those
        // about merging tracks, editing playlists or the Last.fm importer. They stay in
        // Retune's English.
        _ => message.message,
    }
    .into()
}

fn file_name(path: &str) -> String {
    let name = Path::new(path).file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// When Retune goes on, in words.
fn resuming(at: Option<u64>) -> Option<String> {
    let at = DateTime::from_timestamp(at? as i64, 0)?;
    Some(time(at.into(), Local::now()))
}

fn limited(quota_exhausted: bool, resume_at: Option<u64>) -> String {
    match (quota_exhausted, resuming(resume_at)) {
        (false, None) => t!("spotify-limited"),
        (false, Some(time)) => t!("spotify-limited-until", time = time),
        (true, None) => t!("quota-used-up"),
        (true, Some(time)) => t!("quota-used-up-until", time = time),
    }
}

fn partial(progress: &[SectionProgress], quota_exhausted: bool, resume_at: Option<u64>) -> String {
    let next = match resuming(resume_at) {
        Some(time) => t!("partial-goes-on", time = time),
        None if quota_exhausted => t!("partial-quota"),
        None => t!("partial-later"),
    };
    if progress.is_empty() {
        return t!("sync-partial", next = next);
    }
    let progress: Vec<_> = progress.iter().map(part).collect();
    t!(
        "sync-partial-progress",
        progress = progress.join(&t!("list-comma")),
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
    fn a_cause_is_worded_as_well() {
        language::choose(Some("de"));
        let cause = Box::new(MessageCode::NoSpotifyDevice.into());
        let message = words(MessageCode::VolumeNotApplied { cause }.into());
        assert_eq!(
            message,
            t!("volume-not-applied", cause = t!("no-spotify-device"))
        );
        assert!(message.contains(&t!("no-spotify-device")));
        let taken = MessageCode::SpotifySignInPortTaken { port: 8898 };
        assert!(words(taken.into()).contains("8898"));
    }

    #[test]
    fn files_that_were_not_added_are_counted_and_the_first_is_named() {
        language::choose(Some("en"));
        let not_added = |count| {
            let paths = vec!["/music/one.xyz".into()];
            words(MessageCode::FilesNotImported { count, paths }.into())
        };
        assert_eq!(not_added(1), "Could not add one.xyz");
        assert_eq!(not_added(7), "Could not add 7 files, such as one.xyz");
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
