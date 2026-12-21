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

impl LastFmImportSessionV2 {
    /// Saved rows are self-contained. Rejoin identical release lists after
    /// all overlays have been applied, without grouping by URI alone.
    pub(crate) fn share_release_candidates(&mut self) {
        for batch in &self.batches {
            if batch.source_ids.len() < 2 {
                continue;
            }
            let mut shared = None;
            for id in &batch.source_ids {
                let Some(result) = self.matches.get_mut(id) else {
                    continue;
                };
                if !result
                    .candidates
                    .first()
                    .is_some_and(|c| c.uri.starts_with("spotify:album:"))
                {
                    continue;
                }
                let first = shared.get_or_insert_with(|| result.candidates.clone());
                if *first == result.candidates {
                    result.candidates = first.clone();
                }
            }
        }
    }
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
    let candidates = std::sync::Arc::new(candidates);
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

    fn release_fixture(count: usize) -> (LastFmImportSessionV2, Vec<AlbumCandidate>) {
        let mut session = LastFmImportSessionV2::new("listener".into(), "spotify".into(), 100);
        session.phase = ImportPhase::Review;
        session.rows = (0..count)
            .map(|n| SourceRow {
                stable_id: format!("row-{n}"),
                artist: "Artist".into(),
                album: "Release".into(),
                track: format!("Song {n}"),
                variants: vec![],
                play_count: 1,
                earliest: 1,
                latest: 1,
            })
            .collect();
        session.batches = build_review_batches(&session.rows);
        let candidates = (0..10)
            .map(|i| AlbumCandidate {
                uri: format!("spotify:album:{i}"),
                name: "Release".into(),
                artist: "Artist".into(),
                track_uris: (0..count)
                    .map(|n| format!("spotify:track:{i}-{n}"))
                    .collect(),
                track_names: session.rows.iter().map(|row| row.track.clone()).collect(),
                track_artists: vec!["Artist".into(); count],
                track_albums: vec!["Release".into(); count],
                track_durations: vec![190; count],
                ..Default::default()
            })
            .collect();
        (session, candidates)
    }

    #[test]
    fn release_lists_share_until_edited_and_rejoin_after_reload() {
        use std::sync::Arc;
        let (mut session, candidates) = release_fixture(3);
        let mut matches = release_matches("Release", &session.rows, "query".into(), candidates);
        assert!(Arc::ptr_eq(&matches[0].candidates, &matches[1].candidates));
        matches[1].candidates_mut()[0].track_names[0] = "Correction".into();
        assert_eq!(matches[0].candidates[0].track_names[0], "Song 0");
        session.matches = matches
            .into_iter()
            .map(|m| (m.source_id.clone(), m))
            .collect();
        let bytes = serde_json::to_vec(&session).unwrap();
        let mut restored: LastFmImportSessionV2 = serde_json::from_slice(&bytes).unwrap();
        restored.share_release_candidates();
        let list = |n| &restored.matches[&format!("row-{n}")].candidates;
        assert!(Arc::ptr_eq(list(0), list(2)));
        assert!(!Arc::ptr_eq(list(0), list(1)));
        assert_eq!(bytes, serde_json::to_vec(&restored).unwrap());
        let mut page = QueueRowHints::default()
            .detail_page(&restored, &[], 1, "Artist", "Release")
            .unwrap();
        page.rows.sort_by_key(|item| item.source.stable_id.clone());
        let wire = serde_json::to_value(&page).unwrap();
        let rows = &wire["rows"];
        assert_eq!(
            rows[0]["matchResult"]["candidates"][0]["trackNames"][0],
            "Song 0"
        );
        assert_eq!(
            rows[1]["matchResult"]["candidates"][0]["trackNames"][0],
            "Correction"
        );
        assert_eq!(rows[2]["candidatesFrom"], 0);
        assert!(rows[2]["matchResult"]["candidates"]
            .as_array()
            .unwrap()
            .is_empty());
        assert_eq!(rows[2]["matchResult"]["sourceId"], "row-2");
    }

    #[test]
    #[ignore = "sparse release audit"]
    fn audit_sparse_storage() {
        let (mut session, candidates) = release_fixture(12);
        session.matches = release_matches("Release", &session.rows, "query".into(), candidates)
            .into_iter()
            .map(|m| (m.source_id.clone(), m))
            .collect();
        let mut single = session.matches["row-0"].clone();
        single.candidates_mut().truncate(1);
        single.candidates_mut()[0].uri = "spotify:track:solo".into();
        for n in 0..12000 {
            let mut m = single.clone();
            m.source_id = format!("single-{n}");
            session.matches.insert(m.source_id.clone(), m);
        }
        for legacy in [false, true] {
            if legacy {
                for m in session.matches.values_mut() {
                    m.candidates_mut();
                }
            }
            let bytes = serde_json::to_vec(&session).unwrap();
            let mut elapsed = vec![];
            for _ in 0..7 {
                let start = std::time::Instant::now();
                let decoded = crate::lastfm::storage::checkpoint::decode(&bytes).unwrap();
                elapsed.push(start.elapsed());
                assert_eq!(decoded.matches.len(), session.matches.len());
            }
            elapsed.sort();
            eprintln!(
                "median legacy={legacy} bytes={} decode={:?}",
                bytes.len(),
                elapsed[3]
            );
        }
    }

