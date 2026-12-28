//! The window of the Last.fm importer, shown by another installed program.
//!
//! Only one program can have the data folder open. The one with the window
//! therefore opens none, and sends its requests to this one, as lines of JSON
//! through its standard output. Its memory is free again once it is closed.
use super::{AppEvent, Services};
use crate::{
    handover::installed_frontend,
    message::{MessageCode, UserMessage},
    serve::{serve, Output},
    tasks,
};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::RecvTimeoutError,
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::sync::watch;

/// The argument that asks a program for only the window of the importer.
/// `docs/FRONTENDS.md` says what that program has to do.
pub const IMPORTER_WINDOW: &str = "--lastfm-importer";
/// Has the `language` setting for that program, which cannot read it before its
/// window opens. It is not set for the language of the system.
const LANGUAGE: &str = "RETUNE_LANGUAGE";
const OPENING: Duration = Duration::from_secs(30);

/// How long the program may take to quit by itself.
const QUITTING: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });

struct Open {
    /// None while it is quitting.
    program: Option<Running>,
    /// None once nothing more is served.
    output: Option<Output>,
    /// Changes when the program is gone.
    gone: watch::Receiver<()>,
}

struct Running {
    child: Child,
    _here: watch::Sender<()>,
}

impl Running {
    /// Waits for the program to quit, and stops it if it does not.
    fn quit(mut self) {
        let late = Instant::now() + QUITTING;
        while Instant::now() < late {
            match self.child.try_wait() {
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Ok(Some(_)) => return,
                Err(error) => return log::warn!("Lost the importer's program: {error}"),
            }
        }
        if let Err(error) = self.child.kill().and_then(|()| self.child.wait()) {
            log::warn!("Could not stop the importer's program: {error}");
        }
    }
}

#[derive(Default)]
pub(super) struct ImporterWindow {
    /// Stays until the program is gone, so there is never a second one.
    open: Mutex<Option<Open>>,
    /// A second request waits for the window of the first.
    opening: tokio::sync::Mutex<()>,
    /// No window opens any more.
    shut: Arc<AtomicBool>,
}

/// What to do when the importer is wanted.
enum Found {
    Nothing,
    Window(Output),
    /// It is closing.
    Leaving(watch::Receiver<()>),
}

impl ImporterWindow {
    fn open(&self) -> std::sync::MutexGuard<'_, Option<Open>> {
        self.open.lock().expect("importer window mutex poisoned")
    }

    pub(super) fn event(&self, event: &AppEvent) {
        if let Some(output) = self.open().as_ref().and_then(|open| open.output.as_ref()) {
            output.event(event);
        }
    }

    fn find(&self) -> Found {
        let mut open = self.open();
        let Some(open) = &mut *open else {
            return Found::Nothing;
        };
        let program = open.program.as_mut();
        let runs = program.is_some_and(|program| matches!(program.child.try_wait(), Ok(None)));
        match open.output.as_ref().filter(|output| !output.is_closed()) {
            Some(output) if runs => Found::Window(output.clone()),
            _ => Found::Leaving(open.gone.clone()),
        }
    }

    /// Returns when the program is gone. It quits by itself once nothing can
    /// come from here any more, or else is stopped, also if nobody waits.
    pub(super) async fn quit(&self) {
        let (program, mut gone) = {
            let mut open = self.open();
            let Some(open) = &mut *open else {
                return;
            };
            open.output = None;
            (open.program.take(), open.gone.clone())
        };
        if let Some(program) = program {
            tasks::spawn_blocking(move || program.quit());
        }
        while gone.changed().await.is_ok() {}
        // There can be another one by now.
        self.open().take_if(|open| open.program.is_none());
    }

    /// Also for a program that is still starting.
    pub(super) async fn shutdown(&self) {
        self.shut.store(true, Ordering::Release);
        self.quit().await;
        let _opening = self.opening.lock().await;
        self.quit().await;
    }
}

type Started = (Child, ChildStdin, BufReader<ChildStdout>);

