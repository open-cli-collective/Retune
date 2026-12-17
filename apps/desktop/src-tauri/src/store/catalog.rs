//! A checkpoint selects one of two user-state slots. Only the selected slot
//! is live. The write gate serializes both kinds of commit.
use std::{
    fs::File,
    io::{self, Read},
    path::PathBuf,
};

use retune_core::{
    io::{import, SCHEMA_VERSION},
    model::{AlbumKey, Library, Rating, TrackId, TrackState},
};
use serde::{Deserialize, Serialize};

use super::{atomic_write, read_limited, FsOverlayStore, StoreResult, MAX_LIBRARY_BYTES};

const MAX_STATE_BYTES: u64 = 512 * 1024;
const PREFIX: &[u8] = br#"{"retune_state":"#;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub(crate) enum UserEdit {
    Track(usize, TrackState),
    Album(AlbumKey, Option<Rating>),
}

impl UserEdit {
    pub(crate) fn apply(&self, library: &mut Library) {
        match self {
            Self::Album(key, rating) => library.set_album_rating(key.clone(), *rating),
            Self::Track(position, state) => library
                .apply_track_state(*position, *state)
                .expect("edit prepared against the same catalog under the write gate"),
        }
    }

    pub(crate) fn candidate(&self, before: &Library) -> Library {
        let mut next = before.clone();
        self.apply(&mut next);
        next
    }
}

// Store a sorted array of fixed-length tuples. Every value (including nulls)
// is required. This compact encoding is private to the desktop state file.
#[derive(Serialize, Deserialize)]
struct Row(usize, TrackId, bool, Option<Rating>, u32, Option<u64>);

impl Row {
    fn new(position: usize, t: TrackState) -> Self {
        Self(
            position,
            t.id,
            t.enabled,
            t.rating,
            t.play_count,
            t.last_played_at,
        )
    }

    fn apply(self, library: &mut Library) -> io::Result<()> {
        let Self(position, id, enabled, rating, play_count, last_played_at) = self;
        library
            .apply_track_state(
                position,
                TrackState {
                    id,
                    enabled,
                    rating,
                    play_count,
                    last_played_at,
                },
            )
            .map_err(|e| invalid(e.to_string()))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    generation: u64,
    tracks: Vec<Row>,
    // A null rating clears an override in the checkpoint.
    #[serde(default)]
    albums: Vec<(AlbumKey, Option<Rating>)>,
}

// The generation is always the first field, so writes only read a fixed
// prefix. Full loads also validate it against the decoded JSON envelope.
fn header(bytes: &[u8]) -> io::Result<Option<u64>> {
    let Some(rest) = bytes.strip_prefix(PREFIX) else {
        return Ok(None);
    };
    let end = rest
        .iter()
        .position(|b| *b == b',')
        .ok_or_else(|| invalid("Incomplete catalog header"))?;
    Ok(Some(
        serde_json::from_slice(&rest[..end]).map_err(|_| invalid("Invalid catalog generation"))?,
    ))
}

impl FsOverlayStore {
    fn slot(&self, generation: u64) -> PathBuf {
        self.path
            .with_file_name(format!("library-state-{}.json", generation % 2))
    }

    fn generation(&self) -> io::Result<Option<u64>> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut bytes = Vec::with_capacity(64);
        file.take(64).read_to_end(&mut bytes)?;
        header(&bytes)
    }

    fn state(&self, generation: u64) -> StoreResult<State> {
        let bytes = read_limited(&self.slot(generation), MAX_STATE_BYTES)?;
        let state: State = serde_json::from_slice(&bytes)?;
        if state.generation != generation {
            return Err(invalid("User state belongs to a different catalog").into());
        }
        if state.tracks.windows(2).any(|rows| rows[0].0 >= rows[1].0) {
            return Err(invalid("Duplicate or unordered track state").into());
        }
        Ok(state)
    }

