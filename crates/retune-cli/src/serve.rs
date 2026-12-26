//! `retune serve`: the API for programs in any language. Every line is one
//! JSON-RPC 2.0 message. `docs/FRONTENDS.md` describes it.
use futures_util::{future::BoxFuture, poll, stream::FuturesUnordered, FutureExt, StreamExt};
use retune_app::api::{AppEvent, InvalidRequest, Request, Services};
use serde::{de::Error, Deserialize, Deserializer};
use serde_json::{json, value::RawValue, Value};
use std::{
    io::{BufRead, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, OwnedSemaphorePermit, Semaphore};

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const UNKNOWN_METHOD: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
/// The request was understood, but failed.
const FAILED: i32 = -32000;

/// For requests that are still running when the input ends.
const LAST_REPLIES: Duration = Duration::from_secs(10);

/// Requests without a written reply. Every reply can be as large as the
/// library, so a program that does not read them must not get more of them.
const MAX_REQUESTS: usize = 256;

enum Line {
    /// A reply holds its place among the `MAX_REQUESTS` until it is written.
    Text(String, Option<OwnedSemaphorePermit>),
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
                let (mut text, _place) = match line {
                    Line::Text(text, place) => (text + "\n", place),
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
            .try_send(Line::Text(notification(method, params), None))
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
    jsonrpc: String,
    /// Kept as written. Without one, no reply is wanted.
    #[serde(default, deserialize_with = "id")]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

/// Tells `"id": null` from no ID.
fn id<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Value>, D::Error> {
    match Value::deserialize(from)? {
        id @ (Value::Null | Value::Number(_) | Value::String(_)) => Ok(Some(id)),
        _ => Err(D::Error::custom("the id must be a string or a number")),
    }
}

fn failure(id: &Value, code: i32, message: &str) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }).to_string()
}

fn read(line: &str) -> Result<(Option<Value>, Request), Option<String>> {
    let fail = |id: &Value, code, message: &str| Some(failure(id, code, message));
    let parsed: Box<RawValue> = serde_json::from_str(line)
        .map_err(|error| fail(&Value::Null, PARSE_ERROR, &error.to_string()))?;
    let invalid = |message: &str| fail(&Value::Null, INVALID_REQUEST, message);
    // Serde would also take the fields from a list, in order.
    if !parsed.get().starts_with('{') {
        return Err(invalid("expected an object"));
    }
    let message: Message =
        serde_json::from_str(parsed.get()).map_err(|error| invalid(&error.to_string()))?;
    if message.jsonrpc != "2.0" {
        return Err(invalid("jsonrpc must be \"2.0\""));
    }
    let Message {
        id, method, params, ..
    } = message;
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
    let places = Arc::new(Semaphore::new(MAX_REQUESTS));
    let mut running: FuturesUnordered<BoxFuture<'_, ()>> = FuturesUnordered::new();
    loop {
        let next = async {
            let place = Arc::clone(&places).acquire_owned().await;
            (place.expect("never closed"), lines.recv().await)
        };
        tokio::select! {
            (place, line) = next => {
                let Some(line) = line else { break };
                let line = line.map_err(|error| error.to_string())?;
                if line.trim().is_empty() {
                    continue;
                }
                let mut work = answer(services, output, line, place).boxed();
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

async fn answer(
    services: &Arc<Services>,
    output: &Output,
    line: String,
    place: OwnedSemaphorePermit,
) {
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
        let _ = output.lines.send(Line::Text(reply, Some(place))).await;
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
        for line in ["[]", r#"["2.0",1,"pause",{}]"#] {
            assert_eq!(code(line), Some((Value::Null, -32600)), "{line}");
        }
        for envelope in [
            r#""id":1"#,
            r#""id":{},"method":"pause""#,
            r#""id":[1],"method":"pause""#,
            r#""id":true,"method":"pause""#,
        ] {
            let line = format!(r#"{{"jsonrpc":"2.0",{envelope}}}"#);
            assert_eq!(code(&line), Some((Value::Null, -32600)), "{line}");
        }
        for version in ["", r#""jsonrpc":"1.0","#, r#""jsonrpc":2.0,"#] {
            let line = format!(r#"{{{version}"id":1,"method":"pause"}}"#);
            assert_eq!(code(&line), Some((Value::Null, -32600)), "{line}");
        }
        assert_eq!(
            code(r#"{"jsonrpc":"2.0","id":"a","method":"x"}"#),
            Some((json!("a"), -32601))
        );
        let seek =
            |params| format!(r#"{{"jsonrpc":"2.0","id":null,"method":"seek","params":{params}}}"#);
        for params in ["{}", "[10]", r#"{"seconds":1,"minutes":1}"#] {
            assert_eq!(code(&seek(params)), Some((Value::Null, -32602)), "{params}");
        }
        assert_eq!(
            code(r#"{"jsonrpc":"2.0","method":"x"}"#),
            None,
            "wants no reply"
        );
        let (id, request) = read(&seek(r#"{"seconds":10}"#)).ok().unwrap();
        assert_eq!((id, request.method().as_str()), (Some(Value::Null), "seek"));
        for id in [None, Some(json!(1)), Some(json!("a"))] {
            let mut line = json!({ "jsonrpc": "2.0", "method": "pause" });
            if let Some(id) = &id {
                line["id"] = id.clone();
            }
            assert_eq!(read(&line.to_string()).ok().unwrap().0, id);
        }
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

    /// Tells when the last line has been read.
    struct Lines(std::io::Cursor<String>, std_mpsc::Sender<()>);

    impl std::io::Read for Lines {
        fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(into)
        }
    }

    impl BufRead for Lines {
        fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
            let rest = self.0.fill_buf()?;
            if rest.is_empty() {
                let _ = self.1.send(());
            }
            Ok(rest)
        }
        fn consume(&mut self, amount: usize) {
            self.0.consume(amount);
        }
    }

    #[test]
    fn requests_wait_while_nobody_reads_the_replies() {
        const REQUESTS: usize = MAX_REQUESTS * 2;
        let data = tempfile::tempdir().unwrap();
        let host = crate::host(None, Default::default());
        let loaded = retune_app::api::load(data.path(), Default::default()).unwrap();
        let services = Services::open(loaded, host).unwrap();
        let (allow, allowed) = std_mpsc::channel();
        let (send, written) = std_mpsc::channel();
        let output = Output::new(Slow(allowed, send));
        let line = |id| {
            format!(
                "{}\n",
                json!({ "jsonrpc": "2.0", "id": id, "method": "getPlayer" })
            )
        };
        let (read_all, all_read) = std_mpsc::channel();
        let input = Lines(
            std::io::Cursor::new((0..REQUESTS).map(line).collect()),
            read_all,
        );
        let reader = std::thread::spawn(move || {
            let early = all_read.recv_timeout(Duration::from_millis(500)).is_ok();
            for _ in 0..REQUESTS {
                allow.send(()).unwrap();
            }
            assert_eq!(written.iter().take(REQUESTS).count(), REQUESTS);
            early
        });
        retune_app::tasks::block_on(serve(&services, input, &output)).unwrap();
        assert!(!reader.join().unwrap(), "read more than it can answer");
    }
}
