//! A checkpoint selects one of two user-state slots. Only the selected slot
//! is live. The write gate serializes both kinds of commit.
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    path::PathBuf,
    sync::atomic::Ordering,
};

pub use crate::library::UserEdit;
use crate::track_edits::{GetInfoEdit, GetInfoTargets, StructuralEdit};
use retune_core::{
    io::{import, SCHEMA_VERSION},
    model::{AlbumKey, Library, Rating, TrackId, TrackState},
};
use serde::{Deserialize, Serialize};

use super::{atomic_write, FsOverlayStore, StoreResult};
use crate::durable_file::read_limited;

const MAX_STATE_BYTES: u64 = 512 * 1024;
const PREFIX: &[u8] = br#"{"retune_state":"#;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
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

// Bound the replay work independently of the size of the compacted state.
const MAX_JOURNAL: usize = 32 * 1024;
// A short removal can require a scan of a large, sparse catalog on replay.
const MAX_STRUCTURAL: usize = 64;
const MAX_METADATA_ROWS: usize = 20_000;
const MAX_EXPANDED: u64 = 256 * 1024;

#[derive(Serialize, Deserialize)]
enum Entry {
    History(retune_core::model::PlayBatch),
    Structural(Box<StructuralEdit>),
    Track(Row),
    Album(AlbumKey, Option<Rating>),
}

impl Entry {
    fn metadata(&self) -> Option<(&GetInfoTargets, &GetInfoEdit)> {
        let Self::Structural(record) = self else {
            return None;
        };
        match record.as_ref() {
            StructuralEdit::Metadata(targets, edit) => Some((targets, edit)),
            _ => None,
        }
    }

    fn metadata_rows(&self) -> usize {
        self.metadata().map_or(0, |(targets, _)| targets.count())
    }

    fn exceeds_text_limit(&self) -> StoreResult<bool> {
        if let Some((targets, patch)) = self.metadata() {
            // Bound new text even when a short range expands to thousands of rows.
            // A genre override moves the previous genre to orig_cat. A rating
            // uses no more space than the existing null or single digit.
            let text = [&patch.name, &patch.art, &patch.alb, &patch.cat]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
            return Ok(
                serde_json::to_vec(&text)?.len() as u64 * targets.count() as u64 > MAX_EXPANDED,
            );
        }
        Ok(false)
    }

    fn replay(self, library: &mut Library) -> StoreResult<()> {
        match self {
            Self::Album(key, rating) => library.set_album_rating(key, rating),
            Self::Track(row) => row.apply(library)?,
            Self::History(batch) => batch.replay(library).map_err(invalid)?,
            Self::Structural(edit) => edit
                .replay(library)
                .map_err(|error| invalid(error.message))?,
        }
        Ok(())
    }

    fn merge(self, state: &mut State) {
        match self {
            Self::History(_) | Self::Structural(_) => {
                unreachable!("position-sensitive records require ordered replay")
            }
            Self::Album(key, rating) => {
                if let Some((_, value)) = state.albums.iter_mut().find(|(k, _)| *k == key) {
                    *value = rating;
                } else {
                    state.albums.push((key, rating));
                }
            }
            Self::Track(row) => match state.tracks.binary_search_by_key(&row.0, |r| r.0) {
                Ok(index) => state.tracks[index] = row,
                Err(index) => state.tracks.insert(index, row),
            },
        }
    }
}

// Bind each record to its checkpoint and byte offset. A newline commits the
// frame. JSON escapes embedded newlines, including those in album names.
pub(super) fn checksum(generation: u64, offset: usize, data: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(&generation.to_le_bytes());
    crc.update(&(offset as u64).to_le_bytes());
    crc.update(data);
    crc.sum()
}

struct Journal {
    state: State,
    // Once storage positions change, no subsequent edit can be folded into
    // the original position map, even if that edit is an ordinary play.
    ordered: Vec<Entry>,
    structural: usize,
    metadata_rows: usize,
    size: usize,
    journal_size: usize,
    incomplete: bool,
}

impl Journal {
    fn decode(bytes: &[u8], generation: u64) -> StoreResult<Self> {
        let mut lines = bytes.split_inclusive(|b| *b == b'\n');
        let base = lines.next().unwrap_or_default();
        let mut state: State = serde_json::from_slice(base)?;
        if state.generation != generation {
            return Err(invalid("User state belongs to a different catalog").into());
        }
        if state.tracks.windows(2).any(|rows| rows[0].0 >= rows[1].0) {
            return Err(invalid("Duplicate or unordered track state").into());
        }
        let mut albums = std::collections::BTreeSet::new();
        if state.albums.iter().any(|(key, _)| !albums.insert(key)) {
            return Err(invalid("Duplicate album state").into());
        }
        let journal_size = bytes.len() - base.len();
        if journal_size > MAX_JOURNAL {
            return Err(invalid("User-state journal exceeds its limit").into());
        }
        let mut ordered = Vec::new();
        let mut structural = 0;
        let mut metadata_rows = 0;
        let mut offset = base.len();
        for line in lines {
            let Some(frame) = line.strip_suffix(b"\n") else {
                // A short final write never replaces the prior committed value.
                break;
            };
            let Some((tag, payload)) = frame.split_at_checked(8) else {
                return Err(invalid("Truncated user-state record").into());
            };
            let expected = format!("{:08x}", checksum(generation, offset, payload));
            if tag != expected.as_bytes() {
                return Err(invalid("Invalid user-state record checksum").into());
            }
            let entry = serde_json::from_slice::<Entry>(payload)?;
            if matches!(entry, Entry::Structural(_)) {
                metadata_rows += entry.metadata_rows();
                if metadata_rows > MAX_METADATA_ROWS || entry.exceeds_text_limit()? {
                    return Err(invalid("Get Info journal limit exceeded").into());
                }
                structural += 1;
                if structural > MAX_STRUCTURAL {
                    return Err(invalid("Too many structural records").into());
                }
            }
            if ordered.is_empty() && !matches!(entry, Entry::Structural(_) | Entry::History(_)) {
                entry.merge(&mut state);
            } else {
                ordered.push(entry);
            }
            offset += line.len();
        }
        Ok(Self {
            state,
            ordered,
            structural,
            metadata_rows,
            size: bytes.len(),
            journal_size,
            incomplete: offset != bytes.len() || !base.ends_with(b"\n"),
        })
    }
}

