use super::matching::CollectionLookup;
#[cfg(test)]
use super::model::ImportBatch;
use super::model::ImportPageView;
#[cfg(test)]
use super::model::{ImportPhase, LastFmSyncState};
#[cfg(test)]
use super::model::{LastFmImportSessionV2, PersistedLastFmMappings};
#[cfg(test)]
use super::{batch_options_key, QueueRowHints};
#[cfg(test)]
use crate::lastfm::review::{
    apply_review_action, default_decision, ignore_artist, is_actionable,
    model::{
        AlbumCandidate, CollectionAlbumCandidate, CollectionCoverage, CollectionMatchView,
        MatchResult, PageOptions, ReviewAction, RowDecision, RowStatus, SourceRow,
    },
    queue_item, queue_page_view, source_album_key,
};
#[cfg(test)]
use std::collections::{BTreeMap, BTreeSet};
#[cfg(test)]
pub(super) fn page_view(
    session: Option<&LastFmImportSessionV2>,
    sync: &LastFmSyncState,
    batch_id: u32,
    artist: &str,
    album: &str,
) -> Option<ImportPageView> {
    QueueRowHints::default().detail_page(session?, &sync.apply_queue, batch_id, artist, album)
}

// Library metadata is a live view, never cached in a matching candidate or imported
// into the review draft until the user accepts/saves its options.
#[cfg(test)]
pub(super) fn project_library_matches(
    page: &mut ImportPageView,
    library: &retune_core::Library,
    spotify: &crate::store::SpotifyLibraryState,
) {
    project_snapshot_matches(
        page,
        &CollectionSnapshot {
            catalog: crate::library::LibrarySession::new(library.clone()).browse_snapshot(None),
            spotify: crate::spotify_membership::PublishedMembership::new(spotify.clone()),
        },
    );
}
pub(super) fn project_snapshot_matches(page: &mut ImportPageView, snapshot: &CollectionSnapshot) {
    page.project_library_matches(&snapshot.catalog, snapshot.spotify.as_ref());
}

pub(super) struct CollectionSnapshot {
    catalog: crate::library::BrowseSnapshot,
    spotify: std::sync::Arc<crate::spotify_membership::PublishedMembership>,
}

impl CollectionSnapshot {
    pub(super) fn matches_owner(&self, expected: &str) -> bool {
        super::cached_spotify_identity_matches(expected, self.spotify.state()) == Some(true)
    }
}

impl CollectionLookup for CollectionSnapshot {
    fn contains(&self, uri: &str) -> bool {
        let spotify = self.spotify.state();
        self.catalog.resolved_track(uri).is_some()
            || (spotify.is_exact()
                && (spotify.saved_tracks.contains_key(uri) || self.spotify.album_contains(uri)))
    }

    fn contains_album(&self, uri: &str) -> bool {
        self.spotify.state().is_exact() && self.spotify.state().saved_albums.contains_key(uri)
    }
}

pub(super) fn collection_membership_from(
    library: &crate::store::LibraryState,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
) -> CollectionSnapshot {
    CollectionSnapshot {
        catalog: library.browse_snapshot(None),
        spotify: spotify_membership.published(),
    }
}

#[cfg(test)]
pub(super) fn album_source_ids(
    session: &LastFmImportSessionV2,
    artist: &str,
    album: &str,
) -> Vec<String> {
    session
        .rows
        .iter()
        .filter(|row| row.artist == artist && row.album == album)
        .map(|row| row.stable_id.clone())
        .collect()
}

#[cfg(test)]
pub fn ignore_album(session: &mut LastFmImportSessionV2, artist: &str, album: &str) {
    let ids = album_source_ids(session, artist, album);
    for id in ids {
        if is_actionable(session, &id) {
            session.decisions.insert(
                id,
                RowDecision {
                    status: RowStatus::IgnoredAlbum,
                },
            );
        }
    }
}

