//! `retune serve`: the API for programs in any language. Every line is one
//! JSON-RPC 2.0 message. `docs/FRONTENDS.md` describes it.
use futures_util::{future::BoxFuture, poll, stream::FuturesUnordered, FutureExt, StreamExt};
use retune_app::api::{AppEvent, InvalidRequest, Request, Services};
use serde::Deserialize;
use serde_json::{json, value::RawValue, Value};
use std::{
    io::{BufRead, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const UNKNOWN_METHOD: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
/// The request was understood, but failed.
const FAILED: i32 = -32000;

/// For requests that are still running when the input ends.
const LAST_REPLIES: Duration = Duration::from_secs(10);

enum Line {
    Text(String),
    /// Everything before this was written.
    Flush(oneshot::Sender<()>),
}

/// Lines on their way to the other program.
#[derive(Clone)]
pub struct Output {
    lines: mpsc::Sender<Line>,
    missed: Arc<AtomicBool>,
}

fn notification(method: &str, params: Value) -> String {
    json!({ "jsonrpc": "2.0", "method": method, "params": params }).to_string()
}

impl Output {
    /// The services report from the thread that drives playback, so writing
    /// has a thread of its own.
    pub fn new(mut out: impl Write + Send + 'static) -> Self {
        let (lines, mut waiting) = mpsc::channel(1_024);
        let missed = Arc::new(AtomicBool::new(false));
        let dropped = Arc::clone(&missed);
        std::thread::spawn(move || {
            while let Some(line) = waiting.blocking_recv() {
                let mut text = match line {
                    Line::Text(text) => text + "\n",
                    Line::Flush(done) => {
                        let _ = done.send(());
                        continue;
                    }
                };
                if dropped.swap(false, Ordering::AcqRel) {
                    text += &notification("missed", json!({}));
                    text.push('\n');
                }
                if out
                    .write_all(text.as_bytes())
                    .and_then(|()| out.flush())
                    .is_err()
                {
                    return;
                }
            }
        });
        Self { lines, missed }
    }

    /// Never waits. If the other program does not keep up, this is dropped,
    /// and a `missed` notification says so.
    pub fn notify(&self, method: &str, params: Value) -> bool {
        let sent = self
            .lines
            .try_send(Line::Text(notification(method, params)))
            .is_ok();
        if !sent {
            self.missed.store(true, Ordering::Release);
        }
        sent
    }

    pub fn event(&self, event: &AppEvent) {
        if let Ok(event) = serde_json::to_value(event) {
            self.notify("event", event);
        }
    }

    /// Gives what was sent a moment to be written before the program ends.
    pub async fn finish(&self) {
        let (done, written) = oneshot::channel();
        let flush = async {
            if self.lines.send(Line::Flush(done)).await.is_ok() {
                let _ = written.await;
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(1), flush).await;
    }
}

/// What JSON-RPC calls a request.
#[derive(Deserialize)]
struct Message {
    /// Kept as written. Without one, no reply is wanted.
    #[serde(default, deserialize_with = "present")]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

/// Tells `"id": null` from no ID.
fn present<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(from).map(Some)
}

fn failure(id: &Value, code: i32, message: &str) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }).to_string()
}

fn read(line: &str) -> Result<(Option<Value>, Request), Option<String>> {
    let fail = |id: &Value, code, message: &str| Some(failure(id, code, message));
    let parsed: Box<RawValue> = serde_json::from_str(line)
        .map_err(|error| fail(&Value::Null, PARSE_ERROR, &error.to_string()))?;
    let Message { id, method, params } = serde_json::from_str(parsed.get())
        .map_err(|error| fail(&Value::Null, INVALID_REQUEST, &error.to_string()))?;
    let request = Request::read(&method, params).map_err(|error| {
        let (code, message) = match error {
            InvalidRequest::UnknownMethod(name) => (UNKNOWN_METHOD, format!("no method {name}")),
            InvalidRequest::Params(message) => (INVALID_PARAMS, message),
        };
        id.as_ref().map(|id| failure(id, code, &message))
    })?;
    Ok((id, request))
}