    #[test]
    #[ignore = "durable release storage audit"]
    fn audit_release_storage() {
        use crate::lastfm::storage::ImportSessionStore;
        use std::time::Instant;
        for (count, editions, batches) in [(12, 3, 1), (30, 10, 1), (30, 10, 10)] {
            let dir = tempfile::tempdir().unwrap();
            let store = ImportSessionStore::new(dir.path());
            let (mut session, mut candidates) = release_fixture(count);
            candidates.truncate(editions);
            let template = session.rows.clone();
            session.rows.clear();
            for i in 0..batches {
                let mut rows = template.clone();
                for row in &mut rows {
                    row.stable_id = format!("{i}-{}", row.stable_id);
                    row.album = format!("Release {i}");
                }
                let mut batch = session.batches[0].clone();
                batch.page = i + 1;
                batch.source_ids = rows.iter().map(|r| r.stable_id.clone()).collect();
                batch.representative_album = Some(rows[0].album.clone());
                let results =
                    release_matches(&rows[0].album, &rows, "query".into(), candidates.clone());
                session
                    .matches
                    .extend(results.into_iter().map(|m| (m.source_id.clone(), m)));
                session.rows.extend(rows);
                if i == 0 {
                    session.batches.clear();
                }
                session.batches.push(batch);
            }
            let mut times = [vec![], vec![], vec![], vec![]];
            let mut sizes = (0, 0);
            let updates = session
                .matches
                .iter()
                .map(|(id, m)| {
                    let mut next = m.clone();
                    next.search_term = "edit".into();
                    (id.clone(), next)
                })
                .collect::<BTreeMap<_, _>>();
            for _ in 0..11 {
                let start = Instant::now();
                store.save(&session).unwrap();
                times[0].push(start.elapsed());
                let start = Instant::now();
                let restored = store.load().unwrap().unwrap();
                times[1].push(start.elapsed());
                assert_eq!(restored, session);
                drop(restored);
                let start = Instant::now();
                assert!(store.save_matches(&session, &updates).unwrap());
                times[2].push(start.elapsed());
                let start = Instant::now();
                let restored = store.load().unwrap().unwrap();
                times[3].push(start.elapsed());
                assert_eq!(restored.matches, updates);
                sizes = (
                    std::fs::metadata(dir.path().join("lastfm-import.json"))
                        .unwrap()
                        .len(),
                    std::fs::metadata(store.layout_path()).unwrap().len(),
                );
            }
            eprintln!(
                "median {count}x{editions}x{batches} {:?} bytes {sizes:?}",
                times.map(|mut t| {
                    t.sort();
                    t[5]
                })
            );
        }
    }

    #[test]
    #[ignore = "release candidate sharing audit"]
    fn audit_release_sharing() {
        use std::time::Instant;
        let (mut session, candidates) = release_fixture(30);
        let mut times = [vec![], vec![], vec![], vec![]];
        let mut sizes = (0, 0, 0);
        for _ in 0..21 {
            session.matches.clear();
            let plan = AlbumPickerSearch::new(&session, 1, "row-0", "alternative").unwrap();
            let input = candidates.clone();
            let start = Instant::now();
            let matches = plan.finish(input);
            times[0].push(start.elapsed());
            assert_eq!(matches.len(), 30);
            let copies = matches
                .iter()
                .map(|m| m.candidates.as_ptr())
                .collect::<HashSet<_>>()
                .len();
            session.matches = matches
                .into_iter()
                .map(|m| (m.source_id.clone(), m))
                .collect();
            let start = Instant::now();
            let page = QueueRowHints::default()
                .detail_page(&session, &[], 1, "Artist", "Release")
                .unwrap();
            times[1].push(start.elapsed());
            assert_eq!(page.rows.len(), 30);
            let start = Instant::now();
            let wire = serde_json::to_vec(&page).unwrap();
            times[2].push(start.elapsed());
            let start = Instant::now();
            let stored = serde_json::to_vec(&session.matches.values().collect::<Vec<_>>()).unwrap();
            times[3].push(start.elapsed());
            sizes = (copies, wire.len(), stored.len());
        }
        eprintln!(
            "median {:?} sizes {sizes:?}",
            times.map(|mut t| {
                t.sort();
                t[10]
            })
        );
    }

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
