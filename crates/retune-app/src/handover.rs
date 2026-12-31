//! Frontends that are installed next to each other, and what one leaves for
//! the next: the choice of frontend, and what was playing.
use crate::{
    durable_file,
    message::{MessageCode, UserMessage},
    playback::PlaybackSession,
    unix_now,
};
use serde::{Deserialize, Serialize};
use std::{
    ffi::{OsStr, OsString},
    fs, io,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

const FILE: &str = "handover.json";
/// Exists from when a chosen frontend starts until its window is there.
const OPENING: &str = "frontend-opening";
/// Enough for the queue of a library with a million tracks.
const MAX_BYTES: u64 = 512 * 1024 * 1024;
/// How long the next program waits for the last one to save and quit. Later,
/// nobody expects their music to go on.
const LIMIT_SECS: u64 = 30;
/// Names the frontend to open, whatever the settings say.
const FRONTEND: &str = "RETUNE_FRONTEND";
const DATA_DIR: &str = "RETUNE_DATA_DIR";

/// The last program had this folder open until just now.
#[derive(Deserialize, Serialize)]
pub(crate) struct Handover {
    at: u64,
    /// What was playing.
    pub session: Option<PlaybackSession>,
}

pub(crate) fn write(folder: &Path, session: Option<PlaybackSession>) -> io::Result<()> {
    let at = unix_now();
    let bytes = serde_json::to_vec(&Handover { at, session })?;
    durable_file::atomic_write(&folder.join(FILE), &bytes, Some(0o600))
}

/// Leaves the folder and what was playing to another installed frontend, and
/// starts that.
pub(crate) fn leave(
    folder: &Path,
    program: &str,
    session: Option<PlaybackSession>,
) -> Result<(), UserMessage> {
    start_after(write(folder, session), folder, program)
}

fn start_after(written: io::Result<()>, folder: &Path, program: &str) -> Result<(), UserMessage> {
    let started = written
        .map_err(|error| UserMessage::from(error.to_string()))
        .and_then(|()| start_frontend(program, folder));
    if started.is_err() {
        // A write that failed can have left the file as well.
        let _ = fs::remove_file(folder.join(FILE));
    }
    started
}

/// Whether this program was started to be the frontend. What the last one
/// left is only for that one, not for a command that runs in between.
pub(crate) fn is_successor() -> bool {
    std::env::var(FRONTEND).is_ok_and(|name| own_name() == Some(name))
}

/// It is only good once.
pub(crate) fn take(folder: &Path) -> Option<Handover> {
    let path = folder.join(FILE);
    let bytes = durable_file::read_limited(&path, MAX_BYTES);
    if let Err(error) = fs::remove_file(&path) {
        if error.kind() != io::ErrorKind::NotFound {
            log::warn!("Could not remove {}: {error}", path.display());
        }
        return None;
    }
    serde_json::from_slice(&bytes.ok()?)
        .inspect_err(|error| log::warn!("Could not read what was playing: {error}"))
        .ok()
        .filter(|handover: &Handover| is_recent(handover.at))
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
    let mut parts = Path::new(program).components();
    let (Some(Component::Normal(_)), None) = (parts.next(), parts.next()) else {
        return None;
    };
    let own = std::env::current_exe().ok()?.canonicalize().ok()?;
    let name = format!("{program}{}", std::env::consts::EXE_SUFFIX);
    // A link could lead out of the folder.
    let path = own.with_file_name(name).canonicalize().ok()?;
    (path.is_file() && path.parent() == own.parent()).then_some(path)
}

/// Opens another installed frontend on this data folder. It waits up to half
/// a minute for this program to quit.
pub fn start_frontend(program: &str, data_folder: &Path) -> Result<(), UserMessage> {
    let named = || program.to_owned();
    let path = installed_frontend(program)
        .ok_or_else(|| MessageCode::PlayerNotInstalled { program: named() })?;
    let failed = |error: String| {
        MessageCode::PlayerNotStarted { program: named() }
            .saying(format!("Could not start {program}: {error}"))
    };
    let mut command = match mac_app(&path) {
        // macOS keeps the windows of a program that it did not open itself
        // behind others. The app's main program then becomes the chosen one.
        Some(app) => {
            let variable = |name: &str, value: &OsStr| {
                let mut text = OsString::from(format!("{name}="));
                text.push(value);
                text
            };
            let mut open = Command::new("/usr/bin/open");
            open.arg("-n")
                .arg("--env")
                .arg(variable(FRONTEND, program.as_ref()))
                .arg("--env")
                .arg(variable(DATA_DIR, data_folder.as_ref()))
                .arg(app);
            let output = open.output().map_err(|error| failed(error.to_string()))?;
            if output.status.success() {
                return Ok(());
            }
            let error = String::from_utf8_lossy(&output.stderr);
            return Err(failed(error.trim().to_owned()));
        }
        None => command(&path, data_folder),
    };
    // Closing a terminal ends its process group.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    command
        .env(FRONTEND, program)
        .stdin(Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|error| failed(error.to_string()))
}

/// The Mac app that contains a program.
fn mac_app(program: &Path) -> Option<&Path> {
    let folder = program.parent()?;
    let app = folder.parent()?.parent()?;
    let inside = folder.ends_with("Contents/MacOS") && app.extension()? == "app";
    (cfg!(target_os = "macos") && inside).then_some(app)
}

fn command(path: &Path, data_folder: &Path) -> Command {
    let mut command = Command::new(path);
    command.env(DATA_DIR, data_folder);
    command
}

/// The installed frontend to run instead of this one: the one that is being
/// switched to, or else the one that the user had last. Ask before opening a
/// window. An app's main program has to ask, because it is always the first.
/// One that did not get as far as its window last time is not tried again.
/// `known` names the ones that belong to this app. The folder can have other
/// programs, and the settings are a file that anything can change.
pub fn chosen_frontend(data_folder: &Path, known: &[&str]) -> Option<Command> {
    let frontend = std::env::var(FRONTEND).ok().or_else(|| {
        let frontend = saved_setting(data_folder, "frontend")?;
        Some(frontend).filter(|name| !name.is_empty())
    })?;
    if own_name()? == frontend || !known.contains(&frontend.as_str()) {
        return None;
    }
    let path = installed_frontend(&frontend)?;
    let opening = data_folder.join(OPENING);
    if opening.exists() {
        opened(data_folder);
        return None;
    }
    // Without a data folder there is no choice to be stuck with.
    let _ = fs::write(opening, []);
    let mut command = command(&path, data_folder);
    command.env(FRONTEND, frontend);
    Some(command)
}

/// The `language` setting, for a window that is created before the services are
/// open. `None` stands for the language of the system.
pub fn saved_language(data_folder: &Path) -> Option<String> {
    saved_setting(data_folder, "language")
}

/// A text in the settings, without opening them.
fn saved_setting(data_folder: &Path, name: &str) -> Option<String> {
    if let Some(value) = crate::archive::staged_setting(data_folder, name) {
        return (!value.is_empty()).then_some(value);
    }
    let settings = fs::read(data_folder.join("settings.json")).ok()?;
    let settings: serde_json::Value = serde_json::from_slice(&settings).ok()?;
    Some(settings.get(name)?.as_str()?.to_owned())
}

/// The window of this frontend is there.
pub(crate) fn opened(data_folder: &Path) {
    let _ = fs::remove_file(data_folder.join(OPENING));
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
        assert!(take(folder.path()).is_some_and(|last| last.session.is_none()));
        assert!(!is_coming(folder.path()));
        assert!(take(folder.path()).is_none());

        let session = r#"{"tracks":[],"order":[],"index":0,"stopped":false,"place":
            {"playing":true,"position_ms":0,"counted":false,"played_ms":0,"skipped":false}}"#;
        let leave = |at: u64| {
            let text = format!(r#"{{"at":{at},"session":{session}}}"#);
            fs::write(folder.path().join(FILE), text).unwrap();
            take(folder.path()).is_some_and(|last| last.session.is_some())
        };
        assert!(leave(unix_now()));
        assert!(!leave(unix_now() - LIMIT_SECS - 5));
        assert!(!folder.path().join(FILE).exists());
        assert!(!is_recent(0));
    }

    #[test]
    fn nothing_is_left_for_a_program_that_did_not_start() {
        let folder = tempfile::tempdir().unwrap();
        assert!(leave(folder.path(), "no-such-frontend", None).is_err());
        assert!(!is_coming(folder.path()));

        // The file is there, but the write says that it failed.
        let written = durable_file::atomic_write_with_failure(
            &folder.path().join(FILE),
            b"{}",
            None,
            durable_file::FailureStage::ParentSync,
        );
        assert!(written.is_err() && is_coming(folder.path()));
        assert!(start_after(written, folder.path(), "any").is_err());
        assert!(!is_coming(folder.path()));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_folder_is_not_a_frontend() {
        let own = std::env::current_exe().unwrap();
        let name = format!("retune-test-link-{}", std::process::id());
        let link = own.with_file_name(&name);
        std::os::unix::fs::symlink("/bin/ls", &link).unwrap();
        let found = installed_frontend(&name);
        fs::remove_file(link).unwrap();
        assert_eq!(found, None);
    }

    #[test]
    fn the_language_can_be_read_before_the_settings_are_open() {
        let folder = tempfile::tempdir().unwrap();
        let read = |text: &str| {
            fs::write(folder.path().join("settings.json"), text).unwrap();
            saved_language(folder.path())
        };
        assert_eq!(saved_language(folder.path()), None);
        assert_eq!(
            read(r#"{"language":"de","volume":7}"#).as_deref(),
            Some("de")
        );
        assert_eq!(read(r#"{"language":null}"#), None);
        assert_eq!(read("damaged"), None);
    }

    #[test]
    fn only_an_installed_frontend_is_chosen() {
        let folder = tempfile::tempdir().unwrap();
        let choose = |name: &str| {
            let text = format!(r#"{{"frontend":"{name}","theme":"system"}}"#);
            fs::write(folder.path().join("settings.json"), text).unwrap();
            chosen_frontend(folder.path(), &[name]).is_some()
        };
        assert!(chosen_frontend(folder.path(), &[]).is_none(), "no settings");
        assert!(!choose(""));
        assert!(!choose("no-such-frontend"));
        assert!(!choose(&own_name().unwrap()));

        let name = format!("retune-test-frontend-{}", std::process::id());
        let program = std::env::current_exe()
            .unwrap()
            .with_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        fs::write(&program, "").unwrap();
        assert!(!choose(&format!("./{name}")));
        assert!(!choose(program.with_extension("").to_str().unwrap()));
        let unknown = chosen_frontend(folder.path(), &["another"]);
        assert!(unknown.is_none(), "not one of this app's");
        let tries = [(); 3].map(|()| choose(&name));
        opened(folder.path());
        let after_opening = choose(&name);
        fs::remove_file(program).unwrap();
        assert_eq!(tries, [true, false, true], "it crashed the first time");
        assert!(after_opening);
        assert!(start_frontend("no-such-frontend", folder.path()).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_program_in_a_mac_app_is_opened_through_the_app() {
        let app = |path: &'static str| mac_app(Path::new(path));
        let retune = Path::new("/Applications/My Retune.app");
        let program = "/Applications/My Retune.app/Contents/MacOS/retroamp";
        assert_eq!(app(program), Some(retune));
        assert_eq!(app("/usr/local/bin/retroamp"), None);
        assert_eq!(app("/target/release/retroamp"), None);
    }
}