/// Returns once the window is there.
fn start(program: PathBuf, language: Option<&str>, shut: &AtomicBool) -> std::io::Result<Started> {
    if shut.load(Ordering::Acquire) {
        return Err(std::io::Error::other("the player is quitting"));
    }
    let mut command = Command::new(program);
    match language {
        Some(language) => command.env(LANGUAGE, language),
        None => command.env_remove(LANGUAGE),
    };
    let mut child = command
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
    let late = Instant::now() + OPENING;
    let first = loop {
        match first.recv_timeout(Duration::from_millis(50)) {
            Err(RecvTimeoutError::Timeout)
                if Instant::now() < late && !shut.load(Ordering::Acquire) => {}
            first => break first,
        }
    };
    if let Ok(Ok((lines, line))) = first {
        let line: Value = serde_json::from_str(&line).unwrap_or_default();
        if line["method"] == "ready" && !shut.load(Ordering::Acquire) {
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
    pub async fn open_importer(self: &Arc<Self>, program: &str) -> Result<(), UserMessage> {
        let _opening = self.importer_window.opening.lock().await;
        match self.importer_window.find() {
            Found::Nothing => {}
            Found::Window(output) if output.notify("show", json!({})) => return Ok(()),
            Found::Window(_) => return Err(MessageCode::ImporterNotResponding.into()),
            Found::Leaving(mut gone) => while gone.changed().await.is_ok() {},
        }
        let name = program.to_owned();
        let settings = self.settings.shared();
        let shut = Arc::clone(&self.importer_window.shut);
        let started = tasks::spawn_blocking(move || {
            let path =
                installed_frontend(&name).ok_or_else(|| MessageCode::PlayerNotInstalled {
                    program: name.clone(),
                })?;
            start(path, settings.language.as_deref(), &shut).map_err(|error| {
                MessageCode::ImporterNotOpened
                    .saying(format!("Could not open the importer: {error}"))
            })
        });
        let (child, input, lines) = started.await.map_err(|error| error.to_string())??;
        let output = Output::new(input);
        let (here, gone) = watch::channel(());
        *self.importer_window.open() = Some(Open {
            program: Some(Running { child, _here: here }),
            output: Some(output.clone()),
            gone,
        });
        let services = Arc::clone(self);
        let serving = tasks::spawn(async move {
            if let Err(error) = serve(&services, lines, &output).await {
                log::warn!("The importer's window stopped: {error}");
            }
            // The program only sees the end of its input once both are gone.
            drop(output);
            if let Some(open) = &mut *services.importer_window.open() {
                open.output = None;
            }
            services.set_importer_open(false);
            services.importer_window.quit().await;
        });
        self.background
            .lock()
            .expect("background tasks mutex poisoned")
            .push(serving.abort_handle());
        Ok(())
    }

    /// For the importer's window, which cannot show the account's settings.
    /// The frontend gets an event to show them.
    pub fn show_lastfm_settings(&self) -> Result<(), UserMessage> {
        self.emit(AppEvent::LastfmSettingsWanted)
            .map_err(Into::into)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::lastfm::{connection, importer};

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
        let path = file.into_temp_path();
        // Linux does not start a file that is open for writing. If this process
        // wrote it, a program that another test starts could still have it open.
        let write =
            r#"printf '#!/bin/sh\n%s' "$1" > "$0.new" && chmod 700 "$0.new" && mv "$0.new" "$0""#;
        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", write]).arg(&path).arg(script);
        assert!(shell.status().unwrap().success());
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
        let id = running(&services);
        services.shutdown().await;
        assert!(is_gone(id));
    }

    fn running(services: &Services) -> u32 {
        let open = services.importer_window.open();
        open.as_ref().unwrap().program.as_ref().unwrap().child.id()
    }

    fn is_gone(id: u32) -> bool {
        let mut state = Command::new("/bin/ps");
        state.args(["-o", "stat=", "-p", &id.to_string()]);
        state.output().unwrap().stdout.is_empty()
    }

    #[tokio::test]
    async fn a_program_that_does_not_quit_is_stopped_with_this_one() {
        let data = tempfile::tempdir().unwrap();
        let services = services(data.path());
        let window = program("echo '{\"jsonrpc\":\"2.0\",\"method\":\"ready\"}'\nexec sleep 60");
        services.open_importer(name(&window)).await.unwrap();
        let id = running(&services);
        assert!(!is_gone(id));
        services.shutdown().await;
        assert!(is_gone(id));
        assert!(services.importer_window.open().is_none());
    }

    #[tokio::test]
    async fn the_window_opens_in_the_saved_language() {
        let data = tempfile::tempdir().unwrap();
        let services = services(data.path());
        for (language, expected) in [(Some("pt-BR"), "pt-BR"), (None, "none")] {
            let save = |settings: &mut crate::settings::Settings| {
                settings.language = language.map(Into::into);
                Ok(())
            };
            services.settings.mutate(save, |_, _| Ok(())).await.unwrap();
            let window = program(&format!(
                "[ \"${{{LANGUAGE}-none}}\" = {expected} ] || exit 1\n\
                 echo '{{\"jsonrpc\":\"2.0\",\"method\":\"ready\"}}'"
            ));
            services.open_importer(name(&window)).await.unwrap();
            until("closed", || services.importer_window.open().is_none()).await;
        }
    }

    #[tokio::test]
    async fn there_is_one_window_however_the_last_one_ends() {
        const READY: &str = r#"echo '{"jsonrpc":"2.0","method":"ready"}'"#;
        let data = tempfile::tempdir().unwrap();
        let services = services(data.path());
        let running = data.path().join("running");
        let twice = data.path().join("twice");
        // Another one may only start once this one is gone.
        let around = |end: &str| {
            let (running, twice) = (running.display(), twice.display());
            format!(
                "mkdir '{running}' || touch '{twice}'\n{READY}\n{end}\n\
                 rmdir '{running}'\n"
            )
        };
        for end in [
            // At once, while the server may still be finishing.
            "",
            // Says nothing more, and leaves when nothing more can come.
            "exec 1>&-\ncat > /dev/null",
        ] {
            let window = program(&around(end));
            for _ in 0..5 {
                services.open_importer(name(&window)).await.unwrap();
                let closing = || !matches!(services.importer_window.find(), Found::Window(_));
                until("closing", closing).await;
            }
            until("closed", || services.importer_window.open().is_none()).await;
        }
        assert!(!twice.exists());
        // One that never leaves is stopped.
        let window = program(&format!("{READY}\nexec 1>&-\nexec sleep 60"));
        services.open_importer(name(&window)).await.unwrap();
        until("stopped", || services.importer_window.open().is_none()).await;
    }

    #[tokio::test]
    async fn quitting_also_stops_a_window_that_is_still_opening() {
        let data = tempfile::tempdir().unwrap();
        let services = services(data.path());
        let started = data.path().join("started");
        let window = program(&format!("echo $$ > '{}'\nexec sleep 60", started.display()));
        let id = || {
            let id = std::fs::read_to_string(&started).ok()?;
            id.trim().parse().ok()
        };
        let (first, second, ()) = tokio::join!(
            services.open_importer(name(&window)),
            // This one waits for the first.
            services.open_importer(name(&window)),
            async {
                until("started", || id().is_some()).await;
                services.shutdown().await;
                assert!(is_gone(id().unwrap()));
            }
        );
        let (first, second) = (first.unwrap_err(), second.unwrap_err());
        assert!(first.message.contains("did not open"), "{first}");
        assert!(second.message.contains("quitting"), "{second}");
        assert!(services.importer_window.open().is_none());
    }

    #[tokio::test]
    async fn a_window_that_does_not_read_is_not_replaced() {
        let data = tempfile::tempdir().unwrap();
        let services = services(data.path());
        let window = program("echo '{\"jsonrpc\":\"2.0\",\"method\":\"ready\"}'\nexec sleep 60");
        services.open_importer(name(&window)).await.unwrap();
        let first = running(&services);
        for _ in 0..20_000 {
            services.importer_window.event(&AppEvent::LastfmChanged);
        }
        let error = services.open_importer(name(&window)).await.unwrap_err();
        assert!(error.message.contains("does not respond"), "{error}");
        assert_eq!(running(&services), first);
        services.shutdown().await;
        assert!(is_gone(first));
    }

    #[tokio::test]
    async fn a_program_without_the_window_is_a_problem_to_show() {
        let data = tempfile::tempdir().unwrap();
        let services = services(data.path());
        for script in ["exit 1", "echo hello\nsleep 60"] {
            let window = program(script);
            let error = services.open_importer(name(&window)).await.unwrap_err();
            assert!(error.message.contains("did not open"), "{error}");
        }
        let error = services.open_importer("no-such-frontend").await;
        assert!(error.unwrap_err().message.contains("not installed"));
        assert!(services.importer_window.open().is_none());
    }
}