    pub(super) fn load_catalog(&self, bytes: &[u8]) -> StoreResult<Library> {
        #[derive(Deserialize)]
        struct Catalog {
            retune_state: Option<u64>,
            version: u32,
            library: Library,
        }
        if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
            return Ok(import(bytes)?);
        }
        let generation = header(bytes)?;
        let Ok(Catalog {
            retune_state,
            version: 1..=SCHEMA_VERSION,
            mut library,
        }) = serde_json::from_slice(bytes)
        else {
            if generation.is_some() {
                return Err(invalid("Invalid or unsupported library checkpoint").into());
            }
            return Ok(import(bytes)?);
        };
        if generation != retune_state {
            return Err(invalid("Unexpected catalog header").into());
        }
        if let Some(generation) = generation {
            let edits = self.state(generation)?;
            for (key, rating) in edits.albums {
                library.set_album_rating(key, rating);
            }
            for row in edits.tracks {
                row.apply(&mut library)?;
            }
        }
        Ok(library)
    }

    pub(super) fn checkpoint(&self, library: &Library) -> StoreResult<()> {
        #[derive(Serialize)]
        struct Catalog<'a> {
            retune_state: u64,
            version: u32,
            library: &'a Library,
        }
        let previous = self.generation()?;
        let generation = (rand::random::<u64>() & !1) | previous.map_or(0, |g| 1 - g % 2);
        let empty = serde_json::to_vec(&State {
            generation,
            tracks: Vec::new(),
            albums: Vec::new(),
        })?;
        let slot = self.slot(generation);
        // Sync the inactive slot while serializing the checkpoint. Joining
        // before the catalog write preserves the durable commit order.
        let bytes = std::thread::scope(|scope| -> StoreResult<_> {
            let write = std::thread::Builder::new()
                .spawn_scoped(scope, || atomic_write(&slot, &empty, None))?;
            let result = serde_json::to_vec(&Catalog {
                retune_state: generation,
                version: SCHEMA_VERSION,
                library,
            });
            write
                .join()
                .map_err(|_| io::Error::other("User state writer panicked"))??;
            Ok(result?)
        })?;
        if bytes.len() as u64 > MAX_LIBRARY_BYTES {
            return Err(invalid("Library exceeds checkpoint size limit").into());
        }
        atomic_write(&self.path, &bytes, None)?;
        if let Some(old) = previous {
            let _ = std::fs::remove_file(self.slot(old));
        }
        Ok(())
    }

    pub(super) fn persist_edit(&self, before: &Library, edit: &UserEdit) -> StoreResult<()> {
        let Some(generation) = self.generation()? else {
            return self.checkpoint(&edit.candidate(before));
        };
        let mut state = self.state(generation)?;
        match edit {
            UserEdit::Album(key, rating) => {
                if let Some((_, value)) = state.albums.iter_mut().find(|(k, _)| k == key) {
                    *value = *rating;
                } else {
                    state.albums.push((key.clone(), *rating));
                }
            }
            UserEdit::Track(position, track) => {
                let row = Row::new(*position, *track);
                match state.tracks.binary_search_by_key(position, |row| row.0) {
                    Ok(index) => state.tracks[index] = row,
                    Err(index) => state.tracks.insert(index, row),
                }
            }
        }
        let bytes = serde_json::to_vec(&state)?;
        if bytes.len() as u64 > MAX_STATE_BYTES {
            return self.checkpoint(&edit.candidate(before));
        }
        atomic_write(&self.slot(generation), &bytes, None)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fixture,
        library_state::LibraryState,
        persistence::{fail_next_atomic_write, FailureStage},
        store::OverlayStore,
    };
    use retune_core::io::export_json;
    use std::fs;

    #[test]
    fn out_of_order_edits_are_sorted_and_duplicates_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let library = fixture::library();
        store.save(&library).unwrap();
        let generation = store.generation().unwrap().unwrap();
        let owner = LibraryState::new(library, store.clone());
        for i in [2, 0, 1, 2] {
            let uri = owner.read_snapshot().tracks()[i].uri.clone();
            owner.record_play(&uri, 5).unwrap();
        }
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
        let mut state = store.state(generation).unwrap();
        assert_eq!(state.tracks.len(), 3);
        state.tracks[1].0 = 0;
        fs::write(store.slot(generation), serde_json::to_vec(&state).unwrap()).unwrap();
        assert!(store.load().is_err());
    }

    #[test]
    fn edits_larger_than_the_limit_roll_into_a_complete_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let library = fixture::library();
        let mut key = AlbumKey::of(&library.tracks()[0]);
        key.alb = "a".repeat(MAX_STATE_BYTES as usize);
        store.save(&library).unwrap();
        let generation = store.generation().unwrap();
        let owner = LibraryState::new(library, store.clone());
        owner.set_album_rating(key, Rating::new(4)).unwrap();
        assert_ne!(store.generation().unwrap(), generation);
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
    }

    #[test]
    fn album_clear_masks_checkpoint_and_survives_portable_export() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let mut library = fixture::library();
        let key = AlbumKey::of(&library.tracks()[0]);
        library.set_album_rating(key.clone(), Rating::new(3));
        store.save(&library).unwrap();
        let generation = store.generation().unwrap().unwrap();
        let owner = LibraryState::new(library, store.clone());
        owner.set_album_rating(key.clone(), Rating::new(5)).unwrap();
        owner.set_album_rating(key.clone(), None).unwrap();
        assert_eq!(
            store.state(generation).unwrap().albums,
            vec![(key.clone(), None)]
        );
        let reloaded = store.load().unwrap().unwrap();
        assert_eq!(reloaded.album_rating(&key), None);
        assert_eq!(import(&export_json(&reloaded)).unwrap(), owner.snapshot());
    }

    #[test]
    fn legacy_migration_and_interrupted_checkpoint_preserve_live_edits() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let mut library = fixture::library();
        let uri = library.tracks()[0].uri.clone();
        fs::write(&store.path, export_json(&library)).unwrap();
        let owner = LibraryState::new(store.load().unwrap().unwrap(), store.clone());
        assert_eq!(store.generation().unwrap(), None);
        for at in [7, 3] {
            let old = owner.read_snapshot();
            assert!(owner.record_play(&uri, at).unwrap());
            assert_eq!(*old, library);
            library.record_play(&uri, at);
            assert_eq!(store.load().unwrap().unwrap(), library);
        }
        let checkpoint = fs::read(&store.path).unwrap();
        assert_ne!(import(&checkpoint).unwrap(), library);
        let inactive = store.slot(store.generation().unwrap().unwrap() ^ 1);
        fail_next_atomic_write(&inactive, FailureStage::ParentSync);
        assert!(store.save(&Library::new()).is_err());
        assert_eq!(store.load().unwrap().unwrap(), library);
        fail_next_atomic_write(&store.path, FailureStage::Rename);
        assert!(store.save(&Library::new()).is_err());
        assert_eq!(store.load().unwrap().unwrap(), library);
        store.save(&Library::new()).unwrap();
        assert_eq!(store.load().unwrap().unwrap(), Library::new());
    }

    #[test]
    fn reconcile_sidecar_failures_and_reject_wrong_or_missing_state() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let mut library = fixture::library();
        let uri = library.tracks()[0].uri.clone();
        store.save(&library).unwrap();
        let owner = LibraryState::new(library.clone(), store.clone());
        let generation = store.generation().unwrap().unwrap();
        let slot = store.slot(generation);
        fail_next_atomic_write(&slot, FailureStage::Rename);
        assert!(owner.record_play(&uri, 5).is_err());
        assert_eq!(owner.snapshot(), library);
        fail_next_atomic_write(&slot, FailureStage::ParentSync);
        assert!(owner.record_play(&uri, 6).is_err());
        library.record_play(&uri, 6);
        assert_eq!(owner.snapshot(), library);
        assert_eq!(store.load().unwrap().unwrap(), library);
        let mut state = store.state(generation).unwrap();
        state.tracks[0].1 = library.tracks()[1].id;
        fs::write(&slot, serde_json::to_vec(&state).unwrap()).unwrap();
        assert!(store.load().is_err());
        state.tracks.clear();
        state.generation ^= 2;
        fs::write(&slot, serde_json::to_vec(&state).unwrap()).unwrap();
        assert!(store.load().is_err());
        fs::remove_file(slot).unwrap();
        assert!(store.load().is_err());
    }
}
