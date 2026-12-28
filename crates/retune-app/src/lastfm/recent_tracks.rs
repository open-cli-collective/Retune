//! Shared recent-tracks response parsing for historical and incremental imports.
use super::{history::ParsedRecentTracksPage, review::model::ParsedScrobble};
use crate::message::{MessageCode, UserMessage};
use serde_json::Value;
pub fn parse_recent_tracks_page(value: &Value) -> Result<ParsedRecentTracksPage, UserMessage> {
    let recent = value.get("recenttracks").ok_or_else(|| {
        MessageCode::LastfmUnavailable.saying("Last.fm response did not contain recent tracks.")
    })?;
    let attributes = recent.get("@attr");
    let page = attributes
        .and_then(|value| value.get("page"))
        .and_then(Value::as_str)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let total_pages = attributes
        .and_then(|value| value.get("totalPages"))
        .and_then(Value::as_str)
        .and_then(|value| value.parse().ok());
    let total = attributes
        .and_then(|value| value.get("total"))
        .and_then(Value::as_str)
        .and_then(|value| value.parse().ok());
    let entries = match recent.get("track") {
        Some(Value::Array(entries)) => entries.as_slice(),
        Some(entry @ Value::Object(_)) => std::slice::from_ref(entry),
        Some(Value::Null) | None => &[],
        Some(_) => {
            return Err(MessageCode::LastfmUnavailable
                .saying("Last.fm recent tracks had an invalid track list."))
        }
    };
    let mut parsed = ParsedRecentTracksPage {
        tracks: Vec::with_capacity(entries.len()),
        page,
        total_pages,
        total,
        ..ParsedRecentTracksPage::default()
    };
    for entry in entries {
        if is_now_playing(entry) {
            parsed.skipped_now_playing += 1;
            continue;
        }
        let timestamp = entry
            .get("date")
            .and_then(|date| date.get("uts"))
            .and_then(Value::as_str)
            .and_then(|value| value.parse().ok())
            .filter(|timestamp| *timestamp > 0);
        let Some(timestamp) = timestamp else {
            parsed.skipped_undated += 1;
            continue;
        };
        let artist = entry
            .get("artist")
            .and_then(value_text)
            .unwrap_or_default()
            .trim();
        let track = entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        let album = entry
            .get("album")
            .and_then(value_text)
            .unwrap_or_default()
            .trim();
        if artist.is_empty() || track.is_empty() {
            parsed.skipped_undated += 1;
            continue;
        }
        parsed.tracks.push(ParsedScrobble {
            artist: artist.to_owned(),
            album: album.to_owned(),
            track: track.to_owned(),
            timestamp,
        });
    }
    Ok(parsed)
}

fn value_text(value: &Value) -> Option<&str> {
    value
        .as_str()
        .or_else(|| value.get("#text").and_then(Value::as_str))
        .or_else(|| value.get("text").and_then(Value::as_str))
}

fn is_now_playing(value: &Value) -> bool {
    match value.get("@attr").and_then(|attr| attr.get("nowplaying")) {
        Some(Value::String(s)) => s == "1" || s.eq_ignore_ascii_case("true"),
        Some(Value::Number(n)) => n.as_u64() == Some(1),
        Some(Value::Bool(true)) => true,
        _ => false,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn response(entries: Value) -> Value {
        serde_json::json!({
            "recenttracks": {
                "track": entries,
                "@attr": {"page": "2", "totalPages": "4", "total": "601"}
            }
        })
    }

    fn scrobble(artist: &str, album: &str, track: &str, timestamp: u64) -> ParsedScrobble {
        ParsedScrobble {
            artist: artist.into(),
            album: album.into(),
            track: track.into(),
            timestamp,
        }
    }

    #[test]
    fn parses_nowplaying_and_undated_rows_without_retaining_them() {
        let parsed = parse_recent_tracks_page(&response(serde_json::json!([
            {"artist": {"#text": "Artist"}, "album": {"#text": "Album"}, "name": "Song", "date": {"uts": "20"}},
            {"artist": {"#text": "Live"}, "name": "Now", "@attr": {"nowplaying": "1"}},
            {"artist": {"#text": "Live"}, "name": "Now too", "@attr": {"nowplaying": true}},
            {"artist": {"#text": "Old"}, "name": "Missing date"},
        ])))
        .unwrap();

        assert_eq!(parsed.page, 2);
        assert_eq!(parsed.total_pages, Some(4));
        assert_eq!(parsed.total, Some(601));
        assert_eq!(parsed.tracks.len(), 1);
        assert_eq!(parsed.skipped_now_playing, 2);
        assert_eq!(parsed.skipped_undated, 1);
        assert_eq!(parsed.tracks[0].timestamp, 20);
    }

    #[test]
    fn parses_a_single_track_object_and_text_fields() {
        let parsed = parse_recent_tracks_page(&response(serde_json::json!({
            "artist": "Artist", "album": "Album", "name": "Song", "date": {"uts": "9"}
        })))
        .unwrap();
        assert_eq!(parsed.tracks, vec![scrobble("Artist", "Album", "Song", 9)]);
    }

    #[test]
    fn trims_before_allocating_and_accepts_legacy_text() {
        let parsed=parse_recent_tracks_page(&response(serde_json::json!([
 {"artist":{"text":" Artist "},"album":{"#text":" Album "},"name":" Name ","date":{"uts":"7"}},
 {"@attr":{"nowplaying":1}},
 {"artist":"  ","name":"Blank","date":{"uts":"8"}}
 ]))).unwrap();
        assert_eq!(parsed.tracks, [scrobble("Artist", "Album", "Name", 7)]);
        assert_eq!((parsed.skipped_now_playing, parsed.skipped_undated), (1, 1));
        assert!(parse_recent_tracks_page(&response(serde_json::json!("bad"))).is_err());
    }
}
