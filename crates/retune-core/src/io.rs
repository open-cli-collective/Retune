//! Versioned serialization of the overlay library: plain-JSON export/import
//! for backup, restore, and merge. Pure bytes-in/bytes-out — file paths,
//! compression, and the filesystem live in the shell.

use serde::Serialize;

use crate::model::Library;

/// Current schema version written by [`export_json`].
pub const SCHEMA_VERSION: u32 = 2;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("not a Retune library export (missing version envelope)")]
    MissingEnvelope,
    #[error("schema version {0} is newer than this app understands ({SCHEMA_VERSION})")]
    FromTheFuture(u32),
    #[error("invalid library data: {0}")]
    Invalid(String),
}

/// Serializes the current version envelope with all local track decisions.
pub fn export_json(library: &Library) -> Vec<u8> {
    #[derive(Serialize)]
    struct Envelope<'a> {
        version: u32,
        library: &'a Library,
    }

    serde_json::to_vec(&Envelope {
        version: SCHEMA_VERSION,
        library,
    })
    .expect("Library is always serializable")
}

/// Accepts current exports and legacy v1 libraries without track decisions.
/// A handwritten-envelope fixture test pins that v1 files load forever.
pub fn import(bytes: &[u8]) -> Result<Library, ImportError> {
    // Decode normal saves directly into the validated model. Building a Value
    // first allocates a second tree of strings and maps for the entire library.
    #[derive(serde::Deserialize)]
    struct Envelope {
        version: u32,
        library: Library,
    }
    // Serde also accepts positional arrays for structs. Only object envelopes
    // are part of the export format.
    if bytes.iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b'{') {
        if let Ok(Envelope {
            version: 1..=SCHEMA_VERSION,
            library,
        }) = serde_json::from_slice(bytes)
        {
            return Ok(library);
        }
    }
    // Preserve the original error precedence for malformed or future envelopes,
    // even if their library payload no longer matches our schema.
    let mut envelope: serde_json::Value = serde_json::from_slice(bytes)?;
    let object = envelope
        .as_object_mut()
        .ok_or(ImportError::MissingEnvelope)?;
    let version = object
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .ok_or(ImportError::MissingEnvelope)?;
    if version > u64::from(SCHEMA_VERSION) {
        return Err(ImportError::FromTheFuture(
            u32::try_from(version).unwrap_or(u32::MAX),
        ));
    }
    if version == 0 {
        return Err(ImportError::MissingEnvelope);
    }
    let library = object
        .remove("library")
        .ok_or(ImportError::MissingEnvelope)?;
    Ok(serde_json::from_value(library)?)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::model::{AlbumKey, NewTrack, Rating};

    fn library() -> Library {
        let mut library = Library::new();
        let id = library.add(NewTrack {
            uri: "spotify:track:one".into(),
            cat: "Rock".into(),
            art: "Artist".into(),
            alb: "Album".into(),
            name: "Track".into(),
            duration: Duration::from_secs(42),
            added_at: Some(1_600_000_000),
            kind: Some("Spotify".into()),
            bitrate_kbps: Some(320),
            ..NewTrack::default()
        });
        library
            .click_track_star(id, Rating::new(5).unwrap())
            .unwrap();
        library.merge_history_absolute("spotify:track:one", Some(3), None, Some(1_700_000_000));
        library.set_album_rating(
            AlbumKey::of(library.get(id).unwrap()),
            Some(Rating::new(4).unwrap()),
        );
        library
    }

    #[test]
    fn json_export_round_trips_everything() {
        let library = library();
        assert_eq!(import(&export_json(&library)).unwrap(), library);
    }

    #[test]
    fn corrupt_and_missing_envelopes_return_errors() {
        assert!(matches!(
            import(br#"{"version":1,"library":"#),
            Err(ImportError::Json(_))
        ));
        assert!(matches!(
            import(br#"{"library":{}}"#),
            Err(ImportError::MissingEnvelope)
        ));
    }

    #[test]
    fn imports_with_duplicate_ids_or_uris_are_rejected() {
        let dup = |id: u64, uri: &str| {
            format!(
                r#"{{"id":{id},"uri":"{uri}","source":"music","cat":"Rock","art":"A","alb":"B","name":"N","duration":{{"secs":1,"nanos":0}},"rating":null,"orig_cat":null}}"#
            )
        };
        let envelope = |tracks: &str| {
            format!(
                r#"{{"version":1,"library":{{"tracks":[{tracks}],"album_ratings":[],"next_id":0}}}}"#
            )
        };

        let same_id = envelope(&format!("{},{}", dup(1, "a"), dup(1, "b")));
        assert!(matches!(
            import(same_id.as_bytes()),
            Err(ImportError::Json(_))
        ));

        let same_uri = envelope(&format!("{},{}", dup(1, "a"), dup(2, "a")));
        assert!(matches!(
            import(same_uri.as_bytes()),
            Err(ImportError::Json(_))
        ));
    }

    #[test]
    fn imported_next_id_is_recomputed_from_tracks() {
        let hostile = format!(
            r#"{{"version":1,"library":{{"tracks":[{{"id":7,"uri":"a","source":"music","cat":"Rock","art":"A","alb":"B","name":"N","duration":{{"secs":1,"nanos":0}},"rating":null,"orig_cat":null}}],"album_ratings":[],"next_id":{}}}}}"#,
            u64::MAX
        );
        let mut library = import(hostile.as_bytes()).unwrap();
        let id = library.add(NewTrack {
            uri: "b".into(),
            cat: "Rock".into(),
            art: "A".into(),
            alb: "B".into(),
            name: "M".into(),
            duration: Duration::from_secs(1),
            ..NewTrack::default()
        });
        assert_eq!(id.0, 8);
    }

    #[test]
    fn direct_import_still_requires_a_supported_object_envelope() {
        let payload = serde_json::to_string(&library()).unwrap();
        for invalid in [
            format!("[1,{payload}]"),
            format!(r#"{{"version":0,"library":{payload}}}"#),
        ] {
            assert!(matches!(
                import(invalid.as_bytes()),
                Err(ImportError::MissingEnvelope)
            ));
        }
        let reordered = format!(r#"  {{"library":{payload},"version":2}}"#);
        assert_eq!(import(reordered.as_bytes()).unwrap(), library());
    }

    #[test]
    fn future_versions_are_rejected() {
        assert!(matches!(
            import(br#"{"version":999,"library":{}}"#),
            Err(ImportError::FromTheFuture(999))
        ));
    }

    #[test]
    fn handwritten_v1_envelope_loads() {
        let fixture = br#"{
            "version": 1,
            "library": {
                "tracks": [{
                    "id": 7,
                    "uri": "fixture:track",
                    "source": "music",
                    "cat": "Rock",
                    "art": "Artist",
                    "alb": "Album",
                    "name": "Fixture",
                    "duration": {"secs": 42, "nanos": 0},
                    "rating": 5,
                    "orig_cat": "Original"
                }],
                "album_ratings": [[
                    {"source": "music", "art": "Artist", "alb": "Album"},
                    4
                ]],
                "next_id": 8
            }
        }"#;
        let library = import(fixture).unwrap();
        let library = import(&export_json(&library)).unwrap();
        let track = &library.tracks()[0];
        assert_eq!(track.play_count, 0);
        assert_eq!(track.last_played_at, None);
        assert_eq!(track.added_at, None);
        assert_eq!(track.kind, None);
        assert_eq!(track.bitrate_kbps, None);
        assert!(track.enabled);

        assert_eq!(library.tracks()[0].id.0, 7);
        assert_eq!(library.tracks()[0].orig_cat.as_deref(), Some("Original"));
        assert_eq!(
            library.album_rating(&AlbumKey::of(&library.tracks()[0])),
            Rating::new(4)
        );
    }

    #[test]
    fn playback_exclusions_are_sparse_and_round_trip() {
        let mut library = library();
        let id = library.tracks()[0].id;
        let enabled = String::from_utf8(export_json(&library)).unwrap();
        assert!(!enabled.contains("\"enabled\""));

        library.set_track_enabled(id, false).unwrap();
        let disabled = export_json(&library);
        assert!(String::from_utf8_lossy(&disabled).contains("\"enabled\":false"));
        assert!(!import(&disabled).unwrap().tracks()[0].enabled);
    }
}
