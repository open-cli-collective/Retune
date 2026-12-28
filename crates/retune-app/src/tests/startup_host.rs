//! A host with no desktop, window or IPC opens app data, recovers an
//! interrupted sync, edits the library and reopens it.
use crate::{
    message::MessageCode,
    settings::Theme,
    spotify_sync_commit::{Change, Journal, Store},
    startup,
    store::{
        FsOverlayStore, FsSettingsStore, FsSpotifyLibraryStore, LibraryState, OverlayStore,
        Settings, SpotifyLibraryState,
    },
    transaction::JournalStore,
};
use retune_core::model::{Library, NewTrack, Rating};

fn library(names: &[&str]) -> Library {
    let mut library = Library::new();
    library.add_all(names.iter().map(|name| NewTrack {
        uri: format!("spotify:track:{name}"),
        name: (*name).into(),
        ..Default::default()
    }));
    library
}

#[test]
fn recovers_an_interrupted_sync_then_edits_and_reopens() {
    let dir = tempfile::tempdir().unwrap();
    let (before, after) = (library(&["old"]), library(&["old", "new"]));
    let member = |account: &str| SpotifyLibraryState {
        account_id: account.into(),
        ..Default::default()
    };
    let dark = Settings {
        theme: Theme::Dark,
        ..Default::default()
    };
    FsOverlayStore::new(dir.path()).save(&before).unwrap();
    FsSpotifyLibraryStore::new(dir.path())
        .save(&member("before"))
        .unwrap();
    FsSettingsStore::new(dir.path())
        .save(&Settings::default())
        .unwrap();
    // The process stopped after recording the sync and before applying it.
    Store::new(dir.path())
        .save(&Journal::applying(
            Change {
                before: member("before"),
                after: member("after"),
            },
            Change {
                before,
                after: after.clone(),
            },
            Change {
                before: Settings::default(),
                after: dark.clone(),
            },
        ))
        .unwrap();

    let files = startup::load(dir.path(), startup::FirstLibrary::Demo).unwrap();
    assert_eq!(files.library, after);
    assert_eq!(files.spotify_library.account_id, "after");
    assert_eq!(files.settings, dark);
    assert!(files.recovery_notice.is_none());
    assert!(Store::new(dir.path()).load().unwrap().is_none());

    let owner = LibraryState::from_checkpoint(
        files.library,
        FsOverlayStore::new(dir.path()),
        Default::default(),
        files.fingerprints,
    );
    let id = owner.read_snapshot().tracks()[1].id;
    owner.click_track_star(id, Rating::new(4).unwrap()).unwrap();
    let edited = owner.read_snapshot();
    drop((owner, files.lock));
    let reopened = startup::load(dir.path(), startup::FirstLibrary::Demo).unwrap();
    assert_eq!(reopened.library, *edited);
    assert_ne!(reopened.library, after);
}

#[test]
fn a_new_install_saves_the_library_its_host_chose() {
    let dir = tempfile::tempdir().unwrap();
    let files = startup::load(dir.path(), startup::FirstLibrary::Demo).unwrap();
    let first = files.library.clone();
    assert!(!first.tracks().is_empty());
    let second = startup::load(dir.path(), startup::FirstLibrary::Empty);
    let refused = second.err().expect("one program at a time");
    let folder = dir.path().display().to_string();
    assert_eq!(refused.reason, MessageCode::FolderInUse { folder });
    drop(files);
    let again = startup::load(dir.path(), startup::FirstLibrary::Empty).unwrap();
    assert_eq!(again.library, first);
}

#[test]
fn the_next_program_waits_until_the_last_one_has_quit() {
    let dir = tempfile::tempdir().unwrap();
    let open_as = |successor| startup::load_as(dir.path(), startup::FirstLibrary::Empty, successor);
    let open = || open_as(true);
    let last = open().unwrap();
    crate::handover::write(dir.path(), None).unwrap();
    assert!(open_as(false).is_err(), "a command does not wait");
    std::thread::scope(|threads| {
        let next = threads.spawn(|| open().map(drop).map_err(|error| error.to_string()));
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!next.is_finished());
        drop(last);
        assert_eq!(next.join().unwrap(), Ok(()));
    });
    crate::handover::write(dir.path(), None).unwrap();
    assert!(open_as(false).unwrap().handover.is_none());
    assert!(open().unwrap().handover.is_some(), "still there");
    let _open = open().unwrap();
    assert!(open().is_err(), "a handover is only good once");
}
