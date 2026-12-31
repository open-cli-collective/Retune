//! Relink missing files by a shared prefix change. Never scan for new
//! recordings, refresh tags, or restore removed tracks in this workflow.
use crate::{
    message::UserMessage,
    services::{AppEvent, Services},
};
use retune_audio::{file_uri, import_file, path_from_file_uri};
use retune_core::model::Library;
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Debug, PartialEq)]
pub struct RelinkPlan {
    folder: PathBuf,
    changes: BTreeMap<String, String>,
    missing: usize,
    conflicts: usize,
}
impl RelinkPlan {
    pub fn matched(&self) -> usize {
        self.changes.len()
    }
    pub fn missing(&self) -> usize {
        self.missing
    }
    pub fn conflicts(&self) -> usize {
        self.conflicts
    }
    pub fn example(&self) -> String {
        self.changes
            .first_key_value()
            .map(|(old, new)| {
                format!(
                    "{}\n→ {}",
                    path_from_file_uri(old).unwrap_or_default().display(),
                    path_from_file_uri(new).unwrap_or_default().display()
                )
            })
            .unwrap_or_default()
    }
}

fn preview(library: &Library, folder: &Path) -> Result<RelinkPlan, UserMessage> {
    let folder = folder.canonicalize().map_err(|e| e.to_string())?;
    if !folder.is_dir() {
        return Err("Choose a music folder.".into());
    }
    let mut plan = RelinkPlan {
        folder: folder.clone(),
        changes: BTreeMap::new(),
        missing: 0,
        conflicts: 0,
    };
    let reserved: HashSet<_> = library.known_tracks().map(|t| t.uri.as_str()).collect();
    let mut candidates: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for track in library
        .tracks()
        .iter()
        .filter(|t| t.uri.starts_with("file:"))
    {
        let Ok(old) = path_from_file_uri(&track.uri) else {
            plan.missing += 1;
            continue;
        };
        match old.try_exists() {
            Ok(true) => continue,
            Err(_) => {
                plan.conflicts += 1;
                continue;
            }
            Ok(false) => {}
        }
        // Older imports don't record the selected music root. Try suffixes
        // at directory boundaries, never a recursive filename search.
        let mut found = HashSet::new();
        for ancestor in old.ancestors().skip(1) {
            let Ok(relative) = old.strip_prefix(ancestor) else {
                continue;
            };
            if !relative
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            {
                continue;
            }
            let path = folder.join(relative);
            if path.is_file() {
                found.insert(path);
            }
        }
        if found.is_empty() {
            plan.missing += 1;
            continue;
        }
        if found.len() != 1 {
            plan.conflicts += 1;
            continue;
        }
        let path = found.into_iter().next().unwrap();
        let Ok(canonical) = path.canonicalize() else {
            plan.conflicts += 1;
            continue;
        };
        if !canonical.starts_with(&folder) {
            plan.conflicts += 1;
            continue;
        }
        let Ok(file) = import_file(&canonical) else {
            plan.conflicts += 1;
            continue;
        };
        let uri = file_uri(&file.canonical_path);
        // A direct child has only a filename to go on. Require independent
        // agreement on title and artist, even for matching folder names.
        let direct = path.parent() == Some(folder.as_path());
        let disagrees = |tag: Option<&str>, saved: &str| {
            tag.map_or(direct, |s| !s.trim().eq_ignore_ascii_case(saved.trim()))
        };
        if reserved.contains(uri.as_str())
            || library.is_retained(&uri)
            || file.canonical_path != canonical
            || file.tags.duration.abs_diff(track.duration).as_millis() > 1000
            || disagrees(file.tags.title.as_deref(), &track.name)
            || disagrees(file.tags.artist.as_deref(), &track.art)
        {
            plan.conflicts += 1;
            continue;
        }
        candidates.entry(uri).or_default().push(track.uri.clone());
    }
    for (new, mut old) in candidates {
        if old.len() == 1 {
            plan.changes.insert(old.pop().unwrap(), new);
        } else {
            plan.conflicts += old.len();
        }
    }
    Ok(plan)
}

impl Services {
    pub async fn locate_music_folder(&self, folder: PathBuf) -> Result<RelinkPlan, UserMessage> {
        let library = self.library.read_snapshot();
        crate::tasks::spawn_blocking(move || preview(&library, &folder))
            .await
            .map_err(|e| e.to_string())?
    }

    pub async fn relink_music(self: &Arc<Self>, plan: RelinkPlan) -> Result<usize, UserMessage> {
        let services = Arc::clone(self);
        crate::tasks::spawn_blocking(move || {
            if plan.changes.is_empty() {
                return Ok(0);
            }
            let snapshot = services.library.read_snapshot();
            if preview(&snapshot, &plan.folder)? != plan {
                return Err("Files changed. Locate the music folder again.".into());
            }
            services.library.mutate(|library| {
                if *library != *snapshot {
                    return Err("Library changed. Locate the music folder again.".into());
                }
                library
                    .relink_files(&plan.changes)
                    .map_err(UserMessage::from)
            })?;
            services.emit(AppEvent::LibraryChanged)?;
            Ok(plan.matched())
        })
        .await
        .map_err(|e| e.to_string())?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_files::{commit_prepared, prepare_paths};
    use std::fs;
    fn song(p: &Path) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::copy(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../retune-audio/tests/fixtures/cc0-audio.mp3"),
            p,
        )
        .unwrap();
    }

