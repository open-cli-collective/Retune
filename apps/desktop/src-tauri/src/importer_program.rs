//! Only the window of the Last.fm importer, for another frontend that has
//! none. That one started this program and has the library open. What the
//! window asks for goes there as lines of JSON, and so do the answers back.
//! `docs/FRONTENDS.md` describes this.
use crate::{
    external_links, language,
    lastfm_import::commands::build_importer_window,
    main_events::{ImporterPlayback, SpotifyPlayRequest},
    menu::install_importer_menu,
};
use retune_app::api::PlayerStateEvent;
use serde::Deserialize;
use serde_json::{json, value::RawValue, Map, Value};
use std::{
    collections::HashMap,
    io::{BufRead, Write},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, MutexGuard,
    },
};
use tauri::{
    ipc::{Channel, Invoke, InvokeBody, InvokeError, InvokeResponseBody, JavaScriptChannelId},
    Emitter, Manager,
};
use tokio::sync::{mpsc, oneshot};

const WINDOW: &str = "lastfm-importer";

/// Without an answer. The window never needs nearly as many at once.
const MAX_REQUESTS: usize = 128;

type Reply = Result<Box<RawValue>, Problem>;

struct Waiting {
    reply: oneshot::Sender<Reply>,
    progress: Option<Channel<Value>>,
}

type Requests = Arc<Mutex<HashMap<u64, Waiting>>>;

/// The frontend that has the library open.
struct Frontend {
    next: AtomicU64,
    lines: mpsc::Sender<Value>,
    waiting: Requests,
    playback: Mutex<ImporterPlayback>,
}

/// A reply, or a message of its own.
#[derive(Deserialize)]
struct Line {
    id: Option<u64>,
    result: Option<Box<RawValue>>,
    error: Option<Problem>,
    method: Option<String>,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Deserialize)]
struct Problem {
    message: String,
    /// Its `code` and `args`, unless it is one of ours or a mistake in the request.
    #[serde(default)]
    data: Map<String, Value>,
}

impl<T: Into<String>> From<T> for Problem {
    fn from(message: T) -> Self {
        Self {
            message: message.into(),
            data: Map::new(),
        }
    }
}

/// As the commands of Retune itself fail, so that the window sees no difference.
impl From<Problem> for InvokeError {
    fn from(Problem { message, mut data }: Problem) -> Self {
        if data.is_empty() {
            return Self::from(message);
        }
        data.insert("message".into(), message.into());
        Self(data.into())
    }
}

fn lock(waiting: &Requests) -> MutexGuard<'_, HashMap<u64, Waiting>> {
    waiting.lock().expect("requests mutex poisoned")
}

/// The commands without a request, as the window sends them.
#[derive(Deserialize)]
struct PlayTrack {
    track: SpotifyPlayRequest,
}

