# Building a frontend

Everything Retune does is in the `retune-app` crate, behind one API. The desktop
app, the `retune` command and Retroamp have no other access,
so any of them could live in a repository of its own, and so can yours. There
are two ways in, with the same requests, replies and events:

- A Rust program calls `retune_app::api` directly.
- Any other program starts `retune serve` and exchanges lines of JSON.

The API is not versioned yet and changes whenever that makes it better. Pin a
commit.

One program can use a data folder at a time. A frontend can start with an empty
folder, and opens the library, settings and accounts that Retune left there.

## Another language

`retune --data-dir <folder> serve` reads requests from its input and writes
replies and events to its output, as [JSON-RPC 2.0](https://www.jsonrpc.org/specification)
with one message per line. [`examples/go/main.go`](../examples/go/main.go) is a
complete client in Go, without dependencies.

```text
<- {"jsonrpc":"2.0","method":"ready","params":{"version":"0.1.0"}}
-> {"jsonrpc":"2.0","id":1,"method":"listTracks","params":{"filter":{"query":"björk"}}}
<- {"jsonrpc":"2.0","id":1,"result":{"tracks":[...],"artists":[...],...}}
-> {"jsonrpc":"2.0","id":2,"method":"playLibrary","params":{"filter":{"query":"björk"},"start":3}}
<- {"jsonrpc":"2.0","method":"event","params":{"event":"player","data":{"isPlaying":true,...}}}
<- {"jsonrpc":"2.0","id":2,"result":{"started":true,...}}
```

`retune schema` prints a JSON Schema of every method, with a description, its
parameters and its result, of every event, and as `failure` of every message with
its code. It is made from the code, so it
is always complete. Types for another language can be generated from it.

Things to know:

- Requests can be sent before `ready`, but are only read after it.
- Requests start in the order they arrive and run at the same time. A slow one,
  such as `searchSpotify`, does not hold up `pause`. Replies can therefore come
  in another order, so match them by `id`.
- Retune reads no more requests while 256 are running or have a reply that waits
  to be read. Not even `pause` gets through then, so keep reading the output
  while you send requests. After a minute without progress it quits. Of these, 64 can be `waitUntilIdle`. More of them fail.
- Each connection prepares at most two full list replies at once across
  `listTracks`, `listPlaylistTracks`, `getQueue` and `listNames`. Later ones
  wait for a write to finish before reading their snapshot. Other requests
  can still run within the overall limit. Wait for the reply before making
  a change if you need a listing of the state before that change.
- Every request needs `"jsonrpc":"2.0"`. An `id` is a string or a number. A
  request without one gets no reply. Batches are not supported.
- An action that has nothing to tell replies `null`.
- A failed request has the code `-32000`, a `message` for the user, and `data`
  with a `code` that says what happened. See [Messages](#messages-and-languages).
  The other codes are JSON-RPC's own and point to a mistake in the frontend.

Retune also sends these notifications:

| Method | Parameters | Meaning |
| --- | --- | --- |
| `ready` | `version` | The data folder is open. Sent once, first |
| `event` | `event`, `data` | Something changed. See below |
| `progress` | `id`, `progress` | How far a long request is |
| `openUrl` | `url` | Open this page for the user, to sign in to Spotify or Last.fm |
| `missed` | | Events were dropped, because the frontend did not read them in time. Ask for the current state again |

Close the input to quit. Retune then answers what it can within ten seconds,
saves, and exits. It also exits when nobody reads its output.

## Rust

```rust
use retune_app::{
    api::{self, AppEvent, Background, Host, Request, Services},
    tasks,
};
```

1. `api::load` opens a data folder.
2. `Services::open` connects everything. The `Host` tells it the app's version,
   how to open a web page, and where events go. The event callback runs on
   Retune's own threads, one of which drives playback, so it must return at
   once: pass the event on.
3. `Services::start` begins the work in the background, and `ready` waits until
   saved state is loaded.
4. Every action is a method of `Services`. `Services::request` takes a `Request`
   value instead, for frontends that receive them from elsewhere.
5. `Services::shutdown` saves everything before the program ends.

### Sharing one running application

Open and start once. Give each trusted in-process client a clone of the same
`Arc<Services>`. Each calls `subscribe_events()` before reading its first
snapshot, then awaits `next()` on its own cursor. Refresh affected views on
`ClientUpdate::Event`. On `Missed`, subscribe again before reloading state
so older buffered events cannot replace the new snapshot. One shared history
holds at most 64 events. Dropping a receiver detaches just that observer.

Keep one owner for prompts, URLs, background work and shutdown. Playback,
settings and import decisions are shared. The receiver observes changes and
does not hold the data folder open. This needs no listener or extra process.

Call `Services::release_browse_caches` after opening if you never use the
startup window projection, as the CLI and Retroamp do. The host can also call
it under memory pressure. This drops the reserved snapshot, search history,
search index and text ranks. Active readers can finish and playback orders
remain valid. The next search or text sort may have to rebuild its index.

With the feature `media-keys`, `api::MediaKeys` connects the media keys of the
computer and shows the track in its Now Playing panel. Make one on the main
thread when the window is there, and pass it every `AppEvent::Player`. On Windows
it needs the handle of that window, `Some(hwnd)`, and does nothing without it.
Elsewhere pass `None`. It needs an event loop, so it is not in `retune serve`.

What only your frontend needs, such as which windows are open, belongs in a file
of its own in the data folder. `api::atomic_write` replaces that without ever
leaving half a file.

`retune_app::tasks` runs futures, so a frontend needs no async runtime of its
own. [`examples/rust`](../examples/rust/src/main.rs) is the smallest frontend, and
[Retroamp](../prototypes/retroamp) is one with a window.

A frontend outside this repository needs one dependency:

```toml
retune-app = { git = "https://github.com/open-cli-collective/Retune", rev = "<commit>" }
```

Start with a copy of this repository's `Cargo.lock`. The librespot fork does not
build with the newest version of all of its dependencies.

## Several frontends in one app

Frontends that are installed in one folder can take turns. Each is a program of
its own, so the one that is not in use costs no memory. The Mac app does this
with Retune and Retroamp, in the menu View > Player.

- `api::installed_frontend` tells whether another one is there, by the name of
  its program. Offer the switch only then.
- `Services::switch_to` pauses the music, leaves the queue and the place in it
  for the other program, and starts that. Then quit, with `shutdown`. If it
  fails, the music goes on where it was.
- In the program that was started this way, `api::load` waits up to 30 seconds
  for the last frontend to quit, and `Services::start(Background::Full)` goes on
  with its music, unless the user plays something else first. Any other program
  that opens the folder meanwhile, such as the CLI, neither waits nor takes it.
- Full background mode also checks saved Spotify shadows on authorization and
  every 15 minutes while authorized. Frontends only request checks on open
  or an explicit refresh. On-demand hosts run no periodic shadow checks.
- `Services::remember_frontend` makes this the frontend that opens next time.
  Call it when the window is there. One that cannot open is then never
  remembered, and one that crashes before this is not opened the next time.
- `api::chosen_frontend` returns the one to open instead, if it is another of
  the names that you pass. The folder can have programs of other apps. The
  main program of a Mac app must ask this first, because macOS starts that one
  even when another is wanted. (A program that macOS did not open itself stays
  behind other windows.) `RETUNE_FRONTEND` names it during a switch.
- `api::start_frontend` opens another one without leaving anything to it, for a
  frontend that cannot open its own window.

The other program gets the data folder in `RETUNE_DATA_DIR`. `api::data_folder`
reads that, or finds the folder of an app by its identifier.

### The Last.fm importer

A client showing one batch at a time can run this offline against an existing
review queue, with the player closed when using a separate CLI process.

```sh
retune import queue-view '{"kind":"current","sort":"plays","query":"","archived":false}'
```

The same request goes in `searchImportBatches.request` or
`commitImportReview.view`. The result contains at most one item. Use its
`page`, `artist` and `album` as the batch identity, with `page` named
`batchId` for `getImportBatch`. Pass `cursor.next` or `cursor.previous` as
`selected` to move. An empty result means no visible match. Keep private draft
edits scoped to that batch. A missing queue after a successful decision
requires another read, never another submission.

For a custom review UI, `Services::commit_import_review` (wire method
`commitImportReview`) accepts a batch, action and an open queue view. Send
the revision of the last confirmed queue as `base`, plus the current order,
filter and desired selection. Keep speculative edits separate. Apply the
returned queue only if the original view still matches. If the queue is
missing or stale, reopen it without repeating the action. A caller that
only needs state can still use `reviewImportBatch`. In the CLI, add
`--view` with the same JSON open request to `retune import review` to
receive the queue alongside the saved state. A coordinated commit publishes
`importReviewCommitted` with the same `revision` as its reply. This number is
local to the service lifetime, separate from the queue revision. Suppress
only the exact notification already covered by an installed reply. Treat
unrecognized or missed changes as a reason to read again.

Retune's importer can be the window of another frontend, so a frontend needs
none of its own. Retroamp uses it like this:

- `Services::open_importer` starts the program with the window, or brings the
  window to the front. Only one program can have the data folder open, so that
  one does not open it. Everything goes on in yours, including the music. Its
  memory is free again when the window closes, and it closes with your program.
- The window can ask for the account's settings, which it does not have. Show
  yours on the event `lastfmSettingsWanted`.

A frontend can also offer such a window, or start one itself. The program gets
the argument `--lastfm-importer` (`api::IMPORTER_WINDOW`), writes requests to its
output and reads the replies and events from its input, in the same lines as
`retune serve`. So the two can be connected directly. Beyond that:

- Its first line is the notification `ready`, once the window is there. Without
  it, `open_importer` fails after 30 seconds.
- It then sends `setImporterOpen`, because the importer otherwise leaves memory
  after each request, and with it the revisions of `searchImportBatches`.
- On the notification `show` it brings its window to the front.
- It quits when its input ends.

In Rust, `api::serve` answers such lines, whatever they come through.

## State and events

An event says that something changed. `player` and `connectionChanged` carry the
new state. For most others, ask for the part you show: `libraryChanged` means
that `listTracks` can have a new answer.

`Services::track_list` gives a Rust frontend what is playing, all music or a playlist in
one form, to draw only the rows in view. Use `library_list(filter, sort)` or
`playlist_list(id, sort)` to pin a specific display order. Pass its display
index to `play_list`. For playlist moves and removals call `source_row` first,
since repeated tracks have distinct source positions. `listTracks`, `listPlaylistTracks` and
`getQueue` are the same for other languages, and `playLibrary`, `playPlaylist`
and `playQueued` play from a row of them. `addToQueue` puts tracks after what is
playing.

Users bring their own Spotify app. They create it on
<https://developer.spotify.com/dashboard> with the redirect URI
`http://127.0.0.1:8898/callback`, and its Client ID goes into the
`spotifyClientId` setting. Saving it signs nobody in, so call `connectSpotify`
right after. In Rust, both addresses are constants of
`retune_app::api`.

`needsReauth` in the connection means that the user signed in before Retune asked
for the permissions in `missingScopes`. Everything else still works, so name what
is missing and offer `connectSpotify`, but do not treat the account as signed out.

Playing music from Spotify needs two permissions: `connectSpotify` for the
library and `allowSpotifyPlayback` for the sound. `connectSpotify` asks for both,
one page after the other. Playing music from the library
without them does not fail. The reply has `started: false` and names what it
`needs`, and playback starts by itself once the user has agreed. A track that is
not in the library cannot be looked up without the first permission, so that
does fail.

## Messages and languages

Retune speaks English, and knows nothing about other languages. A frontend that
does brings its own translations. Whatever Retune says comes as a `UserMessage`:

```json
{"code":"syncing-saved","args":{"section":"albums"},"message":"Syncing saved albums…"}
```

- `code` says what happened, and does not change. Translate this, and compare
  only this: `import-queue-expired`, for example, means to open the list again.
- `args` has the values to put into the translation, if there are any. Numbers and
  times are not formatted.
- `message` is the text in English. Show it for every code you do not know, such
  as a newer one. Its wording can change at any time.

A code can come with a more detailed text than usual, such as what Spotify
answered. An argument called `cause` is a message too, with a code of its own:
`volume-not-applied`, for example, says that the volume was saved, and its `cause`
why the player does not follow it yet.

State has the same messages: `problem` of the Last.fm connection, `syncProblem` and
`retryableError` of the importer, `problem` of a batch or `importApplyFinished` that
failed, and `shadow.error` of a playlist. Those that are saved keep their code, so
they can be shown in another language later. Before 0.5.0, `problem`, `syncProblem` and
`shadow.error` were plain text.

Many problems still have the code `other`, which means that there is only the
text. They get a code of their own over time.

`api::load` and `api::start_frontend` fail with a `UserMessage` too. `folder-in-use`, for
example, means that another Retune has to be closed first.

The events `notice`, `operationError` and `syncProgress` carry the same. A
`syncProgress` of `null` means that nothing is left to show. The commands of the
CLI print a failure as `{"error":"<message>","code":"…","args":{…}}`.

The `language` setting is what the user chose for the interface, or `null` for the
language of the system. All frontends share it, but each reads it for itself: Retune
keeps the text without looking at it. `settingsChanged` tells when it has changed.
`api::saved_language` reads it before the services are open, and the window of the
importer gets it as `RETUNE_LANGUAGE`, which is not set for `null`.

A search in the importer's list also finds batches by their state. Send the words that
you show for the states as `states` of an `open`, `focus` or `filter` request of
`searchImportBatches`. They replace the English ones, and are compared like any other
text, without regard to case and accents.

Some text is data and must not be translated before it is sent back, such as
`Uncategorized`, the genre of tracks without one (`api::UNCATEGORIZED`). Translate it
only where it is shown.

## Changing the API

A new message gets a variant in `crates/retune-app/src/message.rs`, with its values and
the English text. A code that frontends know is never renamed or given another
meaning.

Add a method to `Services`, list it in `crates/retune-app/src/request.rs`, and
export its types in `api.rs`. Tests then ask for a command in `retune`
(`crates/retune-cli/src/coverage.rs`). A new desktop command needs an entry in
`apps/desktop/src-tauri/src/api_coverage.rs`: the request that does the same, or
why it needs a window.

`scripts/check-outside-frontend.sh` builds a frontend that is not part of this
repository. CI runs it.

### Following a native library list

Follow the [library activity subscription contract](architecture/library.md).
Materialize rich rows with `TrackList::library_track`, use `TrackList::get` for
external playlist entries, and await `changed()` in a task owned by the window.

For a library or playlist browser that borrows rows, keep a `SongBrowser`
per client. Choose a `SongView` with `navigate` or call `choose_playlist`
with an available playlist. Capture `begin_read()`, await the read's
`load(&services)` off the window thread, and call `finish` with the reply,
current query and focused row. Ignore a superseded reply (`Ok(None)`).
Apply the returned `SongFocus` to the window. On a library notification,
`refresh` returns `Some(true)` to redraw, `Some(false)` for no change, or
`None` to read again. Reload separately on playlist or ordering changes.

Call `visible_facets` when panes change and `select` when the user makes
a choice, then `filter` with the latest query. Read labels and totals from
`groups()` and borrow visible songs with `song(row)`. Capture
`playback(selected_row)` before leaving the view and await the resulting
request's `play(&services)`. Positions are zero-based and preserve repeats.

### Spotify search results

Native hosts can pass the first `Services::search_spotify` response to
`SpotifySearch::new`. Keep one session per open search. Get a ticket with
`page` using the selected group's next offset, fetch with its query and offset,
then pass the ticket and response to `receive`. Dropping a failed ticket leaves
the cursor available for retry. Forward successful membership changes to
`mark_album` and `mark_track`. Drop the session when the account changes.

For navigation, create a `SpotifyHistory` per window. Its default page type
is the `SpotifyNavigation` returned by track lookup. You can supply your own
page type to retain view state. Call `begin` for a submitted query and pass its
ticket and the result of `search_spotify` at offset zero to `finish`. Keep the
current view on failure. A missing ticket means blank or already pending text.
A missing completion means a more recent action superseded the request.
Always complete a cancelled search with an error or retire it through navigation.
Use `open`, `back` and `home` for detail pages, and `disconnect` on sign-out.

### Spotify routes and playback origins

`resolveSpotifyRoute` accepts a `route` with the search `query`, a `navigation`
array of artist and album entries and one `action`. Use `{"kind":"open","entry":{"kind":"artist","id":"…"}}`,
`{"kind":"back"}` or `{"kind":"restore","uri":"spotify:track:…"}`. The reply
contains the updated navigation array, `backTo` label target, `close` flag and
optional `reveal` URI for results. A blank query means the detail was opened
from the library. Keep the search rows in the host. Restoring retargets only
the top album's highlight. Earlier visits to the same album retain their own
highlights. This pure operation requires neither a connection nor a playback
command. Native callers can use `SpotifyRouteRequest::resolve` directly.

The CLI accepts the same route object directly.

```sh
retune spotify route '{"query":"jazz","navigation":[],"action":{"kind":"restore","uri":"spotify:track:example"}}'
```

See [Spotify route limits](architecture/spotify.md#spotify-route-limits) for
request size limits. An oversized request returns an error without a new route.

### Spotify membership

Native clients can pass a `SpotifyMembershipChange` to
`Services::change_spotify_membership`. The individual save/remove methods
use the same session coordinator. Track saves return library IDs. For several
tracks, `save_spotify_tracks` returns one ID per distinct URI in order of first
occurrence. Keep pending
visuals local and wait for confirmation before assuming a write succeeded.

### Editing a playlist from a view

The CLI exposes `playlist open ID` for inspection. Within one
`retune serve` session, `openPlaylist` returns `rows` and
`generation`. Send that generation with `moveInPlaylist` or
`removeFromPlaylist` and use source positions. Native callers use
`TrackList::playlist_generation` and the corresponding `_at` methods.
After a stale response, reload before asking for a new edit. Never persist
the generation across launches. One-shot commands without a generation act
on current positions.

### Spotify subscriptions

Match `spotifyChanged.data.sessionRevision` to the current connection before
applying its `update`. The event envelope uses `event: "spotifyChanged"`.
Native views can call `SpotifyUpdate::apply_to_album`. A true return value
requests a fresh album projection. A follow change carries the artist ID and
confirmed direction. Drop pending UI feedback on a session replacement.
