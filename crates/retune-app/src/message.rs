//! What Retune tells the user, as a code that a frontend can translate and as
//! English text for every frontend that does not. Nothing here knows about
//! languages.
use crate::{
    spotify_provider::format_resume_time,
    spotify_sync::{LibraryKind, SectionProgress},
};
use schemars::JsonSchema;
use serde::Serialize;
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
#[derive(Clone, Debug, Eq, JsonSchema, PartialEq, Serialize)]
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
}

impl MessageCode {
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
        }
        .into()
    }
}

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
