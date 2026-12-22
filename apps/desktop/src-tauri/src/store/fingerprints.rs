//! Optional checkpoint accelerator. The slot is deliberately outside the
//! binding. Replay invalidates weak block references for affected pages.
use base64::{engine::general_purpose::STANDARD_NO_PAD as BASE64, Engine};
use retune_core::{
    io::SCHEMA_VERSION,
    model::{Library, LibraryFingerprint},
};
use std::io::{self, Write};
// Use the desktop's existing hardware-dispatched SHA-256 implementation.
// The standalone model keeps its portable implementation for replay.
fn sha256(bytes: &[u8]) -> [u8; 32] {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .try_into()
        .expect("SHA-256 has 32 bytes")
}

const FIELD: &[u8] = br#","retune_blocks_v1":""#;
pub(super) const END: &[u8] = br#""}"#;
const MAX_INDEX: usize = 4 * 1024 * 1024;
const MIN_TRACKS: usize = 1024;

struct Checkpoint<W> {
    sink: W,
    remaining: u64,
    hash: ring::digest::Context,
}

impl<W: Write> Write for Checkpoint<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > self.remaining {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Library exceeds checkpoint size limit",
            ));
        }
        let n = self.sink.write(bytes)?;
        self.hash.update(&bytes[..n]);
        self.remaining -= n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.sink.flush()
    }
}

pub(super) fn write_checkpoint(
    library: &Library,
    generation: u64,
    limit: u64,
    sink: impl Write,
) -> io::Result<()> {
    let prefix = format!(r#"{{"retune_state":{generation},"version":{SCHEMA_VERSION},"library":"#);
    let mut sink = sink;
    if library.tracks().len() < MIN_TRACKS {
        // Small catalogs have no index. Avoid updating SHA for each JSON token.
        let mut out = prefix.into_bytes();
        serde_json::to_writer(&mut out, library)?;
        out.push(b'}');
        if out.len() as u64 > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Library exceeds checkpoint size limit",
            ));
        }
        return sink.write_all(&out);
    }
    let mut out = Checkpoint {
        sink,
        remaining: limit,
        hash: ring::digest::Context::new(&ring::digest::SHA256),
    };
    out.write_all(prefix.as_bytes())?;
    let hashes = encode_blocks(library, &mut out)?;
    let size = base64::encoded_len(hashes.len() * 32, false).unwrap();
    let overhead = FIELD.len() + size + 1 + 43 + END.len();
    if !hashes.is_empty() && size <= MAX_INDEX && overhead as u64 <= out.remaining {
        out.write_all(FIELD)?;
        out.write_all(BASE64.encode(hashes.as_flattened()).as_bytes())?;
        out.write_all(b".")?;
        let seal = out.hash.finish();
        out.sink
            .write_all(BASE64.encode(seal.as_ref()).as_bytes())?;
        return out.sink.write_all(END);
    }
    out.write_all(b"}")
}