fn encode_base(state: &State) -> StoreResult<Vec<u8>> {
    let mut bytes = serde_json::to_vec(state)?;
    bytes.push(b'\n');
    Ok(bytes)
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
    // A failed rename barrier can leave a visible replacement. Reconciliation
    // may publish it, but the next append must first make its name durable.
    // The write gate serializes replacements and appends across store clones.
    fn replace_active(&self, path: &std::path::Path, bytes: &[u8]) -> StoreResult<()> {
        self.directory_synced.store(false, Ordering::Relaxed);
        atomic_write(path, bytes, None)?;
        self.directory_synced.store(true, Ordering::Relaxed);
        Ok(())
    }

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

    fn journal(&self, generation: u64) -> StoreResult<Journal> {
        let bytes = read_limited(&self.slot(generation), MAX_STATE_BYTES)?;
        Journal::decode(&bytes, generation)
    }

    #[cfg(test)]
    fn state(&self, generation: u64) -> StoreResult<State> {
        Ok(self.journal(generation)?.state)
    }

    pub(super) fn load_catalog(
        &self,
        bytes: &[u8],
        seed: Option<&mut retune_core::model::LibraryFingerprint>,
    ) -> StoreResult<Library> {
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
        let (decoded, blocks) = if seed.is_some()
            && generation.is_some()
            && bytes.ends_with(super::fingerprints::END)
        {
            std::thread::scope(|scope| {
                let check = std::thread::Builder::new()
                    .spawn_scoped(scope, || super::fingerprints::verified(bytes))
                    .ok();
                let decoded = serde_json::from_slice(bytes);
                (decoded, check.and_then(|task| task.join().ok()).flatten())
            })
        } else {
            (serde_json::from_slice(bytes), None)
        };
        let Ok(Catalog {
            retune_state,
            version: 1..=SCHEMA_VERSION,
            mut library,
        }) = decoded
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
            if let (Some(cache), Some(hashes)) = (seed, blocks) {
                *cache =
                    retune_core::model::LibraryFingerprint::from_verified_blocks(&library, hashes);
            }
            let Journal {
                state: edits,
                ordered,
                ..
            } = self.journal(generation)?;
            for (key, rating) in edits.albums {
                library.set_album_rating(key, rating);
            }
            for row in edits.tracks {
                row.apply(&mut library)?;
            }
            for entry in ordered {
                entry.replay(&mut library)?;
            }
        }
        Ok(library)
    }

    /// Called under the library writer gate. A full save replaces the file,
    /// so its age naturally resets on sync, restore and journal rollover.
    pub(super) fn consolidate(&self, minimum_age: std::time::Duration) -> StoreResult<()> {
        if !minimum_age.is_zero() {
            let modified = self.path.metadata()?.modified()?;
            if modified.elapsed().unwrap_or_default() < minimum_age {
                return Ok(());
            }
        }
        let Some(generation) = self.generation()? else {
            return Ok(());
        };
        let journal = self.journal(generation)?;
        // Compaction can leave only a base snapshot and no appended frames.
        if journal.state.tracks.is_empty()
            && journal.state.albums.is_empty()
            && journal.ordered.is_empty()
        {
            return Ok(());
        }
        // Rebuild solely from validated durable data. Even an unpublished or
        // stale in-memory view must never become a maintenance checkpoint.
        let library = self
            .load_with_fingerprints(None)?
            .ok_or_else(|| invalid("Missing library checkpoint"))?;
        super::OverlayStore::save(self, &library)
    }

    pub(super) fn checkpoint(&self, library: &Library) -> StoreResult<()> {
        let previous = self.generation()?;
        let generation = (rand::random::<u64>() & !1) | previous.map_or(0, |g| 1 - g % 2);
        let empty = encode_base(&State {
            generation,
            tracks: Vec::new(),
            albums: Vec::new(),
        })?;
        let slot = self.slot(generation);
        // Only the temporary catalog may overlap the inactive slot write.
        // The slot must be durable before the catalog can be renamed.
        self.directory_synced.store(false, Ordering::Relaxed);
        std::thread::scope(|scope| -> io::Result<()> {
            let write = std::thread::Builder::new()
                .spawn_scoped(scope, || atomic_write(&slot, &empty, None))?;
            crate::durable_file::atomic_write_stream(&self.path, None, |file| {
                let mut sink = io::BufWriter::with_capacity(
                    library
                        .tracks()
                        .len()
                        .saturating_mul(192)
                        .clamp(8192, 1024 * 1024),
                    file,
                );
                super::fingerprints::write_checkpoint(library, generation, &mut sink)?;
                sink.flush()?;
                write
                    .join()
                    .map_err(|_| io::Error::other("User state writer panicked"))?
            })
        })?;
        self.directory_synced.store(true, Ordering::Relaxed);
        if let Some(old) = previous {
            let _ = std::fs::remove_file(self.slot(old));
        }
        Ok(())
    }

    pub(super) fn persist_edit(&self, before: &Library, edit: &UserEdit) -> StoreResult<()> {
        let entry = match edit {
            UserEdit::Track(position, track) => Entry::Track(Row::new(*position, *track)),
            UserEdit::Album(key, rating) => Entry::Album(key.clone(), *rating),
        };
        self.persist_entry(entry, || self.checkpoint(&edit.candidate(before)))
    }

    pub(super) fn persist_history(
        &self,
        next: &Library,
        batch: &retune_core::model::PlayBatch,
    ) -> StoreResult<()> {
        self.persist_entry(Entry::History(batch.clone()), || self.checkpoint(next))
    }

    pub(super) fn persist_structural(
        &self,
        next: &Library,
        edit: &StructuralEdit,
    ) -> StoreResult<()> {
        self.persist_entry(Entry::Structural(Box::new(edit.clone())), || {
            self.checkpoint(next)
        })
    }

    fn persist_entry(
        &self,
        entry: Entry,
        checkpoint: impl FnOnce() -> StoreResult<()>,
    ) -> StoreResult<()> {
        let Some(generation) = self.generation()? else {
            return checkpoint();
        };
        if entry.metadata_rows() > 0 && entry.exceeds_text_limit()? {
            return checkpoint();
        }
        let mut journal = self.journal(generation)?;
        let payload = serde_json::to_vec(&entry)?;
        let size = payload.len() + 9;
        let path = self.slot(generation);
        // Legacy bases lack a newline. Repair torn tails and compact full
        // journals by switching atomically, never truncating the live file.
        if journal.incomplete
            || journal.metadata_rows + entry.metadata_rows() > MAX_METADATA_ROWS
            || (matches!(entry, Entry::Structural(_)) && journal.structural >= MAX_STRUCTURAL)
            || journal.journal_size + size > MAX_JOURNAL
            || (journal.size + size) as u64 > MAX_STATE_BYTES
        {
            // A full checkpoint is the only safe compaction across position changes.
            if !journal.ordered.is_empty()
                || matches!(entry, Entry::Structural(_) | Entry::History(_))
            {
                return checkpoint();
            }
            entry.merge(&mut journal.state);
            let bytes = encode_base(&journal.state)?;
            if bytes.len() as u64 > MAX_STATE_BYTES {
                return checkpoint();
            }
            return self.replace_active(&path, &bytes);
        }
        let mut frame =
            format!("{:08x}", checksum(generation, journal.size, &payload)).into_bytes();
        frame.extend_from_slice(&payload);
        frame.push(b'\n');
        // Also guard the first append after restart in case the previous
        // process exited between a rename and the directory barrier.
        if !self.directory_synced.load(Ordering::Relaxed) {
            #[cfg(test)]
            crate::durable_file::check_append_failure(
                &path,
                crate::durable_file::FailureStage::ParentSync,
            )?;
            crate::durable_file::sync_parent(&path)?;
            self.directory_synced.store(true, Ordering::Relaxed);
        }
        let mut file = OpenOptions::new().append(true).open(&path)?;
        #[cfg(test)]
        crate::durable_file::check_append_failure(&path, crate::durable_file::FailureStage::Write)?;
        file.write_all(&frame)?;
        #[cfg(test)]
        crate::durable_file::check_append_failure(&path, crate::durable_file::FailureStage::Sync)?;
        file.sync_all()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        durable_file::{fail_next_atomic_write, FailureStage},
        fixture,
        store::{LibraryState, OverlayStore},
    };
    use retune_core::io::export_json;
    use std::fs;

    #[test]
    fn maintenance_observes_age_and_commits_the_durable_journal_only_once() {
        use std::time::{Duration, SystemTime};
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let library = fixture::library();
        let uri = library.tracks()[0].uri.clone();
        store.save(&library).unwrap();
        let before = fs::read(&store.path).unwrap();
        let initial = store.generation().unwrap().unwrap();
        let owner = LibraryState::new(library.clone(), store.clone());
        owner.record_play(&uri, 1).unwrap();
        let day = Duration::from_secs(86400);
        owner.checkpoint_if_idle(day).unwrap();
        assert_eq!(fs::read(&store.path).unwrap(), before);
        OpenOptions::new()
            .write(true)
            .open(&store.path)
            .unwrap()
            .set_modified(SystemTime::now() - day - Duration::from_secs(60))
            .unwrap();

        let active = owner.begin_transaction().unwrap();
        owner.checkpoint_if_idle(day).unwrap();
        assert_eq!(fs::read(&store.path).unwrap(), before);
        drop(active);

        fail_next_atomic_write(&store.path, FailureStage::Rename);
        assert!(owner.checkpoint_if_idle(day).is_err());
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
        assert_eq!(fs::read(&store.path).unwrap(), before);
        // A stale in-memory session cannot overwrite a play committed to disk.
        let stale = LibraryState::new(library, store.clone());
        stale.checkpoint_if_idle(day).unwrap();
        let after = fs::read(&store.path).unwrap();
        assert_eq!(import(&after).unwrap(), owner.snapshot());
        assert_ne!(initial, store.generation().unwrap().unwrap());
        owner.checkpoint_if_idle(Duration::ZERO).unwrap();
        assert_eq!(fs::read(&store.path).unwrap(), after);
        owner.record_play(&uri, 2).unwrap();
        owner.checkpoint_if_idle(day).unwrap();
        assert_eq!(fs::read(&store.path).unwrap(), after);
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
    }

    #[test]
    fn maintenance_preserves_corrupt_and_recovery_blocked_state() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let library = fixture::library();
        store.save(&library).unwrap();
        let before = fs::read(&store.path).unwrap();
        let policy = std::sync::Arc::new(crate::restore_latch::RestoreMutationState::default());
        let owner =
            LibraryState::new_with_restore_state(library.clone(), store.clone(), policy.clone());
        owner.record_play(&library.tracks()[0].uri, 1).unwrap();
        policy.mark_recovery_required();
        assert!(owner.checkpoint_if_idle(std::time::Duration::ZERO).is_err());
        let slot = store.slot(store.generation().unwrap().unwrap());
        fs::write(&slot, b"corrupt").unwrap();
        assert!(store.consolidate(std::time::Duration::ZERO).is_err());
        assert_eq!(fs::read(slot).unwrap(), b"corrupt");
        assert_eq!(fs::read(&store.path).unwrap(), before);
    }

    #[test]
    fn oversized_history_rolls_over_only_after_checkpoint_commit() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let mut library = Library::new();
        library.add_all((0..3000).map(|i| retune_core::model::NewTrack {
            uri: i.to_string(),
            ..Default::default()
        }));
        store.save(&library).unwrap();
        let generation = store.generation().unwrap();
        let mut next = library.clone();
        let increments = library
            .tracks()
            .iter()
            .map(|t| (t.uri.clone(), 3))
            .collect();
        let batch = next.apply_play_increments(&increments, &Default::default());
        assert!(serde_json::to_vec(&batch).unwrap().len() > MAX_JOURNAL);
        fail_next_atomic_write(&store.path, FailureStage::Rename);
        assert!(store.save_history(&next, &batch).is_err());
        assert_eq!(store.load().unwrap().unwrap(), library);
        store.save_history(&next, &batch).unwrap();
        assert_ne!(store.generation().unwrap(), generation);
        assert_eq!(store.load().unwrap().unwrap(), next);
    }

    #[test]
    fn history_frame_is_atomic_and_preserves_subsequent_local_plays() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let prior = fixture::library();
        store.save(&prior).unwrap();
        let slot = store.slot(store.generation().unwrap().unwrap());
        let prefix = fs::read(&slot).unwrap();
        let mut next = prior.clone();
        let first = prior.tracks()[0].uri.clone();
        let batch = next.apply_play_increments(
            &[(first.clone(), 3), (prior.tracks()[1].uri.clone(), 7)].into(),
            &Default::default(),
        );
        store.save_history(&next, &batch).unwrap();
        let mut full = fs::read(&slot).unwrap();
        assert!(full.len() > prefix.len());
        for end in prefix.len()..full.len() {
            fs::write(&slot, &full[..end]).unwrap();
            assert_eq!(store.load().unwrap().unwrap(), prior);
        }
        full[prefix.len()] ^= 1;
        fs::write(&slot, &full).unwrap();
        assert!(store.load().is_err());
        full[prefix.len()] ^= 1;
        fs::write(&slot, &full).unwrap();
        assert_eq!(store.load().unwrap().unwrap(), next);
        let owner = LibraryState::new(next, store.clone());
        owner.record_play(&first, 100).unwrap();
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
        owner.checkpoint_if_idle(std::time::Duration::ZERO).unwrap();
        assert_eq!(
            import(&fs::read(&store.path).unwrap()).unwrap(),
            owner.snapshot()
        );
    }

    fn indexed_fixture() -> Library {
        let mut library = Library::new();
        library.add_all((0..1500).map(|i| retune_core::model::NewTrack {
            uri: format!("track:{i}"),
            name: format!("Name {i}"),
            ..Default::default()
        }));
        library
    }

    fn check_startup(store: &FsOverlayStore) -> Library {
        use retune_core::model::LibraryFingerprint;
        let mut cached = LibraryFingerprint::default();
        let reloaded = store
            .load_with_fingerprints(Some(&mut cached))
            .unwrap()
            .unwrap();
        assert_eq!(
            cached.digest(&reloaded).unwrap(),
            LibraryFingerprint::default().digest(&reloaded).unwrap()
        );
        reloaded
    }

    #[tokio::test]
    async fn indexed_startup_replays_stats_and_structural_changes_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let original = indexed_fixture();
        let id = original.tracks()[390].id;
        store.save(&original).unwrap();
        assert_eq!(check_startup(&store), original);
        let owner = LibraryState::new(original, store.clone());
        owner.record_play("track:700", 77).unwrap();
        owner.set_track_enabled(id, false).unwrap();
        assert_eq!(check_startup(&store), owner.snapshot());
        let playback = crate::playback::Playback::default();
        decisions(&owner, &playback)
            .remove(vec![id.0])
            .await
            .unwrap();
        let mut next = owner.snapshot();
        let batch = next.apply_play_increments(
            &[("track:390".into(), 3), ("track:1001".into(), 5)].into(),
            &Default::default(),
        );
        store.save_history(&next, &batch).unwrap();
        assert_eq!(check_startup(&store), next);
        store.save(&next).unwrap();
        assert_eq!(check_startup(&store), next);
    }

    #[test]
    fn indexed_startup_ignores_stale_hints_but_rejects_invalid_state() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let original = indexed_fixture();
        store.save(&original).unwrap();
        let bytes = fs::read_to_string(&store.path).unwrap();
        let edited = bytes.replacen("Name 1000", "Edit 1000", 1);
        fs::write(&store.path, edited).unwrap();
        assert_eq!(check_startup(&store).tracks()[1000].name, "Edit 1000");
        let mut damaged = bytes.into_bytes();
        let pos = damaged.len() - 6;
        damaged[pos] = b'!';
        fs::write(&store.path, damaged).unwrap();
        assert_eq!(check_startup(&store), original);
        store.save(&original).unwrap();
        fs::write(store.slot(store.generation().unwrap().unwrap()), b"invalid").unwrap();
        assert!(store
            .load_with_fingerprints(Some(&mut Default::default()))
            .is_err());
    }

    #[test]
    fn indexed_rollover_publishes_only_a_complete_generation() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let mut original = indexed_fixture();
        store.save(&original).unwrap();
        let generation = store.generation().unwrap().unwrap();
        let history =
            original.apply_play_increments(&[("track:250".into(), 4)].into(), &Default::default());
        store.save_history(&original, &history).unwrap();
        let mut changed = original.clone();
        changed.record_play("track:501", 20);
        for path in [store.slot(generation ^ 1), store.path.clone()] {
            for stage in [
                FailureStage::Create,
                FailureStage::Write,
                FailureStage::Sync,
                FailureStage::Rename,
                FailureStage::ParentSync,
            ] {
                fail_next_atomic_write(&path, stage);
                assert!(store.save(&changed).is_err());
                let reopened = FsOverlayStore::new(dir.path());
                if path == store.path && stage == FailureStage::ParentSync {
                    assert_eq!(check_startup(&reopened), changed);
                } else {
                    assert_eq!(reopened.generation().unwrap(), Some(generation));
                    assert_eq!(check_startup(&reopened), original);
                }
            }
        }
    }

    fn decisions<'a>(
        library: &'a LibraryState,
        playback: &'a crate::playback::Playback,
    ) -> crate::track_edits::TrackEdits<
        'a,
        FsOverlayStore,
        crate::restore_latch::RestoreMutationState,
        impl Fn() -> std::sync::Arc<crate::spotify_sync::PublishedMembership>,
    > {
        crate::track_edits::TrackEdits {
            library,
            playback,
            membership: || crate::spotify_sync::PublishedMembership::new(Default::default()),
        }
    }

    #[tokio::test]
    async fn get_info_replays_rating_intent_and_genres_across_removal() {
        use crate::track_edits::RatingChange;
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let library = fixture::library();
        let a = library.tracks()[0].clone();
        let b = library.tracks()[1].clone();
        store.save(&library).unwrap();
        let generation = store.generation().unwrap();
        let owner = LibraryState::new(library, store.clone());
        let batch = GetInfoTargets::Batch(vec![a.id.0, b.id.0]);
        let edit = GetInfoEdit {
            cat: Some("Custom".into()),
            rating_change: Some(RatingChange { stars: Some(5) }),
            ..Default::default()
        };
        owner.save_get_info(batch.clone(), edit.clone()).unwrap();
        owner.record_play(&b.uri, 123).unwrap();
        let playback = crate::playback::Playback::default();
        decisions(&owner, &playback)
            .remove(vec![a.id.0])
            .await
            .unwrap();
        owner
            .save_get_info(
                GetInfoTargets::One(b.id.0),
                GetInfoEdit {
                    alb: Some("New album".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded, owner.snapshot());
        assert_eq!(loaded.get(b.id).unwrap().rating, Rating::new(5));
        assert_eq!(
            loaded.get(b.id).unwrap().orig_cat.as_ref(),
            Some(b.orig_cat.as_ref().unwrap_or(&b.cat))
        );
        assert!(owner.save_get_info(batch, edit).is_err());
        owner
            .save_get_info(
                GetInfoTargets::One(b.id.0),
                GetInfoEdit {
                    rating_change: Some(RatingChange { stars: None }),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(store.generation().unwrap(), generation);
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded.get(b.id).unwrap().rating, None);
        assert_eq!(loaded, owner.snapshot());
    }

    #[test]
    fn get_info_limits_range_replay_and_rolls_over_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let mut library = Library::new();
        library.add_all((0..10_000).map(|i| retune_core::model::NewTrack {
            uri: format!("song:{i}"),
            ..Default::default()
        }));
        let ids = library.tracks().iter().map(|t| t.id.0).collect::<Vec<_>>();
        store.save(&library).unwrap();
        let generation = store.generation().unwrap().unwrap();
        let owner = LibraryState::new(library, store.clone());
        for name in ["one", "two"] {
            owner
                .save_get_info(
                    GetInfoTargets::Batch(ids.clone()),
                    GetInfoEdit {
                        name: Some(name.into()),
                        ..Default::default()
                    },
                )
                .unwrap();
        }
        let journal = store.journal(generation).unwrap();
        assert_eq!(journal.metadata_rows, MAX_METADATA_ROWS);
        assert!(journal.journal_size < 1024);
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
        owner
            .save_get_info(
                GetInfoTargets::One(ids[0]),
                GetInfoEdit {
                    name: Some("third".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_ne!(store.generation().unwrap(), Some(generation));
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
    }

    #[test]
    fn get_info_batch_recovers_all_or_none_and_bounds_expansion() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let mut library = Library::new();
        library.add_all((0..100).map(|i| retune_core::model::NewTrack {
            uri: format!("song:{i}"),
            ..Default::default()
        }));
        let batch = GetInfoTargets::Batch(library.tracks().iter().map(|t| t.id.0).collect());
        store.save(&library).unwrap();
        let generation = store.generation().unwrap().unwrap();
        let slot = store.slot(generation);
        let owner = LibraryState::new(library.clone(), store.clone());
        let save = |name: &str| {
            owner.save_get_info(
                batch.clone(),
                GetInfoEdit {
                    name: Some(name.into()),
                    ..Default::default()
                },
            )
        };
        fail_next_atomic_write(&slot, FailureStage::Write);
        assert!(save("first").is_err());
        assert_eq!(owner.snapshot(), library);
        fail_next_atomic_write(&slot, FailureStage::Sync);
        assert!(save("second").is_err());
        assert!(owner
            .read_snapshot()
            .tracks()
            .iter()
            .all(|t| t.name == "second"));
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
        let committed = fs::read(&slot).unwrap();
        save("second").unwrap();
        assert_eq!(fs::read(&slot).unwrap(), committed);
        save("third").unwrap();
        let mut bytes = fs::read(&slot).unwrap();
        bytes.pop();
        fs::write(&slot, bytes).unwrap();
        let recovered = store.load().unwrap().unwrap();
        assert!(recovered.tracks().iter().all(|t| t.name == "second"));
        fs::write(&slot, committed).unwrap();
        let reopened = LibraryState::new(recovered.clone(), store.clone());
        let large = GetInfoEdit {
            name: Some("x".repeat(4096)),
            ..Default::default()
        };
        fail_next_atomic_write(&store.path, FailureStage::Rename);
        assert!(reopened
            .save_get_info(batch.clone(), large.clone())
            .is_err());
        assert_eq!(store.load().unwrap().unwrap(), recovered);
        reopened.save_get_info(batch, large).unwrap();
        assert_ne!(store.generation().unwrap(), Some(generation));
        assert_eq!(store.load().unwrap().unwrap(), reopened.snapshot());
    }

    #[tokio::test]
    async fn oversized_removal_checkpoints_without_splitting_the_decision() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let mut library = Library::new();
        library.add_all((0..10_000).map(|i| retune_core::model::NewTrack {
            uri: format!("song:{i}"),
            ..Default::default()
        }));
        let ids = library.tracks().iter().map(|t| t.id.0).collect::<Vec<_>>();
        store.save(&library).unwrap();
        let generation = store.generation().unwrap();
        let owner = LibraryState::new(library.clone(), store.clone());
        let playback = crate::playback::Playback::default();
        let edits = decisions(&owner, &playback);
        fail_next_atomic_write(&store.path, FailureStage::Rename);
        assert!(edits.remove(ids.clone()).await.is_err());
        assert_eq!(store.load().unwrap().unwrap(), library);
        edits.remove(ids).await.unwrap();
        assert_ne!(generation, store.generation().unwrap());
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
        assert_eq!(owner.read_snapshot().removed_tracks().len(), 10_000);
    }

    #[tokio::test]
    async fn structural_rollover_includes_the_triggering_edit() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let library = fixture::library();
        store.save(&library).unwrap();
        let generation = store.generation().unwrap();
        let owner = LibraryState::new(library, store.clone());
        let playback = crate::playback::Playback::default();
        let edits = decisions(&owner, &playback);
        for _ in 0..MAX_STRUCTURAL / 2 {
            let first = owner.read_snapshot().tracks()[0].clone();
            edits.remove(vec![first.id.0]).await.unwrap();
            edits.restore(first.uri.clone()).await.unwrap();
        }
        assert_eq!(store.generation().unwrap(), generation);
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
        let id = owner.read_snapshot().tracks()[0].id;
        edits.remove(vec![id.0]).await.unwrap();
        assert_ne!(store.generation().unwrap(), generation);
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
        assert_eq!(owner.read_snapshot().removed_tracks()[0].id, id);
    }

    #[tokio::test]
    async fn structural_merges_replay_exact_targets_before_later_edits_and_undo() {
        use crate::track_edits::MergeEdit;
        use retune_core::model::{MergePlayCount, NewTrack};
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let library = fixture::library();
        let [one, two, three, four] = [0, 1, 2, 3].map(|i| library.tracks()[i].clone());
        store.save(&library).unwrap();
        let generation = store.generation().unwrap();
        let owner = LibraryState::new(library, store.clone());
        let playback = crate::playback::Playback::default();
        let edits = decisions(&owner, &playback);
        let lookup = |id: String| async move {
            Ok(NewTrack {
                uri: format!("spotify:track:{id}"),
                name: "Remote".into(),
                ..Default::default()
            })
        };
        let edit = || MergeEdit {
            name: "Song".into(),
            art: "Artist".into(),
            alb: "Album".into(),
            cat: "Genre".into(),
            play_count: MergePlayCount::Sum,
            rating: Some(3),
        };
        let reload = || {
            assert_eq!(
                FsOverlayStore::new(dir.path()).load().unwrap().unwrap(),
                owner.snapshot()
            )
        };
        owner.record_play(&one.uri, 1001).unwrap();
        let selected = vec![two.id.0, one.id.0];
        let preview = edits
            .preview(selected.clone(), Some(three.uri.clone()), lookup)
            .await
            .unwrap();
        let id = edits
            .merge(
                selected,
                three.uri.clone(),
                edit(),
                preview.revision,
                lookup,
            )
            .await
            .unwrap();
        assert_eq!(id, three.id.0);
        reload();
        owner.record_play(&one.uri, 1002).unwrap();
        let selected = vec![id, four.id.0];
        let uri = "spotify:track:new".to_string();
        let preview = edits
            .preview(selected.clone(), Some(uri.clone()), lookup)
            .await
            .unwrap();
        let new_id = edits
            .merge(selected, uri.clone(), edit(), preview.revision, lookup)
            .await
            .unwrap();
        reload();
        owner
            .set_album_rating(
                AlbumKey::of(owner.read_snapshot().get(TrackId(new_id)).unwrap()),
                Rating::new(4),
            )
            .unwrap();
        owner.set_track_enabled(TrackId(new_id), false).unwrap();
        owner.record_play(&four.uri, 1003).unwrap();
        reload();
        edits.undo(new_id).await.unwrap();
        reload();
        edits.undo(id).await.unwrap();
        reload();
        assert_eq!(store.generation().unwrap(), generation);
        assert_eq!(
            owner.read_snapshot().get_by_uri(&uri).unwrap().play_count,
            1
        );
        assert_eq!(
            import(&export_json(&owner.snapshot())).unwrap(),
            owner.snapshot()
        );
    }

    #[tokio::test]
    async fn structural_history_keeps_rows_in_order_and_repairs_torn_tail() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let library = fixture::library();
        let first = library.tracks()[0].clone();
        let second = library.tracks()[1].clone();
        store.save(&library).unwrap();
        let original = fs::read(&store.path).unwrap();
        let generation = store.generation().unwrap().unwrap();
        let slot = store.slot(generation);
        let owner = LibraryState::new(library, store.clone());
        let playback = crate::playback::Playback::default();
        let edits = decisions(&owner, &playback);
        owner.record_play(&first.uri, 101).unwrap();
        owner.set_track_enabled(first.id, false).unwrap();
        let prior = owner.snapshot();
        let prefix = fs::read(&slot).unwrap();
        edits.remove(vec![first.id.0]).await.unwrap();
        let full = fs::read(&slot).unwrap();
        assert!(full.len() > prefix.len() && full.starts_with(&prefix));
        for cut in prefix.len()..full.len() {
            fs::write(&slot, &full[..cut]).unwrap();
            assert_eq!(store.load().unwrap().unwrap(), prior);
        }
        let mut corrupt = full.clone();
        corrupt[prefix.len()] ^= 1;
        fs::write(&slot, corrupt).unwrap();
        assert!(store.load().is_err());
        fs::write(&slot, full).unwrap();
        assert_eq!(owner.read_snapshot().tracks()[0].id, second.id);
        owner.record_play(&second.uri, 102).unwrap();
        edits.restore(first.uri.clone()).await.unwrap();
        owner.record_play(&first.uri, 103).unwrap();
        assert_eq!(fs::read(&store.path).unwrap(), original);
        let reopened = FsOverlayStore::new(dir.path());
        assert_eq!(reopened.load().unwrap().unwrap(), owner.snapshot());
        OpenOptions::new()
            .append(true)
            .open(slot)
            .unwrap()
            .write_all(b"partial")
            .unwrap();
        fail_next_atomic_write(&store.path, FailureStage::Rename);
        assert!(owner.record_play(&second.uri, 104).is_err());
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
        owner.record_play(&second.uri, 105).unwrap();
        assert_ne!(store.generation().unwrap(), Some(generation));
        assert_eq!(reopened.load().unwrap().unwrap(), owner.snapshot());
    }

    #[tokio::test]
    async fn structural_append_errors_reconcile_both_sides_of_the_sync_barrier() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let library = fixture::library();
        let track = library.tracks()[0].clone();
        store.save(&library).unwrap();
        let slot = store.slot(store.generation().unwrap().unwrap());
        let owner = LibraryState::new(library.clone(), store.clone());
        let playback = crate::playback::Playback::default();
        let edits = decisions(&owner, &playback);
        let events = std::cell::Cell::new(0);
        let notify = || {
            events.set(events.get() + 1);
            Err("delivery failed".to_owned())
        };
        for (stage, count) in [(FailureStage::Write, 0), (FailureStage::Sync, 1)] {
            fail_next_atomic_write(&slot, stage);
            let error =
                crate::track_edits::notify_edit(&owner, edits.remove(vec![track.id.0]), notify)
                    .await
                    .unwrap_err();
            assert_ne!(error.message, "delivery failed");
            assert_eq!(events.get(), count);
            if count == 0 {
                assert_eq!(owner.snapshot(), library);
            }
        }
        assert_eq!(owner.snapshot().removed_tracks().len(), 1);
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
        assert_eq!(edits.restore(track.uri.clone()).await.unwrap(), track.id.0);
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
    }

    #[test]
    fn every_torn_tail_recovers_the_committed_prefix_and_allows_another_edit() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let library = fixture::library();
        let uri = library.tracks()[0].uri.clone();
        let id = library.tracks()[0].id;
        store.save(&library).unwrap();
        let owner = LibraryState::new(library, store.clone());
        let generation = store.generation().unwrap().unwrap();
        let slot = store.slot(generation);
        owner.record_play(&uri, 7).unwrap();
        let committed = fs::read(&slot).unwrap();
        let before = owner.snapshot();
        owner.record_play(&uri, 9).unwrap();
        let mut full = fs::read(&slot).unwrap();
        assert!(full.starts_with(&committed));
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
        for cut in committed.len()..full.len() {
            let recovered = Journal::decode(&full[..cut], generation).unwrap();
            assert_eq!(recovered.state.tracks[0].3, before.tracks()[0].rating);
            assert_eq!(recovered.state.tracks[0].4, before.tracks()[0].play_count);
        }
        fs::write(&slot, &full[..full.len() - 3]).unwrap();
        let reopened = store.load().unwrap().unwrap();
        assert_eq!(reopened, before);
        let owner = LibraryState::new(reopened, store.clone());
        owner.click_track_star(id, Rating::new(4).unwrap()).unwrap();
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
        full[committed.len()] ^= 1;
        fs::write(&slot, full).unwrap();
        assert!(store.load().is_err());
        assert!(owner.record_play(&uri, 12).is_err());
    }

    #[test]
    fn legacy_state_and_journal_rollover_use_atomic_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let library = fixture::library();
        let mut key = AlbumKey::of(&library.tracks()[0]);
        key.alb = "é\n".repeat(MAX_JOURNAL / 6);
        store.save(&library).unwrap();
        let generation = store.generation().unwrap().unwrap();
        let slot = store.slot(generation);
        let mut legacy = store.state(generation).unwrap();
        legacy.albums.push((key.clone(), Rating::new(1)));
        fs::write(&slot, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let owner = LibraryState::new(store.load().unwrap().unwrap(), store.clone());
        assert_eq!(owner.read_snapshot().album_rating(&key), Rating::new(1));
        owner.set_album_rating(key.clone(), Rating::new(2)).unwrap();
        owner.set_album_rating(key.clone(), Rating::new(3)).unwrap();
        assert!(store.journal(generation).unwrap().journal_size > 0);
        fail_next_atomic_write(&slot, FailureStage::Rename);
        assert!(owner.set_album_rating(key.clone(), None).is_err());
        assert_eq!(
            store.load().unwrap().unwrap().album_rating(&key),
            Rating::new(3)
        );
        owner.set_album_rating(key, None).unwrap();
        assert_eq!(store.journal(generation).unwrap().journal_size, 0);
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
        owner.checkpoint_if_idle(std::time::Duration::ZERO).unwrap();
        assert_ne!(store.generation().unwrap(), Some(generation));
        assert_eq!(
            import(&fs::read(&store.path).unwrap()).unwrap(),
            owner.snapshot()
        );
    }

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
    fn reject_conflicting_album_overrides_before_replay() {
        let key = AlbumKey::of(&fixture::library().tracks()[0]);
        let bytes = encode_base(&State {
            generation: 42,
            tracks: vec![],
            albums: vec![(key.clone(), Rating::new(4)), (key, None)],
        })
        .unwrap();
        assert!(Journal::decode(&bytes, 42).is_err());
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
    fn failed_compaction_barrier_blocks_appends_until_retry_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        let library = fixture::library();
        let uri = library.tracks()[0].uri.clone();
        store.save(&library).unwrap();
        let owner = LibraryState::new(library, store.clone());
        let slot = store.slot(store.generation().unwrap().unwrap());
        // Force compaction by leaving an incomplete tail.
        OpenOptions::new()
            .append(true)
            .open(&slot)
            .unwrap()
            .write_all(b"short")
            .unwrap();
        crate::durable_file::fail_atomic_writes(&slot, FailureStage::ParentSync, 2);
        assert!(owner.record_play(&uri, 5).is_err());
        let visible = fs::read(&slot).unwrap();
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
        assert!(owner.record_play(&uri, 6).is_err());
        assert_eq!(fs::read(&slot).unwrap(), visible);
        owner.record_play(&uri, 7).unwrap();
        assert_eq!(store.load().unwrap().unwrap(), owner.snapshot());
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
        fail_next_atomic_write(&slot, FailureStage::Write);
        assert!(owner.record_play(&uri, 5).is_err());
        assert_eq!(owner.snapshot(), library);
        fail_next_atomic_write(&slot, FailureStage::Sync);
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
