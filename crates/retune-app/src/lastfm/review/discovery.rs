//! Release discovery policy. The host supplies gated provider operations.
use super::*;
use crate::SearchAlbum;
use retune_core::model::NewTrack;

pub enum CollectionSearch {
    Direct(String),
    Text(String),
}

impl CollectionSearch {
    pub fn parse(query: &str) -> Result<Option<Self>, String> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(None);
        }
        Ok(Some(match spotify_share_uri(query, "album")? {
            Some(uri) => Self::Direct(uri),
            None => Self::Text(collection_album_search_term(query)),
        }))
    }
}

pub enum CollectionResults {
    Album(Box<CollectionAlbumCandidate>),
    Summaries(Vec<SearchAlbum>),
}
impl CollectionResults {
    pub fn finish(self, saved: impl FnOnce(&str) -> bool) -> Vec<CollectionAlbumCandidate> {
        match self {
            Self::Album(mut album) => {
                album.matching.in_library = saved(&album.matching.uri);
                vec![*album]
            }
            Self::Summaries(items) => items.into_iter().map(collection_album_summary).collect(),
        }
    }
}

pub enum AlbumDiscovery<'a> {
    Automatic {
        album: &'a str,
        artist: &'a str,
        source_count: usize,
    },
    Manual,
}

impl AlbumDiscovery<'_> {
    /// Fetch only the chosen tier, sequentially, and stop on the first error.
    pub async fn retrieve<F, Fut>(
        &self,
        summaries: Vec<SearchAlbum>,
        preview: impl FnOnce(&[SearchAlbum]),
        mut fetch: F,
    ) -> Result<Vec<AlbumCandidate>, String>
    where
        F: FnMut(String) -> Fut,
        Fut: std::future::Future<Output = Result<Vec<NewTrack>, String>>,
    {
        let albums = match self {
            Self::Automatic {
                album,
                artist,
                source_count,
            } => supported_album_summaries(summaries, album, artist, *source_count),
            Self::Manual => summaries.into_iter().take(10).collect(),
        };
        let mut pending_preview = matches!(self, Self::Manual).then(|| {
            (
                tokio::time::Instant::now() + std::time::Duration::from_millis(60),
                preview,
            )
        });
        let mut candidates = Vec::with_capacity(albums.len());
        for album in &albums {
            // Resume the same request after the shared deadline, without retries or
            // racing more requests against a possible quota error.
            let mut request = std::pin::pin!(fetch(album.uri.clone()));
            let tracks = if let Some((deadline, show)) = pending_preview.take() {
                match tokio::time::timeout_at(deadline, request.as_mut()).await {
                    Ok(result) => {
                        pending_preview = Some((deadline, show));
                        result?
                    }
                    Err(_) => {
                        show(&albums);
                        request.await?
                    }
                }
            } else {
                request.await?
            };
            let mut candidate = AlbumCandidate {
                uri: album.uri.clone(),
                name: album.name.clone(),
                artist: album.artist.clone(),
                ..Default::default()
            };
            for track in tracks {
                candidate.track_uris.push(track.uri);
                candidate.track_names.push(track.name);
                candidate.track_artists.push(track.art);
                candidate.track_albums.push(track.alb);
                candidate.track_durations.push(track.duration.as_secs());
            }
            candidates.push(candidate);
        }
        Ok(candidates)
    }
}

pub fn collection_seed(
    album: &str,
    rows: &[SourceRow],
    mut candidates: Vec<AlbumCandidate>,
) -> (Vec<CollectionAlbumCandidate>, Option<String>) {
    classify_album_candidates_for_rows(rows, &mut candidates);
    let selected =
        automatic_album_candidate_for_rows(album, rows, &candidates).map(|c| c.uri.clone());
    (
        candidates
            .into_iter()
            .map(collection_album_candidate_from_release)
            .collect(),
        selected,
    )
}

pub fn release_matches(
    album: &str,
    rows: &[SourceRow],
    search_term: String,
    mut candidates: Vec<AlbumCandidate>,
) -> Vec<MatchResult> {
    classify_album_candidates_for_rows(rows, &mut candidates);
    let selected =
        automatic_album_candidate_for_rows(album, rows, &candidates).map(|c| c.uri.clone());
    rows.iter()
        .map(|row| {
            match_result_for_release(
                row,
                search_term.clone(),
                candidates.clone(),
                selected.as_deref(),
            )
        })
        .collect()
}
fn album_summary_title_tier(source: &str, candidate: &str) -> Option<u8> {
    let source_compact = normalize_for_match(source);
    let candidate_compact = normalize_for_match(candidate);
    if source_compact.is_empty() || candidate_compact.is_empty() {
        return None;
    }
    if source_compact == candidate_compact {
        return Some(0);
    }
    if normalized_word_sequences(source) == normalized_word_sequences(candidate) {
        return Some(1);
    }
    if titles_share_contained_words(source, candidate) {
        return Some(2);
    }
    let source_tokens = significant_title_tokens(source);
    let candidate_tokens = significant_title_tokens(candidate);
    let shorter = source_tokens.len().min(candidate_tokens.len());
    (shorter > 0 && source_tokens.intersection(&candidate_tokens).count() * 5 >= shorter * 4)
        .then_some(3)
}