impl Frontend {
    /// The other program does not read on while it has too much to do, so
    /// writing has a thread of its own.
    fn new(mut out: impl Write + Send + 'static) -> Self {
        let (lines, mut next) = mpsc::channel::<Value>(64);
        let waiting = Requests::default();
        let unanswered = Arc::clone(&waiting);
        std::thread::spawn(move || {
            while let Some(line) = next.blocking_recv() {
                if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
                    break;
                }
            }
            // First takes no more, so that nothing can wait after this.
            drop(next);
            lock(&unanswered).clear();
        });
        Self {
            next: AtomicU64::new(0),
            lines,
            waiting,
            playback: Mutex::default(),
        }
    }

    fn waiting(&self) -> MutexGuard<'_, HashMap<u64, Waiting>> {
        lock(&self.waiting)
    }

    async fn ask(&self, method: &str, params: Value, progress: Option<Channel<Value>>) -> Reply {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (reply, answer) = oneshot::channel();
        {
            let mut waiting = self.waiting();
            if waiting.len() >= MAX_REQUESTS {
                return Err(text!("player-busy").into());
            }
            waiting.insert(id, Waiting { reply, progress });
        }
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if self.lines.send(request).await.is_err() {
            self.waiting().remove(&id);
        }
        answer
            .await
            .unwrap_or_else(|_| Err(text!("player-gone").into()))
    }

    async fn ask_for<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
    ) -> Result<T, Problem> {
        let reply = self.ask(method, params, None).await?;
        serde_json::from_str(reply.get()).map_err(|error| error.to_string().into())
    }

    /// The new state, if it differs.
    fn plays(&self, player: &PlayerStateEvent) -> Option<ImporterPlayback> {
        let next = ImporterPlayback::of(player);
        let mut playback = self.playback.lock().expect("playback mutex poisoned");
        (*playback != next).then(|| {
            *playback = next.clone();
            next
        })
    }

    fn playback(&self) -> ImporterPlayback {
        let playback = self.playback.lock().expect("playback mutex poisoned");
        playback.clone()
    }

    /// Also pauses or resumes it, if it is what plays there.
    async fn play(&self, track: &SpotifyPlayRequest) -> Result<(), Problem> {
        track.check()?;
        let play = json!({ "track": track.uri });
        let reply: Value = self.ask_for("toggleTrack", play).await?;
        match reply["started"].as_bool() {
            Some(true) => Ok(()),
            _ => Err(text!("player-permission").into()),
        }
    }

    /// Asks what plays, and tells the window if that is news.
    async fn look_at_player(&self) -> Result<Option<ImporterPlayback>, Problem> {
        let player = self.ask_for("getPlayer", json!({})).await?;
        Ok(self.plays(&player))
    }

    /// What the window needs of the settings.
    async fn appearance(&self) -> Result<Value, Problem> {
        let settings: Value = self.ask_for("getSettings", json!({})).await?;
        Ok(json!({ "theme": settings["theme"], "language": settings["language"] }))
    }

    fn tell_appearance(self: &Arc<Self>, window: &tauri::AppHandle) {
        let (this, window) = (Arc::clone(self), window.clone());
        tauri::async_runtime::spawn(async move {
            if let Ok(appearance) = this.appearance().await {
                if language::show(appearance["language"].as_str()) {
                    translate_shell(&window);
                }
                tell(&window, "appearance-changed", appearance);
            }
        });
    }

    fn read(self: &Arc<Self>, line: &str, window: &tauri::AppHandle) {
        let Ok(line) = serde_json::from_str::<Line>(line) else {
            return;
        };
        match (line.id, line.method.as_deref()) {
            (Some(id), _) => {
                if let Some(waiting) = self.waiting().remove(&id) {
                    let _ = waiting.reply.send(match line.error {
                        Some(problem) => Err(problem),
                        None => Ok(line.result.unwrap_or_else(null)),
                    });
                }
            }
            (None, Some("progress")) => {
                let id = line.params["id"].as_u64().unwrap_or(u64::MAX);
                if let Some(progress) = self
                    .waiting()
                    .get(&id)
                    .and_then(|waiting| waiting.progress.as_ref())
                {
                    let _ = progress.send(line.params["progress"].clone());
                }
            }
            (None, Some("event")) => {
                let data = &line.params["data"];
                match line.params["event"].as_str() {
                    Some("importReviewCommitted") => tell(window, "lastfm-import-changed", data),
                    Some("importChanged" | "importDetailReturned") => {
                        tell(window, "lastfm-import-changed", ())
                    }
                    Some("importApplyFinished") => {
                        tell(window, "lastfm-import-apply-finished", data)
                    }
                    Some("lastfmChanged") => tell(window, "lastfm-changed", ()),
                    Some("settingsChanged") => self.tell_appearance(window),
                    Some("player") => {
                        let player = PlayerStateEvent::deserialize(data).ok();
                        if let Some(playback) = player.and_then(|player| self.plays(&player)) {
                            tell(window, "lastfm-import-playback", playback);
                        }
                    }
                    _ => {}
                }
            }
            // Events were lost, so everything can have changed.
            (None, Some("missed")) => {
                tell(window, "lastfm-import-changed", ());
                tell(window, "lastfm-changed", ());
                self.tell_appearance(window);
                let (this, window) = (Arc::clone(self), window.clone());
                tauri::async_runtime::spawn(async move {
                    if let Ok(Some(playback)) = this.look_at_player().await {
                        tell(&window, "lastfm-import-playback", playback);
                    }
                });
            }
            (None, Some("show")) => show(window),
            _ => {}
        }
    }
}