// Limit each queued buffer even for unusually large tracks or archives. Overlap
// serialization with the checksum and file writes while keeping the queue
// small. Dropping the receiver unblocks the producer on any sink failure.
fn encode_blocks(library: &Library, out: &mut impl Write) -> io::Result<Vec<[u8; 32]>> {
    if library.tracks().len() < 16_384 {
        return Ok(LibraryFingerprint::append_indexed_json(
            library, out, sha256,
        )?);
    }
    struct Blocks(std::sync::mpsc::SyncSender<Vec<u8>>);
    impl Write for Blocks {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let n = bytes.len().min(64 * 1024);
            self.0
                .send(bytes[..n].to_vec())
                .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    std::thread::scope(|scope| {
        let (sender, receiver) = std::sync::mpsc::sync_channel(4);
        let Ok(task) = std::thread::Builder::new().spawn_scoped(scope, move || {
            LibraryFingerprint::append_indexed_json(library, &mut Blocks(sender), sha256)
        }) else {
            return Ok(LibraryFingerprint::append_indexed_json(
                library, out, sha256,
            )?);
        };
        for bytes in receiver {
            out.write_all(&bytes)?;
        }
        Ok(task
            .join()
            .map_err(|_| io::Error::other("Checkpoint encoder panicked"))??)
    })
}

#[cfg(test)]
fn encode(library: &Library, generation: u64, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    write_checkpoint(library, generation, limit, &mut bytes)?;
    Ok(bytes)
}

// Verify the complete emitted prefix including the index and its version.
// Unknown layouts and stale or malformed hints use ordinary lazy hashing.
pub(super) fn verified(bytes: &[u8]) -> Option<Vec<[u8; 32]>> {
    let payload = bytes.strip_suffix(END)?;
    let (prefix, seal) = payload.split_at_checked(payload.len().checked_sub(43)?)?;
    let field = prefix.strip_suffix(b".")?;
    let colon = field.iter().rposition(|&b| b == b':')?;
    let start = (colon + 2).checked_sub(FIELD.len())?;
    let encoded = field.get(start..)?.strip_prefix(FIELD)?;
    if encoded.len() > MAX_INDEX || BASE64.decode(seal).ok()? != sha256(prefix)[..] {
        return None;
    }
    let raw = BASE64.decode(encoded).ok()?;
    let (blocks, tail) = raw.as_chunks::<32>();
    tail.is_empty().then(|| blocks.to_vec())
}

#[test]
fn hints_are_optional_and_bound_to_the_entire_envelope() {
    let mut library = Library::new();
    library.add_all((0..1025).map(|i| retune_core::model::NewTrack {
        uri: i.to_string(),
        ..Default::default()
    }));
    assert!(encode(&library, 1, 0).is_err());
    let ordinary = encode(
        &library,
        1,
        serde_json::to_vec(&library).unwrap().len() as u64 + 100,
    )
    .unwrap();
    assert!(encode(&library, 1, ordinary.len() as u64 - 1).is_err());
    assert!(verified(&ordinary).is_none());
    let full = encode(&library, 1, u64::MAX).unwrap();
    assert_eq!(verified(&full).unwrap().len(), 9);
    assert_eq!(
        encode(&library, 1, full.len() as u64 - 1).unwrap(),
        ordinary
    );
    let mut copy = full.clone();
    for i in [17, full.len() / 2, full.len() - 50, full.len() - 8] {
        copy[i] ^= 1;
        assert!(verified(&copy).is_none());
        copy[i] ^= 1;
    }
    for cut in 0..full.len() {
        if full[..cut].ends_with(END) {
            assert!(verified(&full[..cut]).is_none());
        }
    }
}

#[test]
fn large_checkpoint_propagates_sink_failure_and_matches_serial_encoding() {
    let mut library = Library::new();
    library.add_all((0..20_000).map(|i| retune_core::model::NewTrack {
        uri: format!("track:{i}"),
        ..Default::default()
    }));
    let removed = library
        .tracks()
        .iter()
        .skip(16_384)
        .map(|r| r.id)
        .collect::<Vec<_>>();
    library.remove_tracks(&removed).unwrap();
    let error = write_checkpoint(&library, 1, 1024, io::sink()).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    let mut bytes = Vec::new();
    let blocks = encode_blocks(&library, &mut bytes).unwrap();
    #[derive(Default)]
    struct Limited(Vec<u8>);
    impl Write for Limited {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            assert!(
                bytes.len() <= 64 * 1024,
                "archive emitted in a single large write"
            );
            self.0.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut serial = Limited::default();
    let expected = LibraryFingerprint::append_indexed_json(&library, &mut serial, sha256).unwrap();
    assert_eq!(blocks, expected);
    assert_eq!(bytes, serial.0);
    assert_eq!(serial.0, serde_json::to_vec(&library).unwrap());
}

#[test]
#[ignore = "release process peak memory with RETUNE_CHECKPOINT_SINK=buffer or stream"]
fn audit_indexed_checkpoint_sink() {
    let mut library = Library::new();
    library.add_all((0..100_000).map(|i| retune_core::model::NewTrack {
        uri: format!("spotify:track:{i}"),
        name: format!("Track {i}"),
        art: "Artist".into(),
        alb: "Album".into(),
        ..Default::default()
    }));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.json");
    let kind = std::env::var("RETUNE_CHECKPOINT_SINK").unwrap();
    for _ in 0..3 {
        match kind.as_str() {
            "buffer" => crate::persistence::atomic_write(
                &path,
                &encode(&library, 1, u64::MAX).unwrap(),
                None,
            )
            .unwrap(),
            "stream" => crate::persistence::atomic_write_stream(&path, None, |file| {
                let mut sink = io::BufWriter::with_capacity(1024 * 1024, file);
                write_checkpoint(&library, 1, u64::MAX, &mut sink)?;
                sink.flush()
            })
            .unwrap(),
            _ => panic!("select buffer or stream"),
        }
    }
    eprintln!(
        "CHECKPOINT_SINK kind={kind} bytes={}",
        std::fs::metadata(path).unwrap().len()
    );
}
