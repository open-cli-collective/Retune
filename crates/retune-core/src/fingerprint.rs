//! Version 1 recovery identity, independent of page layout and process addresses.
use super::{Library, TrackRecord};
use sha2::{Digest, Sha256};
use std::io::{self, Write};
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
    digest: [u8; 32],
}

/// A disposable optimization. Copy-on-write disassociates weak references on
/// every page mutation, even when the writer has the last strong reference.
#[derive(Default)]
pub struct LibraryFingerprint {
    header: CachedHeader,
    blocks: Vec<CachedBlock>,
}

struct HeaderTail<W> {
    writer: W,
    first: bool,
}

impl<W: Write> Write for HeaderTail<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // BufWriter coalesces the fixed, short opening tokens. Fail the
        // temporary write if a future schema changes their representation.
        let tail = if self.first {
            self.first = false;
            bytes.strip_prefix(br#"{"tracks":[]"#).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "Unexpected library field order")
            })?
        } else {
            bytes
        };
        self.writer.write_all(tail)?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

impl LibraryFingerprint {
    /// Append the regular compact library JSON, collecting recovery hashes
    /// while each logical block is still in the serialization buffer.
    pub fn append_indexed_json(
        library: &Library,
        out: &mut impl std::io::Write,
        sha256: impl Fn(&[u8]) -> [u8; 32],
    ) -> Result<Vec<[u8; 32]>, serde_json::Error> {
        let mut header = library.clone();
        header.tracks = Default::default();
        const PREFIX: &[u8] = br#"{"tracks":"#;
        out.write_all(PREFIX).map_err(serde_json::Error::io)?;
        let mut bytes = Vec::new();
        let mut hashes = Vec::with_capacity(library.tracks.len().div_ceil(BLOCK));
        let mut rows = library.tracks.iter();
        let mut block = Vec::with_capacity(BLOCK);
        loop {
            block.clear();
            block.extend(rows.by_ref().take(BLOCK));
            if block.is_empty() {
                break;
            }
            bytes.clear();
            serde_json::to_writer(&mut bytes, &block)?;
            hashes.push(sha256(&bytes));
            // Emit a single flat sequence, retaining standalone array hashes.
            if hashes.len() > 1 {
                bytes[0] = b',';
            }
            bytes.pop();
            out.write_all(&bytes).map_err(serde_json::Error::io)?;
        }
        out.write_all(if hashes.is_empty() { b"[]" } else { b"]" })
            .map_err(serde_json::Error::io)?;
        // Serialize the remaining fields through the ordinary wire model.
        // Skip exactly the empty track sequence replaced above. Never build
        // an archive-sized buffer for removed recordings or merge history.
        let mut suffix = io::BufWriter::with_capacity(
            64 * 1024,
            HeaderTail {
                writer: out,
                first: true,
            },
        );
        serde_json::to_writer(&mut suffix, &header)?;
        suffix.flush().map_err(serde_json::Error::io)?;
        Ok(hashes)
    }

    /// Bind verified checkpoint hashes to the decoded pages *before* edits
    /// replay. Only a host that validated the exact bytes may supply hashes.
    pub fn from_verified_blocks(library: &Library, hashes: Vec<[u8; 32]>) -> Self {
        let tracks = library.tracks();
        if hashes.len() != tracks.len().div_ceil(BLOCK) {
            return Self::default();
        }
        let blocks = hashes
            .into_iter()
            .enumerate()
            .map(|(i, digest)| {
                let start = i * BLOCK;
                let end = (start + BLOCK).min(tracks.len());
                let (pages, offset) = tracks.block_pages(start, end);
                CachedBlock {
                    pages: pages.iter().map(Arc::downgrade).collect(),
                    offset,
                    length: end - start,
                    digest,
                }
            })
            .collect();
        Self {
            blocks,
            ..Default::default()
        }
    }

    pub fn digest(&mut self, library: &Library) -> Result<[u8; 32], serde_json::Error> {
        let mut root = Sha256::new();
        root.update(b"retune-library-v1");
        // The allocator is derived from surviving IDs on reload. Those IDs
        // are already covered by the track blocks and decisions. Normalize
        // this transient high-water mark after provider removals.
        if !std::ptr::eq(
            self.header.decisions.as_ptr(),
            Arc::as_ptr(&library.decisions),
        ) || !std::ptr::eq(
            self.header.ratings.as_ptr(),
            Arc::as_ptr(&library.album_ratings),
        ) {
            let mut header = library.clone();
            header.tracks = Default::default();
            header.next_id = 0;
            self.header = CachedHeader {
                decisions: Arc::downgrade(&library.decisions),
                ratings: Arc::downgrade(&library.album_ratings),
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
    assert_eq!(
        LibraryFingerprint::default().digest(&added).unwrap(),
        sparse
    );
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

#[test]
fn indexed_wire_matches_ordinary_serialization_and_replay_detaches_only_changed_pages() {
    for count in [0, 1, 127, 128, 129, 256, 513] {
        let mut lib = Library::new();
        lib.add_all((0..count).map(|i| super::NewTrack {
            uri: i.to_string(),
            name: "雪\n\"".into(),
            ..Default::default()
        }));
        if count > 500 {
            lib.remove_tracks(&[lib.tracks()[5].id]).unwrap();
        }
        let mut bytes = vec![0];
        let hashes =
            LibraryFingerprint::append_indexed_json(&lib, &mut bytes, |s| Sha256::digest(s).into())
                .unwrap();
        assert_eq!(bytes[1..], serde_json::to_vec(&lib).unwrap());
        let mut packed: Library = serde_json::from_slice(&bytes[1..]).unwrap();
        let mut cached = LibraryFingerprint::from_verified_blocks(&packed, hashes);
        let mut fresh = LibraryFingerprint::default();
        let expected = fresh.digest(&packed).unwrap();
        assert_eq!(cached.blocks.len(), fresh.blocks.len());
        for (a, b) in cached.blocks.iter().zip(&fresh.blocks) {
            assert_eq!(a.digest, b.digest);
        }
        assert_eq!(cached.digest(&packed).unwrap(), expected);
        if count > 0 {
            packed.record_play("0", 123);
            assert_eq!(
                cached.digest(&packed).unwrap(),
                LibraryFingerprint::default().digest(&packed).unwrap()
            );
        }
    }
}
