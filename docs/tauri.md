# Tauri desktop shell

This document is the current architecture contract for Retune's Tauri shell.
It covers webview authority, IPC and event delivery, native integration,
lifecycle ownership, platform configuration, and distribution trust. Domain
behavior belongs in the corresponding document under `docs/architecture/`.

The repository-wide numbered Tauri audit was completed and retired after its
durable decisions were incorporated here and in the code. Git history retains
the finding-by-finding evidence. New defects belong in code review or a new
time-bounded audit, not in a permanent completed-findings ledger.

## Boundary and invariants

- `retune-core`, provider adapters, and audio backends do not depend on Tauri.
- The Rust shell owns native windows, dialogs, drag-and-drop, external URL
  opening, filesystem provenance, persistent stores, credential stores, and
  process lifecycle.
- The native file-drop handler consumes every drop in the main window, so HTML
  drag-and-drop never completes there. In-app drags use pointer events
  (`playlistDrag.ts`, and the reorder handlers in `App.tsx`).
- React routing is presentation, not authorization. Tauri capabilities and
  application-command permissions are the webview authority boundary.
- JavaScript never supplies an arbitrary local path to a privileged command.
  File paths enter through a Rust-owned native dialog or native drop event and
  are validated before use.
- Remote content is never navigated inside a Retune webview. The shell maps a
  closed external-destination enum to validated HTTPS URLs and opens them with
  the native opener.
- Core event payloads are safe for every webview permitted to listen. Private
  main-window state travels through the main-only command channel.
- Potentially blocking filesystem, serialization, credential-store, and
  network work does not run on the async executor thread.

## Windows and authority

Retune has three webview labels:

| Window | Purpose | Authority |
| --- | --- | --- |
| `main` | Library, Spotify, playback, and auxiliary-window launch | `main-commands`, event listen/unlisten, and title mutation |
| `lastfm-importer` | Last.fm import review and application | `importer-commands` and event listen/unlisten |
| `preferences` | Preferences, account setup, removed-track recovery, and diagnostics | `preferences-commands`, event listen/unlisten, and closing its own window |

`tauri.conf.json` activates exactly `default`, `lastfm-importer`, and `preferences`; adding a
capability file does not silently enable it. The capability files name one
window apiece and avoid aggregate `core:default`, opener defaults, frontend
event emission, image-from-path, and reveal-in-directory permissions. Plugins
may be registered for Rust use without granting their JavaScript permissions.

`build.rs` declares every application command in a Tauri `AppManifest`.
`generate_handler!`, generated command permissions, `main.toml`, and
`importer.toml` and `preferences.toml` must remain in parity. `scripts/check-tauri-acl.mjs` enforces
that parity, the exact window capability sets, the importer allow-list, the
absence of raw frontend path import, and the absence of sensitive core-event
payloads.

The main window can send a library ID to `preload_library_track`. Rust
resolves the enabled Spotify track from the current catalog. The command
does not accept paths or URIs and cannot authorize or start playback.
The main-only `preload_playlist_track` checks a playlist ID, upstream index
and expected URI against an authoritative playlist snapshot before hinting.
The main-only `preload_player_step` accepts a current ID and direction,
leaving target resolution to the Rust queue.

Preferences is a singleton native window with a standard title bar, resize
handles, and a minimum size. It can move outside the main window. Cancel or
native close discards draft preferences; OK persists a settings patch before
closing. Text-size changes preview inside Preferences until OK. Its controls
remain usable at the minimum size via scrolling. Labels do not select text;
editable fields and diagnostics remain selectable. It receives only the commands
used by its tabs, without playback or private main-channel authority. Account,
settings, and import status changes arrive as targeted invalidations.

