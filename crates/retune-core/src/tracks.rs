//! Dense storage in independently shared pages. Positions remain stable
//! until a structural edit, and serialization is still one flat sequence.
use super::TrackRecord;
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{SeqAccess, Visitor},
};
use std::{
    ops::{Index, IndexMut},
    sync::Arc,
};

const PAGE: usize = 128;
type Page = Arc<Vec<TrackRecord>>;

#[derive(Clone, Debug, Default)]
pub struct Tracks {
    pages: Vec<Page>,
    // Empty for packed catalogs. After deletions, locate each logical block
    // of 128 records without copying the untouched pages to fill gaps.
    layout: Option<Arc<Layout>>,
}

#[derive(Debug, Default, Clone)]
struct Layout {
    starts: Vec<usize>,
    blocks: Vec<usize>,
}

impl PartialEq for Tracks {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl Tracks {
    pub fn len(&self) -> usize {
        self.pages.last().map_or(0, |last| {
            let i = self.pages.len() - 1;
            self.layout
                .as_ref()
                .map_or(i * PAGE, |layout| layout.starts[i])
                + last.len()
        })
    }

    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    pub fn first(&self) -> Option<&TrackRecord> {
        self.get(0)
    }

    pub fn get(&self, i: usize) -> Option<&TrackRecord> {
        let (page, slot) = self.locate(i)?;
        self.pages.get(page)?.get(slot)
    }

    fn locate(&self, i: usize) -> Option<(usize, usize)> {
        let Some(layout) = &self.layout else {
            return Some((i / PAGE, i % PAGE));
        };
        let mut page = *layout.blocks.get(i / PAGE)?;
        while layout.starts.get(page + 1).is_some_and(|&start| start <= i) {
            page += 1;
        }
        Some((page, i - layout.starts[page]))
    }

    // Fingerprint blocks have fixed logical boundaries even after sparse
    // deletions. Only borrow page identities, never retain a catalog.
    pub(super) fn block_pages(&self, start: usize, end: usize) -> (&[Page], usize) {
        let (first, offset) = self.locate(start).unwrap();
        let (last, _) = self.locate(end - 1).unwrap();
        (&self.pages[first..=last], offset)
    }

    pub fn iter(&self) -> <&Self as IntoIterator>::IntoIter {
        self.into_iter()
    }

    pub(super) fn get_mut(&mut self, i: usize) -> Option<&mut TrackRecord> {
        let (page, slot) = self.locate(i)?;
        Arc::make_mut(self.pages.get_mut(page)?).get_mut(slot)
    }

    pub(super) fn push(&mut self, track: TrackRecord) {
        let new_page = self.pages.last().is_none_or(|p| p.len() == PAGE);
        let len = self.len();
        if let Some(layout) = &mut self.layout {
            let layout = Arc::make_mut(layout);
            if new_page {
                layout.starts.push(len);
            }
            if len.is_multiple_of(PAGE) {
                layout.blocks.push(layout.starts.len() - 1);
            }
        }
        if new_page {
            self.pages.push(Arc::new(Vec::with_capacity(PAGE)));
        }
        Arc::make_mut(self.pages.last_mut().unwrap()).push(track);
    }

    pub(super) fn into_records(self) -> impl Iterator<Item = TrackRecord> {
        self.pages.into_iter().flat_map(Arc::unwrap_or_clone)
    }

    pub(super) fn retain(&mut self, keep: impl Fn(&TrackRecord) -> bool) {
        let mut changed = false;
        self.pages.retain_mut(|page| {
            let Some(first) = page.iter().position(|record| !keep(record)) else {
                return true;
            };
            changed = true;
            let mut i = 0;
            Arc::make_mut(page).retain(|record| {
                let retain = i < first || (i > first && keep(record));
                i += 1;
                retain
            });
            !page.is_empty()
        });
        if changed {
            self.rebuild_layout();
        }
    }

    /// Positions are distinct and refer to the pre-edit catalog. Extract in
    /// storage order, matching the archive order of a full partition.
    pub(super) fn extract(&mut self, mut positions: Vec<usize>) -> Vec<TrackRecord> {
        positions.sort_unstable();
        let mut removed = Vec::with_capacity(positions.len());
        let mut pending = positions.into_iter().peekable();
        let mut offset = 0;
        self.pages.retain_mut(|page| {
            let mut position = offset;
            offset += page.len();
            if pending.peek().is_some_and(|&i| i < offset) {
                removed.extend(Arc::make_mut(page).extract_if(.., |_| {
                    let take = pending.next_if_eq(&position).is_some();
                    position += 1;
                    take
                }));
            }
            !page.is_empty()
        });
        debug_assert!(pending.next().is_none());
        self.rebuild_layout();
        removed
    }

