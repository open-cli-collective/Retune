//! Version 1 recovery identity, independent of page layout and process addresses.
use super::{Library, TrackRecord};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Weak};

const BLOCK: usize = 128;

#[derive(Default)]
struct CachedBlock {
    pages: Vec<Weak<Vec<TrackRecord>>>,
    offset: usize,
    length: usize,
    digest: [u8; 32],
}

#[derive(Default)]
struct CachedHeader {
    decisions: Weak<super::TrackDecisions>,
    ratings: Weak<std::collections::BTreeMap<super::AlbumKey, super::Rating>>,
    next_id: u64,
    digest: [u8; 32],
}

/// A disposable optimization. Copy-on-write disassociates weak references on
/// every page mutation, even when the writer has the last strong reference.
#[derive(Default)]
pub struct LibraryFingerprint {
    header: CachedHeader,
    blocks: Vec<CachedBlock>,
}

impl LibraryFingerprint {
    pub fn digest(&mut self, library: &Library) -> Result<[u8; 32], serde_json::Error> {
        let mut root = Sha256::new();
        root.update(b"retune-library-v1");
        // Include all non-track state, including removed tracks, merge history,
        // next ID and album ratings. The ordinary wire format uses ordered maps.
        if self.header.next_id != library.next_id
            || !std::ptr::eq(
                self.header.decisions.as_ptr(),
                Arc::as_ptr(&library.decisions),
            )
            || !std::ptr::eq(
                self.header.ratings.as_ptr(),
                Arc::as_ptr(&library.album_ratings),
            )
        {
            let mut header = library.clone();
            header.tracks = Default::default();
            self.header = CachedHeader {
                decisions: Arc::downgrade(&library.decisions),
                ratings: Arc::downgrade(&library.album_ratings),
                next_id: library.next_id,
                digest: Sha256::digest(serde_json::to_vec(&header)?).into(),
            };
        }
        root.update(self.header.digest);
        let tracks = library.tracks();
        root.update((tracks.len() as u64).to_le_bytes());
        self.blocks
            .resize_with(tracks.len().div_ceil(BLOCK), CachedBlock::default);
        let mut bytes = Vec::new();
        for (i, block) in self.blocks.iter_mut().enumerate() {
            let start = i * BLOCK;
            let end = (start + BLOCK).min(tracks.len());
            let (pages, offset) = tracks.block_pages(start, end);
            let unchanged = block.offset == offset
                && block.length == end - start
                && block.pages.len() == pages.len()
                && block
                    .pages
                    .iter()
                    .zip(pages)
                    .all(|(old, current)| std::ptr::eq(old.as_ptr(), Arc::as_ptr(current)));
            if !unchanged {
                bytes.clear();
                let rows = (start..end).map(|i| &tracks[i]).collect::<Vec<_>>();
                serde_json::to_writer(&mut bytes, &rows)?;
                *block = CachedBlock {
                    pages: pages.iter().map(Arc::downgrade).collect(),
                    offset,
                    length: end - start,
                    digest: Sha256::digest(&bytes).into(),
                };
            }
            root.update(block.digest);
        }
        Ok(root.finalize().into())
    }
}

#[test]
fn stable_after_repacking_and_sensitive_to_unrelated_and_hidden_edits() {
    use super::{AlbumKey, NewTrack, Rating};
    let mut lib = Library::new();
    lib.add_all((0..600).map(|i| NewTrack {
        uri: i.to_string(),
        ..Default::default()
    }));
    let mut cache = LibraryFingerprint::default();
    let before = cache.digest(&lib).unwrap();
    assert!(lib.record_play("400", 3));
    assert_ne!(cache.digest(&lib).unwrap(), before);
    let removed = [lib.tracks()[1].id, lib.tracks()[175].id];
    lib.remove_tracks(&removed).unwrap();
    let sparse = cache.digest(&lib).unwrap();
    let mut added = lib.clone();
    added.next_id += 1;
    assert_ne!(cache.digest(&added).unwrap(), sparse);
    assert_eq!(cache.digest(&lib).unwrap(), sparse);
    let packed: Library = serde_json::from_slice(&serde_json::to_vec(&lib).unwrap()).unwrap();
    assert_eq!(
        sparse,
        LibraryFingerprint::default().digest(&packed).unwrap()
    );
    assert!(lib.record_play("1", 5));
    let hidden = cache.digest(&lib).unwrap();
    assert_ne!(hidden, sparse);
    lib.set_album_rating(AlbumKey::of(&lib.tracks()[0]), Rating::new(4));
    assert_ne!(cache.digest(&lib).unwrap(), hidden);
    assert_eq!(
        cache.digest(&lib).unwrap(),
        LibraryFingerprint::default().digest(&lib).unwrap()
    );
}