/// Serves until the input ends, or nobody reads the output.
pub async fn serve(
    services: &Arc<Services>,
    input: impl BufRead + Send + 'static,
    output: &Output,
) -> Result<(), String> {
    let (send, mut lines) = mpsc::channel(16);
    // Reading blocks and cannot be cancelled. The thread ends with the process.
    std::thread::spawn(move || {
        for line in input.lines() {
            if send.blocking_send(line).is_err() {
                return;
            }
        }
    });
    let mut running: FuturesUnordered<BoxFuture<'_, ()>> = FuturesUnordered::new();
    loop {
        tokio::select! {
            line = lines.recv() => {
                let Some(line) = line else { break };
                let line = line.map_err(|error| error.to_string())?;
                if line.trim().is_empty() {
                    continue;
                }
                let mut work = answer(services, output, line).boxed();
                // Requests start in the order they arrive, but a slow one does
                // not hold up the next.
                if poll!(work.as_mut()).is_pending() {
                    running.push(work);
                }
            }
            Some(()) = running.next() => {}
            () = output.lines.closed() => return Ok(()),
        }
    }
    let rest = async { while running.next().await.is_some() {} };
    tokio::select! {
        _ = tokio::time::timeout(LAST_REPLIES, rest) => {}
        () = output.lines.closed() => {}
    }
    Ok(())
}

async fn answer(services: &Arc<Services>, output: &Output, line: String) {
    let reply = match read(&line) {
        Err(reply) => reply,
        Ok((id, request)) => {
            let progress = |progress| {
                output.notify("progress", json!({ "id": id, "progress": progress }));
            };
            let result = services.request(request, &progress).await;
            id.as_ref().map(|id| match result {
                Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string(),
                Err(error) => failure(id, FAILED, &error),
            })
        }
    };
    if let Some(reply) = reply {
        // A reply is never dropped. Closed output is noticed elsewhere.
        let _ = output.lines.send(Line::Text(reply)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc as std_mpsc;

    #[test]
    fn mistakes_name_their_request_when_it_has_an_id() {
        let code = |line: &str| -> Option<(Value, i64)> {
            let reply = read(line).err().expect("a mistake")?;
            let reply: Value = serde_json::from_str(&reply).unwrap();
            Some((
                reply["id"].clone(),
                reply["error"]["code"].as_i64().unwrap(),
            ))
        };
        assert_eq!(code("{"), Some((Value::Null, -32700)));
        assert_eq!(code("[]"), Some((Value::Null, -32600)));
        assert_eq!(code(r#"{"id":1}"#), Some((Value::Null, -32600)));
        assert_eq!(
            code(r#"{"id":"a","method":"x"}"#),
            Some((json!("a"), -32601))
        );
        let seek = |params| format!(r#"{{"id":null,"method":"seek","params":{params}}}"#);
        for params in ["{}", "[10]", r#"{"seconds":1,"minutes":1}"#] {
            assert_eq!(code(&seek(params)), Some((Value::Null, -32602)), "{params}");
        }
        assert_eq!(code(r#"{"method":"x"}"#), None, "wants no reply");
        let (id, request) = read(&seek(r#"{"seconds":10}"#)).ok().unwrap();
        assert_eq!((id, request.method().as_str()), (Some(Value::Null), "seek"));
        let (id, _) = read(r#"{"method":"pause"}"#).ok().unwrap();
        assert_eq!(id, None);
    }

    /// Writes one line for each permission it gets.
    struct Slow(std_mpsc::Receiver<()>, std_mpsc::Sender<String>);

    impl Write for Slow {
        fn write(&mut self, text: &[u8]) -> std::io::Result<usize> {
            self.0.recv().map_err(std::io::Error::other)?;
            let _ = self.1.send(String::from_utf8(text.to_vec()).unwrap());
            Ok(text.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_slow_reader_is_told_that_it_missed_something() {
        let (allow, allowed) = std_mpsc::channel();
        let (send, written) = std_mpsc::channel();
        let output = Output::new(Slow(allowed, send));
        while output.notify("event", json!({})) {}
        for _ in 0..3 {
            allow.send(()).unwrap();
        }
        let text: String = written.iter().take(3).collect();
        assert_eq!(text.matches("missed").count(), 1, "{text}");
        assert!(output.notify("event", json!({})), "there is room again");
    }
}
