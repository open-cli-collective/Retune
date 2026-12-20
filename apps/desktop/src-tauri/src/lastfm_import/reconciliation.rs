pub(crate) use retune_app::lastfm::review::{resolved_timestamps, source_album_key};
#[cfg(test)]
use std::collections::BTreeMap;
use std::collections::BTreeSet;

use retune_core::model::{AlbumKey, Library, Rating, TrackEdit};

#[cfg(test)]
pub(crate) use retune_app::lastfm::reconciliation::apply_incremental_updates;
#[cfg(test)]
pub(crate) use retune_app::lastfm::reconciliation::reconcile_incremental;

use super::model::HistoryUpdate;
#[cfg(test)]
use super::model::{ExternalScrobble, LastFmMappings};
#[cfg(test)]
use super::model::{JournalRecovery, JournalRecoveryError, LastFmApplicationJournal};
#[cfg(test)]
use super::source::source_id;

#[cfg(test)]
pub(crate) use retune_app::lastfm::recover_application_journal;

pub(crate) fn apply_history_updates(library: &mut Library, updates: &[HistoryUpdate]) {
    for update in updates {
        library.merge_history_absolute(
            &update.uri,
            update.play_count,
            update.earliest,
            update.latest,
        );
    }
}

pub(crate) fn apply_metadata(
    library: &mut Library,
    tracks: &[String],
    whole_album: bool,
    genre: Option<&str>,
    rating: Option<u8>,
) -> Result<(), String> {
    let by_uri = library.tracks_by_uri();
    let ids = tracks
        .iter()
        .filter_map(|uri| by_uri.get(uri.as_str()).map(|track| track.id))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    if let Some(genre) = genre.map(str::trim).filter(|genre| !genre.is_empty()) {
        for id in &ids {
            library
                .edit(
                    *id,
                    TrackEdit {
                        cat: Some(genre.to_owned()),
                        ..TrackEdit::default()
                    },
                )
                .map_err(|error| error.to_string())?;
        }
    }
    let Some(stars) = rating else {
        return Ok(());
    };
    let rating = Rating::new(stars).ok_or_else(|| "Rating must be between 1 and 5.".to_string())?;
    if whole_album {
        let Some(first) = ids.first().and_then(|id| library.get(*id)) else {
            return Ok(());
        };
        library.set_album_rating(AlbumKey::of(first), Some(rating));
    } else {
        for id in ids {
            library
                .set_track_rating(id, Some(rating))
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use retune_core::model::{NewTrack, SourceId};

    use super::*;

    fn event(artist: &str, album: &str, track: &str, timestamp: u64) -> ExternalScrobble {
        ExternalScrobble {
            artist: artist.into(),
            album: album.into(),
            track: track.into(),
            timestamp,
            submitted: None,
        }
    }

    #[test]
    fn incremental_history_follows_merged_aliases_even_while_the_entry_is_hidden() {
        use retune_core::model::{MergePlayCount, TrackMergeOptions, TrackMergeTarget};
        let mut library = Library::new();
        let first = library.add(NewTrack {
            uri: "spotify:track:one".into(),
            ..NewTrack::default()
        });
        let second = library.add(NewTrack {
            uri: "spotify:track:two".into(),
            ..NewTrack::default()
        });
        library.merge_history_absolute("spotify:track:one", Some(114), None, None);
        library
            .merge_tracks(
                &[first, second],
                TrackMergeTarget::Existing(first),
                TrackMergeOptions {
                    edit: TrackEdit::default(),
                    rating: None,
                    play_count: MergePlayCount::Highest,
                    merged_at: 1,
                },
            )
            .unwrap();
        library.remove_tracks(&[first]).unwrap();
        let mappings = LastFmMappings {
            track_mappings: BTreeMap::from([(
                source_id("Artist", "Album", "Song"),
                "spotify:track:two".into(),
            )]),
            ..Default::default()
        };
        let available = library
            .known_tracks()
            .map(|track| track.uri.clone())
            .collect();
        let result = reconcile_incremental(
            &[event("Artist", "Album", "Song", 10)],
            &[],
            &mappings,
            &available,
            0,
            20,
        );
        assert!(result.unresolved.is_empty());
        apply_incremental_updates(&mut library, &result.increments, &result.latest);
        assert!(library.tracks().is_empty());
        assert_eq!(library.removed_tracks()[0].play_count, 115);
        library.restore_track("spotify:track:two").unwrap();
        library.undo_track_merge(first).unwrap();
        assert_eq!(library.get(first).unwrap().play_count, 115);
    }

    #[test]
    fn reconciliation_maps_an_external_scrobble_once() {
        let mappings = LastFmMappings {
            track_mappings: BTreeMap::from([(
                source_id("Artist", "Album", "Song"),
                "spotify:track:one".into(),
            )]),
            ..LastFmMappings::default()
        };
        let result = reconcile_incremental(
            &[event("Artist", "Album", "Song", 150)],
            &[],
            &mappings,
            &BTreeSet::from(["spotify:track:one".to_owned()]),
            100,
            200,
        );

        assert_eq!(
            result.increments,
            BTreeMap::from([(String::from("spotify:track:one"), 1)])
        );
        assert!(result.unresolved.is_empty());
    }

    #[test]
    fn mapped_backlog_occurrence_adds_to_existing_count() {
        let mappings = LastFmMappings {
            track_mappings: BTreeMap::from([(
                source_id("Artist", "Album", "Song"),
                "spotify:track:one".into(),
            )]),
            ..LastFmMappings::default()
        };
        let result = reconcile_incremental(
            &[event("Artist", "Album", "Song", 10)],
            &[],
            &mappings,
            &BTreeSet::from(["spotify:track:one".into()]),
            0,
            20,
        );
        let mut library = Library::new();
        let id = library.add(NewTrack {
            uri: "spotify:track:one".into(),
            ..NewTrack::default()
        });
        library.merge_history_absolute("spotify:track:one", Some(100), None, None);

        apply_incremental_updates(&mut library, &result.increments, &result.latest);

        assert_eq!(library.get(id).unwrap().play_count, 101);
    }

    #[test]
    fn incremental_updates_saturate_and_journal_recovery_is_exactly_once() {
        let mut before = Library::new();
        before.add(NewTrack {
            uri: "spotify:track:one".into(),
            name: "Song".into(),
            source: SourceId::Music,
            ..NewTrack::default()
        });
        before.merge_history_absolute("spotify:track:one", Some((u32::MAX - 1) as u64), None, None);
        let mut after = before.clone();
        apply_incremental_updates(
            &mut after,
            &BTreeMap::from([(String::from("spotify:track:one"), 2)]),
            &BTreeMap::from([(String::from("spotify:track:one"), 40)]),
        );
        assert_eq!(after.tracks()[0].play_count, u32::MAX);
        assert_eq!(after.tracks()[0].last_played_at, Some(40));
        let journal = LastFmApplicationJournal {
            before_library: before.clone(),
            after_library: after.clone(),
            checkpoint_before: Some(1),
            checkpoint_after: Some(2),
            backlog_before: Vec::new(),
            backlog_after: Vec::new(),
            consumed_receipts: Vec::new(),
        };
        assert_eq!(
            recover_application_journal(&mut before, &journal).unwrap(),
            JournalRecovery::AppliedBefore
        );
        assert_eq!(before, after);
        assert_eq!(
            recover_application_journal(&mut before, &journal).unwrap(),
            JournalRecovery::AlreadyApplied
        );
        let mut conflict = Library::new();
        conflict.add(NewTrack {
            uri: "spotify:track:one".into(),
            name: "Song".into(),
            source: SourceId::Music,
            ..NewTrack::default()
        });
        conflict.merge_history_absolute("spotify:track:one", Some(1), None, None);
        assert_eq!(
            recover_application_journal(&mut conflict, &journal),
            Err(JournalRecoveryError::Conflict)
        );
    }

    #[test]
    fn metadata_scope_and_blank_values_preserve_existing_data() {
        let mut library = Library::new();
        let first = library.add(NewTrack {
            uri: "one".into(),
            art: "A".into(),
            alb: "B".into(),
            cat: "Old".into(),
            ..Default::default()
        });
        let second = library.add(NewTrack {
            uri: "two".into(),
            art: "A".into(),
            alb: "B".into(),
            cat: "Old".into(),
            ..Default::default()
        });
        apply_metadata(
            &mut library,
            &["one".into(), "two".into()],
            false,
            Some(" "),
            Some(5),
        )
        .unwrap();
        assert_eq!(
            library.get(first).unwrap().rating.map(Rating::stars),
            Some(5)
        );
        assert_eq!(
            library.get(second).unwrap().rating.map(Rating::stars),
            Some(5)
        );
        assert_eq!(library.get(first).unwrap().cat, "Old");
        apply_metadata(
            &mut library,
            &["one".into(), "two".into()],
            true,
            Some("Rock"),
            Some(4),
        )
        .unwrap();
        assert_eq!(
            library
                .album_rating(&AlbumKey {
                    source: SourceId::Music,
                    art: "A".into(),
                    alb: "B".into(),
                })
                .map(Rating::stars),
            Some(4)
        );
        assert_eq!(
            library.get(first).unwrap().rating.map(Rating::stars),
            Some(5)
        );
    }
}
