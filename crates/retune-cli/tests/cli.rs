//! Runs the program the way a person or a script would. Nothing here plays
//! sound or contacts a service.
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::Duration,
};

fn retune(data: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_retune"));
    command.arg("--data-dir").arg(data);
    command
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../retune-audio/tests/fixtures")
        .join(name)
}

fn result(output: Output) -> Value {
    let problems = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{problems}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn last_error(output: &Output) -> String {
    assert!(!output.status.success());
    let text = String::from_utf8_lossy(&output.stderr);
    let line: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    line["error"].as_str().unwrap().to_owned()
}

#[test]
fn separate_runs_share_one_library() {
    let data = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| retune(data.path()).args(args).output().unwrap();
    let file = fixture("cc0-audio-tagged.mp3");

    let added = result(run(&["add-files", file.to_str().unwrap()]));
    assert_eq!(added["added"], json!([0]));
    assert_eq!(added["tracks"], added["added"]);
    result(run(&["edit", "0", "--name", "Renamed", "--rating", "4"]));
    result(run(&["settings", "set", r#"{"zebra":false}"#]));
    result(run(&["volume", "17"]));

    let tracks = result(run(&["tracks", "renamed"]));
    assert_eq!(tracks["tracks"][0]["name"], "Renamed");
    assert_eq!(tracks["tracks"][0]["rating"]["stars"], 4);
    assert_eq!(tracks["artists"], json!(["Fixture Artist"]));
    let second = fixture("cc0-audio-tagged.flac");
    result(run(&["add-files", second.to_str().unwrap()]));
    result(run(&["edit", "1", "--name", "Another"]));
    let names = |args: &[&str]| -> Vec<Value> {
        let found = result(run(args));
        let rows = found["tracks"].as_array().unwrap().iter();
        rows.map(|row| row["name"].clone()).collect()
    };
    assert_eq!(names(&["tracks"]), ["Renamed", "Another"]);
    assert_eq!(names(&["tracks", "--sort", "name"]), ["Another", "Renamed"]);
    let rated = ["tracks", "--sort", "rating", "--desc"];
    assert_eq!(names(&rated), ["Renamed", "Another"]);
    let settings = result(run(&["settings", "show"]));
    assert_eq!(settings["zebra"], false);
    assert_eq!(settings["volume"], 17);
    assert_eq!(result(run(&["import", "queue"]))["total"], 0);

    assert_eq!(last_error(&run(&["track", "9"])), "unknown track id 9");
    let refused = last_error(&run(&["spotify", "search", "x"]));
    assert!(
        refused.contains("Spotify Client ID is missing"),
        "{refused}"
    );
}

#[test]
fn one_program_drives_another_line_by_line_and_owns_the_folder() {
    let data = tempfile::tempdir().unwrap();
    let mut shell = retune(data.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = shell.stdin.take().unwrap();
    let mut lines = BufReader::new(shell.stdout.take().unwrap()).lines();
    let mut ask = |line: &str| -> Value {
        writeln!(input, "{line}").unwrap();
        serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap()
    };

    assert_eq!(ask("tracks 'two words'")["tracks"], json!([]));
    assert_eq!(ask("shuffle true"), json!({ "ok": true }));
    assert_eq!(ask("status")["shuffle"], true);
    assert_eq!(ask("queue"), json!({ "index": null, "tracks": [] }));
    assert_eq!(ask("stop"), json!({ "ok": true }));
    assert_eq!(ask("jump 0")["error"], "Choose a track to play");
    // Mistakes are answers too, and the next line still works.
    assert!(ask("unknown")["error"].is_string());
    assert_eq!(ask("tracks 'open")["error"], "Unfinished quote.");
    assert_eq!(ask("track 5")["error"], "unknown track id 5");
    // Help has many lines, and is still one answer.
    let help = ask("tracks --help");
    assert!(help["help"].as_str().unwrap().contains("Usage:"), "{help}");
    assert_eq!(ask("status")["shuffle"], true);

    let second = retune(data.path()).arg("tracks").output().unwrap();
    let refused = last_error(&second);
    assert!(refused.contains("Another Retune is using"), "{refused}");

    drop(ask);
    drop(input);
    assert!(shell.wait().unwrap().success(), "ends with its input");
    result(retune(data.path()).arg("tracks").output().unwrap());
}

/// More than a pipe holds. Playback reports from the thread that drives it, so
/// waiting for a reader would stop the music.
#[test]
fn nobody_has_to_read_the_events() {
    let data = tempfile::tempdir().unwrap();
    let mut shell = retune(data.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = shell.stdin.take().unwrap();
    let lines = BufReader::new(shell.stdout.take().unwrap()).lines();
    let (send, answers) = std::sync::mpsc::channel();
    std::thread::spawn(move || lines.for_each(|line| drop(send.send(line))));
    // Every file that cannot be added is named in an event.
    let missing = format!("/missing/{}.mp3", "x".repeat(1_000));
    for number in 0..200 {
        writeln!(input, "add-files {missing}").unwrap();
        let answer = answers.recv_timeout(Duration::from_secs(20));
        assert!(answer.is_ok(), "stopped at command {number}");
    }
    drop(input);
    shell.wait().unwrap();
}
