//! Exercise the public controller through a plain Tokio host without a
//! webview, a Spotify session, or a physical audio output device.
use std::{sync::Arc, time::Duration};

use retune_app::playback::{PlayOutcome, Playback, PlaybackEffect, QueueTracks};
use retune_core::{model::NewTrack, Library};

#[tokio::test]
async fn a_host_receives_reduced_file_errors_for_catalog_queues() {
    let dir = tempfile::tempdir().unwrap();
    let mut library = Library::new();
    library.add(NewTrack {
        name: "Missing song".into(),
        uri: retune_audio::file_uri(&dir.path().join("missing.wav")),
        ..Default::default()
    });
    let queue = QueueTracks::indexed(Arc::new(library), vec![0]).unwrap();
    let player = Arc::new(Playback::default());
    let (send, mut errors) = tokio::sync::mpsc::unbounded_channel();
    let task = tokio::spawn(player.listen(
        || Err("offline".into()),
        move |effect| {
            if let PlaybackEffect::OperationError(message) = effect {
                send.send(message).unwrap();
            }
        },
    ));
    let intent = player.begin_play_intent();
    let outcome = player
        .play_for_intent(None, queue, Some(0), intent)
        .await
        .unwrap();
    assert_eq!(outcome, PlayOutcome::Started);
    let message = tokio::time::timeout(Duration::from_secs(3), errors.recv())
        .await
        .unwrap();
    assert_eq!(message.as_deref(), Some("Missing song is unavailable."));
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
}
