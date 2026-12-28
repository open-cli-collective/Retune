//! JSON that the desktop's TypeScript also checks.
use crate::{
    lastfm::{importer::model::ImportApplyFinished, review::QueueRequest},
    services::{review::validate_queue_view, KnownView},
    track_order::SortColumn,
};

#[test]
fn the_window_says_which_view_it_has() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../../tests/fixtures/ipc-contracts.json")).unwrap();
    let view: KnownView = serde_json::from_value(fixture["browseView"].clone()).unwrap();
    let sort = view.sort.unwrap();
    assert_eq!(sort.column, Some(SortColumn::LastPlayed));
    assert!(sort.desc && sort.ignore_leading_the);
    let known = [view.known_revision, view.known_stats, view.known_order];
    assert_eq!(known, [Some(7), Some(3), Some(21)]);
}

#[test]
fn queue_view_bounds_utf8_bytes_and_terms_before_dispatch() {
    use crate::lastfm::review::{QueueSort, StateWords};
    for (query, valid) in [
        ("é".repeat(512), true),
        ("é".repeat(513), false),
        ("a ".repeat(32), true),
        ("a ".repeat(33), false),
    ] {
        for request in [
            QueueRequest::Open {
                base: None,
                query: query.clone(),
                states: None,
                sort: QueueSort::Artist,
                archived: false,
                selected: None,
            },
            QueueRequest::Filter {
                selected: None,
                query,
                states: None,
                sort: QueueSort::Plays,
                archived: true,
                revision: 1,
            },
        ] {
            assert_eq!(validate_queue_view(&request).is_ok(), valid);
        }
    }
    for (length, valid) in [(1024, true), (1025, false)] {
        let request = QueueRequest::Focus {
            revision: 1,
            query: String::new(),
            states: Some(StateWords {
                archived: "a".repeat(length),
                ..Default::default()
            }),
            sort: QueueSort::Artist,
            archived: false,
            selected: 1,
        };
        assert_eq!(validate_queue_view(&request).is_ok(), valid);
    }
}

#[test]
fn apply_failure_wire_contract_is_closed_and_stable() {
    use crate::lastfm::{review::model::ApplyFailureCode, worker::apply_failure_event};
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../../tests/fixtures/ipc-contracts.json")).unwrap();
    assert_eq!(
        serde_json::to_value(ImportApplyFinished::Succeeded { batch_id: 4 }).unwrap(),
        fixture["importApplyFinished"]["succeeded"]
    );
    assert_eq!(
        serde_json::to_value(ApplyFailureCode::SpotifyRateLimited).unwrap(),
        serde_json::json!("spotify-rate-limited")
    );
    assert_eq!(
        serde_json::to_value(ApplyFailureCode::SpotifyQuotaExhausted).unwrap(),
        serde_json::json!("spotify-quota-exhausted")
    );
    assert_eq!(
        serde_json::to_value(ApplyFailureCode::ApplyFailed).unwrap(),
        serde_json::json!("apply-failed")
    );
    assert_eq!(
        serde_json::to_value(apply_failure_event(
            4,
            &crate::lastfm::importer::model::ApplyFailure {
                code: ApplyFailureCode::SpotifyRateLimited,
                message: Box::new("try later".into()),
                endpoint_family: Some("/me/library".into()),
                retry_at: Some(8_000),
                ambiguous_outcome: false,
            },
        ))
        .unwrap(),
        fixture["importApplyFinished"]["failed"]
    );
}
