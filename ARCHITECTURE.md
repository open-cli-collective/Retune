# Retune architecture

Retune is a backend with one public API, `retune_app::api`, and frontends that
use nothing else. The desktop is a Tauri shell whose React views invoke
commands. The `retune` command does the same work without a window, and
`retune serve` offers it to programs in other languages. Each opens `Services`,
which composes a pure library domain, Spotify integration, local-audio support,
persistence, and playback, in its own process. [Building a frontend](docs/FRONTENDS.md)
describes the API.

```text
React UI
   │ Tauri commands/events
   ▼
desktop application shell      retune command (retune-cli)
   │                              │
   └──────────────┬───────────────┘
                  ▼
retune-app        app-data files and startup, settings, Last.fm connection and importer, library and playlist sessions, playback controller, reducer and backends
   ├── retune-core       pure library and browse model
   ├── retune-spotify    OAuth, Web API, normalization, materialized catalog
   └── retune-audio      local-file scan, tags, decoding
```

`Services` uses the `Application` facade for library navigation, display
registration, playlist reuse and library queue preparation.

`cargo test --release -p retune-app headless -- --nocapture` is an offline
50,000-track search, selection and queue check. It keeps a source order per
complete browse revision and uses it for filtered rows. It drives the same playback requests as the desktop through filtered library,
reversed playlist and resource resolution, plus deferred login and grant
retries. It exercises client replacement, missing authorization, provider removal,
a missing file and a simulated play completion through the ordered persistence
worker. It uses empty in-memory credentials and never opens an audio device.

`cargo test --release -p retune-app real_data -- --ignored --nocapture` times
real data. With `RETUNE_PERF_DATA=<app-data folder>` it opens a private copy
through the same startup and recovery as the desktop, then browses it, and
searches it for `RETUNE_PERF_QUERY`. Credentials are never copied.

`RETUNE_PERF_DATA` can also be an importer checkpoint, for five isolated saves,
or for review and search with a query. Use a standalone V2 checkpoint with
completed history for search. The test
copies the file to temporary storage, simulates the original owner offline
for review and prints aggregate results. It ignores sidecars, credentials
and live account state. It is a benchmark, not a recovery or backup tool.

`retune-app` is meant to run every player and importer action without a
window, so a CLI or another GUI can be a complete frontend. It owns the
app-data formats, startup recovery, and the settings, membership and library
sessions that coordinate writes. It also owns cross-file commit and recovery
for Spotify library sync and backup restore. The desktop acquires the component
gates and publishes the committed snapshots while holding them.

Services start background work through `retune_app::tasks`, so a host needs no
async runtime of its own. The desktop supplies Tauri's; other hosts get one on
first use.

`Services` is the composition root for every frontend. It
opens the stores, connects playback, library, playlists, Spotify and Last.fm,
runs their background work, and exposes each user action as a method. A frontend
supplies a `Host`: app version, credentials, a way to open a web page, and a
callback that receives every `AppEvent`. It then calls `start`, and `shutdown`
before it exits. None of the crates under `crates/` depends on Tauri.

`Services` never holds window, menu or media-key state. A frontend with a window
owns an `api::MediaKeys`, which is the same for all of them. A new user action
belongs there unless it only concerns one frontend, so that no other frontend
has to repeat it. `request.rs` lists every action once, with its parameters and
reply. The CLI, `retune serve` and the schema are made from that list, and tests
fail when the CLI or the list lacks something the desktop can do.

`Services::track_list` reads what is playing, all music or a playlist as the
same `TrackList`, and `play_list` plays it from any row. A native frontend keeps
the list and asks for the rows in view. The desktop window has its own richer
views, because its rows cross into a web view.

The desktop starts in `run()` in `apps/desktop/src-tauri/src/lib.rs`; `main.rs`
only calls it. Its `AppState` adds windows, menus and media keys to `Services`,
`show_event` turns each `AppEvent` into window events, and its commands
translate IPC arguments into `Services` calls.

## Package map

| Path | Responsibility |
| --- | --- |
| `crates/retune-core` | Tracks, overlay edits, ratings, browse projections, merge/restore, portable serialization |
| `crates/retune-spotify` | PKCE authentication, token storage interfaces, Web API client, retries/rate limits, response normalization |
| `crates/retune-audio` | Local-file discovery, metadata/artwork probing, decoding, seeking, and conversion to an output format, without an audio device |
| `crates/retune-app` | The `Services` composition root, app-data stores and startup recovery, the Spotify sync provider, settings, the Last.fm connection and scrobble queue, Last.fm review and recovery, library sessions and local track decisions, Spotify browsing, library edits and sync orchestration, playlist sync and mutations, the shadow playlist reader, backups, local-file imports, write coordination, playback controller, event reduction, pinned queues, Spotify and local-file backends |
| `crates/retune-cli` | Every request of the API as a command or a line of input, with JSON results, and `retune serve`, the API for other languages |
| `examples` | The smallest frontends in Rust and Go. CI builds the Rust one outside the repository |
| `prototypes/retroamp` | Retroamp, a small Winamp-style GPUI player on the same API. A separate workspace, tested by the Mac CI job and shipped in the Mac app and the Linux packages |
| `apps/desktop/src-tauri` | Commands, windows, menus, file dialogs, media keys, app lifecycle |
| `apps/desktop/src` | React views and ephemeral interaction state |

