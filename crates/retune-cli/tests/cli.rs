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
    assert_eq!(ask("queue")["tracks"], json!([]));
    assert_eq!(ask("stop"), json!({ "ok": true }));
    // Nothing found is not the same as done.
    assert_eq!(ask("pending-play"), Value::Null);
    assert_eq!(ask("pending-play --cancel"), json!({ "ok": true }));
    assert_eq!(ask("jump 0")["error"], "Choose a track to play");
    // Mistakes are answers too, and the next line still works.
    assert!(ask("unknown")["error"].is_string());
    assert_eq!(ask("tracks 'open")["error"], "Unfinished quote.");
    assert_eq!(
        ask("track 5"),
        json!({ "error": "unknown track id 5", "code": "track-not-in-library" })
    );
    ask(r#"settings set '{"language":"pt-BR"}'"#);
    assert_eq!(ask("settings show")["language"], "pt-BR");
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

/// A program in another language, reading and writing lines.
struct Client {
    process: std::process::Child,
    input: Option<std::process::ChildStdin>,
    messages: std::sync::mpsc::Receiver<Value>,
}

impl Client {
    fn start(data: &Path) -> Self {
        let mut process = retune(data)
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let lines = BufReader::new(process.stdout.take().unwrap()).lines();
        let (send, messages) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in lines {
                let message = serde_json::from_str(&line.unwrap()).unwrap();
                if send.send(message).is_err() {
                    return;
                }
            }
        });
        let input = process.stdin.take();
        let client = Self {
            process,
            input,
            messages,
        };
        assert_eq!(client.next()["method"], "ready");
        client
    }

    fn next(&self) -> Value {
        self.messages.recv_timeout(Duration::from_secs(20)).unwrap()
    }

    fn send(&mut self, mut message: Value) {
        message["jsonrpc"] = "2.0".into();
        writeln!(self.input.as_mut().unwrap(), "{message}").unwrap();
    }

    /// The next message with this in it.
    fn wait_for(&self, key: &str, value: Value) -> Value {
        std::iter::repeat_with(|| self.next())
            .find(|message| message[key] == value)
            .unwrap()
    }
}

#[test]
fn a_program_sends_requests_and_receives_events() {
    let data = tempfile::tempdir().unwrap();
    let mut client = Client::start(data.path());
    let file = fixture("cc0-audio-tagged.mp3");
    client.send(json!({ "id": "add", "method": "addFiles", "params": { "paths": [file] } }));
    let mut events = vec![];
    let added = loop {
        let message = client.next();
        assert_eq!(message["jsonrpc"], "2.0");
        if message["id"] == "add" {
            break message;
        }
        assert_eq!(message["method"], "event");
        events.push(message["params"]["event"].clone());
    };
    assert_eq!(added["result"]["added"], json!([0]));
    assert!(events.contains(&json!("libraryChanged")), "{events:?}");

    client.send(json!({ "id": 1, "method": "waitUntilIdle" }));
    client.send(
        json!({ "id": 2, "method": "listTracks", "params": { "sort": { "column": "name" } } }),
    );
    client.send(json!({ "id": 3, "method": "setVolume", "params": { "percent": 30 } }));
    client.send(json!({ "id": 4, "method": "getArtwork", "params": { "uri": "x" } }));
    client.send(json!({ "id": 5, "method": "nonsense" }));
    let mut replies = std::collections::BTreeMap::new();
    while replies.len() < 5 {
        let message = client.next();
        if let Some(id) = message["id"].as_u64() {
            replies.insert(id, message);
        }
    }
    assert_eq!(
        replies[&2]["result"]["tracks"][0]["artist"],
        "Fixture Artist"
    );
    assert_eq!(replies[&3]["result"], Value::Null);
    assert_eq!(replies[&5]["error"]["code"], -32601);

    // Everything that was asked is still answered after the input ends.
    client.send(json!({ "id": 6, "method": "getSettings" }));
    drop(client.input.take());
    assert_eq!(client.wait_for("id", json!(6))["result"]["volume"], 30);
    assert!(client.process.wait().unwrap().success());
}

/// Opening a pipe to read waits until something opens it to write.
#[cfg(unix)]
#[test]
fn a_slow_request_does_not_hold_up_the_next() {
    let data = tempfile::tempdir().unwrap();
    let pipe = data.path().join("pipe");
    assert!(Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .unwrap()
        .success());
    let mut client = Client::start(&data.path().join("library"));
    client.send(json!({ "id": 1, "method": "importBackup", "params": { "file": pipe } }));
    client.send(json!({ "id": 2, "method": "pause" }));
    let reply = std::iter::repeat_with(|| client.next())
        .find(|message| message.get("id").is_some())
        .unwrap();
    assert_eq!(reply["id"], 2);

    std::fs::write(&pipe, "not a backup").unwrap();
    assert!(client.wait_for("id", json!(1))["error"].is_object());
}

#[test]
fn the_description_covers_every_reference() {
    let output = Command::new(env!("CARGO_BIN_EXE_retune"))
        .arg("schema")
        .output();
    let schema = result(output.unwrap());
    fn check(at: &Value, definitions: &Value) {
        match at {
            Value::Object(fields) => {
                if let Some(name) = fields.get("$ref").and_then(Value::as_str) {
                    let name = name.strip_prefix("#/$defs/").expect(name);
                    assert!(definitions.get(name).is_some(), "{name}");
                }
                fields.values().for_each(|value| check(value, definitions));
            }
            Value::Array(items) => items.iter().for_each(|item| check(item, definitions)),
            _ => {}
        }
    }
    check(&schema, &schema["$defs"]);
    let method = &schema["methods"]["listTracks"];
    assert!(method["description"].is_string());
    assert_eq!(method["params"]["type"], "object");
}
