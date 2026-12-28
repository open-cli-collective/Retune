//! What Retune tells the user, as a code that a frontend can translate and as
//! English text for every frontend that does not. Nothing here knows about
//! languages.
use crate::{
    spotify_provider::format_resume_time,
    spotify_sync::{LibraryKind, SectionProgress},
    unix_now,
};
use retune_core::model::DecisionError;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use std::fmt;

/// Something to tell the user, such as why a request failed.
#[derive(Clone, Debug, Eq, JsonSchema, PartialEq, Serialize)]
pub struct UserMessage {
    #[serde(flatten)]
    pub reason: MessageCode,
    /// In English. The wording can change; `code` does not.
    pub message: String,
}

/// What a message says, without its words.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(
    tag = "code",
    content = "args",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum MessageCode {
    /// Has no code of its own yet. The text is all there is.
    Other,
    /// The importer has no list of batches to show.
    NothingToReview,
    /// The importer's list has changed since the revision that was asked for.
    ImportQueueExpired,
    SpotifySyncFailed,
    /// Reading one part of the Spotify library.
    SyncingSaved {
        section: LibraryKind,
    },
    SavingLibrary,
    /// Spotify allowed only a part of the sync. Without `resume_at`, in Unix
    /// seconds, it does not continue by itself.
    SyncPartial {
        progress: Vec<SectionProgress>,
        quota_exhausted: bool,
        resume_at: Option<u64>,
    },
    SyncedWithoutGenres,

    /// There is no Spotify Client ID in the settings.
    SpotifyClientIdMissing,
    /// This needs a Spotify account, and none is connected.
    SpotifyNotConnected,
    /// The account or Client ID was replaced while this was going on.
    SpotifyConnectionChanged,
    SpotifySignInRunning,
    /// Another program uses the port that the browser answers to.
    SpotifySignInPortTaken {
        port: u16,
    },
    /// Nobody answered in the browser.
    SpotifySignInTimedOut,
    /// The user or Spotify said no in the browser.
    SpotifySignInDenied,
    SpotifySignInFailed,
    /// Spotify no longer accepts the sign-in. Connecting again helps.
    SpotifySignInExpired,
    /// Playback was allowed for another account than the connected one.
    SpotifyAccountMismatch,
    /// The sign-in is from before Retune needed all of its permissions.
    /// Connecting again helps.
    SpotifyPermissionsMissing,
    BrowserNotOpened,
    /// The tokens could not be read from or written to where they are kept.
    SpotifyTokensInaccessible,
    /// There was no answer, usually because of the network.
    SpotifyUnreachable,
    /// Spotify has a problem of its own.
    SpotifyUnavailable,
    /// Spotify allows no more requests for now. `resume_at` is in Unix seconds.
    SpotifyLimited {
        quota_exhausted: bool,
        resume_at: Option<u64>,
    },
    /// Spotify refused a request, with an HTTP status.
    SpotifyRefused {
        status: u16,
    },
    /// A change may have reached Spotify or not. Look before trying again.
    SpotifyChangeUncertain,

    /// Built-in playback needs a permission of its own.
    PlaybackNotAuthorized,
    /// Spotify refused built-in playback, which needs Premium.
    PlaybackRejected,
    /// The permission was given in the meantime. Trying again works.
    PlaybackReauthorized,
    BuiltInPlaybackUnavailable,
    BuiltInPlaybackRestarting,
    BuiltInPlaybackStopped,
    FilePlaybackUnavailable,
    /// Playback on another device needs Spotify to be open there.
    NoSpotifyDevice,
    /// Playback paused because no audio device works.
    NoAudioDevice,
    AudiobooksUnsupported,
    /// Playback goes on with the next track.
    TrackUnavailable {
        name: String,
    },
    NothingPlaying,
    NoTrackChosen,
    /// There is nothing to play in what was chosen.
    NothingToPlay,
    /// All of the chosen tracks are disabled.
    NoEnabledTrack,
    FileNotInLibrary,
    /// These changed after they were shown, so a position in them means nothing.
    QueueChanged,
    PlaylistChanged,
    LibraryChanged,
    PlaylistNotFound,
    /// What became of a play request that did not start.
    PlaybackReplaced,
    PlaybackStopped,
    SpotifyDisconnected,
    PlaybackNotStarted,
    /// The setting is saved, but the player does not follow it yet.
    VolumeNotApplied {
        cause: Box<UserMessage>,
    },
    RepeatNotApplied {
        cause: Box<UserMessage>,
    },
    /// What the last frontend played does not go on here.
    PlaybackNotResumed {
        cause: Box<UserMessage>,
    },

    /// A change is lost, because its file could not be written.
    ChangeNotSaved,
    /// Files may be in an unknown state. Nothing can be saved until Retune
    /// has been restarted.
    RecoveryRequired,
    /// Something long is changing the library. Try again after it.
    LibraryBusy,
    TrackNotInLibrary,
    TooFewTracksToMerge,
    /// Music and podcasts, for example, cannot become one track.
    MixedMediaToMerge,
    MergeTargetGone,
    MergeTargetInvalid,
    /// The tracks changed after the preview was made.
    MergePreviewOutdated,
    /// It is among the removed tracks. Restore it first.
    TrackRemoved,
    TrackNotRemoved,
    TrackNotMerged,
    TextTooLong,
    ImportRunning,
    /// `paths` has the first of them.
    FilesNotImported {
        count: usize,
        paths: Vec<String>,
    },
    /// Files cannot be in a Spotify playlist. `names` has the first of them.
    FilesNotForSpotify {
        count: usize,
        names: Vec<String>,
    },
    NotFromSpotify,
    /// Spotify has no album or artist for this track.
    SpotifyItemUnavailable,
    /// The library has to be synced with Spotify before this.
    SpotifyNotSynced,
    PlaylistNameInvalid,
    PlaylistNotOwned,
    /// The playlist has items that Retune does not know, so it leaves it alone.
    PlaylistItemsUnsupported,
    /// Spotify removes all copies of a track, so all have to be chosen.
    PlaylistDuplicatesNotChosen,
    /// The playlist was changed elsewhere. The new one is shown, without the
    /// change that was asked for.
    PlaylistReloaded,
    /// Playlists have to be read from Spotify again before they can change.
    PlaylistsOutdated,
    /// The user's own playlists are in Retune without shadowing them.
    PlaylistAlreadySynced,
    /// Reading playlists of others needs the permission for built-in playback.
    ShadowingNotAuthorized,
    ShadowOfOtherAccount,

    LastfmNotConnected,
    LastfmLoading,
    /// This build of Retune cannot talk to Last.fm.
    LastfmNotConfigured,
    /// Last.fm refused this build of Retune.
    LastfmAppRejected,
    LastfmSessionExpired,
    /// No answer, or a problem at Last.fm. Trying again later helps.
    LastfmUnavailable,
    /// The account that owns the API key needs Last.fm Pro.
    LastfmProRequired,
    /// The sign-in or the waiting plays could not be read or written. Last.fm stays
    /// off until Retune has been restarted.
    LastfmStorageFailed,
    LastfmRefused,
    LastfmSignInNotStarted,
    /// The user has not said yes in the browser.
    LastfmSignInNotAllowed,
    LastfmSignInExpired,
    /// The user disconnected or started over meanwhile.
    LastfmSignInReplaced,
    LastfmSignInFailed,
    /// The import belongs to other accounts than the connected ones.
    ImportAccountMismatch,
    /// The saved import could not be read. It is unchanged.
    ImportNotLoaded,
    /// Some of what was saved could not be read. A copy of it was kept.
    LastfmDataRepaired,
    /// Only the chosen tracks of a failed batch will be imported again.
    ImportBatchUnverified,
    /// There is no import in review.
    ImportNotActive,
    ImportBatchNotFound,
    /// What was chosen has changed since it was shown.
    ImportReviewChanged,
    /// The batch is still being imported.
    ImportBatchBusy,
    ImportAcceptAllRunning,
    /// A failed import can only be tried again as it was.
    ImportChoicesFrozen,
    ImportPlayCountsLocked,
    /// Neither music nor play counts are to be imported.
    ImportOptionsEmpty,
    ImportMatchNeeded,
    ImportAlbumNeeded,
    /// The batch is matched with several albums, which rules this out.
    ImportUsesAlbumMatches,
    /// Other kinds of batches can do this.
    ImportNotForThisBatch,
    ImportMatchUnsupported,
    /// It is empty, too long, or has line breaks.
    ImportNameInvalid,
    ImportTooFewBatches,
    /// Only batches with the same options can be combined.
    ImportOptionsDiffer,
    ImporterNotResponding,
    ImporterNotOpened,
    /// `expected` and `found` are `album`, `track` and so on, as in Spotify's links.
    SpotifyLinkInvalid {
        expected: String,
    },
    SpotifyLinkOfOtherKind {
        found: String,
        expected: String,
    },
    /// `program` is the name of its file.
    PlayerNotInstalled {
        program: String,
    },
    PlayerNotStarted {
        program: String,
    },
    /// Changing to another player is already going on.
    PlayerAlreadyOpening,

    /// Another program has the data folder open. Close it first.
    FolderInUse {
        folder: String,
    },
    /// Retune cannot start, because something in the data folder cannot be read or
    /// written.
    DataNotLoaded,
    /// Retune started with an empty library. The damaged file is now at `moved_to`.
    LibraryDamaged {
        moved_to: String,
    },
    /// Connecting again helps. The damaged file is now at `moved_to`.
    SpotifySignInDamaged {
        moved_to: String,
    },
    /// What was synced from Spotify is missing from the library.
    SpotifyLibraryNotLoaded,
    BackupNotWritten,
    BackupNotRead,
    /// The file is no backup, or it is damaged.
    BackupInvalid,
    /// Another version of Retune made it.
    BackupUnsupported,
    AudioCacheNotMeasured,
    AudioCacheNotCleared,
    /// The setting changed after it was decided what to delete. Nothing was deleted.
    StreamingQualityChanged,
}