fn album_summary_track_rank(source_count: usize, candidate_count: u32) -> (u8, u32) {
    if candidate_count == 0 {
        (1, u32::MAX)
    } else {
        (0, candidate_count.abs_diff(source_count as u32))
    }
}

pub fn supported_album_summaries(
    summaries: Vec<SearchAlbum>,
    source_album: &str,
    source_artist: &str,
    source_count: usize,
) -> Vec<SearchAlbum> {
    let mut supported = summaries
        .into_iter()
        .enumerate()
        .filter_map(|(spotify_order, album)| {
            let title_tier = album_summary_title_tier(source_album, &album.name)?;
            let track_rank = album_summary_track_rank(source_count, album.track_count);
            let artist_rank =
                if normalize_catalog_text(source_artist) == normalize_catalog_text(&album.artist) {
                    0
                } else if source_artists_compatible(source_artist, &album.artist) {
                    1
                } else {
                    2
                };
            Some((title_tier, track_rank, artist_rank, spotify_order, album))
        })
        .collect::<Vec<_>>();
    let Some(strongest_title_tier) = supported.iter().map(|item| item.0).min() else {
        return Vec::new();
    };
    supported.retain(|item| item.0 == strongest_title_tier);
    supported.sort_by_key(|(title_tier, track_rank, artist_rank, spotify_order, _)| {
        (*title_tier, *track_rank, *artist_rank, *spotify_order)
    });
    supported
        .into_iter()
        .take(3)
        .map(|(_, _, _, _, album)| album)
        .collect()
}

pub fn collection_album_summary(album: SearchAlbum) -> CollectionAlbumCandidate {
    CollectionAlbumCandidate {
        matching: AlbumCandidate {
            uri: album.uri,
            name: album.name,
            artist: album.artist,
            in_library: album.in_library,
            track_uris: Vec::new(),
            track_names: Vec::new(),
            track_artists: Vec::new(),
            track_albums: Vec::new(),
            track_durations: Vec::new(),
            relation: None,
        },
        image_url: album.image_url,
        release_date: album.year,
        album_type: album.album_type,
        total_tracks: album.track_count,
        track_numbers: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summaries() -> Vec<SearchAlbum> {
        (0..12)
            .map(|index| SearchAlbum {
                uri: format!("spotify:album:{index}"),
                name: "Release".into(),
                artist: "Artist".into(),
                year: None,
                image_url: None,
                album_type: None,
                track_count: 3,
                in_library: false,
            })
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn manual_preview_does_not_restart_requests_or_fetch_past_an_error() {
        let mut requests = Vec::new();
        let mut shown = Vec::new();
        let result = AlbumDiscovery::Manual
            .retrieve(
                summaries(),
                |items| shown = items.to_vec(),
                |uri| {
                    requests.push(uri);
                    let limited = requests.len() == 3;
                    async move {
                        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                        if limited {
                            Err("limited".into())
                        } else {
                            Ok(vec![])
                        }
                    }
                },
            )
            .await;
        assert_eq!(result.unwrap_err(), "limited");
        assert_eq!(shown, summaries()[..10]);
        assert_eq!(
            requests,
            shown[..3]
                .iter()
                .map(|item| item.uri.clone())
                .collect::<Vec<_>>()
        );
        let ready = AlbumDiscovery::Manual
            .retrieve(
                summaries(),
                |_| panic!("fast path"),
                |_| async { Ok(vec![]) },
            )
            .await
            .unwrap();
        assert_eq!(ready.len(), 10);
    }

    #[tokio::test]
    #[ignore = "simulated provider latency audit"]
    async fn manual_discovery_latency() {
        use std::time::{Duration, Instant};
        for delay in [0, 25, 100] {
            let start = Instant::now();
            let mut preview = None;
            let mut requests = 0;
            let candidates = AlbumDiscovery::Manual
                .retrieve(
                    summaries(),
                    |items| {
                        assert_eq!(items.len(), 10);
                        preview = Some(start.elapsed());
                    },
                    |_| {
                        requests += 1;
                        async move {
                            if delay > 0 {
                                tokio::time::sleep(Duration::from_millis(delay)).await;
                            }
                            Ok(vec![])
                        }
                    },
                )
                .await
                .unwrap();
            let complete = start.elapsed();
            assert_eq!(requests, 10);
            assert_eq!(candidates.len(), 10);
            eprintln!(
                "delay={delay} first={:?} complete={complete:?}",
                preview.unwrap_or(complete)
            );
        }
    }

    #[test]
    fn collection_queries_only_check_membership_for_direct_results() {
        assert!(CollectionSearch::parse("  ").unwrap().is_none());
        assert!(
            matches!(CollectionSearch::parse("  artist:Example ").unwrap(),Some(CollectionSearch::Text(s)) if s=="artist:Example")
        );
        assert!(CollectionSearch::parse("spotify:track:0123456789012345678901").is_err());
        let mut album = CollectionAlbumCandidate::default();
        album.matching.uri = "spotify:album:one".into();
        let output =
            CollectionResults::Album(Box::new(album)).finish(|uri| uri == "spotify:album:one");
        assert!(output[0].matching.in_library);
        let summaries = CollectionResults::Summaries(vec![]);
        assert!(summaries
            .finish(|_| panic!("summaries need no local lookup"))
            .is_empty());
    }
}
