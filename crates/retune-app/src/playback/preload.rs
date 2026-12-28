//! Speculation never starts a backend, logs in or changes the queue.
use super::{Playback, PlaybackSources, PreloadHint};
use crate::library::BrowseSnapshot;
use retune_core::model::{TrackId, TrackRecord};

pub enum PreloadRequest<'a> {
    Step {
        current_id: u64,
        direction: i8,
    },
    Library(u64),
    Playlist {
        id: &'a str,
        index: usize,
        uri: &'a str,
    },
}

impl Playback {
    pub async fn preload(&self, sources: &impl PlaybackSources, request: PreloadRequest<'_>) {
        if !self.local_requested() || !self.is_local_active().await {
            return;
        }
        match request {
            PreloadRequest::Step {
                current_id,
                direction,
            } => {
                if matches!(direction, -1 | 1) {
                    self.hint(PreloadHint::Step {
                        current_id,
                        direction,
                    });
                }
            }
            PreloadRequest::Library(id) => {
                let view = sources.library();
                if let Some(track) = view.library().get(TrackId(id)) {
                    if track.enabled && track.id.0 == id {
                        self.hint(PreloadHint::Track(&track.uri));
                    }
                }
            }
            PreloadRequest::Playlist { id, index, uri } => {
                if !uri.starts_with("spotify:track:") {
                    return;
                }
                let intent = self.current_play_intent();
                let Ok(snapshot) = sources.authorized_playlist(id).await else {
                    return;
                };
                if !self.is_current_play_intent(intent) {
                    return;
                }
                let Some(list) = snapshot.cache().playlists.iter().find(|p| p.id == id) else {
                    return;
                };
                // The displayed sort order can differ from the upstream position.
                let Some(upstream) = list.tracks.get(index) else {
                    return;
                };
                let view = sources.library();
                if let Some(target) = displayed_target(&view, upstream, uri) {
                    self.hint(PreloadHint::Track(target));
                }
            }
        }
    }
}

fn lookup_track<'a>(view: &'a BrowseSnapshot, uri: &str) -> Option<&'a TrackRecord> {
    view.play_position(uri)
        .map(|position| &view.library().tracks()[position])
}

// Only the current projection of the authorized occurrence may supply a hint.
fn displayed_target<'a>(
    view: &'a BrowseSnapshot,
    upstream: &'a str,
    displayed: &str,
) -> Option<&'a str> {
    if upstream != displayed && view.library().canonical_uri(upstream) != displayed {
        return None;
    }
    playlist_target(view, upstream).filter(|target| *target == displayed)
}

fn playlist_target<'a>(view: &'a BrowseSnapshot, uri: &'a str) -> Option<&'a str> {
    match lookup_track(view, uri) {
        Some(track) if !track.enabled => None,
        Some(track) => Some(&track.uri),
        None => Some(uri),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::LibrarySession;
    use retune_core::model::{Library, NewTrack};

    #[test]
    #[ignore = "release preload timings"]
    fn audit_transport_playlist_lookup() {
        use std::{hint::black_box, time::Instant};
        let mut library = Library::new();
        library.add_all((0..50_000).map(|i| NewTrack {
            uri: format!("spotify:track:{i:05}"),
            ..Default::default()
        }));
        let session = LibrarySession::new(library);
        let view = session.browse_snapshot(None);
        for warm in [false, true] {
            if warm {
                assert_eq!(view.position_at_uri("spotify:track:49999"), Some(49999));
            }
            for uri in [
                "spotify:track:00000",
                "spotify:track:49999",
                "spotify:track:50000",
            ] {
                let lookup = || lookup_track(&view, black_box(uri));
                assert_eq!(lookup().is_some(), uri != "spotify:track:50000");
                let mut times = (0..25)
                    .map(|_| {
                        let start = Instant::now();
                        for _ in 0..100 {
                            black_box(lookup());
                        }
                        start.elapsed() / 100
                    })
                    .collect::<Vec<_>>();
                times.sort();
                eprintln!(
                    "warm={warm} {uri} median={:?} p95={:?}",
                    times[12], times[23]
                );
            }
        }
    }

    #[tokio::test]
    async fn inactive_denied_and_out_of_range_hints_skip_library_resolution() {
        use crate::message::UserMessage;
        use crate::playlists::{PlaylistCache, PlaylistSession, PlaylistSnapshot};
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        struct Sources(AtomicUsize);
        impl PlaybackSources for Sources {
            fn library(&self) -> BrowseSnapshot {
                panic!("invalid hint reached library")
            }
            fn playlists(&self) -> Result<Arc<PlaylistCache>, UserMessage> {
                panic!("bypassed authorization")
            }
            async fn authorized_playlist(&self, id: &str) -> Result<PlaylistSnapshot, UserMessage> {
                self.0.fetch_add(1, Ordering::Relaxed);
                if id != "mix" {
                    return Err("wrong shadow account".into());
                }
                let cache = serde_json::from_value(serde_json::json!({
                    "playlists":[{"id":"mix","name":"Mix","owned":true,"snapshot_id":"one","tracks":["spotify:track:a"]}]
                })).unwrap();
                Ok(PlaylistSession::new(cache).snapshot().unwrap())
            }
        }
        let player = Playback::default();
        let sources = Sources(AtomicUsize::new(0));
        player.set_requested_backend(super::super::PlaybackBackend::Local);
        let uri = "spotify:track:a";
        player
            .preload(
                &sources,
                PreloadRequest::Playlist {
                    id: "mix",
                    index: 0,
                    uri,
                },
            )
            .await;
        assert_eq!(sources.0.load(Ordering::Relaxed), 0);
        player.local_active.store(true, Ordering::Release);
        for (id, index, uri) in [("denied", 0, uri), ("mix", 1, uri)] {
            player
                .preload(&sources, PreloadRequest::Playlist { id, index, uri })
                .await;
        }
        assert_eq!(sources.0.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn playlist_target_respects_merged_tracks_and_enabled_flags() {
        use retune_core::model::{MergePlayCount, TrackEdit, TrackMergeOptions, TrackMergeTarget};
        let source = "spotify:track:source";
        let target = "spotify:track:target";
        let mut library = Library::new();
        let empty = LibrarySession::new(library.clone()).browse_snapshot(None);
        assert_eq!(playlist_target(&empty, source), Some(source));
        assert!(!empty.has_uri_index());
        let ids = [source, target].map(|uri| {
            library.add(NewTrack {
                uri: uri.into(),
                ..NewTrack::default()
            })
        });
        library
            .merge_tracks(
                &ids,
                TrackMergeTarget::Existing(ids[1]),
                TrackMergeOptions {
                    edit: TrackEdit::default(),
                    rating: None,
                    play_count: MergePlayCount::Highest,
                    merged_at: 1,
                },
            )
            .unwrap();

        let view = LibrarySession::new(library.clone()).browse_snapshot(None);
        assert_eq!(playlist_target(&view, source), Some(target));
        assert_eq!(displayed_target(&view, source, target), Some(target));
        assert_eq!(displayed_target(&view, source, source), None);
        assert_eq!(displayed_target(&view, "spotify:track:other", target), None);
        assert!(view.position_at_uri(target).is_some());
        assert_eq!(playlist_target(&view, source), Some(target));
        library.set_track_enabled(ids[1], false).unwrap();
        let disabled = LibrarySession::new(library).browse_snapshot(None);
        assert!(disabled.position_at_uri(target).is_some());
        assert_eq!(playlist_target(&disabled, source), None);
        assert_eq!(displayed_target(&disabled, source, target), None);
    }
}