#[cfg(test)]
pub fn skip_album(session: &mut LastFmImportSessionV2, artist: &str, album: &str) {
    let ids = album_source_ids(session, artist, album);
    for id in ids {
        if is_actionable(session, &id) {
            session.decisions.insert(
                id,
                RowDecision {
                    status: RowStatus::Skipped,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lastfm::importer::model::ExternalScrobble;

    fn row(id: &str, artist: &str, album: &str) -> SourceRow {
        SourceRow {
            stable_id: id.into(),
            artist: artist.into(),
            album: album.into(),
            track: id.into(),
            variants: Vec::new(),
            play_count: 1,
            earliest: 1,
            latest: 1,
        }
    }

    #[test]
    fn batch_rename_validation_rejects_empty_line_breaks_and_long_names() {
        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
        session.rows = vec![row("one", "Artist", "Album")];
        session.batches = vec![ImportBatch {
            page: 1,
            source_ids: vec!["one".into()],
            custom: false,
            presentation_name: None,
            collection_shaped: None,
            representative_artist: None,
            representative_album: None,
            album_labels: Vec::new(),
        }];

        session.phase = ImportPhase::Review;
        let mut session = std::sync::Arc::new(session);
        let mut rename = |name: &str| {
            super::super::DraftEdit::Rename(name).publish(
                &mut session,
                "user",
                "spotify",
                1,
                "Artist",
                "Album",
            )
        };
        assert_eq!(
            rename("  ").unwrap_err().message,
            "Batch name cannot be empty."
        );
        assert_eq!(
            rename("A\nB").unwrap_err().message,
            "Batch name cannot contain line breaks."
        );
        assert_eq!(
            rename(&"a".repeat(121)).unwrap_err().message,
            "Batch name must be 120 characters or fewer."
        );
        assert!(rename("  Renamed  ").unwrap());
        assert!(!rename("Renamed").unwrap());
        let renamed = session;
        assert_eq!(
            renamed.batches[0].presentation_name.as_deref(),
            Some("Renamed")
        );
    }

    #[test]
    fn archived_batch_is_persisted_excluded_from_work_and_reversible() {
        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
        session.phase = ImportPhase::Review;
        session.rows = vec![
            row("done", "Artist", "Album"),
            row("pending", "Artist", "Album"),
        ];
        session.batches = vec![ImportBatch {
            page: 1,
            source_ids: vec!["done".into(), "pending".into()],
            custom: false,
            presentation_name: None,
            collection_shaped: None,
            representative_artist: None,
            representative_album: None,
            album_labels: Vec::new(),
        }];
        session.decisions.insert(
            "done".into(),
            RowDecision {
                status: RowStatus::Done,
            },
        );
        let persisted = PersistedLastFmMappings::default();
        let (archived, mappings) = apply_review_action(
            Some(session),
            persisted.clone(),
            "user",
            "spotify",
            1,
            ReviewAction::ArchiveBatch,
            "Artist",
            "Album",
        )
        .unwrap();
        assert_eq!(archived.remaining(), 0);
        assert!(!is_actionable(&archived, "pending"));
        assert_eq!(mappings, persisted);
        let rows = archived.rows.iter().collect::<Vec<_>>();
        let item = queue_item(&archived, &archived.batches[0], &rows, None).unwrap();
        assert!(item.archived);
        assert!(!item.remaining);
        assert_eq!(item.imported_play_count, 1);
        let mut completed = archived.clone();
        completed.decisions.insert(
            "pending".into(),
            RowDecision {
                status: RowStatus::Done,
            },
        );
        let rows = completed.rows.iter().collect::<Vec<_>>();
        assert!(
            !queue_item(&completed, &completed.batches[0], &rows, None)
                .unwrap()
                .archived
        );
        let archived: LastFmImportSessionV2 =
            serde_json::from_value(serde_json::to_value(archived).unwrap()).unwrap();
        let (restored, mappings) = apply_review_action(
            Some(archived),
            mappings,
            "user",
            "spotify",
            1,
            ReviewAction::UnarchiveBatch,
            "Artist",
            "Album",
        )
        .unwrap();
        assert_eq!(restored.remaining(), 1);
        assert!(is_actionable(&restored, "pending"));
        assert_eq!(mappings, persisted);
    }

    #[test]
    fn legacy_excluded_fields_leave_rows_actionable_and_unmapped_scrobbles_unresolved() {
        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
        session.rows = vec![row("one", "Artist", "Album")];
        let mut legacy_session = serde_json::to_value(&session).unwrap();
        legacy_session["decisions"]["one"] = serde_json::json!({
            "status": "pending",
            "excluded": true,
        });
        let session: LastFmImportSessionV2 = serde_json::from_value(legacy_session).unwrap();
        assert!(is_actionable(&session, "one"));
        let session_json = serde_json::to_value(&session).unwrap();
        assert!(session_json["decisions"]["one"].get("excluded").is_none());

        let event = ExternalScrobble {
            artist: "Artist".into(),
            album: "Album".into(),
            track: "Song".into(),
            timestamp: 1,
            submitted: None,
        };
        let mut legacy_mappings = serde_json::to_value(PersistedLastFmMappings::default()).unwrap();
        legacy_mappings["mappings"]["excludedTracks"] =
            serde_json::json!([crate::lastfm::importer::source::source_id(
                &event.artist,
                &event.album,
                &event.track
            )]);
        let mappings: PersistedLastFmMappings = serde_json::from_value(legacy_mappings).unwrap();
        let result = crate::lastfm::importer::reconciliation::reconcile_incremental(
            std::slice::from_ref(&event),
            &[],
            &mappings.mappings,
            &BTreeSet::new(),
            0,
            2,
        );
        assert_eq!(result.unresolved, vec![event]);
        let mappings_json = serde_json::to_value(mappings).unwrap();
        assert!(mappings_json["mappings"].get("excludedTracks").is_none());
    }

    #[test]
    fn library_match_metadata_uses_live_overlays_and_distinguishes_album_membership() {
        use retune_core::{
            model::{NewTrack, TrackEdit},
            AlbumKey, Library, Rating,
        };
        let album = AlbumCandidate {
            uri: "spotify:album:album".into(),
            name: "Album".into(),
            artist: "Artist".into(),
            in_library: true, // An old candidate flag must not masquerade as current membership.
            track_uris: vec!["spotify:track:one".into(), "spotify:track:two".into()],
            ..AlbumCandidate::default()
        };
        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
        session.rows = vec![row("one", "Artist", "Album"), row("two", "Artist", "Album")];
        for row in &session.rows {
            session.matches.insert(
                row.stable_id.clone(),
                MatchResult {
                    source_id: row.stable_id.clone(),
                    search_term: String::new(),
                    confidence: None,
                    selected_uri: Some(album.uri.clone()),
                    candidates: vec![album.clone()].into(),
                    track_matches: BTreeMap::from([(
                        row.stable_id.clone(),
                        format!("spotify:track:{}", row.stable_id),
                    )]),
                },
            );
        }
        let mut page = page_view(
            Some(&session),
            &LastFmSyncState::default(),
            1,
            "Artist",
            "Album",
        )
        .unwrap();
        let mut library = Library::new();
        for uri in &album.track_uris {
            library.add(NewTrack {
                uri: uri.clone(),
                art: "Artist".into(),
                alb: "Album".into(),
                cat: "Christmas".into(),
                ..NewTrack::default()
            });
        }
        let first = library.tracks()[0].id;
        let second = library.tracks()[1].id;
        library.set_album_rating(AlbumKey::of(&library.tracks()[0]), Rating::new(4));
        library.set_track_rating(second, Rating::new(5)).unwrap();
        library.merge_history_absolute(&album.track_uris[0], Some(50), None, None);
        library.merge_history_absolute(&album.track_uris[1], Some(7), None, None);
        let mut spotify = crate::store::SpotifyLibraryState {
            account_id: "spotify".into(),
            complete: true,
            ..Default::default()
        };
        project_library_matches(&mut page, &library, &spotify);
        assert_eq!(page.suggested_genre.as_deref(), Some("Christmas"));
        assert_eq!(page.library_matches[&album.uri].play_count, Some(57));
        {
            use retune_core::model::{MergePlayCount, TrackMergeOptions, TrackMergeTarget};
            let mut merged = library.clone();
            merged
                .merge_tracks(
                    &[first, second],
                    TrackMergeTarget::Existing(first),
                    TrackMergeOptions {
                        edit: Default::default(),
                        rating: None,
                        play_count: MergePlayCount::Sum,
                        merged_at: 1,
                    },
                )
                .unwrap();
            project_library_matches(&mut page, &merged, &Default::default());
            assert!(page.library_matches[&album.uri].in_library);
            assert_eq!(page.library_matches[&album.uri].play_count, Some(57));
            assert_eq!(
                page.library_matches[&album.track_uris[1]].play_count,
                Some(57)
            );
            project_library_matches(&mut page, &library, &spotify);
        }
        assert_eq!(page.library_matches[&album.uri].rating, Some(4));
        assert!(!page.library_matches[&album.uri].in_library);
        assert!(page.library_matches[&album.track_uris[0]].in_library);
        assert!(!page.library_matches[&album.track_uris[0]].album_in_library);
        assert_eq!(page.library_matches[&album.track_uris[0]].rating, Some(4));
        assert_eq!(page.library_matches[&album.track_uris[1]].rating, Some(5));
        spotify.saved_albums.insert(
            album.uri.clone(),
            crate::store::SavedAlbumRecord {
                uri: album.uri.clone(),
                name: album.name.clone(),
                artists: vec![album.artist.clone()],
                release_date: None,
                album_type: None,
                added_at: None,
                track_uris: album.track_uris.clone(),
            }
            .into(),
        );
        project_library_matches(&mut page, &library, &spotify);
        assert!(page.library_matches[&album.uri].in_library);
        assert!(page.library_matches[&album.track_uris[0]].album_in_library);
        library
            .edit(
                second,
                TrackEdit {
                    cat: Some("Rock".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        project_library_matches(&mut page, &library, &spotify);
        assert_eq!(page.suggested_genre, None);
        assert_eq!(
            page.library_matches[&album.uri].genres,
            vec!["Christmas", "Rock"]
        );
        library
            .edit(
                first,
                TrackEdit {
                    cat: Some(retune_core::UNCATEGORIZED.into()),
                    ..Default::default()
                },
            )
            .unwrap();
        library
            .edit(
                second,
                TrackEdit {
                    cat: Some(String::new()),
                    ..Default::default()
                },
            )
            .unwrap();
        project_library_matches(&mut page, &library, &spotify);
        assert_eq!(page.suggested_genre, None);
        assert!(page.library_matches[&album.uri].genres.is_empty());
        let first_album = CollectionAlbumCandidate {
            matching: album.clone(),
            ..Default::default()
        };
        let second_album = CollectionAlbumCandidate {
            matching: AlbumCandidate {
                uri: "spotify:album:other".into(),
                track_uris: vec!["spotify:track:other".into()],
                ..Default::default()
            },
            ..Default::default()
        };
        library
            .edit(
                first,
                TrackEdit {
                    cat: Some("Christmas".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let third = library.add(NewTrack {
            uri: "spotify:track:other".into(),
            cat: "Rock".into(),
            ..Default::default()
        });
        page.collection = Some(CollectionMatchView {
            selected_album_uris: vec![
                first_album.matching.uri.clone(),
                second_album.matching.uri.clone(),
            ],
            cached_albums: vec![first_album, second_album],
            full_album_uris: BTreeSet::new(),
            coverage: CollectionCoverage {
                matched: 0,
                ambiguous: 0,
                unresolved: 0,
                selected_albums: Vec::new(),
                previews: Vec::new(),
            },
            whole_album_ready: false,
        });
        project_library_matches(&mut page, &library, &spotify);
        assert_eq!(page.suggested_genre, None);
        library
            .edit(
                third,
                TrackEdit {
                    cat: Some("Christmas".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        project_library_matches(&mut page, &library, &spotify);
        assert_eq!(page.suggested_genre.as_deref(), Some("Christmas"));
        page.collection = None;
        // Unknown membership uses complete local album content, as the album browser does.
        project_library_matches(
            &mut page,
            &library,
            &crate::store::SpotifyLibraryState::default(),
        );
        assert!(page.library_matches[&album.uri].in_library);
        project_library_matches(
            &mut page,
            &Library::new(),
            &crate::store::SpotifyLibraryState::default(),
        );
        assert!(!page.library_matches[&album.uri].in_library);
        assert_eq!(page.library_matches[&album.track_uris[0]].play_count, None);
        assert_eq!(page.library_matches[&album.track_uris[0]].rating, None);
    }

    #[test]
    fn review_actions_cascade_and_remaining_count_is_durable() {
        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
        session.rows = vec![
            row("one", "A", "Album"),
            row("two", "A", "Other"),
            row("three", "B", "Album"),
        ];

        assert_eq!(session.remaining(), 3);
        skip_album(&mut session, "A", "Album");
        assert_eq!(session.remaining(), 3);
        session.decisions.values_mut().for_each(|decision| {
            if decision.status == RowStatus::Skipped {
                decision.status = RowStatus::Pending;
            }
        });
        ignore_artist(&mut session, "A");
        assert_eq!(session.remaining(), 1);
        session.decisions.insert(
            "three".into(),
            RowDecision {
                status: RowStatus::Skipped,
            },
        );
        assert_eq!(session.remaining(), 1);
        ignore_album(&mut session, "B", "Album");
        assert_eq!(session.remaining(), 0);
    }

    #[test]
    fn queue_and_page_projection_are_pure_and_keep_source_order() {
        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
        session.rows = vec![
            row("one", "A", "Album"),
            row("two", "A", "Album"),
            row("three", "B", "Other"),
        ];
        let original = session.clone();
        let sync = LastFmSyncState::default();

        let queue = queue_page_view(Some(&session), &sync.apply_queue, 0, 10).unwrap();
        assert_eq!(queue.total, 2);
        assert_eq!(queue.items.len(), 2);
        let first = &queue.items[0];
        let page = page_view(
            Some(&session),
            &sync,
            first.page,
            &first.artist,
            &first.album,
        )
        .unwrap();

        assert_eq!(page.page_number, 1);
        assert_eq!(page.page_count, 2);
        assert_eq!(page.spotify_account_id.as_deref(), Some("spotify"));
        let wire = serde_json::to_value(&page).unwrap();
        assert!(wire.get("state").is_none() && wire.get("spotifyAccountId").is_none());
        assert_eq!(
            page.rows
                .iter()
                .map(|item| item.source.stable_id.as_str())
                .collect::<Vec<_>>(),
            vec!["one", "two"]
        );
        assert_eq!(session, original);
    }

    #[test]
    fn review_transformations_validate_and_return_candidate_records() {
        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
        session.phase = ImportPhase::Review;
        session.rows = vec![row("one", "A", "Album"), row("two", "A", "Album")];
        let sync = LastFmSyncState::default();
        let item = queue_page_view(Some(&session), &sync.apply_queue, 0, 10)
            .unwrap()
            .items
            .remove(0);

        let options = PageOptions {
            selected_track_ids: ["one".to_owned()].into_iter().collect(),
            ..PageOptions::default()
        };
        let mut session = std::sync::Arc::new(session);
        super::super::DraftEdit::Options(options.clone())
            .publish(
                &mut session,
                "user",
                "spotify",
                item.page,
                &item.artist,
                &item.album,
            )
            .unwrap();
        let session = std::sync::Arc::unwrap_or_clone(session);
        assert_eq!(
            session.page_options.get(&batch_options_key(item.page)),
            Some(&options)
        );

        let (session, mappings) = apply_review_action(
            Some(session),
            PersistedLastFmMappings::default(),
            "user",
            "spotify",
            item.page,
            ReviewAction::IgnoreAlbum,
            &item.artist,
            &item.album,
        )
        .unwrap();
        assert_eq!(
            default_decision(&session, "one").status,
            RowStatus::IgnoredAlbum
        );
        assert!(mappings
            .mappings
            .ignored_albums
            .contains(&source_album_key("A", "Album")));
        assert_eq!(mappings.lastfm_username.as_deref(), Some("user"));
        assert_eq!(mappings.spotify_account_id.as_deref(), Some("spotify"));
    }
}