impl MessageCode {
    /// With a text that says more than the code does, such as what a server
    /// answered.
    pub(crate) fn saying(self, message: impl Into<String>) -> UserMessage {
        UserMessage {
            reason: self,
            message: message.into(),
        }
    }

    fn english(&self) -> String {
        match self {
            Self::Other => "Something went wrong.",
            Self::NothingToReview => "There is nothing to review.",
            Self::ImportQueueExpired => "This revision of the review list has expired.",
            Self::SpotifySyncFailed => "Retune couldn’t sync Spotify; your cached library is unchanged. The network may be blocking Spotify. Try another network or VPN, then sync again.",
            Self::SyncingSaved { section } => return format!("Syncing saved {}…", section.saved_as()),
            Self::SavingLibrary => "Saving library…",
            Self::SyncPartial { progress, quota_exhausted, resume_at } => {
                return partial_sync(progress, *quota_exhausted, *resume_at, chrono::Local::now())
            }
            Self::SyncedWithoutGenres => "Imported without genres (Spotify rate limit) — genres will fill in on a later sync.",
            Self::SpotifyClientIdMissing => "Spotify Client ID is missing. Add it in Preferences, then try again.",
            Self::SpotifyNotConnected => "Connect to Spotify first.",
            Self::SpotifyConnectionChanged => "The Spotify connection changed. Try again.",
            Self::SpotifySignInRunning => "Spotify authorization is already in progress.",
            Self::SpotifySignInPortTaken { port } => {
                return format!("Port {port} is in use, so Spotify cannot answer.")
            }
            Self::SpotifySignInTimedOut => "Spotify authorization timed out.",
            Self::SpotifySignInDenied => "Spotify authorization was denied.",
            Self::SpotifySignInFailed => "Spotify authorization failed.",
            Self::SpotifySignInExpired => "The Spotify sign-in has expired. Connect again.",
            Self::SpotifyAccountMismatch => "Playback authorization used a different Spotify account. Try again with the account connected to Retune.",
            Self::SpotifyPermissionsMissing => "Reconnect to Spotify to enable playlists (File → Account).",
            Self::BrowserNotOpened => "The browser could not be opened.",
            Self::SpotifyTokensInaccessible => "The Spotify sign-in could not be read or saved.",
            Self::SpotifyUnreachable => "Spotify could not be reached.",
            Self::SpotifyUnavailable => "Spotify has a problem. Try again later.",
            Self::SpotifyLimited { .. } => "Spotify allows no more requests for now.",
            Self::SpotifyRefused { status } => return format!("Spotify refused the request (HTTP {status})."),
            Self::SpotifyChangeUncertain => "The change may have reached Spotify. Check before trying again.",
            Self::PlaybackNotAuthorized => "Spotify playback needs one-time authorization before this track can play.",
            Self::PlaybackRejected => "Spotify rejected playback authorization. Spotify Premium is required; authorize playback again before retrying this track.",
            Self::PlaybackReauthorized => "Spotify playback was reauthorized. Try again.",
            Self::BuiltInPlaybackUnavailable => "Local playback is unavailable",
            Self::BuiltInPlaybackRestarting => "Restarting built-in playback…",
            Self::BuiltInPlaybackStopped => "Built-in playback stopped unexpectedly.",
            Self::FilePlaybackUnavailable => "File playback is unavailable",
            Self::NoSpotifyDevice => "Open Spotify on your desktop",
            Self::NoAudioDevice => "Playback paused because no audio device can be used.",
            Self::AudiobooksUnsupported => "Audiobook playback isn't supported yet.",
            Self::TrackUnavailable { name } => return format!("{name} is unavailable."),
            Self::NothingPlaying => "Nothing is playing",
            Self::NoTrackChosen => "Choose a track to play",
            Self::NothingToPlay => "Playback queue is empty.",
            Self::NoEnabledTrack => "Choose an enabled track to play.",
            Self::FileNotInLibrary => "Local playback resource is not in the library.",
            Self::QueueChanged => "The queue has changed. Try again.",
            Self::PlaylistChanged => "Playlist changed before playback. Select the track again.",
            Self::LibraryChanged => "Library changed before playback. Select the track again.",
            Self::PlaylistNotFound => "Unknown playlist.",
            Self::PlaybackReplaced => "Something else was played instead.",
            Self::PlaybackStopped => "Playback was stopped.",
            Self::SpotifyDisconnected => "Spotify was disconnected.",
            Self::PlaybackNotStarted => "Playback has not started.",
            Self::VolumeNotApplied { cause } => {
                return format!("Volume was saved, but could not be applied: {cause}")
            }
            Self::RepeatNotApplied { cause } => {
                return format!("Repeat mode was saved, but could not be applied: {cause}")
            }
            Self::PlaybackNotResumed { cause } => {
                return format!("Could not go on with what was playing: {cause}")
            }
            Self::ChangeNotSaved => "The change could not be saved.",
            Self::RecoveryRequired => "Restore recovery is required before changes can be saved. Restart Retune to recover.",
            Self::LibraryBusy => "Another library transaction is already applying.",
            Self::TrackNotInLibrary => "Choose tracks that are still in the Retune library.",
            Self::TooFewTracksToMerge => "Select at least two distinct tracks to merge.",
            Self::MixedMediaToMerge => "Choose tracks of the same media type.",
            Self::MergeTargetGone => "The chosen recording is no longer available.",
            Self::MergeTargetInvalid => "Choose an existing library entry or a Spotify track.",
            Self::MergePreviewOutdated => "These tracks changed while the dialog was open. Reload the merge preview and review the updated history.",
            Self::TrackRemoved => "Restore this track before undoing its merge.",
            Self::TrackNotRemoved => "This track is no longer in Removed tracks.",
            Self::TrackNotMerged => "This track has no merge to undo.",
            Self::TextTooLong => "The text is too long.",
            Self::ImportRunning => "A local import is already running.",
            Self::FilesNotImported { count, .. } => return format!("{count} files could not be imported."),
            Self::FilesNotForSpotify { count, names } => return files_not_for_spotify(*count, names),
            Self::NotFromSpotify => "This track is not from Spotify.",
            Self::SpotifyItemUnavailable => "Spotify has no page for this.",
            Self::SpotifyNotSynced => "Sync Spotify before removing a saved track so Retune can preserve tracks supplied by saved albums.",
            Self::PlaylistNameInvalid => "Playlist name is required and must not be too long.",
            Self::PlaylistNotOwned => "Only your playlists can be changed.",
            Self::PlaylistItemsUnsupported => "This playlist contains items Retune does not support.",
            Self::PlaylistDuplicatesNotChosen => "Select every occurrence of a duplicate track before removing it.",
            Self::PlaylistReloaded => "Playlist changed elsewhere — reloaded.",
            Self::PlaylistsOutdated => "Playlist data must be refreshed from Spotify before another change.",
            Self::PlaylistAlreadySynced => "Your own playlists already sync with Retune.",
            Self::ShadowingNotAuthorized => "Connect to Spotify and authorize built-in playback in File → Account to shadow playlists.",
            Self::ShadowOfOtherAccount => "This shadow belongs to another Spotify account.",
            Self::LastfmNotConnected => "Connect Last.fm before importing its history.",
            Self::LastfmLoading => "Retune is still loading Last.fm import state.",
            Self::LastfmNotConfigured => "Last.fm is unavailable in this build because its app credentials are not configured.",
            Self::LastfmAppRejected => "This Retune build cannot use Last.fm because its app identity was rejected.",
            Self::LastfmSessionExpired => "Your Last.fm session expired. Reconnect Last.fm to resume scrobbling.",
            Self::LastfmUnavailable => "Last.fm is temporarily unavailable. Try again later.",
            Self::LastfmProRequired => "Last.fm requires an active Pro subscription on the account that owns Retune’s API key for this request (error 33).",
            Self::LastfmStorageFailed => "Last.fm is unavailable because local persistence could not be trusted. Restart Retune to recover.",
            Self::LastfmRefused => "Last.fm could not complete that request.",
            Self::LastfmSignInNotStarted => "Start Last.fm authorization first.",
            Self::LastfmSignInNotAllowed => "Allow Retune on Last.fm first.",
            Self::LastfmSignInExpired => "That Last.fm sign-in expired. Connect again.",
            Self::LastfmSignInReplaced => "That Last.fm sign-in was cancelled or replaced.",
            Self::LastfmSignInFailed => "Last.fm authorization failed.",
            Self::ImportAccountMismatch => "The saved Last.fm import belongs to a different account; it is suspended for safety.",
            Self::ImportNotLoaded => "Retune could not load your Last.fm import. Nothing in it was changed. Quit and reopen Retune to try again.",
            Self::LastfmDataRepaired => "Some saved Last.fm data could not be read. Retune kept the rest.",
            Self::ImportBatchUnverified => "The original batch could not be verified. Retry Apply will finish only the selected tracks and leave the remaining tracks unchanged.",
            Self::ImportNotActive => "No Last.fm import session is active.",
            Self::ImportBatchNotFound => "Unknown Last.fm import review batch.",
            Self::ImportReviewChanged => "The Last.fm review batch changed. Refresh before editing.",
            Self::ImportBatchBusy => "This Last.fm review batch is already queued for application.",
            Self::ImportAcceptAllRunning => "Accept All is already applying this Last.fm review.",
            Self::ImportChoicesFrozen => "Apply choices are frozen; retry the failed batch with the same choices.",
            Self::ImportPlayCountsLocked => "This Spotify target's play-count strategy is locked after import.",
            Self::ImportOptionsEmpty => "Select content or historical play counts before starting the import.",
            Self::ImportMatchNeeded => "Every selected source track needs a supported Spotify match before this batch can be accepted. Map it before accepting.",
            Self::ImportAlbumNeeded => "Choose one supported Spotify album match before importing a collection as a whole album.",
            Self::ImportUsesAlbumMatches => "This is unavailable after switching to album matches.",
            Self::ImportNotForThisBatch => "This is unavailable for this kind of batch.",
            Self::ImportMatchUnsupported => "That Spotify match is not supported by the source track set.",
            Self::ImportNameInvalid => "The batch name is invalid.",
            Self::ImportTooFewBatches => "Choose at least two distinct Last.fm batches to combine.",
            Self::ImportOptionsDiffer => "Selected batches have different import options; make them match before combining.",
            Self::ImporterNotResponding => "The importer does not respond. Close its window first.",
            Self::ImporterNotOpened => "Could not open the importer.",
            Self::SpotifyLinkInvalid { expected } => return format!("Paste a valid Spotify {expected} link or URI."),
            Self::SpotifyLinkOfOtherKind { found, expected } => return format!("That Spotify link points to a Spotify {found}, not a Spotify {expected}."),
            Self::PlayerNotInstalled { program } => return format!("{program} is not installed next to this program."),
            Self::PlayerNotStarted { program } => return format!("Could not start {program}."),
            Self::PlayerAlreadyOpening => "Another player is already opening.",
            Self::FolderInUse { folder } => return format!("Another Retune is using {folder}. Close it and try again."),
            Self::DataNotLoaded => "Retune could not read its data.",
            Self::LibraryDamaged { moved_to } => return format!("Retune could not load your library. The corrupt file was moved to {moved_to} and an empty library was started."),
            Self::SpotifySignInDamaged { moved_to } => return format!("Retune could not load your Spotify credentials. The damaged file was moved to {moved_to}. Reconnect Spotify to continue."),
            Self::SpotifyLibraryNotLoaded => "Could not load the Spotify catalog.",
            Self::BackupNotWritten => "The backup could not be written.",
            Self::BackupNotRead => "The backup could not be read.",
            Self::BackupInvalid => "This file is not a Retune backup, or it is damaged.",
            Self::BackupUnsupported => "This backup was made by another version of Retune, which this one cannot read.",
            Self::AudioCacheNotMeasured => "Could not measure the audio cache.",
            Self::AudioCacheNotCleared => "Could not clear the audio cache.",
            Self::StreamingQualityChanged => "The streaming quality has changed",
        }
        .into()
    }
}

