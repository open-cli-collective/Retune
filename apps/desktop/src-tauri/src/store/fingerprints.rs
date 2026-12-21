//! Optional checkpoint accelerator. The slot is deliberately outside the
//! binding. Replay invalidates weak block references for affected pages.
use base64::{engine::general_purpose::STANDARD_NO_PAD as BASE64, Engine};
use retune_core::{
    io::SCHEMA_VERSION,
    model::{Library, LibraryFingerprint},
};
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

pub(super) fn encode(
    library: &Library,
    generation: u64,
    limit: u64,
) -> serde_json::Result<Vec<u8>> {
    let mut out = format!(r#"{{"retune_state":{generation},"version":{SCHEMA_VERSION},"library":"#)
        .into_bytes();
    if library.tracks().len() < MIN_TRACKS {
        serde_json::to_writer(&mut out, library)?;
    } else {
        let hashes = LibraryFingerprint::append_indexed_json(library, &mut out, sha256)?;
        let size = base64::encoded_len(hashes.len() * 32, false).unwrap();
        let overhead = FIELD.len() + size + 1 + 43 + END.len();
        if !hashes.is_empty() && size <= MAX_INDEX && (out.len() + overhead) as u64 <= limit {
            out.extend_from_slice(FIELD);
            out.extend_from_slice(BASE64.encode(hashes.as_flattened()).as_bytes());
            out.push(b'.');
            let seal = sha256(&out);
            out.extend_from_slice(BASE64.encode(seal).as_bytes());
            out.extend_from_slice(END);
            return Ok(out);
        }
    }
    out.push(b'}');
    Ok(out)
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
    if raw.len() % 32 != 0 {
        return None;
    }
    Some(
        raw.chunks_exact(32)
            .map(|block| block.try_into().unwrap())
            .collect(),
    )
}

#[test]
fn hints_are_optional_and_bound_to_the_entire_envelope() {
    let mut library = Library::new();
    library.add_all((0..1025).map(|i| retune_core::model::NewTrack {
        uri: i.to_string(),
        ..Default::default()
    }));
    let ordinary = encode(&library, 1, 0).unwrap();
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