Started with `--lastfm-importer`, the desktop app is only the importer's window,
for another frontend that has the library. It opens no data folder: the window's
commands become requests to that frontend, in `importer_program.rs`. A new
command of the window needs a request there, which its tests check. See
[Building a frontend](FRONTENDS.md#the-lastfm-importer).

The importer receives the narrow appearance and genre queries it needs. It
does not receive full settings (of these only the theme and the language), Spotify connection or mutation, direct playback control,
diagnostics, local import, or main-event subscription authority. Shared
commands still validate their resource and state inputs; the ACL answers only
which window may call them. The importer can request playback of a validated
Spotify track through `lastfm_import_play_track`; the private main channel
forwards that request to the main player, which owns connection, authorization,
and queue state. `lastfm_import_playback` returns only the current controlled
Spotify track URI and playing flag. The targeted `lastfm-import-playback` event
publishes that same safe projection when either value changes; local file paths,
external playback, and the rest of the private player state are omitted.

The main window reports document visibility with `set_main_progress_visible`.
Only the current subscription generation can change delivery. While hidden,
the channel retains elapsed-only updates in the latest playback snapshot.
It sends the position once on return unless a newer session change has
already delivered it. Replacement subscribers start with normal delivery
and receive the latest snapshot even if the previous window was hidden.

## Languages

The frontend translates its own texts with Lingui. English is the source, and the
texts stay in the code. `src/locales` has a catalog for each language, which Vite
compiles into a file of its own. A window loads only the one it shows, at the same
time as its view, and never one that is not in the bundle.

`language.rs` tells each window the `language` setting and the languages of the
system in a script that runs before the page, so the first text is right and needs
no IPC call. `tauri.conf.json` therefore has `create: false` for the main window,
and setup creates it first of all. `api::saved_language` reads the setting
for that, before the data folder is loaded. The importer of another frontend takes it
from `RETUNE_LANGUAGE`.

`language.ts` chooses the first of these that has a catalog, else English. A
catalog serves all regions: `de` serves `de-AT`. Dates and numbers use the region
of the system if it has the same language, through the cached formatters in
`formats.ts`. When the setting changes, the windows get it with the settings
(`settings-changed`), or for the importer with the appearance
(`appearance-changed`), load that catalog and draw again without losing their state.

Text that stays on screen is therefore made while drawing, with `useLingui` or
`<Trans>`, not kept in state. Rows of long lists look up no texts and make no
formatters: what they say comes from `labels.ts` or another `perLanguage` table,
which is one object until the language changes, so memoized rows draw again
exactly then. Development builds also offer `en-XA`, which is made
from the English catalog: longer, with accents and brackets, it shows what is not
translated and what gets cut off.

Japanese, Korean and other languages are typed through an input method, where Enter
confirms a word and Escape drops it. `ignoreInputMethodKeys` keeps those keys from
every handler of a window, so a field needs no check of its own.

The menus, native dialogs and the titles of Preferences and the importer belong to
the shell. Their texts are Fluent files in `src-tauri/i18n`, read with `text!`,
which the compiler checks. `PLATFORM()` in them picks words that differ by system,
such as *Ablage* and *Datei*. When the language changes, the shell installs the menu
again on the main thread. The title of the main window comes from its page, because
it names what is shown.

## IPC and events

Frontend calls are centralized in `apps/desktop/src/ipc.ts`; components do not
import the raw Tauri core invoke API. Commands use serializable DTOs for bounded
request/response work. The artwork command checks local library
membership and returns the raw image bytes. The view owns and
revokes a blob URL for each displayed local cover. Remote URLs and missing
artwork retain their JSON string or null response.

The settings command pins one immutable settings snapshot and serializes
only its public fields directly to a JSON response. The view borrows playlist
layouts for the duration of serialization.

The shell passes validated browse requests to `retune_app::Application` and
maps a saved selection miss to the existing `historyMiss` response. It runs
the facade's pinned queue job on a blocking worker.

Library browse borrows track strings from one immutable snapshot and serializes
the result on the blocking worker. Tauri receives the finished JSON response
and the snapshot can be released before delivery to the webview. Track rows
use fixed field order to avoid repeating property names. Only the library
gateway unpacks them. Rust and TypeScript share the contract fixture in
`crates/retune-app/tests/fixtures/browse-row.json`.

At startup a worker prepares the initial unfiltered Music response while
the main window loads. Only the first browse can consume it, and only for
the original metadata generation and playback state. Another source, query,
facet selection or intervening write discards the prepared response. Worker
failure falls back to the ordinary browse path. No rows are persisted.

The gateway indexes at most one complete source by track ID. Each request
may offer the revision that supplied its index. Rust binds that revision to
the source and the current metadata generation. Saved plays, track and album
ratings, and enabled status changes keep the generation, including rating-only
Get Info saves. Changes to track
text, imports, restores and save recovery start a new generation. A mismatch
returns full rows. On a match Rust can
return just the ordered IDs alongside fresh facets, counts and album data.
The gateway resolves them against the index offered by that request, even
if another request finishes first. Unknown IDs or mismatched revisions fail
the browse.

The gateway also offers the cached update cursor as `knownStats`.
A response may advance `statsRevision` with `playUpdates`, an array of
`[id, playCount, lastPlayedAt]` tuples for the whole cached source, including
rows hidden by filters. For track edits, the response also includes an
`overlay` with the global `overlayEdits` count and `tracks` tuples of
`[id, enabled, effectiveRating]`. The gateway copies the array and replaces changed
tracks before applying search or facet IDs. Album rating changes update
inheriting tracks with the same source, artist and album. Explicit track
ratings take precedence. Selected album details come from the fresh facet
response even if no tracks inherit the rating. Older renders retain their
original objects. Only the latest request can advance the cache.

The library owner publishes the immutable snapshot, metadata generation
and update cursor under one lock. The in-memory history covers at most 128
updates and 10,000 track positions combined. A client within that window receives the latest
absolute values once per changed track in its source. A play in another
source or on a removed recording can advance the cursor with an empty
update list. Missing, future or expired cursors require fresh rows. Active
readers can keep advancing indefinitely within the same generation.

Only an unfiltered, complete source can seed that index. When the revision
matches and no facets are selected, Rust sends matching IDs and the visible
duration. Broad indexed results use source order. The gateway restores source
order for storage-order fallback replies.

`browse` takes the sort and what the window already has in `view`: `sort`,
`knownRevision`, `knownStats` and `knownOrder`. A request without a sort comes
from a window that has not read the settings yet, and uses the saved one. For
a sorted source the reply adds `display`. It names the order and holds nothing
else when `knownOrder` is still right, `moved` when one row changed place, or
all `positions`. The rows themselves stay in source order. Matching and
selected IDs arrive in the visible order, marked with `displayOrdered`. A null
ID list means every track matches. An empty list means none match.

A playback queue names an order with its display-relative start index. Rust
pins the order and checks enabled state at playback. `playlist_order` takes a
playlist queue handle and a sort, and returns upstream positions. It refuses a
handle from an older playlist generation.

Rust keeps up to eight recent partial searches for the current revision,
with at most one library's worth of track positions across those searches.
When a normalized query contains a cached query, only the smallest applicable
set of candidates needs to be checked. A source switch or new metadata
generation clears the history on the next browse.
Late searches cannot populate a newer revision.

The core event bus carries targeted, payload-free invalidations such as library,
playlist, connection, settings, appearance, and import-state changes. A
consumer responds by fetching an authorized snapshot. Main-only player state,
Spotify membership and artist updates, startup notices, operation errors,
and the counts of a local import use the private main channel. Spotify
updates target live views only. A new subscriber reads fresh views. Automatic Spotify sync failures use the payload-free
`spotifySyncError` variant so the frontend can select its closed recovery copy;
other operation failures use the generic `operationError` fallback. Its payload,
a `UserMessage`, is logged, not shown; the banner points to the Bug tab in Preferences. Consumers
subscribe before taking their initial snapshot so a change cannot fall between
snapshot and subscription.

Commands reject with the same `UserMessage`, a code with English text. `ipc.ts`
turns every rejection into a `CommandError`. Code compares its `code`, never the
text, and `messageText` in `messages.ts` is the one place that words a message.
[Frontends](FRONTENDS.md#messages-and-languages) has the contract.

Native menu and media-key actions enter the same Rust-owned application paths
as UI actions. Playback backends emit neutral events; the controller/reducer
owns queue advancement and visible playback state.

## Native integration

- The single-instance plugin is registered first on desktop. A second launch
  shows, unminimizes, and focuses the existing main window.
- Window-state persistence records size, position, and maximized state for the
  main window only. The transient importer and Preferences windows are denied.
- Native dialogs perform backup selection, restore selection, local-file
  selection, and user-facing confirmations. Rust receives their results.
- Native file-drop events are accepted only for the intended window and are
  normalized through the same local-import boundary as dialog selections.
- External navigation uses the closed `ExternalDestination` command contract;
  no arbitrary frontend URL reaches the opener plugin.
- OAuth loopback servers, menu resources, global media controls, playback
  subscriptions, and importer tasks have explicit owners and shutdown paths.

- On macOS the bundle also contains Retroamp, a GPUI program with the same
  services. `scripts/build-retroamp.sh` builds it before Tauri packs the bundle.
  View > Player appears only when that program is there. Choosing it hands over
  what is playing, starts it, and exits through the normal drain. See
  `docs/FRONTENDS.md`.

## Runtime and lifecycle

Before Tauri starts, `run` asks which player was used last. If that was
Retroamp, the process becomes Retroamp (`exec`), so no webview is created.
`RETUNE_DATA_DIR` replaces the data folder.

Startup performs crash recovery and reads the overlay, membership, playlists,
settings, and cooldown on an owned blocking task before publishing authoritative
in-memory state. Setup returns while that task runs; the application command
dispatcher waits for its success or rejects calls with the startup failure.
Native menu/media composition remains on the main thread. On macOS the
settings-backed Retune menu is normally the first menu. If startup fails
or takes more than a second without installing it, the default menu provides
Quit until the Retune menu is ready. Early native actions
are ignored until state exists, and exit waits for startup recovery to complete
before the normal drain. Long hydration and follow-up connection work is
owned by spawned tasks; startup notices are published through the main
channel. Persistent mutations use their owning gate and detached completion so
caller cancellation cannot leave durable state newer than an authoritative
cache. Related multi-file changes use recovery journals where an atomic file
replacement alone cannot express the logical transaction.

Last.fm and Spotify each initialize their HTTP client on first use.
Concurrent requests and transport clones share the respective client. Platform certificate and proxy setup
runs on a blocking worker and a failed initialization can be retried.

Filesystem serialization, writes, directory synchronization, credential-store
calls, and other blocking native work use Tokio's blocking pool. Mutexes are
held for short snapshots or publication, not across network calls or blocking
I/O. Network operations retain revision or identity checks before publishing
results so stale completion cannot replace current state.

Synchronous Tauri setup enters owned async work through
`tauri::async_runtime`; it must not call `tokio::spawn` or
`tokio::task::spawn_blocking` before an async runtime task has been entered.
Direct Tokio spawning is valid only from code already running inside that
runtime. This keeps packaged startup independent of incidental test or
development runtime context.

On exit, Retune prevents the first exit request while it cancels retry work,
drains playback persistence with a bounded timeout, shuts down Last.fm-owned
tasks, and flushes the Spotify catalog on the blocking pool. Later exit events
cannot start a second drain. Resume invalidates local playback resources so
device changes are observed.

## Webview and platform configuration

The webview loads only bundled content. The CSP denies base, object, frame, and
form destinations; permits scripts from self; permits artwork from self,
`https://i.scdn.co`, data URLs and blob URLs; and limits connections to Tauri IPC. Adding
a remote origin requires an explicit architecture review.

The frontend entry loads only the component for its native window label. Main,
importer, and Preferences view modules are separate chunks; shared theme/dialog CSS remains
eager. A loading status is replaced by the chosen view, and a chunk-load error
offers a full-window retry without changing the webview's authority.

Vite binds `127.0.0.1` on strict port `5173` and chooses the frontend target
appropriate to the native webview floor. Tauri's development URL must remain
identical. Platform overlays define the supported bundle contract:

| Platform | Bundle | Minimum |
| --- | --- | --- |
| macOS arm64 | `.app` inside a `ditto`-created ZIP | macOS 15+ (Apple-supported releases) |
| Windows x64/ARM64 | NSIS | WebView2 105; downgrade disabled |
| Ubuntu amd64/arm64 | Debian package | Ubuntu 22.04 / WebKitGTK 4.1 |
| Arch x86_64 / Arch ARM aarch64 | `.pkg.tar.zst` from the same Linux payload | Distribution WebKitGTK 4.1 |

The Windows application manifest is an explicit build input and `build.rs`
emits `cargo:rerun-if-changed` for it. Tauri's build helper owns capability,
permission, icon, and configuration inputs. `scripts/check-release.mjs`
enforces platform target and packaging parity.

## Production distribution trust

Local release-mode bundles are development artifacts. Only the release
workflow produces distributable artifacts.

On macOS, CI builds before importing the release certificate, then signs both
executables (`retune-desktop` and `retroamp`) and the app alike with the pinned Open CLI Collective self-signed identity.
The designated requirement binds the application identifier to the exact
certificate fingerprint and rejects a `cdhash` binding. The artifact is not
timestamped, hardened, or Apple-notarized. CI creates the ZIP with Apple's
`ditto -c -k --keepParent` contract, extracts it with `ditto`, and repeats
code-signature verification against the extracted app.

Windows release runners build x64 and ARM64 natively with
MSVC. The application payload, NSIS uninstaller, and outer installer
are unsigned. The same runners verify silent installation,
the installed payload's PE machine type, and silent uninstallation.

Signing actions are pinned to immutable commits. Certificate material and
publication tokens exist only as secrets in the protected
GitHub Actions environment named `release`. Its deployment policy allows only
`main` and `v*` refs and requires maintainer review. Every job that consumes
those credentials declares that environment. Release and manual release dry-run
jobs fail when the pinned macOS certificate is absent or mismatched. The release-writing aggregate job uses the same
protected environment and waits for native Windows install verification before
publication. Linux package dispatch may remain optional.

The credential names and maintainer setup are documented in
`docs/DEVELOPMENT.md`. User-visible verification and install behavior are
documented in `docs/INSTALL.md`.

## Verification contract

The deterministic repository gates are:

```sh
node scripts/check-tauri-acl.mjs
node scripts/check-release.mjs
node scripts/check-docs.mjs
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd apps/desktop
npm ci
npx tauri permission list
npm run test
npm run lint
npm run build
```

Static gates prove configuration, command/permission parity, source-level
ownership rules, workflow structure, and deterministic application behavior.
They do not prove native platform integration or possession of valid signing
credentials.

After changing packaging, run the Release workflow by `workflow_dispatch` on
`main`; it does nothing on other branches. Its five build jobs must produce the
declared asset set. The macOS job must import the
pinned stable certificate, sign the app, and pass `codesign` verification before
and after ZIP packaging. Both Windows builds must pass a silent install check on
their own x64 or ARM64 machine. That check verifies
installation, PE machine type, and uninstallation. It deliberately does not launch the GUI: headless hosted runners
cannot provide reliable evidence for a tray/window application, OAuth, media
controls, or audio devices.

Native smoke validation remains manual: launch the packaged application on the
oldest supported macOS, Windows x64, Windows ARM64, Ubuntu amd64, and Ubuntu
arm64 environments; verify first launch, single-instance focusing, main-window
state restoration, importer non-restoration, native dialogs and drops,
external links, OAuth callbacks, media controls, graceful shutdown, and local
file use while signed out. Record the candidate version and environments with
the release evidence.

## Completion policy

An audit finding is complete only when its owning boundary is corrected, the
smallest deterministic regression proof exists, relevant package checks pass,
and any required native/manual evidence is identified honestly. Once complete,
move durable decisions into this document or the owning domain architecture
document and retire the finding text. Do not retain stale severity counts,
line-number evidence, or accepted-deviation language as current architecture.

An optional open view on `lastfm_import_review` routes the embedded and
standalone importers through `commitImportReview`. Without a view they keep
the state-only response.

Importer invalidations carry a commit revision for coordinated decisions, a
batch number for an addressed detail reply, or no data for a general reload.
An importer running in a separate process also reloads when another editor
publishes a detail. A revision only covers its own successful reply.

The main-only `resolve_spotify_route` command delegates to the same pure
`SpotifyRouteRequest::resolve` operation as `resolveSpotifyRoute` in the
headless API. It does not access credentials or start playback.
