//! The three-column progressive-filter projection (Genre | Artist | Album →
//! track list). One *possible* view of a [`Library`]; alternate layouts are
//! sibling modules consuming the same records.

mod index;
pub use index::BrowseIndex;

use crate::model::{Library, SourceId, TrackRecord};

#[cfg(test)]
thread_local! {
    static SORT_KEY_CALLS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// The user's current browse position within one source. Invariant, enforced
/// by the transition methods: a facet can only be set when every broader
/// facet's implications are respected — selecting a broader level resets the
/// narrower ones; selecting a narrower level never clears a broader one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    cat: Vec<String>,
    art: Vec<String>,
    alb: Vec<String>,
}

impl Selection {
    pub fn cat(&self) -> &[String] {
        &self.cat
    }

    pub fn art(&self) -> &[String] {
        &self.art
    }

    pub fn alb(&self) -> &[String] {
        &self.alb
    }

    /// Select categories (empty = the "All" row). Resets artist and album.
    pub fn select_cat(&mut self, cat: Vec<String>) {
        self.cat = cat;
        self.art.clear();
        self.alb.clear();
    }

    /// Select artists (empty = "All"). Resets album, keeps category.
    pub fn select_art(&mut self, art: Vec<String>) {
        self.art = art;
        self.alb.clear();
    }

    /// Select albums (empty = "All"). Keeps category and artist.
    pub fn select_alb(&mut self, alb: Vec<String>) {
        self.alb = alb;
    }
}

/// The three facet columns for the current selection: every column reflects
/// the *broader* selections (artists are limited to the chosen category;
/// albums to the chosen category + artist). Lists are filtered, sorted
/// case-insensitively, and deduplicated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facets {
    pub cats: Vec<String>,
    pub arts: Vec<String>,
    pub albs: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Facet {
    Category,
    Artist,
    Album,
}

impl Facets {
    /// Check the broadest missing selection first. Search text never limits these columns.
    pub fn missing_facet(&self, selection: &Selection) -> Option<Facet> {
        if selection.cat().iter().any(|v| !self.cats.contains(v)) {
            Some(Facet::Category)
        } else if selection.art().iter().any(|v| !self.arts.contains(v)) {
            Some(Facet::Artist)
        } else if selection.alb().iter().any(|v| !self.albs.contains(v)) {
            Some(Facet::Album)
        } else {
            None
        }
    }
}

pub fn facets(library: &Library, source: SourceId, selection: &Selection) -> Facets {
    let records = library
        .tracks()
        .iter()
        .filter(|track| track.source == source);
    let mut cats = sorted_unique(records.clone().map(|track| track.cat.as_str()));
    cats.sort_by_key(|cat| cat != crate::UNCATEGORIZED);
    let arts = sorted_unique(
        records
            .clone()
            .filter(|track| selected(&selection.cat, &track.cat))
            .map(|track| track.art.as_str()),
    );
    let albs = sorted_unique(
        records
            .filter(|track| {
                selected(&selection.cat, &track.cat) && selected(&selection.art, &track.art)
            })
            .map(|track| track.alb.as_str()),
    );
    Facets { cats, arts, albs }
}

/// The track list for the current intersection of selections. The narrowest
/// selected facet keeps selection order; each group then uses stable browse
/// order: artist, album, disc, track, then library insertion order.
pub fn tracks<'a>(
    library: &'a Library,
    source: SourceId,
    selection: &Selection,
) -> Vec<&'a TrackRecord> {
    matching_positions(library, source, selection, |_| true)
        .into_iter()
        .map(|position| &library.tracks()[position])
        .collect()
}

/// Apply a query before allocating sort keys. Stable sorting preserves the
/// relative order that matching records have in the complete projection.
/// Returns storage positions.
pub fn matching_positions(
    library: &Library,
    source: SourceId,
    selection: &Selection,
    matches: impl Fn(&TrackRecord) -> bool,
) -> Vec<usize> {
    let mut tracks: Vec<_> = library
        .tracks()
        .iter()
        .enumerate()
        .filter(|(_, track)| {
            track.source == source
                && selected(&selection.cat, &track.cat)
                && selected(&selection.art, &track.art)
                && selected(&selection.alb, &track.alb)
                && matches(track)
        })
        .collect();
    tracks.sort_by_cached_key(|(_, track)| {
        #[cfg(test)]
        SORT_KEY_CALLS.set(SORT_KEY_CALLS.get().map(|calls| calls + 1));
        (
            selection_rank(selection, track),
            track.art.to_lowercase(),
            track.alb.to_lowercase(),
            track.disc_no.unwrap_or(1),
            track.track_no.is_none(),
            track.track_no,
        )
    });
    tracks.into_iter().map(|(position, _)| position).collect()
}

