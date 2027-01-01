mod args;
#[cfg(test)]
mod coverage;
mod output;
mod run;

use args::{Action, Cli, Line, LineAction};
use clap::{error::ErrorKind, CommandFactory, Parser};
use output::print;
use retune_app::{
    api::{
        self, credentials_from, serve, AppEvent, Background, Host, Output, Services, UserMessage,
    },
    tasks,
};
use serde_json::json;
use std::{
    io::{BufRead, BufReader, IsTerminal},
    path::Path,
    process::ExitCode,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(Action::Schema) = cli.action {
        print(&api::schema());
        return ExitCode::SUCCESS;
    }
    let Some(data_dir) = cli.data_dir else {
        Cli::command()
            .error(
                ErrorKind::MissingRequiredArgument,
                "Choose a folder with --data-dir or RETUNE_DATA_DIR.",
            )
            .exit();
    };
    let code = match open_and_run(&data_dir, cli.action) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            output::report(output::failure(&error));
            ExitCode::FAILURE
        }
    };
    output::flush();
    code
}

fn open_and_run(data_dir: &Path, action: Option<Action>) -> Result<(), UserMessage> {
    let program = matches!(action, Some(Action::Serve)).then(|| Output::new(std::io::stdout()));
    // Loading from disk announces every part. That is only news to a window.
    let loaded = Arc::new(AtomicBool::new(false));
    let services = Services::open(
        api::load(data_dir, Default::default())?,
        host(program.clone(), Arc::clone(&loaded)),
    )
    .map_err(|error| error.to_string())?;
    services.release_browse_caches();
    tasks::block_on(async {
        services.start(Background::OnDemand);
        services.ready().await;
        loaded.store(true, Ordering::Release);
        let work = async {
            match (action, &program) {
                (_, Some(program)) => {
                    program.notify("ready", json!({ "version": env!("CARGO_PKG_VERSION") }));
                    let input = BufReader::new(std::io::stdin());
                    serve(&services, input, program).await.map_err(Into::into)
                }
                (Some(Action::Command(command)), _) => run::run_to_end(&services, *command).await,
                _ => read_lines(&services).await,
            }
        };
        let result = tokio::select! {
            result = work => result,
            _ = tokio::signal::ctrl_c() => Err("Interrupted.".into()),
        };
        services.shutdown().await;
        if let Some(program) = program {
            program.finish().await;
        }
        result
    })
}

fn host(program: Option<Output>, loaded: Arc<AtomicBool>) -> Host {
    let links = program.clone();
    Host {
        version: env!("CARGO_PKG_VERSION").into(),
        development_credentials: cfg!(any(debug_assertions, feature = "dev-token-store")),
        lastfm: credentials_from(
            option_env!("RETUNE_LASTFM_API_KEY"),
            option_env!("RETUNE_LASTFM_SHARED_SECRET"),
        ),
        events: Arc::new(move |event| {
            let news = !matches!(
                event,
                AppEvent::LibraryChanged
                    | AppEvent::PlaylistsChanged
                    | AppEvent::SyncStatusChanged
                    | AppEvent::LastfmChanged
                    | AppEvent::ImportChanged
                    | AppEvent::ImportReviewCommitted { .. }
                    | AppEvent::ImportDetailReturned { .. }
            );
            if news || loaded.load(Ordering::Acquire) {
                match &program {
                    Some(program) => program.event(&event),
                    None => output::report_event(&event),
                }
            }
            Ok(())
        }),
        open_url: Arc::new(move |url| {
            let link = json!({ "url": url });
            let shown = match &links {
                Some(program) => program.notify("openUrl", link),
                None => output::report(json!({ "event": "openUrl", "data": link })),
            };
            // Nothing can be authorized with a link that nobody sees.
            shown
                .then_some(())
                .ok_or_else(|| "Nobody reads the events, so the link was not shown.".into())
        }),
    }
}

/// Answers every line with exactly one line.
async fn read_lines(services: &Arc<Services>) -> Result<(), UserMessage> {
    let (send, mut lines) = tokio::sync::mpsc::channel(1);
    // Reading blocks and cannot be cancelled. The thread ends with the process.
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            if send.blocking_send(line).is_err() {
                return;
            }
        }
    });
    while let Some(line) = lines.recv().await {
        let line = line.map_err(|error| error.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let words = shlex::split(&line).ok_or("Unfinished quote.");
        let answer = match words.map(Line::try_parse_from) {
            Err(error) => Err(error.into()),
            Ok(Err(error)) if !error.use_stderr() => {
                if std::io::stdout().is_terminal() {
                    let _ = error.print();
                    continue;
                }
                Ok(json!({ "help": error.to_string().trim_end() }))
            }
            Ok(Err(error)) => Err(error.to_string().trim_end().into()),
            Ok(Ok(line)) => match line.action {
                LineAction::Quit => return Ok(()),
                LineAction::Command(command) => run::run(services, *command).await,
            },
        };
        print(&answer.unwrap_or_else(|error| output::failure(&error)));
    }
    Ok(())
}