fn null() -> Box<RawValue> {
    RawValue::from_string("null".into()).expect("null is JSON")
}

/// The window translates what is in it. The menu and the title are ours.
fn translate_shell(app: &tauri::AppHandle) {
    if let Err(error) = install_importer_menu(app) {
        log::warn!("Could not translate the menu: {error}");
    }
    if let Some(window) = app.get_webview_window(WINDOW) {
        let _ = window.set_title(&text!("title-importer"));
    }
}

fn tell(app: &tauri::AppHandle, event: &str, payload: impl serde::Serialize + Clone) {
    let _ = app.emit_to(WINDOW, event, payload);
}

fn show(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window(WINDOW) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// The request with the same answer as a command of the window.
fn request(command: &str, args: &Value) -> Option<(&'static str, Value)> {
    let batch =
        || json!({ "batchId": args["batchId"], "artist": args["artist"], "album": args["album"] });
    let id = &args["batchId"];
    let album = || json!({ "batch": id, "artist": args["artist"], "uri": args["uri"] });
    Some(match command {
        "lastfm_state" => ("getLastfm", json!({})),
        "connect_lastfm" => ("connectLastfm", json!({})),
        "finish_lastfm" => ("finishLastfm", json!({})),
        "sync_lastfm_plays" => ("syncPlays", json!({})),
        "lastfm_sync_status" => ("getPlaySync", json!({})),
        "open_preferences" => ("showLastfmSettings", json!({})),
        "genre_values" => ("listGenres", json!({})),
        "lastfm_import_state" => ("getImport", json!({})),
        "lastfm_import_queue" if args["view"].is_null() => (
            "listImportBatches",
            json!({ "cursor": args["cursor"], "limit": args["limit"] }),
        ),
        "lastfm_import_queue" => ("searchImportBatches", json!({ "request": args["view"] })),
        "lastfm_import_page" => (
            "getImportBatch",
            json!({ "batch": batch(), "prepareOnly": args["prepareOnly"] == true, "edits": args["edits"] }),
        ),
        "lastfm_import_combine_batches" => (
            "combineImportBatches",
            json!({ "batches": args["batchIds"] }),
        ),
        "lastfm_import_rename_batch" => (
            "renameImportBatch",
            json!({ "batch": batch(), "name": args["name"] }),
        ),
        "start_lastfm_import" => ("startImport", json!({ "defaults": args["defaults"] })),
        "lastfm_import_review" if !args["view"].is_null() => (
            "commitImportReview",
            json!({ "batch": batch(), "action": args["action"], "view": args["view"] }),
        ),
        "lastfm_import_review" => (
            "reviewImportBatch",
            json!({ "batch": batch(), "action": args["action"] }),
        ),
        "lastfm_import_options" => (
            "setImportOptions",
            json!({ "batch": batch(), "options": args["options"] }),
        ),
        "lastfm_import_count_mode" => (
            "setImportCountMode",
            json!({ "uri": args["targetUri"], "mode": args["mode"] }),
        ),
        "lastfm_import_search_terms" => ("showImportSearchTerms", json!({ "show": args["show"] })),
        "lastfm_import_select_match" => {
            let matches = json!([{ "id": args["id"], "uri": args["uri"] }]);
            (
                "selectImportMatches",
                json!({ "batch": id, "matches": matches }),
            )
        }
        "lastfm_import_select_matches" => (
            "selectImportMatches",
            json!({ "batch": id, "matches": args["selections"] }),
        ),
        "lastfm_import_collection_search_albums" => (
            "searchImportAlbums",
            json!({ "batch": id, "artist": args["artist"], "query": args["query"] }),
        ),
        "lastfm_import_collection_preview_album" => ("previewImportAlbum", album()),
        "lastfm_import_collection_add_album" => ("addImportAlbum", album()),
        "lastfm_import_collection_remove_album" => ("removeImportAlbum", album()),
        "lastfm_import_collection_set_album_import" => {
            let mut album = album();
            album["include"] = args["enabled"].clone();
            ("includeImportAlbum", album)
        }
        "lastfm_import_activate_collection" => ("matchSeveralAlbums", json!({ "batch": batch() })),
        "lastfm_import_change_track" => (
            "changeImportTrack",
            json!({ "batch": id, "row": args["id"], "query": args["query"] }),
        ),
        "lastfm_import_change_album" => (
            "changeImportAlbum",
            json!({ "batch": id, "row": args["id"], "query": args["query"] }),
        ),
        "lastfm_import_apply" => (
            "acceptImport",
            json!({
                "batch": batch(),
                // Without a list, the request would take every row.
                "rows": args["selectedIds"].as_array().map_or(json!(false), |ids| json!(ids)),
                "archiveRest": args["archiveRemainder"],
                "options": args["options"],
                "next": args["next"],
            }),
        ),
        "lastfm_import_retry_apply" => ("retryImport", json!({ "batch": id })),
        "lastfm_import_prepare_accept_all" => ("previewAcceptAll", json!({})),
        "lastfm_import_accept_all" => ("acceptAllImports", json!({})),
        _ => return None,
    })
}

/// Commands that are more than one request.
const OWN: [&str; 4] = [
    "get_appearance",
    "lastfm_import_playback",
    "lastfm_import_play_track",
    "open_external_destination",
];

async fn answer(
    frontend: &Frontend,
    command: &str,
    args: Value,
    progress: Option<Channel<Value>>,
) -> Result<String, Problem> {
    let json = |value: Value| Ok(value.to_string());
    match command {
        "get_appearance" => {
            return json(frontend.appearance().await?);
        }
        "lastfm_import_playback" => {
            frontend.look_at_player().await?;
            return json(json!(frontend.playback()));
        }
        "lastfm_import_play_track" => {
            let PlayTrack { track } =
                serde_json::from_value(args).map_err(|error| error.to_string())?;
            frontend.play(&track).await?;
            return json(Value::Null);
        }
        "open_external_destination" => {
            let destination = serde_json::from_value(args["destination"].clone())
                .map_err(|error| error.to_string())?;
            external_links::open_external_destination(destination)?;
            return json(Value::Null);
        }
        _ => {}
    }
    let (method, params) = request(command, &args).ok_or("The importer has no such command.")?;
    let reply = match frontend.ask(method, params, progress).await {
        // Without a queue to look through, the first page says why.
        Err(_) if command == "lastfm_import_queue" && args["view"]["kind"] == "open" => {
            frontend.ask("listImportBatches", json!({}), None).await?
        }
        reply => reply?,
    };
    Ok(reply.get().to_owned())
}

fn handle(frontend: &Arc<Frontend>, invoke: Invoke<tauri::Wry>) -> bool {
    let Invoke {
        message, resolver, ..
    } = invoke;
    let command = message.command().to_owned();
    let args = match message.payload() {
        InvokeBody::Json(args) => args.clone(),
        InvokeBody::Raw(_) => return false,
    };
    if !OWN.contains(&command.as_str()) && request(&command, &args).is_none() {
        return false;
    }
    let progress = args["preview"]
        .as_str()
        .and_then(|id| id.parse::<JavaScriptChannelId>().ok())
        .map(|id| id.channel_on(message.webview()));
    let frontend = Arc::clone(frontend);
    resolver.respond_async_serialized(async move {
        answer(&frontend, &command, args, progress)
            .await
            .map(InvokeResponseBody::Json)
            .map_err(InvokeError::from)
    });
    true
}

pub(crate) fn run(mut context: tauri::Context) {
    context.config_mut().app.windows.clear();
    let frontend = Arc::new(Frontend::new(std::io::stdout()));
    let commands = Arc::clone(&frontend);
    let lines = frontend.lines.clone();
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(move |invoke| handle(&commands, invoke))
        .setup(move |app| {
            let chosen = language::passed_on();
            language::show(chosen.as_deref());
            install_importer_menu(app.handle())?;
            build_importer_window(app.handle(), chosen.as_deref())?;
            show(app.handle());
            let app = app.handle().clone();
            std::thread::spawn(move || {
                for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                    frontend.read(&line, &app);
                }
                // The player has quit, and with it the library.
                app.exit(0);
            });
            for line in [
                json!({ "jsonrpc": "2.0", "method": "ready" }),
                json!({
                    "jsonrpc": "2.0", "method": "setImporterOpen", "params": { "open": true },
                }),
            ] {
                lines.try_send(line)?;
            }
            Ok(())
        })
        .run(context)
        .expect("error while running the importer");
}

