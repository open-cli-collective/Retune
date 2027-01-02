//! The API for other programs, in any language. Every line is one JSON-RPC 2.0
//! message. `retune serve` offers all of it, and the window of the importer
//! uses it when another frontend opens it. `docs/FRONTENDS.md` describes it.
use crate::api::{AppEvent, InvalidRequest, Request, Services, UserMessage};
use futures_util::{future::BoxFuture, poll, stream::FuturesUnordered, FutureExt, StreamExt};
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
use tokio::sync::{mpsc, oneshot, watch, OwnedSemaphorePermit, Semaphore};

const UNREAD: &str = "Nobody reads the replies.";

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const UNKNOWN_METHOD: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
/// The request was understood, but failed.
const FAILED: i32 = -32000;

/// For requests that are still running when the input ends.
const LAST_REPLIES: Duration = Duration::from_secs(10);
/// How long `MAX_REQUESTS` may be there without any progress. Only reading on
/// would tell whether the program is still there, and it has sent too much.
const STALLED: Duration = Duration::from_secs(60);

/// Requests without a written reply. Every reply can be as large as the
/// library, so a program that does not read them must not get more of them.
const MAX_REQUESTS: usize = 256;
/// Of these, how many may wait for playback to end. Paused playback never does,
/// so they must leave room for others, such as `stop`.
const MAX_WAITS: usize = 64;

/// One full list in the writer and one being prepared or queued.
const MAX_LISTS: usize = 2;

struct ReplyPlace {
    _request: OwnedSemaphorePermit,
    _list: Option<OwnedSemaphorePermit>,
}

enum Line {
    /// A reply holds its place among the `MAX_REQUESTS` until it is written.
    Text(String, Option<ReplyPlace>),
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