    fn rebuild_layout(&mut self) {
        let mut layout = Layout::default();
        let mut start = 0;
        for (i, page) in self.pages.iter().enumerate() {
            layout.starts.push(start);
            start += page.len();
            if layout.blocks.len() * PAGE < start {
                layout.blocks.push(i);
            }
        }
        self.layout = layout
            .starts
            .last()
            .is_some_and(|&s| s != (layout.starts.len() - 1) * PAGE)
            .then(|| Arc::new(layout));
    }
}

impl Index<usize> for Tracks {
    type Output = TrackRecord;
    fn index(&self, i: usize) -> &TrackRecord {
        self.get(i).expect("track index out of range")
    }
}

impl IndexMut<usize> for Tracks {
    fn index_mut(&mut self, i: usize) -> &mut TrackRecord {
        self.get_mut(i).expect("track index out of range")
    }
}

impl<'a> IntoIterator for &'a Tracks {
    type Item = &'a TrackRecord;
    type IntoIter = std::iter::FlatMap<
        std::slice::Iter<'a, Page>,
        &'a [TrackRecord],
        fn(&'a Page) -> &'a [TrackRecord],
    >;
    fn into_iter(self) -> Self::IntoIter {
        self.pages.iter().flat_map(|page| page.as_slice())
    }
}

impl FromIterator<TrackRecord> for Tracks {
    fn from_iter<T: IntoIterator<Item = TrackRecord>>(records: T) -> Self {
        let mut tracks = Self::default();
        tracks.extend(records);
        tracks
    }
}

impl Extend<TrackRecord> for Tracks {
    fn extend<T: IntoIterator<Item = TrackRecord>>(&mut self, records: T) {
        for record in records {
            self.push(record);
        }
    }
}

impl Serialize for Tracks {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self)
    }
}

// Decode directly into the final pages. In particular, don't keep a flat
// vector of the entire catalog alive while allocating its paged copy.
impl<'de> Deserialize<'de> for Tracks {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Pages;
        impl<'de> Visitor<'de> for Pages {
            type Value = Tracks;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a sequence of tracks")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Tracks, A::Error> {
                let mut tracks = Tracks::default();
                let mut labels = std::collections::HashSet::new();
                while let Some(mut track) = seq.next_element::<TrackRecord>()? {
                    track.share_classification(&mut labels);
                    tracks.push(track);
                }
                Ok(tracks)
            }
        }
        deserializer.deserialize_seq(Pages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Library,
        io::{export_json, import},
        model::NewTrack,
    };

    #[test]
    fn pruning_discards_whole_pages_and_shares_survivors() {
        let mut library = Library::new();
        library.add_all((0..(10 * PAGE)).map(|i| NewTrack {
            uri: format!("song:{i}"),
            ..Default::default()
        }));
        let original = library.clone();
        let removed = original
            .tracks()
            .iter()
            .skip(PAGE)
            .take(9 * PAGE - 1)
            .map(|t| t.uri.clone())
            .collect::<Vec<_>>();
        assert_eq!(library.remove_uris(&removed), removed.len());
        assert_eq!(library.tracks().len(), PAGE + 1);
        assert!(Arc::ptr_eq(
            &original.tracks().pages[0],
            &library.tracks().pages[0]
        ));
        assert_eq!(library.tracks()[PAGE], original.tracks()[10 * PAGE - 1]);
        assert_eq!(original.tracks().len(), 10 * PAGE);
        assert!(library.removed_tracks().is_empty());
    }

    #[test]
    fn sparse_pages_keep_storage_order_and_share_unmodified_records() {
        let mut library = Library::new();
        library.add_all((0..PAGE * 6).map(|i| NewTrack {
            uri: format!("song:{i}"),
            ..Default::default()
        }));
        let original = library.clone();
        let ids = original
            .tracks()
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                *i == 0 || (*i >= PAGE && *i < PAGE * 2) || (*i >= PAGE * 3 && !i.is_multiple_of(5))
            })
            .map(|(_, t)| t.id)
            .collect::<Vec<_>>();
        library.remove_tracks(&ids).unwrap();
        assert!(Arc::ptr_eq(
            &original.tracks().pages[2],
            &library.tracks().pages[1]
        ));
        for round in 0..3 {
            let tracks = library.tracks();
            let expected = tracks.iter().map(|t| t.id).collect::<Vec<_>>();
            assert_eq!(tracks.len(), expected.len());
            for (i, id) in expected.iter().enumerate() {
                assert_eq!(tracks[i].id, *id);
            }
            assert_eq!(
                library.active_positions(&expected).unwrap(),
                (0..expected.len()).collect::<Vec<_>>()
            );
            assert!(tracks.get(expected.len()).is_none());
            assert!(tracks.get(usize::MAX).is_none());
            assert_eq!(import(&export_json(&library)).unwrap(), library);
            library
                .remove_tracks(&[expected[5], expected[2], expected[5]])
                .unwrap();
            library.add_all((0..PAGE * 2).map(|i| NewTrack {
                uri: format!("extra:{round}:{i}"),
                ..Default::default()
            }));
        }
    }

    #[test]
    fn editing_across_page_boundaries_preserves_older_snapshots_and_wire_order() {
        let mut live = Library::new();
        live.add_all((0..2 * PAGE + 1).map(|i| NewTrack {
            uri: format!("song:{i}"),
            ..NewTrack::default()
        }));
        let old = live.clone();
        let id = old.tracks()[PAGE].id;
        live.set_track_enabled(id, false).unwrap();
        assert!(old.tracks()[PAGE].enabled);
        assert!(!live.tracks()[PAGE].enabled);
        for i in [0, 2] {
            assert!(Arc::ptr_eq(&old.tracks().pages[i], &live.tracks().pages[i]));
        }
        assert!(!Arc::ptr_eq(
            &old.tracks().pages[1],
            &live.tracks().pages[1]
        ));
        live.remove_tracks(&[old.tracks()[PAGE - 1].id]).unwrap();
        assert_eq!(live.tracks()[PAGE - 1].id, id);
        assert_eq!(live.tracks().len(), 2 * PAGE);
        assert_eq!(live.tracks().iter().count(), 2 * PAGE);
        assert_eq!(old.tracks().len(), 2 * PAGE + 1);
        assert_eq!(import(&export_json(&live)).unwrap(), live);
    }
}