#[cfg(test)]
mod tests {
    use super::*;
    use retune_app::api::Request;

    /// What the web code sends.
    fn sample() -> Value {
        json!({
            "batchId": 1, "artist": "A", "album": "B", "batchIds": [1, 2], "name": "N",
            "defaults": null, "cursor": 0, "limit": 100, "action": "skip-album",
            "options": {"scope": "s", "importContent": true, "includeHistoricalPlayCounts": true,
                "wholeAlbum": false, "genre": "G", "rating": null},
            "targetUri": "u", "mode": "overwrite", "show": true, "id": "row", "uri": "u",
            "selections": [{"id": "row", "uri": "u"}], "query": "words", "enabled": true,
            "selectedIds": ["row"], "archiveBatch": true, "archiveRemainder": false,
        })
    }

    #[test]
    fn standalone_detail_preserves_explicit_empty_picks_and_absent_edits() {
        let mut args = sample();
        for edits in [
            Value::Null,
            json!({"controls":args["options"], "genreEdited":true, "selectedIds":[]}),
        ] {
            if !edits.is_null() {
                args["edits"] = edits.clone();
            }
            let (method, params) = request("lastfm_import_page", &args).unwrap();
            assert_eq!(method, "getImportBatch");
            assert_eq!(params["edits"], edits);
            assert!(Request::read(method, params).is_ok());
        }
    }