/// One that another version of Retune saved can have a code that this one does
/// not know, or none. Its text is still there.
impl<'de> Deserialize<'de> for UserMessage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Saved {
            message: String,
            #[serde(flatten)]
            reason: Map<String, Value>,
        }
        let Saved { message, reason } = Saved::deserialize(deserializer)?;
        Ok(known(Value::Object(reason)).saying(message))
    }
}

fn known(reason: Value) -> MessageCode {
    serde_json::from_value(reason).unwrap_or(MessageCode::Other)
}

/// Saves an optional message as its text, as before there were codes, and the code
/// in a field beside it. Older versions of Retune only read the text.
macro_rules! saved_beside_text {
    ($name:ident, $text:literal, $reason:literal) => {
        pub(crate) mod $name {
            use super::*;

            #[derive(Deserialize, Serialize)]
            struct Saved {
                #[serde(rename = $text, default)]
                text: Option<String>,
                #[serde(rename = $reason, default, skip_serializing_if = "Option::is_none")]
                reason: Option<Value>,
            }

            pub fn serialize<S: Serializer>(
                message: &Option<UserMessage>,
                serializer: S,
            ) -> Result<S::Ok, S::Error> {
                let code = message.as_ref().map(|message| &message.reason);
                let reason = code
                    .filter(|code| **code != MessageCode::Other)
                    .map(serde_json::to_value)
                    .transpose()
                    .map_err(serde::ser::Error::custom)?;
                let text = message.as_ref().map(|message| message.message.clone());
                Saved { text, reason }.serialize(serializer)
            }

            pub fn deserialize<'de, D: Deserializer<'de>>(
                deserializer: D,
            ) -> Result<Option<UserMessage>, D::Error> {
                let Saved { text, reason } = Saved::deserialize(deserializer)?;
                let reason = reason.map_or(MessageCode::Other, known);
                Ok(text.map(|text| reason.saying(text)))
            }
        }
    };
}
saved_beside_text!(saved_sync_problem, "syncProblem", "syncProblemReason");
saved_beside_text!(saved_error, "error", "errorReason");

