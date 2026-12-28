//! Drive a history import without a desktop runtime, network or filesystem.
use crate::lastfm::{
    history::{HistoryAggregation, HistoryCheckpoint, ParsedRecentTracksPage},
    review::{
        apply_review_action,
        model::{ImportPhase, LastFmImportSessionV2, ParsedScrobble, ReviewAction},
        QueueRowHints,
    },
    status::ImportStateView,
};
use crate::message::UserMessage;

#[test]
fn history_to_review_and_archive_without_a_desktop_host() -> Result<(), UserMessage> {
    let mut session = LastFmImportSessionV2::new("user".into(), "account".into(), 100);
    session.record_history_metadata(1, 4)?;
    let mut page = ParsedRecentTracksPage {
        page: 1,
        total_pages: Some(1),
        tracks: [99, 70, 100, 80]
            .into_iter()
            .map(|timestamp| ParsedScrobble {
                artist: "Artist".into(),
                album: "Release".into(),
                track: "Song".into(),
                timestamp,
            })
            .collect(),
        ..Default::default()
    };
    let ack = HistoryCheckpoint::prepare(&session, 1, &mut page)?.unwrap();
    assert_eq!(page.tracks.len(), 3);
    assert_eq!(session.downloaded_pages, 0);
    ack.acknowledge(&mut session)?;
    assert_eq!(session.phase, ImportPhase::Aggregating);
    let (result, _graph) = HistoryAggregation::build(&session, page.tracks);
    let mut replaced = session.clone();
    replaced.history_to += 1;
    let (late, _) = HistoryAggregation::build(&session, vec![]);
    assert!(late.publish(&mut replaced).is_err());
    assert_eq!(replaced.phase, ImportPhase::Aggregating);
    result.publish(&mut session)?;
    let status = ImportStateView::<()>::project(Some(&session));
    assert_eq!(
        (status.phase, status.included_scrobbles, status.remaining),
        (Some(ImportPhase::Review), 3, 1)
    );
    let mut hints = QueueRowHints::default();
    let queue = hints.page(Some(&session), &[], 0, 10)?;
    let item = &queue.items[0];
    let detail = hints
        .detail_page(&session, &[], item.page, &item.artist, &item.album)
        .unwrap();
    assert_eq!(detail.rows[0].source.play_count, 3);
    let (archived, _) = apply_review_action(
        Some(session),
        Default::default(),
        "user",
        "account",
        item.page,
        ReviewAction::ArchiveBatch,
        &item.artist,
        &item.album,
    )?;
    assert_eq!(ImportStateView::<()>::project(Some(&archived)).remaining, 0);
    Ok(())
}
