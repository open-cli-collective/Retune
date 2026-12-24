mod args;
#[cfg(test)]
mod coverage;
mod events;
mod run;

use args::{Cli, Line, LineAction};
use clap::Parser;
use retune_app::{
    lastfm::connection::credentials_from,
    services::{Background, Host, Services},
    startup, tasks,
};
use run::{print, Session};
use serde_json::json;
use std::{
    io::{BufRead, IsTerminal},
    process::ExitCode,
    sync::Arc,
};

type Error = Box<dyn std::error::Error + Send + Sync>;

fn main() -> ExitCode {
    let result = open(Cli::parse()).and_then(|(session, command)| {
        tasks::block_on(async {
            session.services.start(Background::OnDemand);
            session.services.ready().await;
            session.player.send_modify(|player| player.loaded = true);
            let result = tokio::select! {
                result = act(&session, command) => result,
                _ = tokio::signal::ctrl_c() => Err("Interrupted.".into()),
            };
            session.services.shutdown().await;
            result.map_err(Error::from)
        })
    });
    let code = match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            events::write(json!({ "error": error.to_string() }));
            ExitCode::FAILURE
        }
    };
    events::flush();
    code
}

fn open(cli: Cli) -> Result<(Session, Option<args::Command>), Error> {
    let files = startup::load(&cli.data_dir, Default::default)?;
    let (events, player) = events::channel();
    let services = Services::open(
        &cli.data_dir,
        files,
        Host {
            version: env!("CARGO_PKG_VERSION").into(),
            development_credentials: cfg!(any(debug_assertions, feature = "dev-token-store")),
            lastfm: credentials_from(
                option_env!("RETUNE_LASTFM_API_KEY"),
                option_env!("RETUNE_LASTFM_SHARED_SECRET"),
            ),
            events,
            open_url: Arc::new(|url| {
                // Nothing can be authorized with a link that nobody sees.
                events::write(json!({ "event": "open-url", "url": url }))
                    .then_some(())
                    .ok_or_else(|| "Nobody reads the events, so the link was not shown.".into())
            }),
        },
    )?;
    Ok((Session { services, player }, cli.command))
}

async fn act(session: &Session, command: Option<args::Command>) -> Result<(), String> {
    match command {
        Some(command) => session.run_to_end(&command).await,
        None => read_lines(session).await,
    }
}

/// Answers every line with exactly one line, so another program can drive it.
async fn read_lines(session: &Session) -> Result<(), String> {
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
        let words = shlex::split(&line).ok_or("Unfinished quote.".to_string());
        let answer = match words.map(Line::try_parse_from) {
            Err(error) => Err(error),
            Ok(Err(error)) if !error.use_stderr() => {
                if std::io::stdout().is_terminal() {
                    let _ = error.print();
                    continue;
                }
                Ok(json!({ "help": error.to_string().trim_end() }))
            }
            Ok(Err(error)) => Err(error.to_string().trim_end().to_owned()),
            Ok(Ok(line)) => match line.action {
                LineAction::Quit => return Ok(()),
                LineAction::Status => session.status(),
                LineAction::Wait => session.wait().await.and_then(|()| session.status()),
                LineAction::Command(command) => session.run(&command).await,
            },
        };
        print(&answer.unwrap_or_else(|error| json!({ "error": error })));
    }
    Ok(())
}