    #[test]
    fn moved_folder_keeps_identity_overlay_and_unrelated_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let old = root.join("Old Music");
        let new = root.join("New Volume/Library");
        let mut library = Library::new();
        for name in [
            "Artist/Album/Song.mp3",
            "Other/Record/Song.mp3",
            "Other/Missing.mp3",
        ] {
            song(&old.join(name));
        }
        song(&root.join("stationary.mp3"));
        commit_prepared(
            &mut library,
            prepare_paths([&old, &root.join("stationary.mp3")]),
        );
        let uri = file_uri(&old.join("Artist/Album/Song.mp3"));
        let id = library.get_by_uri(&uri).unwrap().id;
        library
            .set_track_rating(id, retune_core::model::Rating::new(5))
            .unwrap();
        assert!(library.record_play(&uri, 123));
        let mut expected = library.get_by_uri(&uri).unwrap().clone();
        fs::create_dir_all(new.parent().unwrap()).unwrap();
        fs::rename(&old, &new).unwrap();
        fs::remove_file(new.join("Other/Missing.mp3")).unwrap();
        song(&new.join("Artist/Extra.mp3"));
        let plan = preview(&library, &new).unwrap();
        assert_eq!(
            (plan.matched(), plan.missing(), plan.conflicts()),
            (2, 1, 0)
        );
        assert!(library.get_by_uri(&uri).is_some());
        library.relink_files(&plan.changes).unwrap();
        expected.uri = file_uri(&new.join("Artist/Album/Song.mp3"));
        assert_eq!(library.get_by_uri(&expected.uri), Some(&expected));
        assert_eq!(library.tracks().len(), 4);
        let mut reopened =
            retune_core::io::import(&retune_core::io::export_json(&library)).unwrap();
        let summary = commit_prepared(
            &mut reopened,
            prepare_paths([new.join("Artist/Album/Song.mp3")]),
        );
        assert_eq!(summary.tracks, [id.0]);
        assert_eq!(summary.duplicates, 1);
    }

    #[tokio::test]
    async fn restore_prompts_for_missing_music_and_commits_relink_to_disk() {
        use crate::api::{load, Background, Host};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let backup = root.join("archive.zip");
        let old = root.join("Old/Album/file.mp3");
        let new = root.join("New");
        song(&old);
        let open = |folder: &Path| {
            let files = load(folder, Default::default()).unwrap();
            let services = Services::open(
                files,
                Host {
                    version: "test".into(),
                    development_credentials: true,
                    lastfm: None,
                    events: Arc::new(|_| Ok(())),
                    open_url: Arc::new(|_| Ok(())),
                },
            )
            .unwrap();
            services.start(Background::OnDemand);
            services
        };
        let source = open(&root.join("source"));
        source.import_local_files(vec![old.clone()]).await.unwrap();
        source.library.record_play(&file_uri(&old), 123).unwrap();
        source.back_up_retune(backup.clone()).await.unwrap();
        source.shutdown().await;
        fs::rename(root.join("Old"), &new).unwrap();
        let receiver = open(&root.join("staging"));
        let inspected = receiver.inspect_retune_backup(backup).await.unwrap();
        let fresh = root.join("fresh");
        drop(load(&fresh, Default::default()).unwrap());
        inspected.stage(&fresh).unwrap();
        receiver.shutdown().await;
        let restored = open(&fresh);
        assert!(restored.missing_after_restore());
        let plan = restored.locate_music_folder(new.clone()).await.unwrap();
        assert_eq!(restored.relink_music(plan).await.unwrap(), 1);
        restored.shutdown().await;
        let saved = crate::store::FsOverlayStore::new(&fresh)
            .load_with_fingerprints(None)
            .unwrap()
            .unwrap();
        let track = saved
            .get_by_uri(&file_uri(&new.join("Album/file.mp3")))
            .unwrap();
        assert_eq!(track.play_count, 1);
    }

    #[test]
    fn two_sources_cannot_claim_one_file() {
        let tmp = tempfile::tempdir().unwrap();
        let mut library = Library::new();
        for prefix in ["first", "second"] {
            let path = tmp.path().join(prefix).join("album/song.mp3");
            song(&path);
            commit_prepared(&mut library, prepare_paths([&path]));
            fs::remove_file(path).unwrap();
        }
        let new = tmp.path().join("new");
        song(&new.join("album/song.mp3"));
        let plan = preview(&library, &new).unwrap();
        assert_eq!((plan.matched(), plan.conflicts()), (0, 2));
    }
}