    #[test]
    fn every_command_of_the_window_is_answered() {
        let permissions = include_str!("../permissions/importer.toml");
        let mut commands = 0;
        for line in permissions.lines() {
            let Some(name) = line.trim().strip_prefix("\"allow-") else {
                continue;
            };
            let command = name.trim_end_matches("\",").replace('-', "_");
            commands += 1;
            if OWN.contains(&command.as_str()) {
                continue;
            }
            let (method, params) =
                request(&command, &sample()).unwrap_or_else(|| panic!("{command} has no request"));
            if let Err(error) = Request::read(method, params) {
                panic!("{command}: {error:?}");
            }
        }
        assert!(commands > 30);
        let mut looking = sample();
        looking["view"] = json!({"kind": "open", "sort": "plays", "query": "", "archived": false});
        let (method, params) = request("lastfm_import_queue", &looking).unwrap();
        assert_eq!(method, "searchImportBatches");
        assert!(Request::read(method, params).is_ok());
        let (method, params) = request("lastfm_import_review", &looking).unwrap();
        assert_eq!(method, "commitImportReview");
        assert_eq!(params["view"], looking["view"]);
        assert!(Request::read(method, params).is_ok());
        looking["next"] = json!({"batchId": 2, "artist": "A", "album": "C"});
        let (method, params) = request("lastfm_import_apply", &looking).unwrap();
        assert!(Request::read(method, params).is_ok());
        assert!(request("disconnect_spotify", &looking).is_none());
    }

