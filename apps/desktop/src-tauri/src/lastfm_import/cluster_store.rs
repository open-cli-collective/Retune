//! Best-effort acceleration only. The session and its layout are authoritative.
use super::store::ImportSessionStore;
use retune_app::lastfm::review::{model::LastFmImportSessionV2, ReviewClusterCache};
use std::hash::{DefaultHasher, Hash, Hasher};

const FILE: &str = "lastfm-import-clusters.cache";
const MAX_BYTES: usize = 8 * 1024 * 1024;
// Bump for any change to candidate, merge or Singles semantics.
const VERSION: u32 = 1;

#[derive(PartialEq, Eq)]
pub(super) struct Scope {
    snapshot: String,
    username: String,
    account: Option<String>,
}

impl Scope {
    pub fn new(session: &LastFmImportSessionV2) -> Self {
        Self {
            snapshot: session.cache_id.clone(),
            username: session.lastfm_username.clone(),
            account: session.spotify_account_id.clone(),
        }
    }
    // Changes to the standard hasher simply invalidate a disposable cache.
    fn checksum(&self, data: &[u8]) -> [u8; 8] {
        let mut hash = DefaultHasher::new();
        (VERSION, &self.snapshot, &self.username, &self.account, data).hash(&mut hash);
        hash.finish().to_le_bytes()
    }
}

#[derive(Default)]
pub(super) struct ClusterStore {
    scope: Option<Scope>,
    graph: ReviewClusterCache,
}

impl ClusterStore {
    pub fn seeded(scope: Scope, graph: ReviewClusterCache) -> Self {
        Self {
            scope: Some(scope),
            graph,
        }
    }

    pub fn for_session(
        &mut self,
        store: &ImportSessionStore,
        scope: Scope,
    ) -> &mut ReviewClusterCache {
        if self.scope.as_ref() != Some(&scope) {
            self.graph = read(store, &scope).unwrap_or_default();
            self.scope = Some(scope);
        }
        &mut self.graph
    }

    pub fn save(&mut self, store: &ImportSessionStore) {
        let Some(scope) = &self.scope else { return };
        if !self.graph.needs_snapshot() {
            return;
        }
        let mut bytes = vec![0; 8];
        if serde_json::to_writer(&mut bytes, &self.graph).is_err() || bytes.len() > MAX_BYTES {
            return;
        }
        let sum = scope.checksum(&bytes[8..]);
        bytes[..8].copy_from_slice(&sum);
        let path = store.path.with_file_name(FILE);
        if crate::persistence::atomic_write(&path, &bytes, Some(0o600)).is_err() {
            log::debug!("Could not update disposable Last.fm clustering cache");
        } else {
            self.graph.snapshot_saved();
        }
    }
}

fn read(store: &ImportSessionStore, scope: &Scope) -> Option<ReviewClusterCache> {
    let path = store.path.with_file_name(FILE);
    if !std::fs::symlink_metadata(&path).ok()?.is_file() {
        return None;
    }
    let bytes = crate::persistence::read_limited(&path, MAX_BYTES as u64).ok()?;
    let data = bytes.get(8..)?;
    if scope.checksum(data) != bytes[..8] {
        return None;
    }
    serde_json::from_slice(data).ok()
}

pub(super) fn discard(store: &ImportSessionStore) {
    let _ = std::fs::remove_file(store.path.with_file_name(FILE));
}

#[cfg(test)]
mod tests {
    use super::*;
    use retune_app::lastfm::reconciliation::{ExternalScrobble, ReviewBacklog};

    #[test]
    fn disk_graph_is_scoped_disposable_and_equivalent_to_a_full_rebuild() {
        let dir = tempfile::tempdir().unwrap();
        let store = ImportSessionStore::new(dir.path());
        let mut session = LastFmImportSessionV2::new("user".into(), "account".into(), 42);
        let scope = Scope::new(&session);
        let play = |album: &str, track: &str| ExternalScrobble {
            artist: "Artist".into(),
            album: album.into(),
            track: track.into(),
            timestamp: 1,
            submitted: None,
        };
        let mut events = vec![
            play("First", "Song"),
            play("Other", "Title"),
            play("", "Song"),
        ];
        let mut cache = ClusterStore::default();
        let graph = cache.for_session(&store, Scope::new(&session));
        ReviewBacklog::aggregate(&events).replace_cached(&mut session, graph);
        cache.save(&store);
        let mut recovered = read(&store, &scope).unwrap();
        for (user, account, cutoff) in [
            ("other", "account", 42),
            ("user", "other", 42),
            ("user", "account", 43),
        ] {
            let other = LastFmImportSessionV2::new(user.into(), account.into(), cutoff);
            assert!(read(&store, &Scope::new(&other)).is_none());
        }
        events.push(play("Other", "Song"));
        let mut expected = session.clone();
        ReviewBacklog::aggregate(&events).replace(&mut expected);
        ReviewBacklog::aggregate(&events).replace_cached(&mut session, &mut recovered);
        assert_eq!(session, expected);
        let path = dir.path().join(FILE);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[10] ^= 1;
        std::fs::write(&path, &bytes).unwrap();
        assert!(read(&store, &scope).is_none());
        std::fs::File::create(&path)
            .unwrap()
            .set_len(MAX_BYTES as u64 + 1)
            .unwrap();
        assert!(read(&store, &scope).is_none());
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        events.push(play("New album", "Song"));
        ReviewBacklog::aggregate(&events).replace_cached(&mut session, &mut cache.graph);
        cache.save(&store);
        assert!(cache.graph.needs_snapshot());
        assert!(read(&store, &scope).is_none());
    }
}
