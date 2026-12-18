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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tracks {
    pages: Vec<Page>,
}

impl Tracks {
    pub fn len(&self) -> usize {
        self.pages
            .last()
            .map_or(0, |last| (self.pages.len() - 1) * PAGE + last.len())
    }

    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }

    pub fn first(&self) -> Option<&TrackRecord> {
        self.get(0)
    }

    pub fn get(&self, i: usize) -> Option<&TrackRecord> {
        self.pages.get(i / PAGE)?.get(i % PAGE)
    }

    pub fn iter(&self) -> <&Self as IntoIterator>::IntoIter {
        self.into_iter()
    }

    pub(super) fn get_mut(&mut self, i: usize) -> Option<&mut TrackRecord> {
        Arc::make_mut(self.pages.get_mut(i / PAGE)?).get_mut(i % PAGE)
    }

    pub(super) fn push(&mut self, track: TrackRecord) {
        if self.pages.last().is_none_or(|p| p.len() == PAGE) {
            self.pages.push(Arc::new(Vec::with_capacity(PAGE)));
        }
        Arc::make_mut(self.pages.last_mut().unwrap()).push(track);
    }

    pub(super) fn into_records(self) -> impl Iterator<Item = TrackRecord> {
        self.pages.into_iter().flat_map(Arc::unwrap_or_clone)
    }

    pub(super) fn retain(&mut self, keep: impl Fn(&TrackRecord) -> bool) {
        *self = std::mem::take(self).into_records().filter(keep).collect();
    }
}

impl Index<usize> for Tracks {
    type Output = TrackRecord;
    fn index(&self, i: usize) -> &TrackRecord {
        &self.pages[i / PAGE][i % PAGE]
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
