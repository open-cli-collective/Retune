//! A checkpoint and its bounded edit log share one atomic replacement boundary.
use super::{
    atomic_write, catalog::checksum, read_or_default, FsSpotifyLibraryStore, SpotifyLibraryState,
    StoreResult, MAX_SPOTIFY_STATE_BYTES,
};
use retune_app::spotify_sync::MembershipEdit;
use std::{
    fs::OpenOptions,
    io::{self, Read, Seek, SeekFrom, Write},
};

const MAGIC: &[u8] = b"retune-membership-v1 ";
const LIMIT: usize = 32 * 1024;

pub(super) struct Cursor {
    header: Vec<u8>,
    generation: u64,
    account: String,
    base: usize,
    tail: Vec<u8>,
    sync_directory: bool,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid Spotify membership checkpoint or journal",
    )
}

fn decode(bytes: &[u8]) -> StoreResult<(SpotifyLibraryState, Option<Cursor>)> {
    let Some(body) = bytes.strip_prefix(MAGIC) else {
        return Ok((serde_json::from_slice(bytes)?, None));
    };
    let mut lines = body.splitn(2, |b| *b == b'\n');
    let id = lines.next().ok_or_else(invalid)?;
    let generation = serde_json::from_slice(id)?;
    // Use the parser's end offset instead of scanning the entire checkpoint twice.
    let body = lines.next().ok_or_else(invalid)?;
    let mut stream = serde_json::Deserializer::from_slice(body).into_iter::<SpotifyLibraryState>();
    let mut state = stream.next().ok_or_else(invalid)??;
    let tail = body[stream.byte_offset()..]
        .strip_prefix(b"\n")
        .ok_or_else(invalid)?;
    if tail.len() > LIMIT || (!state.is_exact() && !tail.is_empty()) {
        return Err(invalid().into());
    }
    let base = bytes.len() - tail.len();
    let mut offset = base;
    for record in tail.split_inclusive(|b| *b == b'\n') {
        let Some(line) = record.strip_suffix(b"\n") else {
            return Ok((state, None));
        };
        let (crc, payload) = line.split_at_checked(8).ok_or_else(invalid)?;
        if crc != format!("{:08x}", checksum(generation, offset, payload)).as_bytes() {
            return Err(invalid().into());
        }
        serde_json::from_slice::<MembershipEdit>(payload)?.apply(&mut state);
        offset += record.len();
    }
    let cursor = Cursor {
        header: bytes[..MAGIC.len() + id.len() + 1].to_vec(),
        generation,
        account: state.account_id.clone(),
        base,
        tail: tail.to_vec(),
        sync_directory: true,
    };
    Ok((state, Some(cursor)))
}

impl FsSpotifyLibraryStore {
    pub fn load(&self) -> StoreResult<SpotifyLibraryState> {
        let mut cursor = self.cursor.lock().unwrap();
        *cursor = None;
        let (state, next) = read_or_default(&self.path, MAX_SPOTIFY_STATE_BYTES, decode)?;
        *cursor = next;
        Ok(state)
    }
    pub fn save(&self, state: &SpotifyLibraryState) -> StoreResult<()> {
        let mut cursor = self.cursor.lock().unwrap();
        *cursor = None;
        self.before_write()?;
        *cursor = self.checkpoint(state)?;
        Ok(())
    }
    fn before_write(&self) -> StoreResult<()> {
        #[cfg(test)]
        if let Some(hook) = self.save_hook.lock().unwrap().take() {
            hook.pause()?;
        }
        Ok(())
    }
    fn checkpoint_limit(&self) -> u64 {
        #[cfg(test)]
        return self.checkpoint_limit;
        #[cfg(not(test))]
        MAX_SPOTIFY_STATE_BYTES
    }