    #[test]
    fn accepting_needs_a_list_of_rows() {
        for (ids, valid) in [
            (json!([]), true),
            (json!(null), false),
            (json!("row"), false),
        ] {
            let mut args = sample();
            args["selectedIds"] = ids;
            let (method, params) = request("lastfm_import_apply", &args).unwrap();
            assert_eq!(Request::read(method, params).is_ok(), valid);
        }
    }

    #[test]
    fn a_refusal_reaches_the_window_with_its_code() {
        let shown = |error: Value| {
            let line = json!({ "id": 1, "error": error });
            let line: Line = serde_json::from_value(line).unwrap();
            InvokeError::from(line.error.unwrap()).0
        };
        let contracts: Value = serde_json::from_str(include_str!(
            "../../../../crates/retune-app/tests/fixtures/ipc-contracts.json"
        ))
        .unwrap();
        let expired = &contracts["importQueueExpired"];
        let (code, message) = (&expired["code"], &expired["message"]);
        let refusal = json!({ "code": -32000, "message": message, "data": { "code": code } });
        assert_eq!(&shown(refusal), expired);
        assert_eq!(shown(json!({ "code": -32602, "message": "no" })), "no");
    }

    /// Takes nothing until it is told to, and then breaks.
    struct Stuck(std::sync::mpsc::Receiver<()>);

    impl Write for Stuck {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            let _ = self.0.recv();
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_player_that_does_not_read_blocks_only_the_requests() {
        let (go, wait) = std::sync::mpsc::channel();
        let frontend = Arc::new(Frontend::new(Stuck(wait)));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let asks: Vec<_> = (0..MAX_REQUESTS)
                .map(|_| {
                    let frontend = Arc::clone(&frontend);
                    tokio::spawn(async move { frontend.ask("getImport", json!({}), None).await })
                })
                .collect();
            // They run on this only thread, so writing here would never return.
            while frontend.waiting().len() < asks.len() {
                tokio::task::yield_now().await;
            }
            let more = frontend.ask("getImport", json!({}), None).await;
            assert!(more.unwrap_err().message.contains("does not respond"));
            go.send(()).unwrap();
            for ask in asks {
                assert!(ask.await.unwrap().is_err());
            }
        });
        assert!(frontend.waiting().is_empty());
    }

    #[test]
    fn it_plays_only_spotify_tracks() {
        let (asked, requests) = std::sync::mpsc::channel();
        struct Heard(std::sync::mpsc::Sender<Vec<u8>>);
        impl Write for Heard {
            fn write(&mut self, text: &[u8]) -> std::io::Result<usize> {
                let _ = self.0.send(text.to_vec());
                Ok(text.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let frontend = Frontend::new(Heard(asked));
        for uri in [
            "",
            "file:///a.wav",
            "spotify:track:",
            "spotify:track:a/b",
            "spotify:album:a",
        ] {
            let track = json!({
                "uri": uri, "name": "N", "artist": "A", "album": "B", "durationSecs": 1,
            });
            let args = json!({ "track": track });
            let play = answer(&frontend, "lastfm_import_play_track", args, None);
            assert!(tauri::async_runtime::block_on(play).is_err(), "{uri}");
        }
        drop(frontend);
        assert!(requests.recv().is_err(), "nothing was asked");
    }

    #[test]
    fn only_a_change_of_playback_is_news() {
        let frontend = Frontend::new(std::io::sink());
        let mut player = PlayerStateEvent {
            uri: Some("spotify:track:one".into()),
            is_playing: true,
            ..Default::default()
        };
        assert!(frontend.plays(&player).is_some());
        player.elapsed = 5;
        assert!(frontend.plays(&player).is_none());
        player.is_playing = false;
        assert!(frontend.plays(&player).is_some());
    }
}