fn selection_rank(selection: &Selection, track: &TrackRecord) -> usize {
    let (values, value) = if !selection.alb.is_empty() {
        (&selection.alb, &track.alb)
    } else if !selection.art.is_empty() {
        (&selection.art, &track.art)
    } else {
        (&selection.cat, &track.cat)
    };
    values
        .iter()
        .position(|selected| selected == value)
        .unwrap_or_default()
}

fn selected(selection: &[String], value: &str) -> bool {
    selection.is_empty() || selection.iter().any(|selected| selected == value)
}

fn sorted_unique<'a>(values: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut values = values.collect::<Vec<_>>();
    values.sort_unstable();
    values.dedup();
    values.sort_by_cached_key(|value| (value.to_lowercase(), *value));
    values.into_iter().map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::model::NewTrack;

    fn add(library: &mut Library, source: SourceId, uri: &str, cat: &str, art: &str, alb: &str) {
        library.add(NewTrack {
            uri: uri.into(),
            source,
            cat: cat.into(),
            art: art.into(),
            alb: alb.into(),
            name: uri.into(),
            ..NewTrack::default()
        });
    }

    #[test]
    #[ignore = "release selection timing"]
    fn audit_selection_validation() {
        use std::{hint::black_box, time::Instant};
        let mut library = Library::new();
        library.add_all((0..50_000).map(|i| NewTrack {
            uri: format!("local:{i}"),
            alb: format!("Album {}", i / 10),
            ..Default::default()
        }));
        let index = BrowseIndex::build(&library, SourceId::Music, 32 << 20).unwrap();
        let columns = facets(&library, SourceId::Music, &Selection::default());
        for size in [1, 64, 1024] {
            let mut selection = Selection::default();
            selection.select_alb(columns.albs[columns.albs.len() - size..].to_vec());
            for indexed in [false, true] {
                let n = if indexed {
                    100_000 / size
                } else {
                    (64 / size).max(1)
                };
                let mut times = (0..11)
                    .map(|_| {
                        let now = Instant::now();
                        for _ in 0..n {
                            black_box(if indexed {
                                index.missing_facet(black_box(&selection))
                            } else {
                                columns.missing_facet(black_box(&selection))
                            });
                        }
                        now.elapsed() / n as u32
                    })
                    .collect::<Vec<_>>();
                times.sort();
                eprintln!("selected={size} indexed={indexed} median={:?}", times[5]);
            }
        }
    }

    fn library() -> Library {
        let mut library = Library::new();
        add(&mut library, SourceId::Music, "1", "Rock", "beta", "Zoo");
        add(&mut library, SourceId::Music, "2", "Jazz", "Alpha", "First");
        add(
            &mut library,
            SourceId::Music,
            "3",
            "Rock",
            "alpha",
            "Second",
        );
        add(&mut library, SourceId::Music, "4", "Rock", "beta", "Able");
        add(&mut library, SourceId::Music, "5", "Rock", "beta", "Able");
        add(
            &mut library,
            SourceId::Podcasts,
            "podcast",
            "Audio",
            "Network",
            "Show",
        );
        library
    }

    #[test]
    fn compact_index_fits_a_thousand_rows_in_a_64_kib_budget() {
        let mut library = Library::new();
        library.add_all((0..1024).map(|i| NewTrack {
            uri: format!("track-{i}"),
            source: SourceId::Music,
            ..NewTrack::default()
        }));
        let index = BrowseIndex::build(&library, SourceId::Music, 64 * 1024).unwrap();
        assert_eq!(index.source_len(), 1024);
        assert_eq!(index.storage_position(1023), Some(1023));
        assert_eq!(index.storage_position(1024), None);
    }

    #[test]
    fn indexed_intersections_preserve_columns_and_exact_stable_order() {
        let mut library = library();
        add(
            &mut library,
            SourceId::Music,
            "6",
            crate::UNCATEGORIZED,
            "Alpha",
            "second",
        );
        add(&mut library, SourceId::Music, "7", "Jazz", "alpha", "Able");
        add(&mut library, SourceId::Music, "8", "Jazz", "Été", "Able");
        assert!(BrowseIndex::build(&library, SourceId::Music, 1).is_none());
        for source in [SourceId::Music, SourceId::Podcasts, SourceId::Audiobooks] {
            let index = BrowseIndex::build(&library, source, usize::MAX).unwrap();
            let options = |a: &str, b: &str| {
                [
                    vec![],
                    vec![a.to_owned()],
                    vec!["stale".into()],
                    vec![b.into(), a.into(), b.into()],
                ]
            };
            for cats in options("Rock", "Jazz") {
                for arts in options("beta", "alpha") {
                    for albs in options("Able", "Second") {
                        let mut sel = Selection::default();
                        sel.select_cat(cats.clone());
                        sel.select_art(arts.clone());
                        sel.select_alb(albs);
                        for query in ["", "4", "absent"] {
                            let (columns, positions) =
                                index.project(&sel, |i| library.tracks()[i].name.contains(query));
                            assert_eq!(columns, facets(&library, source, &sel));
                            assert_eq!(
                                index.missing_facet(&sel),
                                columns.missing_facet(&sel),
                                "{sel:?}"
                            );
                            let (delta, delta_positions) = index
                                .project_delta(&sel, |i| library.tracks()[i].name.contains(query));
                            assert_eq!(delta_positions, positions);
                            assert!(delta.cats.is_empty());
                            assert_eq!(
                                delta.arts,
                                if cats.is_empty() {
                                    vec![]
                                } else {
                                    columns.arts
                                }
                            );
                            assert_eq!(
                                delta.albs,
                                if cats.is_empty() && arts.is_empty() {
                                    vec![]
                                } else {
                                    columns.albs
                                }
                            );
                            assert_eq!(
                                positions,
                                matching_positions(&library, source, &sel, |t| t
                                    .name
                                    .contains(query)),
                                "{sel:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn selection_transitions_reset_only_narrower_facets() {
        let mut selection = Selection::default();
        selection.select_cat(vec!["Rock".into()]);
        selection.select_art(vec!["Artist".into()]);
        selection.select_alb(vec!["Album".into()]);
        assert_eq!(selection.cat(), ["Rock"]);
        assert_eq!(selection.art(), ["Artist"]);
        assert_eq!(selection.alb(), ["Album"]);

        selection.select_art(vec![]);
        assert_eq!(selection.cat(), ["Rock"]);
        assert!(selection.art().is_empty());
        assert!(selection.alb().is_empty());

        selection.select_alb(vec!["Album".into()]);
        selection.select_cat(vec![]);
        assert!(selection.cat().is_empty());
        assert!(selection.art().is_empty());
        assert!(selection.alb().is_empty());
    }

    #[test]
    fn facets_use_only_broader_selections_and_the_requested_source() {
        let library = library();
        let mut selection = Selection::default();
        selection.select_cat(vec!["Rock".into()]);
        selection.select_art(vec!["beta".into()]);
        selection.select_alb(vec!["Zoo".into()]);

        assert_eq!(
            facets(&library, SourceId::Music, &selection),
            Facets {
                cats: vec!["Jazz".into(), "Rock".into()],
                arts: vec!["alpha".into(), "beta".into()],
                albs: vec!["Able".into(), "Zoo".into()],
            }
        );
    }

    #[test]
    fn uncategorized_category_is_pinned_first() {
        let mut library = library();
        add(
            &mut library,
            SourceId::Music,
            "uncategorized",
            "Uncategorized",
            "Artist",
            "Album",
        );

        assert_eq!(
            facets(&library, SourceId::Music, &Selection::default()).cats,
            ["Uncategorized", "Jazz", "Rock"]
        );
    }

    #[test]
    fn tracks_intersect_selections_and_sort_artist_album_then_insertion() {
        let library = library();
        let mut selection = Selection::default();
        selection.select_cat(vec!["Rock".into()]);

        let uris: Vec<_> = tracks(&library, SourceId::Music, &selection)
            .into_iter()
            .map(|track| track.uri.as_str())
            .collect();
        assert_eq!(uris, ["3", "4", "5", "1"]);

        selection.select_art(vec!["beta".into()]);
        selection.select_alb(vec!["Able".into()]);
        let uris: Vec<_> = tracks(&library, SourceId::Music, &selection)
            .into_iter()
            .map(|track| track.uri.as_str())
            .collect();
        assert_eq!(uris, ["4", "5"]);
    }

    #[test]
    fn multiple_categories_union_artist_facets_and_tracks() {
        let library = library();
        let mut selection = Selection::default();
        selection.select_cat(vec!["Rock".into(), "Jazz".into()]);

        assert_eq!(
            facets(&library, SourceId::Music, &selection).arts,
            ["Alpha", "alpha", "beta"]
        );
        let uris: Vec<_> = tracks(&library, SourceId::Music, &selection)
            .into_iter()
            .map(|track| track.uri.as_str())
            .collect();
        assert_eq!(uris, ["3", "4", "5", "1", "2"]);
    }

    #[test]
    fn most_specific_facet_preserves_selection_order() {
        let library = library();
        let mut selection = Selection::default();
        selection.select_cat(vec!["Rock".into()]);
        selection.select_art(vec!["beta".into(), "alpha".into()]);

        let uris = tracks(&library, SourceId::Music, &selection)
            .into_iter()
            .map(|track| track.uri.as_str())
            .collect::<Vec<_>>();
        assert_eq!(uris, ["4", "5", "1", "3"]);

        selection.select_alb(vec!["Zoo".into(), "Able".into()]);
        let uris = tracks(&library, SourceId::Music, &selection)
            .into_iter()
            .map(|track| track.uri.as_str())
            .collect::<Vec<_>>();
        assert_eq!(uris, ["1", "4", "5"]);
    }

    #[test]
    fn selecting_narrower_facets_keeps_broader_multi_values() {
        let mut selection = Selection::default();
        selection.select_cat(vec!["Jazz".into(), "Rock".into()]);
        selection.select_art(vec!["Alpha".into(), "beta".into()]);
        selection.select_alb(vec!["First".into(), "Zoo".into()]);

        assert_eq!(selection.cat(), ["Jazz", "Rock"]);
        assert_eq!(selection.art(), ["Alpha", "beta"]);
        assert_eq!(selection.alb(), ["First", "Zoo"]);
    }

    #[test]
    fn tracks_sort_by_disc_and_track_with_missing_disc_treated_as_one() {
        let mut library = Library::new();
        for (uri, disc_no, track_no) in [
            ("missing", None, None),
            ("d2t1", Some(2), Some(1)),
            ("d1t2", Some(1), Some(2)),
            ("d1t1", Some(1), Some(1)),
            ("implicit-d1t3", None, Some(3)),
        ] {
            library.add(NewTrack {
                uri: uri.into(),
                cat: "Rock".into(),
                art: "Artist".into(),
                alb: "Album".into(),
                name: uri.into(),
                track_no,
                disc_no,
                ..NewTrack::default()
            });
        }

        let uris: Vec<_> = tracks(&library, SourceId::Music, &Selection::default())
            .into_iter()
            .map(|track| track.uri.as_str())
            .collect();
        assert_eq!(uris, ["d1t1", "d1t2", "implicit-d1t3", "missing", "d2t1"]);
    }

    #[test]
    fn matching_positions_only_sorts_hits_in_selection_order() {
        let mut library = Library::new();
        for (uri, artist) in [
            ("first", "A"),
            ("miss", "A"),
            ("second", "A"),
            ("third", "B"),
            ("other", "C"),
        ] {
            add(&mut library, SourceId::Music, uri, "Rock", artist, "Album");
        }
        let mut selection = Selection::default();
        selection.select_art(vec!["B".into(), "A".into()]);
        SORT_KEY_CALLS.set(Some(0));
        let hits = matching_positions(&library, SourceId::Music, &selection, |track| {
            track.uri != "miss"
        });
        assert_eq!(SORT_KEY_CALLS.replace(None), Some(3));
        assert_eq!(
            hits.iter()
                .map(|&i| library.tracks()[i].uri.as_str())
                .collect::<Vec<_>>(),
            ["third", "first", "second"]
        );
    }

    #[test]
    fn tracks_compute_each_sort_key_once_and_keep_equal_keys_stable() {
        let mut library = Library::new();
        add(
            &mut library,
            SourceId::Music,
            "first",
            "Rock",
            "Alpha",
            "Album",
        );
        add(
            &mut library,
            SourceId::Music,
            "second",
            "Rock",
            "alpha",
            "Album",
        );

        SORT_KEY_CALLS.set(Some(0));
        let uris = tracks(&library, SourceId::Music, &Selection::default())
            .into_iter()
            .map(|track| track.uri.as_str())
            .collect::<Vec<_>>();
        let calls = SORT_KEY_CALLS.replace(None).unwrap();

        assert_eq!(calls, 2);
        assert_eq!(uris, ["first", "second"]);
    }
}