impl fmt::Display for UserMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for UserMessage {}

impl From<MessageCode> for UserMessage {
    fn from(reason: MessageCode) -> Self {
        Self {
            message: reason.english(),
            reason,
        }
    }
}

// There is no way back to `String`: it would lose the code unnoticed.
impl From<String> for UserMessage {
    fn from(message: String) -> Self {
        Self {
            reason: MessageCode::Other,
            message,
        }
    }
}

impl From<&str> for UserMessage {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

impl From<DecisionError> for UserMessage {
    fn from(error: DecisionError) -> Self {
        match error {
            DecisionError::NotInLibrary => MessageCode::TrackNotInLibrary,
            DecisionError::TooFewTracks => MessageCode::TooFewTracksToMerge,
            DecisionError::MixedMedia => MessageCode::MixedMediaToMerge,
            DecisionError::TargetGone => MessageCode::MergeTargetGone,
            DecisionError::TargetNotNew => MessageCode::MergeTargetInvalid,
            DecisionError::Removed => MessageCode::TrackRemoved,
            DecisionError::NotMerged => MessageCode::TrackNotMerged,
        }
        .into()
    }
}

fn files_not_for_spotify(count: usize, names: &[String]) -> String {
    let plural = if count == 1 { "" } else { "s" };
    let more = match count - names.len() {
        0 => String::new(),
        more => format!(" + {more} more"),
    };
    format!(
        "{count} local file track{plural} can't be added to Spotify: {}{more}. Local files stay local.",
        names.join(", ")
    )
}

/// Keeps the text, which has details for the log that no code carries.
impl From<retune_spotify::Error> for UserMessage {
    fn from(error: retune_spotify::Error) -> Self {
        Self::from_spotify(&error, unix_now())
    }
}

impl UserMessage {
    /// Says more about the same thing.
    pub(crate) fn worded(self, words: impl FnOnce(&str) -> String) -> Self {
        self.reason.saying(words(&self.message))
    }