    pub(crate) fn preflight_checkpoint(
        &self,
        state: &SpotifyLibraryState,
        journal_bytes: usize,
    ) -> StoreResult<()> {
        // The enclosing journal already includes the exact compact JSON body.
        // Reserve the widest decimal u64 and both newlines, including on replay.
        let framing = MAGIC.len() + 20 + 2;
        let limit = self.checkpoint_limit();
        if (journal_bytes + framing) as u64 <= limit {
            return Ok(());
        }
        // Only very large transactions need an exact count. Avoid allocating
        // a second copy of a potentially hundreds-of-megabytes snapshot.
        struct Counter(u64);
        impl Write for Counter {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0 += bytes.len() as u64;
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut size = Counter(framing as u64);
        serde_json::to_writer(&mut size, state)?;
        if size.0 > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Spotify membership exceeds the checkpoint size limit",
            )
            .into());
        }
        Ok(())
    }

    fn checkpoint(&self, state: &SpotifyLibraryState) -> StoreResult<Option<Cursor>> {
        let generation = rand::random::<u64>();
        let mut header = MAGIC.to_vec();
        writeln!(header, "{generation}")?;
        let mut bytes = header.clone();
        serde_json::to_writer(&mut bytes, state)?;
        bytes.push(b'\n');
        if bytes.len() as u64 > self.checkpoint_limit() {
            // A legacy Applying marker may have been committed before framing
            // existed. Keep its original representation if only the header
            // crosses the limit. No append cursor is valid for plain JSON.
            let plain = &bytes[header.len()..bytes.len() - 1];
            if plain.len() as u64 > self.checkpoint_limit() {
                return Err(invalid().into());
            }
            atomic_write(&self.path, plain, None)?;
            return Ok(None);
        }
        atomic_write(&self.path, &bytes, None)?;
        Ok(Some(Cursor {
            generation,
            header,
            account: state.account_id.clone(),
            base: bytes.len(),
            tail: vec![],
            sync_directory: false,
        }))
    }
    pub(crate) fn persist_edit(
        &self,
        before: &SpotifyLibraryState,
        edit: &MembershipEdit,
    ) -> StoreResult<()> {
        let mut slot = self.cursor.lock().unwrap();
        let cursor = slot.take();
        self.before_write()?;
        if let Some(mut cursor) = cursor {
            if cursor.account == before.account_id && self.append(&mut cursor, edit)? {
                *slot = Some(cursor);
                return Ok(());
            }
        }
        *slot = self.checkpoint(&edit.candidate(before))?;
        Ok(())
    }
    fn append(&self, cursor: &mut Cursor, edit: &MembershipEdit) -> StoreResult<bool> {
        let payload = serde_json::to_vec(edit)?;
        let offset = cursor.base + cursor.tail.len();
        let mut record =
            format!("{:08x}", checksum(cursor.generation, offset, &payload)).into_bytes();
        record.extend_from_slice(&payload);
        record.push(b'\n');
        if cursor.tail.len() + record.len() > LIMIT
            || (offset + record.len()) as u64 > MAX_SPOTIFY_STATE_BYTES
        {
            return Ok(false);
        }
        // Sync and rollback can replace the file through a separate adapter under the same writer gate.
        let mut file = match OpenOptions::new().read(true).append(true).open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        if file.metadata()?.len() != offset as u64 {
            return Ok(false);
        }
        let mut header = vec![0; cursor.header.len()];
        file.read_exact(&mut header)?;
        if header != cursor.header {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(cursor.base as u64))?;
        let mut tail = vec![0; cursor.tail.len()];
        file.read_exact(&mut tail)?;
        if tail != cursor.tail {
            return Err(invalid().into());
        }
        if cursor.sync_directory {
            #[cfg(test)]
            crate::persistence::check_append_failure(
                &self.path,
                crate::persistence::FailureStage::ParentSync,
            )?;
            crate::persistence::sync_parent(&self.path)?;
            cursor.sync_directory = false;
        }
        #[cfg(test)]
        crate::persistence::check_append_failure(
            &self.path,
            crate::persistence::FailureStage::Write,
        )?;
        file.write_all(&record)?;
        #[cfg(test)]
        crate::persistence::check_append_failure(
            &self.path,
            crate::persistence::FailureStage::Sync,
        )?;
        file.sync_all()?;
        cursor.tail.extend(record);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::{fail_next_atomic_write, FailureStage};
    use std::fs;
    fn exact() -> SpotifyLibraryState {
        SpotifyLibraryState {
            complete: true,
            account_id: "alice".into(),
            ..Default::default()
        }
    }
    fn save(n: u64) -> MembershipEdit {
        MembershipEdit::SaveTracks {
            uris: vec!["one".into()],
            added_at: n,
        }
    }

    #[test]
    fn legacy_migration_and_each_torn_prefix_preserve_the_last_complete_edit() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsSpotifyLibraryStore::new(dir.path());
        fs::write(&store.path, serde_json::to_vec_pretty(&exact()).unwrap()).unwrap();
        let mut state = store.load().unwrap();
        for edit in [save(4), save(2), save(8)] {
            store.persist_edit(&state, &edit).unwrap();
            edit.apply(&mut state);
        }
        assert_eq!(state.saved_tracks["one"], Some(2));
        let prefix = fs::read(&store.path).unwrap();
        let remove = MembershipEdit::RemoveTrack("one".into());
        store.persist_edit(&state, &remove).unwrap();
        let bytes = fs::read(&store.path).unwrap();
        assert!(bytes.starts_with(&prefix) && bytes.len() > prefix.len());
        for n in prefix.len()..bytes.len() {
            assert_eq!(decode(&bytes[..n]).unwrap().0, state);
        }
        assert_eq!(decode(&bytes).unwrap().0, exact());
        let mut corrupt = bytes.clone();
        corrupt[prefix.len()] ^= 1;
        assert!(decode(&corrupt).is_err());
        let mut duplicate = bytes.clone();
        duplicate.extend_from_slice(&bytes[prefix.len()..]);
        assert!(decode(&duplicate).is_err());
        fs::write(&store.path, &bytes[..bytes.len() - 1]).unwrap();
        assert_eq!(store.load().unwrap(), state);
        store.persist_edit(&state, &save(1)).unwrap();
        assert_eq!(store.load().unwrap(), save(1).candidate(&state));
    }
    #[test]
    fn oversized_edit_checkpoints_atomically_and_account_replacement_discards_old_edits() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsSpotifyLibraryStore::new(dir.path());
        store.save(&exact()).unwrap();
        store.persist_edit(&exact(), &save(1)).unwrap();
        let state = save(1).candidate(&exact());
        let big = MembershipEdit::SaveTracks {
            uris: vec!["x".repeat(LIMIT)],
            added_at: 3,
        };
        fail_next_atomic_write(&store.path, FailureStage::Rename);
        assert!(store.persist_edit(&state, &big).is_err());
        assert_eq!(store.load().unwrap(), state);
        store.persist_edit(&state, &big).unwrap();
        assert_eq!(store.load().unwrap(), big.candidate(&state));
        let other = SpotifyLibraryState {
            account_id: "bob".into(),
            ..exact()
        };
        FsSpotifyLibraryStore::new(dir.path()).save(&other).unwrap();
        store.persist_edit(&other, &save(9)).unwrap();
        assert_eq!(store.load().unwrap(), save(9).candidate(&other));
    }
}