    /// Nobody reads it any more.
    pub(crate) fn is_closed(&self) -> bool {
        self.lines.is_closed()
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

/// Says with `data` why it failed, for programs that do not show our text.
fn refusal(id: &Value, UserMessage { reason, message }: &UserMessage) -> String {
    let error = json!({ "code": FAILED, "message": message, "data": reason });
    json!({ "jsonrpc": "2.0", "id": id, "error": error }).to_string()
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
    let (reading, mut input_open) = watch::channel(());
    // Reading blocks and cannot be cancelled. The thread ends with the process.
    std::thread::spawn(move || {
        let _reading = reading;
        for line in input.lines() {
            if send.blocking_send(line).is_err() {
                return;
            }
        }
    });
    let places = Arc::new(Semaphore::new(MAX_REQUESTS));
    let waits = Semaphore::new(MAX_WAITS);
    let lists = Arc::new(Semaphore::new(MAX_LISTS));
    let mut running: FuturesUnordered<BoxFuture<'_, ()>> = FuturesUnordered::new();
    loop {
        let next = async {
            let ended = async {
                while input_open.changed().await.is_ok() {}
                tokio::time::sleep(LAST_REPLIES).await;
            };
            let place = tokio::select! {
                place = Arc::clone(&places).acquire_owned() => place.expect("never closed"),
                () = ended => return Err(UNREAD),
                () = tokio::time::sleep(STALLED) => return Err(UNREAD),
            };
            Ok(lines.recv().await.map(|line| (place, line)))
        };
        tokio::select! {
            next = next => {
                let Some((place, line)) = next? else { break };
                let line = line.map_err(|error| error.to_string())?;
                if line.trim().is_empty() {
                    continue;
                }
                // Requests start in the order they arrive, but a slow one does
                // not hold up the next. Without `unconstrained`, Tokio at times
                // interrupts one that is not slow, and the next overtakes it.
                let work = answer(services, output, line, place, &waits, &lists);
                let mut work = tokio::task::unconstrained(work).boxed();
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

struct WireReply<'a>(Option<&'a Value>);

impl crate::request::ReplyEncoder for WireReply<'_> {
    type Output = Option<String>;

    fn encode<T: serde::Serialize>(self, result: T) -> serde_json::Result<Self::Output> {
        #[derive(serde::Serialize)]
        struct Success<'a, T> {
            id: &'a Value,
            jsonrpc: &'static str,
            result: T,
        }
        self.0
            .map(|id| {
                serde_json::to_string(&Success {
                    id,
                    jsonrpc: "2.0",
                    result,
                })
            })
            .transpose()
    }
}

async fn answer(
    services: &Arc<Services>,
    output: &Output,
    line: String,
    place: OwnedSemaphorePermit,
    waits: &Semaphore,
    lists: &Arc<Semaphore>,
) {
    let mut place = ReplyPlace {
        _request: place,
        _list: None,
    };
    let reply = match read(&line) {
        Err(reply) => reply,
        Ok((id, request)) => {
            // Leave control requests independent. Acquire before reading
            // a snapshot and keep the permit through the writer's flush.
            if matches!(
                request,
                Request::ListTracks { .. }
                    | Request::ListPlaylistTracks { .. }
                    | Request::GetQueue {}
                    | Request::ListNames {}
            ) {
                place._list = Some(
                    Arc::clone(lists)
                        .acquire_owned()
                        .await
                        .expect("never closed"),
                );
            }
            let progress = |progress| {
                output.notify("progress", json!({ "id": id, "progress": progress }));
            };
            let is_wait = matches!(request, Request::WaitUntilIdle {});
            let result = match is_wait.then(|| waits.try_acquire()) {
                Some(Err(_)) => Err("Too many requests wait for playback to end.".into()),
                _wait => {
                    services
                        .request_with(request, &progress, WireReply(id.as_ref()))
                        .await
                }
            };
            match result {
                Ok(reply) => reply,
                Err(error) => id.as_ref().map(|id| refusal(id, &error)),
            }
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
    fn direct_replies_preserve_json_and_omit_notifications() {
        use crate::request::ReplyEncoder;
        let names: Vec<_> = (0..4000).map(|i| format!("Björk \"{i}\"\n")).collect();
        for id in [Value::Null, json!("a"), json!(42)] {
            let old = serde_json::to_value(&names).unwrap();
            let expected = json!({"id": id,"jsonrpc":"2.0","result":old});
            let text = WireReply(Some(&id)).encode(&names).unwrap().unwrap();
            assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), expected);
        }
        // A map with array keys would fail if serialization ran.
        let invalid = std::collections::BTreeMap::from([([1, 2], true)]);
        assert!(WireReply(None).encode(invalid).unwrap().is_none());
    }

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

    fn open() -> (tempfile::TempDir, Arc<Services>) {
        let data = tempfile::tempdir().unwrap();
        let host = crate::api::Host {
            version: "0".into(),
            development_credentials: true,
            lastfm: None,
            events: Arc::new(|_| Ok(())),
            open_url: Arc::new(|_| Ok(())),
        };
        let loaded = crate::api::load(data.path(), Default::default()).unwrap();
        let services = Services::open(loaded, host).unwrap();
        (data, services)
    }

    fn line(id: usize, method: &str) -> String {
        json!({ "jsonrpc": "2.0", "id": id, "method": method }).to_string() + "\n"
    }

    #[test]
    fn spotify_membership_change_reaches_native_and_wire_subscribers() {
        use crate::api::{ClientUpdate, SpotifyChange, SpotifyUpdate};
        let (_data, services) = open();
        crate::tasks::block_on(async {
            let mut events = services.subscribe_events();
            services
                .emit(AppEvent::SpotifyChanged(SpotifyChange {
                    session_revision: 7,
                    update: SpotifyUpdate::Track {
                        uri: "spotify:track:Roads".into(),
                        saved: false,
                        track_id: Some(7),
                        removed_id: None,
                        enabled: false,
                    },
                }))
                .unwrap();
            let Some(ClientUpdate::Event(change)) = events.next().await else {
                panic!()
            };
            let fixture: serde_json::Value =
                serde_json::from_str(include_str!("../tests/fixtures/spotify-change.json"))
                    .unwrap();
            assert_eq!(serde_json::to_value(change.as_ref()).unwrap(), fixture);
        });
    }

    #[test]
    fn independent_clients_share_events_and_can_fall_behind_or_leave() {
        use crate::api::ClientUpdate;
        let (_data, services) = open();
        crate::tasks::block_on(async {
            let mut a = services.subscribe_events();
            let mut b = services.subscribe_events();
            services.emit(AppEvent::LibraryChanged).unwrap();
            let Some(ClientUpdate::Event(first)) = a.next().await else {
                panic!()
            };
            let Some(ClientUpdate::Event(second)) = b.next().await else {
                panic!()
            };
            assert!(Arc::ptr_eq(&first, &second));
            for revision in 0..80 {
                services
                    .emit(AppEvent::ImportReviewCommitted { revision })
                    .unwrap();
                let Some(ClientUpdate::Event(event)) = a.next().await else {
                    panic!()
                };
                assert!(
                    matches!(*event, AppEvent::ImportReviewCommitted {revision: r} if r == revision)
                );
            }
            assert!(matches!(b.next().await, Some(ClientUpdate::Missed(16))));
            drop(b);
            services.emit(AppEvent::PlaylistsChanged).unwrap();
            drop(services);
            assert!(
                matches!(a.next().await, Some(ClientUpdate::Event(e)) if matches!(*e, AppEvent::PlaylistsChanged))
            );
            assert!(a.next().await.is_none());
        });
    }

    #[test]
    fn list_replies_hold_their_budget_until_written() {
        let (_data, services) = open();
        let (allow, allowed) = std_mpsc::channel();
        let (send, written) = std_mpsc::channel();
        let output = Output::new(Slow(allowed, send));
        let lists = Arc::new(Semaphore::new(MAX_LISTS));
        let waits = Semaphore::new(MAX_WAITS);
        let places = Arc::new(Semaphore::new(MAX_REQUESTS));
        let request = |id, method| {
            answer(
                &services,
                &output,
                line(id, method),
                places.clone().try_acquire_owned().unwrap(),
                &waits,
                &lists,
            )
        };
        crate::tasks::block_on(async {
            request(1, "listTracks").await;
            request(2, "listNames").await;
            assert_eq!(lists.available_permits(), 0);
            let third = request(3, "getQueue");
            tokio::pin!(third);
            assert!(poll!(&mut third).is_pending());
            request(4, "getPlayer").await;
            allow.send(()).unwrap();
            tokio::time::timeout(Duration::from_secs(5), third)
                .await
                .unwrap();
            for _ in 0..3 {
                allow.send(()).unwrap();
            }
            output.finish().await;
        });
        for id in [1, 2, 4, 3] {
            let text = written.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["id"], id);
        }
        assert_eq!(lists.available_permits(), MAX_LISTS);
    }

    #[test]
    fn waiting_for_the_end_leaves_room_to_stop() {
        const WAITS: usize = MAX_REQUESTS * 2;
        let (_data, services) = open();
        let (allow, allowed) = std_mpsc::channel();
        let (send, written) = std_mpsc::channel();
        let output = Output::new(Slow(allowed, send));
        for _ in 0..=WAITS {
            allow.send(()).unwrap();
        }
        let mut input: String = (0..WAITS).map(|id| line(id, "waitUntilIdle")).collect();
        input += &line(WAITS, "stop");
        let (stopped, seen) = oneshot::channel();
        let reader = std::thread::spawn(move || {
            let is_stop = |text: &str| text.contains(&format!("\"id\":{WAITS},"));
            let early: Vec<_> = written.iter().take_while(|text| !is_stop(text)).collect();
            stopped.send(()).unwrap();
            (early, written.iter().take(MAX_WAITS).count())
        });
        // Something is about to play until the reply to `stop` was read.
        let playing = services.until_started(async {
            seen.await.unwrap();
            Err("stopped".into())
        });
        let input = std::io::Cursor::new(input);
        let (_, served) = crate::tasks::block_on(async {
            tokio::join!(playing, serve(&services, input, &output))
        });
        served.unwrap();
        let (early, late) = reader.join().unwrap();
        assert_eq!(early.len(), WAITS - MAX_WAITS);
        assert!(early.iter().all(|text| text.contains("Too many")));
        assert_eq!(late, MAX_WAITS);
    }

    #[test]
    fn what_is_answered_at_once_is_answered_in_order() {
        const REQUESTS: usize = 4_096;
        let (_data, services) = open();
        let (allow, allowed) = std_mpsc::channel();
        let (send, written) = std_mpsc::channel();
        let output = Output::new(Slow(allowed, send));
        for _ in 0..REQUESTS {
            allow.send(()).unwrap();
        }
        let input: String = (0..REQUESTS).map(|id| line(id, "getPlayer")).collect();
        let input = std::io::Cursor::new(input);
        crate::tasks::block_on(serve(&services, input, &output)).unwrap();
        for (id, reply) in written.iter().take(REQUESTS).enumerate() {
            let reply: Value = serde_json::from_str(&reply).unwrap();
            assert_eq!(reply["id"], id);
        }
    }

    #[test]
    fn a_failure_says_why_as_a_code_and_as_text() {
        let fixture: Value =
            serde_json::from_str(include_str!("../tests/fixtures/ipc-contracts.json")).unwrap();
        let (_data, services) = open();
        let (allow, allowed) = std_mpsc::channel();
        let (send, written) = std_mpsc::channel();
        let output = Output::new(Slow(allowed, send));
        let search =
            |request| json!({ "method": "searchImportBatches", "params": { "request": request } });
        let mut input = String::new();
        for mut request in [
            search(json!({ "kind": "rows", "revision": 1, "pages": [1] })),
            search(json!({ "kind": "open", "sort": "plays", "query": "", "archived": false })),
            json!({ "method": "importBackup", "params": { "file": "/missing/backup.json" } }),
        ] {
            allow.send(()).unwrap();
            request["jsonrpc"] = "2.0".into();
            request["id"] = 1.into();
            input += &format!("{request}\n");
        }
        let input = std::io::Cursor::new(input);
        crate::tasks::block_on(serve(&services, input, &output)).unwrap();
        let errors: Vec<Value> = written
            .iter()
            .take(3)
            .map(|reply| serde_json::from_str::<Value>(&reply).unwrap()["error"].clone())
            .collect();
        let expired = &fixture["importQueueExpired"];
        let of = |code: &Value| {
            let mut matching = errors.iter().filter(|error| &error["data"]["code"] == code);
            matching
                .next()
                .unwrap_or_else(|| panic!("{code} in {errors:?}"))
        };
        assert_eq!(of(&expired["code"])["message"], expired["message"]);
        of(&json!("nothing-to-review"));
        of(&json!("backup-not-read"));
        assert!(errors.iter().all(|error| error["code"] == FAILED));
    }

    #[test]
    fn it_ends_if_nobody_reads_the_replies() {
        // Whether the end of the input can be seen or not.
        for requests in [MAX_REQUESTS + 8, MAX_REQUESTS * 2] {
            let (ended, end) = std_mpsc::channel();
            std::thread::spawn(move || {
                let (_data, services) = open();
                let (_allow, allowed) = std_mpsc::channel();
                let (send, _written) = std_mpsc::channel();
                let output = Output::new(Slow(allowed, send));
                let input = (0..requests).map(|id| line(id, "getPlayer"));
                let input = std::io::Cursor::new(input.collect::<String>());
                // Its time only passes while `serve` waits for it.
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .start_paused(true)
                    .build()
                    .unwrap();
                let served = runtime.block_on(serve(&services, input, &output));
                ended.send(served).unwrap();
            });
            let served = end.recv_timeout(Duration::from_secs(20));
            assert_eq!(served.expect("ends by itself").unwrap_err(), UNREAD);
        }
    }

    #[test]
    fn requests_wait_while_nobody_reads_the_replies() {
        const REQUESTS: usize = MAX_REQUESTS * 2;
        let (_data, services) = open();
        let (allow, allowed) = std_mpsc::channel();
        let (send, written) = std_mpsc::channel();
        let output = Output::new(Slow(allowed, send));
        let (read_all, all_read) = std_mpsc::channel();
        let input = Lines(
            std::io::Cursor::new((0..REQUESTS).map(|id| line(id, "getPlayer")).collect()),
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
        crate::tasks::block_on(serve(&services, input, &output)).unwrap();
        assert!(!reader.join().unwrap(), "read more than it can answer");
    }
}