    pub(crate) fn from_spotify(error: &retune_spotify::Error, now: u64) -> Self {
        spotify_failure(error, now).saying(error.to_string())
    }
}

fn spotify_failure(error: &retune_spotify::Error, now: u64) -> MessageCode {
    use retune_spotify::{auth::TOKEN_URL, Error};
    let limited = |quota_exhausted, wait: Option<u64>| MessageCode::SpotifyLimited {
        quota_exhausted,
        resume_at: wait.map(|seconds| now.saturating_add(seconds)),
    };
    match error {
        Error::Callback(_) | Error::StateMismatch => MessageCode::SpotifySignInFailed,
        Error::Timeout => MessageCode::SpotifySignInTimedOut,
        Error::AccessDenied(_) => MessageCode::SpotifySignInDenied,
        Error::TokenRequestTimeout
        | Error::ClientInitialization { .. }
        | Error::Transport(_)
        | Error::TransportSource { .. } => MessageCode::SpotifyUnreachable,
        Error::Http { status: 401, .. } => MessageCode::SpotifySignInExpired,
        // Refreshing a sign-in that was revoked.
        Error::Http {
            status: 400,
            endpoint,
            ..
        } if endpoint == TOKEN_URL => MessageCode::SpotifySignInExpired,
        Error::Http { status, .. } => MessageCode::SpotifyRefused { status: *status },
        Error::RateLimited {
            retry_after_secs, ..
        } => limited(false, Some(*retry_after_secs)),
        Error::QuotaExceeded {
            retry_after_secs, ..
        } => limited(true, *retry_after_secs),
        Error::ServerError { .. } | Error::Json { .. } => MessageCode::SpotifyUnavailable,
        Error::AmbiguousMutation { .. } => MessageCode::SpotifyChangeUncertain,
        Error::TokenStore(_) | Error::TokenStoreCorrupt(_) => {
            MessageCode::SpotifyTokensInaccessible
        }
        Error::MissingToken => MessageCode::SpotifyNotConnected,
        Error::InvalidRequest(_) => MessageCode::Other,
    }
}

fn partial_sync(
    progress: &[SectionProgress],
    quota_exhausted: bool,
    resume_at: Option<u64>,
    now: chrono::DateTime<chrono::Local>,
) -> String {
    let detail = progress
        .iter()
        .map(
            |SectionProgress {
                 section,
                 done,
                 total,
             }| match total {
                Some(total) => format!("{done} of {total} {}", section.label()),
                None => format!("{} pending", section.label()),
            },
        )
        .collect::<Vec<_>>()
        .join(", ");
    resume_at.map_or_else(
        || {
            if quota_exhausted {
                if detail.is_empty() {
                    "Partial import — Spotify Development Mode quota is exhausted; sync again after Spotify resets it.".into()
                } else {
                    format!("Partial import ({detail}) — Spotify Development Mode quota is exhausted; sync again after Spotify resets it.")
                }
            } else if detail.is_empty() {
                "Partial import (Spotify rate limit) — run File → Sync later to finish.".into()
            } else {
                format!("Partial import ({detail}) — run File → Sync later to finish.")
            }
        },
        |deadline| {
            let time = format_resume_time(deadline, now);
            if quota_exhausted && detail.is_empty() {
                format!("Partial import (Spotify Development Mode quota) — will finish automatically after {time}.")
            } else if quota_exhausted {
                format!("Partial import (Spotify Development Mode quota) — {detail} — will finish automatically after {time}.")
            } else if detail.is_empty() {
                format!("Partial import — will finish automatically after {time}.")
            } else {
                format!("Partial import — {detail} — will finish automatically after {time}.")
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_message_has_a_code_its_values_and_english_text() {
        let json = |message: UserMessage| serde_json::to_value(message).unwrap();
        assert_eq!(
            json(MessageCode::SavingLibrary.into()),
            json!({ "code": "saving-library", "message": "Saving library…" })
        );
        assert_eq!(
            json("Disk full.".into()),
            json!({ "code": "other", "message": "Disk full." })
        );
        let partial = MessageCode::SyncPartial {
            progress: vec![SectionProgress {
                section: LibraryKind::Shows,
                done: 0,
                total: None,
            }],
            quota_exhausted: false,
            resume_at: None,
        };
        assert_eq!(
            json(partial.into()),
            json!({
                "code": "sync-partial",
                "args": {
                    "progress": [{ "section": "shows", "done": 0, "total": null }],
                    "quotaExhausted": false,
                    "resumeAt": null,
                },
                "message": "Partial import (podcasts pending) — run File → Sync later to finish.",
            })
        );
    }

    #[test]
    fn a_saved_message_survives_other_versions_of_retune() {
        #[derive(Debug, Deserialize, PartialEq, Serialize)]
        struct File {
            #[serde(flatten, with = "saved_error")]
            error: Option<UserMessage>,
        }
        /// As it was read before there were codes.
        #[derive(Deserialize)]
        struct Before {
            error: Option<String>,
        }
        let read = |json: Value| serde_json::from_value::<File>(json).unwrap().error;
        let limited = MessageCode::SpotifyLimited {
            quota_exhausted: false,
            resume_at: Some(90),
        };
        for error in [None, Some("Disk full.".into()), Some(limited.into())] {
            let saved = serde_json::to_value(File {
                error: error.clone(),
            })
            .unwrap();
            let before: Before = serde_json::from_value(saved.clone()).unwrap();
            assert_eq!(
                before.error,
                error.as_ref().map(|error| error.message.clone())
            );
            assert_eq!(read(saved), error);
        }

        let text = "Something new.";
        assert_eq!(read(json!({ "error": text })), Some(text.into()));
        let unknown = json!({ "code": "from-the-future", "args": { "days": 3 } });
        assert_eq!(
            read(json!({ "error": text, "errorReason": unknown })),
            Some(text.into())
        );
        let whole: UserMessage =
            serde_json::from_value(json!({ "code": "from-the-future", "message": text })).unwrap();
        assert_eq!(whole, text.into());
    }

    #[test]
    fn a_cause_is_a_message_of_its_own() {
        let cause = Box::new(MessageCode::NoSpotifyDevice.into());
        let message = UserMessage::from(MessageCode::VolumeNotApplied { cause });
        assert_eq!(
            serde_json::to_value(message).unwrap(),
            json!({
                "code": "volume-not-applied",
                "args": { "cause": {
                    "code": "no-spotify-device",
                    "message": "Open Spotify on your desktop",
                } },
                "message": "Volume was saved, but could not be applied: Open Spotify on your desktop",
            })
        );
    }

    #[test]
    fn files_that_stay_local_are_counted_and_the_first_ones_named() {
        let message = |count, names: &[&str]| {
            let names = names.iter().map(|&name| name.into()).collect();
            UserMessage::from(MessageCode::FilesNotForSpotify { count, names }).message
        };
        assert_eq!(
            message(1, &["One"]),
            "1 local file track can't be added to Spotify: One. Local files stay local."
        );
        assert_eq!(
            message(5, &["One", "Two", "Three"]),
            "5 local file tracks can't be added to Spotify: One, Two, Three + 2 more. Local files stay local."
        );
    }

    #[test]
    fn a_spotify_failure_says_what_to_do_and_keeps_its_details() {
        use retune_spotify::{auth::TOKEN_URL, Error};
        let http = |endpoint: &str, status| Error::Http {
            endpoint: endpoint.into(),
            status,
            body: "details".into(),
        };
        let limited = |quota_exhausted, resume_at| MessageCode::SpotifyLimited {
            quota_exhausted,
            resume_at,
        };
        let endpoint = || "/me".to_owned();
        for (error, code) in [
            (Error::MissingToken, MessageCode::SpotifyNotConnected),
            (Error::Timeout, MessageCode::SpotifySignInTimedOut),
            (http(TOKEN_URL, 400), MessageCode::SpotifySignInExpired),
            (http("/me", 401), MessageCode::SpotifySignInExpired),
            (
                http("/me", 400),
                MessageCode::SpotifyRefused { status: 400 },
            ),
            (
                Error::Transport("offline".into()),
                MessageCode::SpotifyUnreachable,
            ),
            (
                Error::RateLimited {
                    endpoint: endpoint(),
                    retry_after_secs: 20,
                },
                limited(false, Some(120)),
            ),
            (
                Error::QuotaExceeded {
                    endpoint: endpoint(),
                    retry_after_secs: None,
                },
                limited(true, None),
            ),
        ] {
            let text = error.to_string();
            assert_eq!(UserMessage::from_spotify(&error, 100), code.saying(text));
        }
    }

    #[test]
    fn a_partial_sync_covers_the_variant_matrix() {
        let now = chrono::Local::now();
        let time = format_resume_time(90, now);
        let detail = "2 of 5 albums";
        let albums = [SectionProgress {
            section: LibraryKind::Albums,
            done: 2,
            total: Some(5),
        }];
        assert_eq!(
            partial_sync(&[], true, None, now),
            "Partial import — Spotify Development Mode quota is exhausted; sync again after Spotify resets it."
        );
        assert_eq!(
            partial_sync(&albums, true, None, now),
            format!(
                "Partial import ({detail}) — Spotify Development Mode quota is exhausted; sync again after Spotify resets it."
            )
        );
        assert_eq!(
            partial_sync(&[], false, None, now),
            "Partial import (Spotify rate limit) — run File → Sync later to finish."
        );
        assert_eq!(
            partial_sync(&albums, false, None, now),
            format!("Partial import ({detail}) — run File → Sync later to finish.")
        );
        assert_eq!(
            partial_sync(&[], true, Some(90), now),
            format!(
                "Partial import (Spotify Development Mode quota) — will finish automatically after {time}."
            )
        );
        assert_eq!(
            partial_sync(&albums, true, Some(90), now),
            format!(
                "Partial import (Spotify Development Mode quota) — {detail} — will finish automatically after {time}."
            )
        );
        assert_eq!(
            partial_sync(&[], false, Some(90), now),
            format!("Partial import — will finish automatically after {time}.")
        );
        assert_eq!(
            partial_sync(&albums, false, Some(90), now),
            format!("Partial import — {detail} — will finish automatically after {time}.")
        );
    }
}
