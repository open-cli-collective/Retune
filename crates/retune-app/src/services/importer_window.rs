//! The window of the Last.fm importer, shown by another installed program.
//!
//! Only one program can have the data folder open. The one with the window
//! therefore opens none, and sends its requests to this one, as lines of JSON
//! through its standard output. Its memory is free again once it is closed.
use super::{AppEvent, Services};
use crate::{
    handover::installed_frontend,
    serve::{serve, Output},
    tasks,
};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

/// The argument that asks a program for only the window of the importer.
/// `docs/FRONTENDS.md` says what that program has to do.
pub const IMPORTER_WINDOW: &str = "--lastfm-importer";
const OPENING: Duration = Duration::from_secs(30);

struct Open {
    program: Child,
    output: Output,
}

#[derive(Default)]
pub(super) struct ImporterWindow {
    open: Mutex<Option<Open>>,
    /// A second request waits for the window of the first.
    opening: tokio::sync::Mutex<()>,
}

impl ImporterWindow {
    fn open(&self) -> std::sync::MutexGuard<'_, Option<Open>> {
        self.open.lock().expect("importer window mutex poisoned")
    }

    pub(super) fn event(&self, event: &AppEvent) {
        if let Some(open) = &*self.open() {
            open.output.event(event);
        }
    }

    /// The program quits when nothing can come from here any more.
    pub(super) fn close(&self) {
        self.open().take();
    }

    /// Brings the window to the front, if it is there.
    fn show(&self) -> bool {
        self.open().as_mut().is_some_and(|open| {
            matches!(open.program.try_wait(), Ok(None)) && open.output.notify("show", json!({}))
        })
    }

    fn is(&self, program: u32) -> bool {
        self.open()
            .as_ref()
            .is_some_and(|open| open.program.id() == program)
    }
}

type Started = (Child, ChildStdin, BufReader<ChildStdout>);

/// Returns once the window is there.
fn start(program: PathBuf) -> std::io::Result<Started> {
    let mut child = Command::new(program)
        .arg(IMPORTER_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let input = child.stdin.take().expect("its input is a pipe");
    let mut lines = BufReader::new(child.stdout.take().expect("its output is a pipe"));
    let (said, first) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let read = lines.read_line(&mut line);
        let _ = said.send(read.map(|_| (lines, line)));
    });
    let first = first.recv_timeout(OPENING);
    if let Ok(Ok((lines, line))) = first {
        let line: Value = serde_json::from_str(&line).unwrap_or_default();
        if line["method"] == "ready" {
            return Ok((child, input, lines));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(std::io::Error::other("its window did not open"))
}

impl Services {
    /// Opens the importer in a window of another installed frontend, by the
    /// name of its program, or brings that window to the front. Everything
    /// goes on here meanwhile. For frontends without an importer.
    pub async fn open_importer(self: &Arc<Self>, program: &str) -> Result<(), String> {
        let _opening = self.importer_window.opening.lock().await;
        if self.importer_window.show() {
            return Ok(());
        }
        let name = program.to_owned();
        let started = tasks::spawn_blocking(move || {
            let path = installed_frontend(&name)
                .ok_or_else(|| format!("{name} is not installed next to this program."))?;
            start(path).map_err(|error| format!("Could not open the importer: {error}"))
        });
        let (program, input, lines) = started.await.map_err(|error| error.to_string())??;
        let id = program.id();
        let output = Output::new(input);
        *self.importer_window.open() = Some(Open {
            program,
            output: output.clone(),
        });
        let services = Arc::clone(self);
        let serving = tasks::spawn(async move {
            if let Err(error) = serve(&services, lines, &output).await {
                log::warn!("The importer's window stopped: {error}");
            }
            // It may be open again by now.
            if services.importer_window.is(id) {
                let closed = services.importer_window.open().take();
                services.set_importer_open(false);
                if let Some(mut closed) = closed {
                    let _ = tasks::spawn_blocking(move || closed.program.wait()).await;
                }
            }
        });
        self.background
            .lock()
            .expect("background tasks mutex poisoned")
            .push(serving.abort_handle());
        Ok(())
    }

    /// For the importer's window, which cannot show the account's settings.
    /// The frontend gets an event to show them.
    pub fn show_lastfm_settings(&self) -> Result<(), String> {
        self.emit(AppEvent::LastfmSettingsWanted)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::lastfm::{connection, importer};
    use std::os::unix::fs::PermissionsExt;

    fn services(data: &std::path::Path) -> Arc<Services> {
        Arc::new(Services::for_test(
            data,
            Default::default(),
            Default::default(),
            connection::Service::new_for_test(data, true, false),
            importer::Service::new(data),
        ))
    }

    /// A program next to this one, as an installed frontend is.
    fn program(script: &str) -> tempfile::TempPath {
        let own = std::env::current_exe().unwrap().canonicalize().unwrap();
        let file = tempfile::NamedTempFile::new_in(own.parent().unwrap()).unwrap();
        std::fs::write(file.path(), format!("#!/bin/sh\n{script}")).unwrap();
        let path = file.into_temp_path();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    fn name(path: &std::path::Path) -> &str {
        path.file_name().unwrap().to_str().unwrap()
    }

    async fn until(what: &str, done: impl Fn() -> bool) {
        for _ in 0..1_000 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{what}");
    }

    #[tokio::test]
    async fn the_window_gets_replies_and_events_until_it_closes() {
        let data = tempfile::tempdir().unwrap();
        let services = services(data.path());
        let heard = data.path().join("heard");
        let ask = r#"{"jsonrpc":"2.0","id":7,"method":"getImport"}"#;
        let script = format!(
            "[ \"$1\" = {IMPORTER_WINDOW} ] || exit 1\n\
             echo '{{\"jsonrpc\":\"2.0\",\"method\":\"ready\"}}'\necho '{ask}'\n\
             while read -r line; do echo \"$line\" >> '{}'\n\
             case \"$line\" in *lastfmChanged*) exit;; esac; done\n",
            heard.display()
        );
        let window = program(&script);
        let has =
            |text: &str| std::fs::read_to_string(&heard).is_ok_and(|lines| lines.contains(text));
        services.open_importer(name(&window)).await.unwrap();
        until("a reply", || has("\"id\":7")).await;
        // The same window again.
        services.open_importer(name(&window)).await.unwrap();
        until("to the front", || has("\"method\":\"show\"")).await;
        services.importer_window.event(&AppEvent::LastfmChanged);
        until("closed", || services.importer_window.open().is_none()).await;
        // And a new one.
        services.open_importer(name(&window)).await.unwrap();
        assert!(services.importer_window.open().is_some());
        // It leaves with this program.
        let id = services
            .importer_window
            .open()
            .as_ref()
            .unwrap()
            .program
            .id();
        services.shutdown().await;
        let gone = || {
            let mut state = Command::new("/bin/ps");
            state.args(["-o", "stat=", "-p", &id.to_string()]);
            let state = state.output().unwrap().stdout;
            state.is_empty() || state.starts_with(b"Z")
        };
        until("gone", gone).await;
    }

    #[tokio::test]
    async fn a_program_without_the_window_is_a_problem_to_show() {
        let data = tempfile::tempdir().unwrap();
        let services = services(data.path());
        for script in ["exit 1", "echo hello\nsleep 60"] {
            let window = program(script);
            let error = services.open_importer(name(&window)).await.unwrap_err();
            assert!(error.contains("did not open"), "{error}");
        }
        let error = services.open_importer("no-such-frontend").await;
        assert!(error.unwrap_err().contains("not installed"));
        assert!(services.importer_window.open().is_none());
    }
}
