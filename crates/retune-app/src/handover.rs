//! Frontends that are installed next to each other, and what one leaves for
//! the next: the choice of frontend, and what was playing.
use crate::{durable_file, playback::PlaybackSession, unix_now};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const FILE: &str = "handover.json";
/// Enough for the queue of a library with a million tracks.
const MAX_BYTES: u64 = 512 * 1024 * 1024;
/// How long the next program waits for the last one to save and quit. Later,
/// nobody expects their music to go on.
const LIMIT_SECS: u64 = 30;
/// Tells a frontend that it was chosen, whatever the settings say.
const CHOSEN: &str = "RETUNE_CHOSEN";
const DATA_DIR: &str = "RETUNE_DATA_DIR";

#[derive(Deserialize, Serialize)]
struct Handover {
    at: u64,
    session: Option<PlaybackSession>,
}

pub(crate) fn write(folder: &Path, session: Option<PlaybackSession>) -> io::Result<()> {
    let at = unix_now();
    let bytes = serde_json::to_vec(&Handover { at, session })?;
    durable_file::atomic_write(&folder.join(FILE), &bytes, Some(0o600))
}

/// It is only good once.
pub(crate) fn take(folder: &Path) -> Option<PlaybackSession> {
    let path = folder.join(FILE);
    let bytes = durable_file::read_limited(&path, MAX_BYTES);
    if let Err(error) = fs::remove_file(&path) {
        if error.kind() != io::ErrorKind::NotFound {
            log::warn!("Could not remove {}: {error}", path.display());
        }
        return None;
    }
    let handover: Handover = serde_json::from_slice(&bytes.ok()?)
        .inspect_err(|error| log::warn!("Could not read what was playing: {error}"))
        .ok()?;
    handover.session.filter(|_| is_recent(handover.at))
}

/// Whether another program is about to leave this folder to us.
pub(crate) fn is_coming(folder: &Path) -> bool {
    fs::metadata(folder.join(FILE))
        .and_then(|file| file.modified())
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .is_some_and(|at| is_recent(at.as_secs()))
}

fn is_recent(at: u64) -> bool {
    unix_now().abs_diff(at) <= LIMIT_SECS
}

/// The data folder of an installed frontend. `RETUNE_DATA_DIR` replaces it.
pub fn data_folder(identifier: &str) -> Option<PathBuf> {
    std::env::var_os(DATA_DIR)
        .map(PathBuf::from)
        .or_else(|| Some(dirs::data_dir()?.join(identifier)))
}

/// The program of a frontend in the same folder as this one, if it is there.
pub fn installed_frontend(program: &str) -> Option<PathBuf> {
    let own = std::env::current_exe().ok()?;
    let name = format!("{program}{}", std::env::consts::EXE_SUFFIX);
    Some(own.with_file_name(name)).filter(|path| path.is_file())
}

/// Starts another installed frontend on this data folder. It waits up to half
/// a minute for this program to quit.
pub fn start_frontend(program: &str, data_folder: &Path) -> Result<(), String> {
    let mut command = command(program, data_folder)
        .ok_or_else(|| format!("{program} is not installed next to this program."))?;
    // Closing a terminal ends its process group.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    command
        .env(CHOSEN, "1")
        .stdin(Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|error| format!("Could not start {program}: {error}"))
}

fn command(program: &str, data_folder: &Path) -> Option<Command> {
    let mut command = Command::new(installed_frontend(program)?);
    command.env(DATA_DIR, data_folder);
    Some(command)
}

/// The installed frontend that the user last switched to, unless it is this
/// one. Run it instead of opening a window.
pub fn chosen_frontend(data_folder: &Path) -> Option<Command> {
    #[derive(Default, Deserialize)]
    struct Choice {
        #[serde(default)]
        frontend: String,
    }
    if std::env::var_os(CHOSEN).is_some() {
        return None;
    }
    let settings = fs::read(data_folder.join("settings.json")).ok()?;
    let Choice { frontend } = serde_json::from_slice(&settings).unwrap_or_default();
    let known = !frontend.is_empty() && own_name().is_some_and(|own| own != frontend);
    known.then(|| command(&frontend, data_folder)).flatten()
}

pub(crate) fn own_name() -> Option<String> {
    let own = std::env::current_exe().ok()?;
    Some(own.file_stem()?.to_str()?.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_playing_is_good_once_and_not_for_long() {
        let folder = tempfile::tempdir().unwrap();
        assert!(!is_coming(folder.path()));
        write(folder.path(), None).unwrap();
        assert!(is_coming(folder.path()));
        assert!(take(folder.path()).is_none());
        assert!(!is_coming(folder.path()));

        let session = r#"{"tracks":[],"order":[],"index":0,"stopped":false,"place":
            {"playing":true,"position_ms":0,"counted":false,"played_ms":0,"skipped":false}}"#;
        let leave = |at: u64| {
            let text = format!(r#"{{"at":{at},"session":{session}}}"#);
            fs::write(folder.path().join(FILE), text).unwrap();
            take(folder.path()).is_some()
        };
        assert!(leave(unix_now()));
        assert!(!leave(unix_now() - LIMIT_SECS - 5));
        assert!(!folder.path().join(FILE).exists());
        assert!(!is_recent(0));
    }

    #[test]
    fn only_an_installed_frontend_is_chosen() {
        let folder = tempfile::tempdir().unwrap();
        let choose = |name: &str| {
            let text = format!(r#"{{"frontend":"{name}","theme":"system"}}"#);
            fs::write(folder.path().join("settings.json"), text).unwrap();
            chosen_frontend(folder.path()).is_some()
        };
        assert!(chosen_frontend(folder.path()).is_none(), "no settings");
        assert!(!choose(""));
        assert!(!choose("no-such-frontend"));
        assert!(!choose(&own_name().unwrap()));
        assert!(start_frontend("no-such-frontend", folder.path()).is_err());
    }
}