## State ownership

- The core `Library` owns durable overlay records and pure projections.
- `retune-app` owns published library and playlist generations and browse indexes.
- `retune-app` owns the file stores, hosts the sessions and serializes their writes.
- Spotify owns remote library membership, follows, and owned-playlist content.
- `retune-spotify` owns the install-local versioned Spotify music catalog;
  `retune-app` loads and atomically persists it, while account changes
  clear it before a new grant is exposed.
- The playback controller owns the canonical queue, active order, generation,
  and user-facing playback state.
- React owns view selection, navigation, dialog state, and transient gestures.
- `retune-app::lastfm` owns review sessions, queue projection, decision
  planning, retry checkpoints, journal recovery and file storage including
  the raw-page cache. It also owns review residency transitions and durable
  session publication. Its `importer` service supplies locks, scheduling and
  provider calls; `Services` runs its workers, and the desktop maps commands and
  events to windows.

## Principal flows

### Library sync

`Services` asks the shared Spotify provider for one complete library snapshot.
Progressive batches update a sync-owned working copy. `retune-app` owns
schedule updates and decides whether a repeat sync needs data publication.
When neither library nor membership changes and their files exist, the
host releases library edits before persisting just the schedule. Core upsert refreshes provider fields
while preserving local overlay edits. Responses also accrete complete and
partial artist, album, and track facts in the shared catalog.

### User mutation

React invokes a Tauri command. The shell validates the operation, mutates a
locked in-memory model, persists it, then emits an event for affected views.
Remote content actions complete against Spotify before local canonical caches are
updated.

### Playback

The controller selects the local-file engine or configured Spotify backend for
the current URI. Backends emit neutral events; one reducer rejects stale events,
updates state, advances the queue, and records threshold-based play counts.

### Last.fm import

`retune_app::lastfm::importer` exposes historical import and incremental
reconciliation behind one facade. The `retune-app` history worker and incremental downloader share the
recent-tracks parser, account-bound page source and ordered request window.
The history publisher consumes the worker’s leased snapshot, checks ownership
at commit, installs the cluster cache and retires completed pages.
The incremental downloader coordinates fixed windows,
page checkpoints, retries and resumption. Its transaction module coordinates completed
windows, mapping sweeps, library writes, recovery and receipt retirement.
`retune-core` remains deterministic and Last.fm-free.
The connector owns authentication, API requests, scrobble receipts, and its
queue, while the importer depends inward on those connector models. `Services`
coordinates account changes and incremental scheduling.
Inside the connector facade, focused `api`, `store`, and `listening` modules own
signed request execution, credential/ledger persistence, and playback-fact
policy respectively. The facade remains available in a loading state while an
owned task hydrates blocking native stores, preserving responsive startup.

Source snapshots, review state, cached Spotify candidates, durable apply jobs,
and recovery journals remain account-bound and machine-local. Explicit accepted
mappings are the portable exception. Spotify matching and membership writes use
the shared provider/request boundaries, and source download remains independent
of Spotify. Current source, review, application, and incremental contracts live
in [Library](docs/architecture/library.md); candidate ranking and ambiguity
policy live in [Last.fm import matching](docs/architecture/lastfm-import-matching.md).

## Cross-cutting rules

- Provider URI is the normal deduplication identity; local files use canonical
  `file://` URIs. Spotify ingestion also collapses alternate track URIs when the
  album slot and provider metadata match exactly.
- Album identity is source + overlay artist text + overlay album text.
- Overlay metadata is local-only. Remote content operations are explicit.
- Spotify Web API traffic uses one shared client/request gate and typed
  cooldowns. OAuth token requests use the same low-level transport outside that
  gate.
- Application snapshots use atomic replacement. The [listening journal](docs/architecture/persistence.md#recovery-and-portability)
  commits individual edits as checksummed records in an existing slot and
  uses atomic replacement for compaction.
- Incremental Last.fm application is journaled before the atomic library write;
  local play changes cannot interleave with that authoritative boundary.
- Local playback must not require Spotify authentication.

## Current constraints

- The desktop shell targets macOS arm64, Windows x64/ARM64, and Ubuntu 22.04
  amd64/arm64.
- Spotify Premium is required for built-in Spotify playback.
- Spotify Web API playlist-content access is restricted. Explicit read-only
  shadows use separately authorized librespot metadata for saved playlists.
- Audiobook chapters can be synchronized but are not currently playable.

## Domain details

- [Library](docs/architecture/library.md)
- [Last.fm import matching](docs/architecture/lastfm-import-matching.md)
- [Spotify](docs/architecture/spotify.md)
- [Playback](docs/architecture/playback.md)
- [Audio output and hardware acceleration](docs/hardware-acceleration.md)
- [Persistence](docs/architecture/persistence.md)
- [Development](docs/DEVELOPMENT.md)
