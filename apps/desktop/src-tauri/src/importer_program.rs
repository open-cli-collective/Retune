//! Only the window of the Last.fm importer, for another frontend that has
//! none. That one started this program and has the library open. What the
//! window asks for goes there as lines of JSON, and so do the answers back.
//! `docs/FRONTENDS.md` describes this.
use crate::{
    external_links, lastfm_import::commands::build_importer_window, main_events::ImporterPlayback,
};
use retune_app::api::PlayerStateEvent;
use serde::Deserialize;
use serde_json::{json, value::RawValue, Value};
use std::{
    collections::HashMap,
    io::{BufRead, Write},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};
use tauri::{
    ipc::{Channel, Invoke, InvokeBody, InvokeError, InvokeResponseBody, JavaScriptChannelId},
    Emitter, Manager,
};
use tokio::sync::oneshot;

const WINDOW: &str = "lastfm-importer";

type Reply = Result<Box<RawValue>, String>;

struct Waiting {
    reply: oneshot::Sender<Reply>,
    progress: Option<Channel<Value>>,
}

/// The frontend that has the library open.
#[derive(Default)]
struct Frontend {
    next: AtomicU64,
    waiting: Mutex<HashMap<u64, Waiting>>,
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

#[derive(Deserialize)]
struct Problem {
    message: String,
}

fn say(message: &Value) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{message}")?;
    out.flush()
}

impl Frontend {
    fn waiting(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Waiting>> {
        self.waiting.lock().expect("requests mutex poisoned")
    }

    async fn ask(&self, method: &str, params: Value, progress: Option<Channel<Value>>) -> Reply {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (reply, answer) = oneshot::channel();
        self.waiting().insert(id, Waiting { reply, progress });
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if say(&request).is_err() {
            self.waiting().remove(&id);
        }
        answer
            .await
            .unwrap_or_else(|_| Err("The player has quit.".into()))
    }

    async fn ask_for<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
    ) -> Result<T, String> {
        let reply = self.ask(method, params, None).await?;
        serde_json::from_str(reply.get()).map_err(|error| error.to_string())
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

    async fn play(&self, uri: &str) -> Result<(), String> {
        if self.playback().uri.as_deref() == Some(uri) {
            return self.ask("togglePlayback", json!({}), None).await.map(drop);
        }
        let play = json!({ "tracks": [uri] });
        let reply: Value = self.ask_for("playTracks", play).await?;
        match reply["started"].as_bool() {
            Some(true) => Ok(()),
            _ => Err("Allow Spotify playback in the player’s window first.".into()),
        }
    }

    fn read(&self, line: &str, window: &tauri::AppHandle) {
        let Ok(line) = serde_json::from_str::<Line>(line) else {
            return;
        };
        match (line.id, line.method.as_deref()) {
            (Some(id), _) => {
                if let Some(waiting) = self.waiting().remove(&id) {
                    let _ = waiting.reply.send(match line.error {
                        Some(problem) => Err(problem.message),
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
                    Some("importChanged") => tell(window, "lastfm-import-changed", ()),
                    Some("importApplyFinished") => {
                        tell(window, "lastfm-import-apply-finished", data)
                    }
                    Some("lastfmChanged") => tell(window, "lastfm-changed", ()),
                    Some("settingsChanged") if !data.is_null() => {
                        tell(window, "appearance-changed", json!({ "theme": data }))
                    }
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
            }
            (None, Some("show")) => show(window),
            _ => {}
        }
    }
}

fn null() -> Box<RawValue> {
    RawValue::from_string("null".into()).expect("null is JSON")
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
            json!({ "batch": batch(), "prepareOnly": args["prepareOnly"] == true }),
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
                "rows": args["selectedIds"],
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
) -> Result<String, String> {
    let json = |value: Value| Ok(value.to_string());
    match command {
        "get_appearance" => {
            let settings: Value = frontend.ask_for("getSettings", json!({})).await?;
            return json(json!({ "theme": settings["theme"] }));
        }
        "lastfm_import_playback" => {
            let player = frontend.ask_for("getPlayer", json!({})).await?;
            frontend.plays(&player);
            return json(json!(frontend.playback()));
        }
        "lastfm_import_play_track" => {
            let uri = args["track"]["uri"].as_str().unwrap_or_default();
            frontend.play(uri).await?;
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
    let frontend = Arc::<Frontend>::default();
    let commands = Arc::clone(&frontend);
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(move |invoke| handle(&commands, invoke))
        .setup(move |app| {
            build_importer_window(app.handle())?;
            show(app.handle());
            let app = app.handle().clone();
            std::thread::spawn(move || {
                for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                    frontend.read(&line, &app);
                }
                // The player has quit, and with it the library.
                app.exit(0);
            });
            say(&json!({ "jsonrpc": "2.0", "method": "ready" }))?;
            say(&json!({
                "jsonrpc": "2.0", "method": "setImporterOpen", "params": { "open": true },
            }))?;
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
        looking["next"] = json!({"batchId": 2, "artist": "A", "album": "C"});
        let (method, params) = request("lastfm_import_apply", &looking).unwrap();
        assert!(Request::read(method, params).is_ok());
        assert!(request("disconnect_spotify", &looking).is_none());
    }

    #[test]
    fn only_a_change_of_playback_is_news() {
        let frontend = Frontend::default();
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
