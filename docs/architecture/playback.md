# Playback

The Last.fm importer’s matched-track Play/Pause buttons forward a single Spotify
track to the main player through the private main channel. A request for the
current controlled URI toggles playback without replacing its queue or restarting
the track; another URI uses the normal single-track start. Both windows share
connection, authorization, and the controller's one-audible-backend rule.
Listening does not apply an import decision. Rust resolves authoritative playback
metadata through the existing resource resolver. The importer subscribes before
reading its initial playback snapshot and receives only the controlled Spotify
track URI and playing flag; elapsed-time updates do not refresh the review.

The main window sends native elapsed-only changes to a per-player presentation
store subscribed by the position row. Ticks leave the surrounding title,
artwork, search field and transport buttons alone. The controller publishes the current
track metadata, active queue index and length, and playback flags through
the main event subscription. A replacement subscriber receives the latest
session even while paused. A newer pending update takes precedence over the
last successful delivery. A library edit filters pending and active playback orders once per batch,
keeping the playing occurrence. Exclusions publish updated queue positions through
the controller event loop even when playback is paused. The snapshot type and active projection live
in `retune_core::playback`. The transport, artwork and context menu read
this session directly. React keeps navigation origin separately and does
not search or store a track array in the playing state. The frontend does not synthesize playback state: start requests
accept only `spotify:` and `file:` URIs, and fixture or unknown URIs report an
error before they can replace the active queue or origin.
During visible playback, the elapsed and remaining labels each clip a strip
of prepainted digits per column. CSS transforms move those strips and the
seek fill when the position changes. The time elements expose the formatted
labels to assistive technology. A native range input still handles pointer
and keyboard seeking. Both labels and the fill use the same native position.

While the document is hidden, the player keeps the latest session for
transport commands and importer requests. It defers publishing that session
to React until the document becomes visible. The progress store also skips
notifications and the title marquee pauses. On return, the UI reads the
latest session and position without replaying intermediate changes. The
desktop shell coalesces elapsed-only updates for the hidden main window.
Transport changes, queue changes, media keys, importer events, audio and
listening bookkeeping continue normally.

The `retune_app::playback` module owns the controller and three execution
paths: built-in Spotify playback, Spotify Connect, and local-file playback.

`PlaybackRequests` owns request admission, queue resolution, transport steps,
retry validation, execution and outcome publication. Hosts implement
`PlaybackSources` for library and playlist snapshots and named playlist access
checks. The app pins display handles before dispatching blocking work to
Tokio. Explicit library position lists of at most 128 rows resolve inline
against the initialized index. Source and display handles stay on the worker.
Both hosts receive the same ordered playback effects. Queue resolution checks
the playlist generation and catalog revision, then applies display order and
current enabled flags. The shared resource resolver fills missing track
metadata through the Spotify client and checks the returned URI before
playback. Repeated missing URIs share one validated response within a request
while retaining each occurrence ID.

Resource requests reuse the catalog URI index when present. Cold multi-row
requests scan once and single requests skip temporary lookup maps.

Each catalog keeps one validated playlist-to-library mapping in playlist order.
It holds a weak reference to the playlist cache and one storage position per
occurrence. Overlay changes reuse the mapping. Playback always checks the
requested order and filters using the current enabled state. Mixed queues skip
this cache. A new catalog or playlist publication forces fresh resolution.

## Ownership

The controller owns the canonical track list, active order, current position,
repeat/shuffle state, generation, and volume. Backends do not mutate UI state.
They emit neutral events carrying generation/request identity; one reducer
rejects stale events, updates the snapshot, and requests queue advancement.
The host handles play history persistence from completion and listening effects.

`Playback::queue` returns a handle to the queue in the order it plays. It shares
the pinned tracks, and later changes leave it as it was. `queue_revision` in the
published state changes with the tracks or their order, not with the current
position, so a frontend knows when to read the queue again. `play_queued` takes
the revision along with a position, and fails if that queue is gone.

Stopping releases the audio and publishes the current track as `stopped`, at its
beginning. The queue stays. Events of the stopped load are ignored, seeking does
nothing, and playing or toggling loads the track again. A queue that plays to
its end is cleared, as is everything on `clear`, which disconnecting uses.

When the user switches to another frontend, `hand_over` pauses, waits for the
exact position and returns a `PlaybackSession`: the tracks, the order they play
in, and the `Place` in the current one. `take_over` in the next program loads the
track there, playing or paused. The place includes whether this play is counted
and how much of it was heard, so a play that two programs share is counted and
scrobbled once. The next program takes over after Last.fm has read its state,
which ignores playback before that. If the track cannot be loaded, the queue
stays and is stopped. On another device the music plays on, and the next program
starts the track there again at the same second. A track that was paused on
another device starts from its beginning, because Spotify cannot load a track
without playing it.

A complete indexed library browse offers a queue revision. The main window
can send that revision and the source order, or an ordered list of source
positions for filtered, reordered or partially disabled views. Only identical
cached row objects qualify. The gateway counts excluded rows while building
the ID index and updates that count with enabled edits. An exact, fully
playable source can reuse both the array and the clicked row position.
For a complete sorted source the gateway sends the name of the order on
screen and the display-relative start index. Rust pins the clicked order before starting the
worker, so later statistics changes cannot shift the target.
Rust checks the revision against both the current
source and catalog metadata before interpreting any positions. Stale handles
fail before replacing the queue. The resolver enforces the same size and URI
limits and rechecks enabled state. Unmatched rows and unindexed libraries
still send explicit ID and URI pairs.

Playlist opens return a queue handle with the playlist ID, playlist
generation and library metadata revision. The gateway associates it only with
the complete row array. Sidebar starts and unsorted row starts send this
handle and a null or upstream start index. Sorted starts add the original
position of each displayed occurrence and use a display-relative start
index. Rust computes those positions too. The pure `retune-core`
playlist module checks for a complete permutation before resolving any
occurrences. The shell checks playlist authority and shadow ownership
again. A stale generation or catalog fails before queue replacement.
Playlist retries retain their handle and display order.

The Rust resolver walks the immutable playlist in display order, using the
current library overlay and URI position index. When every occurrence maps
directly to a library record, the playlist uses the same lazy indexed queue
as library playback. Merged rows display and play the survivor's URI and
library ID. Sorting preserves each upstream occurrence and never rewrites the
playlist. Playlist-only rows require the mixed resolver. Each non-library occurrence uses the
same synthetic ID as the UI (2^40 plus its upstream position). Both explicit
and playlist starts share cached metadata lookup, hydration and enabled
filtering. The core applies the same start policy to every queue. A direct
start keeps the clicked occurrence even if disabled. A collection start
skips all disabled tracks. React sends a queue handle for native playlists
and creates a full resource list only for the explicit fallback. Rust retains
the prepared queue during authorization.

Indexed queues pin the immutable library snapshot and store validated storage
positions. Queue copies share that backing and lazily materialize track metadata
on demand. Identity scans read the snapshot directly. The core's playback
order shares storage across snapshots and represents contiguous runs as
ranges. Shuffle and exclusions detach on write, leaving earlier snapshots
and the pinned catalog untouched.

`Playback::add_tracks` appends to the current queue, and to one that waits for
authorization. It shares the first tracks and keeps the added ones apart, so it
copies neither. Added tracks play last, in the order given, also with shuffle on;
turning shuffle on again mixes them in. The current load is not touched, and
Connect sends the new track when it gets there. Without a queue, the tracks form
one that is stopped at its first track.

Load and backend changes are latest-intent-wins. Every prepared load carries its
generation, request, URI, and intent identity; a late result cannot start,
publish, count, or advance after a newer intent. A built-in runtime prepared
asynchronously is discarded if Connect or another backend intent wins before
installation.

`Playback` owns the controller, reducer, and backend implementations. `Services`
injects a current-provider resolver and consumes a closed
`PlaybackEffect` callback for player state, errors/recovery, authorization,
connection refresh, play completion, and listening facts. `crates/retune-app` has no
Tauri or `AppState` dependency. The listener takes its receiver synchronously
and returns a future to spawn. `Services` handles connection refresh and durable
play/Last.fm work, and passes the rest on as `AppEvent`s; the desktop maps those
to main-window events and media/artwork updates. The callback runs on the serialized playback event path and must not
synchronously re-enter `Playback`; artwork publication remains spawned by the
shell.

`retune_app::spotify_session::SpotifySession` owns the configured client,
OAuth attempt admission and cancellation, and the revision gate. Library
and playlist sync bind revisions to the captured client. A replacement
invalidates previous work even when a delayed task starts after publication.
The host still owns user consent, credential storage, membership changes
and decisions about when to connect. Removing a client configuration in
the offline example is separate from clearing live credentials on sign-out.

`Playback::publish_outcome` turns authorization failures from play and
step commands into ordered effects using the current provider. The host
forwards `Persist` effects to a single 64-entry `PlaybackEffects` queue.
It spawns the paired worker and implements the play-count and listening
callbacks. Shutdown closes admission and waits for accepted callbacks to
finish. A worker lost before drain reports an error. The desktop enforces
its three-second exit timeout and handles storage errors in its callbacks.

The desktop decodes IPC arguments into one typed `PlayRequest`. The
application resolves handles, validates revisions, filters disabled rows and
checks catalog offsets against the pinned snapshot before allocating lazy
slots. Hosts can also supply explicit rows for mixed queues. The standalone
host test in `crates/retune-app/src/tests/playback_host.rs` exercises the
controller, file worker, reducer and effect callback on Tokio without opening
an audio device.

Playlist sidebar double-click loads the playlist in canonical order and starts a
collection queue. The playback IPC uses a null start index for collection starts:
shuffle off starts at the first enabled track; shuffle on permutes the entire
queue before selecting its first track. Explicit track starts retain a numeric
index and keep the selected track first. Late playlist loads cannot replace a
newer frontend play request.

During playback, shuffle permutes only the future suffix. Turning shuffle
off restores the remaining occurrences to canonical order without losing
the current occurrence or reinstating excluded tracks. Repeat off,
all, and one are controller policies shared by every backend.
The persisted and IPC boundaries use closed lowercase `RepeatMode`
(`off`/`all`/`one`) and `PlaybackBackend` (`connect`/`local`) enums. The
controller passes repeat by value through reducer, routing, preload, and backend
translation. The runtime backend can differ from the saved preference.

`Playback::set_preference` persists volume, repeat and shuffle through the
settings session before applying them to the player. Hosts supply settings
and shuffle notifications. Save failures stop live application. If the live
device fails, the preference stays saved and the caller receives an error
that distinguishes this from a persistence failure. Reapplying a saved value
checks the recovery policy and writer gate, skips the settings copy and
write, then retries the live operation after releasing the gate.

A new controller starts at the saved volume. A local file always starts at the
controller's volume, so a change made while Spotify played, or while nothing
played and Spotify is not set up, applies to the next file.

Ordinary queues omit overlay tracks disabled by the user. Explicitly starting a
disabled track includes that track for the run while later advancement still skips
the other disabled tracks.

The main-window playing title returns to the view captured by the explicit play
request: library source, Genre/Artist/Album filters and query; playlist and its
sort; or Spotify query, result tab/pages and album navigation. This snapshot is
session-local React state, retained as the queue advances. Return navigation
reveals and selects the current URI after rows load without sending a playback
command. Missing or removed rows leave the restored view usable. External
Spotify playback has no Retune launch view.

Navigation and resolved Library projections are view-only; they never mutate or
replace the active queue. An explicit Library, playlist, or other play/start
action establishes the canonical queue and current position. Repeat off stops
at that queue's end, repeat all may wrap, and repeat one remains on the current
track. Queues have no length limit; backend-specific request windows do not truncate the canonical queue.
Explicit queues share read-only library and playlist snapshots. Playlist writes
publish a replacement so in-flight readers can finish on their original data.
Queue preparation runs on the blocking pool. It builds transient URI indexes
only for requested resources, preserves the first cached-playlist match and
duplicate queue entries, and carries an enabled flag beside each prepared row so
filtering does not rescan the library. Only unresolved rows consult the Spotify
catalog under its lock. The lock is released before any provider request.
Provider misses are hydrated afterward
through the shared Spotify client.

Manual library merges resolve queued source URIs to the chosen recording when
preparing a new queue. Durable removal and merge actions exclude removed IDs
from an already-running queue using the existing exclusion path; they do not
interrupt the current recording. Its eventual play count follows the persisted
URI alias, even if the target has since moved to Removed tracks. Ordinary view
refreshes continue to leave the queue untouched.

The reducer emits only neutral, listening-generation-scoped facts: natural
start, cumulative forward listening, discontinuity/seek, and completion. The
shell translates those facts into provider actions. Last.fm owns its
`scrobble_threshold_ms` eligibility, provider state, timestamps, and queueing;
the playback reducer has no Last.fm dependency or scrobble policy.

Incremental Last.fm reconciliation does not reuse that local eligibility
threshold. Accepted local scrobbles are recorded as receipts and deduplicated;
every accepted external scrobble in the exact sync window is already a
represented play and is applied additively after mapping. Playback remains
usable while signed out of Last.fm or Spotify.

## Backends

- Built-in Spotify uses librespot with the stored reusable playback credential,
  a login5 preflight, normalization, gapless playback,
  compressed-audio read-ahead, and an app-data audio cache. Its quality tiers
  are Normal (96 kbps), High (160 kbps), and Very High (320 kbps). A new cache
  limit recreates the session like other audio settings. Opening the cache trims it. A lowered
  limit is applied directly when no session does so. Clearing
  uses the same cache as live sessions and outstanding writers, so eviction accounting
  stays correct and playback continues from the already open file. Opening,
  clearing and trimming run one at a time. Without a live cache, clearing
  counts retained files during the same visit. With one, the player checks
  usage again afterward to include files published during the clear. Each
  played track's file IDs are
  recorded with the quality settings that play them, so that files for other
  settings can be cleared on their own. The same traversal collects file
  IDs and builds librespot's eviction queue. A symlink or scan error disables
  the cache before any eviction. The inventory reflects files before pruning.
- Spotify Connect controls the active Spotify device through the Web API and
  polls its state. Queue requests read at most 200 URIs directly from active
  playback order. Longer runs start at the requested position with offset zero.
  Shorter runs retain their original offset. A mixed queue uses the nearest
  local file on either side of the current track to bound the run, sharing
  track storage with the controller. It distinguishes natural completion, external takeover, and
  device disappearance. One narrow async operation gate orders command and
  poll-driven Spotify calls. The backend captures revision/context identity
  under its state mutex, awaits outside it, and commits only while that identity
  remains current, so delayed transport never blocks state reads. Spotify owns
  audio download, buffering, quality, and output in this mode; the Spotify
  desktop app is needed only for this mode.
- The local-file engine uses `retune-audio` and routes `file://` tracks there
  regardless of the selected Spotify backend. It works while signed out;
  Spotify quality and cache settings do not apply. The file worker waits for
  commands when idle or paused. While playing it wakes every 500 ms to keep two
  seconds of audio queued, and at the end of the queue to finish the track. An
  output with nothing to play stays warm for three seconds between tracks.
  Paused tracks retain the queue and decoder for resume and seek. Each local source reuses
  one interleaved PCM buffer across packets and clears its valid length on
  seek without discarding capacity. Portable Rust converts mono and stereo
  frames with contiguous writes and preserves decoder channel order for
  multichannel output. Symphonia supplies all numeric conversions.
  Metadata probes still validate the first decodable packet but skip PCM
  interleaving. Only Opus headers needing channel repair require copying
  the container codec parameters. The application passes its resume position
  to `FileSource::open_at`. A nonzero start reserves output space and seeks
  without converting the pre-seek packet. Clean decoder exhaustion
  emits natural completion. A late demux or decode failure emits `Unavailable` and never completion.

### Output

Both engines play through `playback/output.rs`. The playing thread decodes,
converts to the device's channels and sample rate, and queues. The device's
thread only copies queued samples and applies volume, so slow storage or
decoding cannot interrupt it. Volume, pause and discard act there, ahead of the
queue. Pausing stops the device and keeps the queue. A lost device is reopened
and continues with the same queue, or from the same position if the new device
runs in another format. A Spotify track cannot be repositioned from its sink
and skips what was queued, up to half a second. If no device can be opened,
even for the first track, the engine reports `Interrupted`. The controller
pauses that track with a message, and Play tries again. The queue does not
advance, because the track is not at fault. [Audio output and hardware
acceleration](../hardware-acceleration.md) has the platform details and says
which steps belong to librespot and which to Retune.

Files with more channels than the device play their first channels only. At the
boundary from a Spotify track to a local file, librespot reports the end of the
track when it is decoded, so the file can start up to half a second early.

Mixed queues switch at URI boundaries. Only one execution path is allowed to be
audible; transitions pause or stop the counterpart before starting the next.
System Play and Pause commands set an explicit state; only Toggle inverts the
current state.

Native media controls and backend callbacks enter the same controller as
neutral play, pause, toggle, next, previous, seek, and volume intents. They do
not maintain a second state machine or advance the queue in a backend handler.

When built-in playback is selected, missing or rejected playback authorization
returns a typed outcome before a new queue is committed or the reducer advances
to the next track. It never falls through to Connect. A disconnected Spotify
request stays unresolved in `retune_app::playback` until login succeeds. The
client supplies a URI hint to defer playback. Resolution still checks the
queue and permissions. A failed login discards the deferred request.

A playback authorization challenge instead pins the prepared snapshot,
including the exact occurrence and shuffle order. The controller checks
the intent, ID and URI before publishing a retry. React checks for a current
prompt and renders the dialog. Cancel, a newer selection, a backend switch
or a client ID change invalidates the intent. File playback needs no grant.

The completing grant claims its own request once while admission is protected.
The desktop releases OAuth and membership guards before replay. A web login
alone cannot satisfy a playback challenge. For a playlist the host checks
access and the app validates the playlist generation and catalog metadata
revision before resuming. A changed source requires a new selection. No
playlist rows or playback order cross the webview boundary again.

## Built-in Spotify data path

The Spotify access-point session supplies track metadata and the audio key. The
CDN supplies encrypted, compressed audio ranges identified by Spotify `FileId`.

```text
Spotify AP (metadata + audio key)       Spotify CDN (encrypted audio ranges)
                 │                                      │
                 └──────────────────┐                   ▼
                                    │       sparse temporary download
                                    │          │                 │
                                    │          │ complete        │ available ranges
                                    │          ▼                 │
                                    │       FileId cache         │
                                    │          └────────┬────────┘
                                    ▼                   ▼
                                  decrypt → decode → ~0.5 s PCM queue
                                                       │
                                                       ▼
                                      Retune's output → system audio
```

An incomplete download remains a sparse temporary file and is never promoted to
the persistent cache. A cache hit bypasses the CDN download, but still requires
decryption and decoding. Library and search results share cache entries whenever
they resolve to the same `FileId`; the Retune view that supplied the URI is not
part of cache identity.

The built-in player can reuse up to 32 successful Spotify track metadata
responses in memory per session. Each response must match the requested track,
fit within 64 KiB, and have positive online lifetimes on both the batch and the
item. The shorter lifetime applies, capped at 15 minutes from request start.
Replays do not extend it. A new session starts empty even when the encrypted
audio file is already on disk. Librespot still evaluates availability and
explicit-content settings on each load and requests a fresh audio key.
Episodes and the Web API catalog use separate paths.

During playback Retune requests about 30 seconds of compressed audio ahead of the
decoder, calculated from the nominal bitrate. This is an asynchronous request
window. During the first 192 KiB of each range, arriving bytes can flush
a partial batch if 100 ms has elapsed since the previous publication.
This needs no timer. The downloader still withholds the last batch until
the response ends cleanly. The decoded queue remains about half a second
so pause, seek, and track changes stay responsive.

When play starts or resumes, an Ogg page may already be in the decoder.
Waiting for the next read can leave too little time to refill. The fork
starts the same asynchronous window early when the measured response
delay consumes the startup budget after applying the prefetch factor.
It also starts early if measured throughput falls below twice the
nominal byte rate and less than one nominal second remains downloaded
at the reader. Without a response measurement it waits for the next
read. Preload hints alone do not trigger this window.

Pausing stops the downloader from filling the rest of the file on its
own. Outstanding ranges can still finish, and a seek while paused can
request a new playback window. An immediately queued resume keeps the
same download policy. A paused track may therefore take longer to become
a complete cache hit, especially if connectivity drops before resuming.

If a foreground Ogg open has already taken 80 ms when its headers arrive,
the fork also requests the last 65,307 bytes (one maximum-size Ogg page).
This overlaps the decoder's end probe with the prefix and any outstanding
key request. No timer delays a fast open. Cache hits, small files whose
ranges would overlap, passthrough, preload hints and selections replacing
another pending load skip this optimization. A switch after the request
starts can still waste up to one tail. The ordinary range checks, retry
and cancellation rules apply.

During preparation, the fork measures how many bytes the reader uses
between jumps. After a probe consumes at least one minimum request, a
new, unreserved probe can request that span plus a quarter block, up to
two blocks and the end of the file. This applies only when the measured
throughput times the estimated round trip covers at least three eighths
of a minimum block. Streaming reads keep the ordinary playback window.

A single unavailable track advances the queue. After three consecutive
Spotify failures the reducer stops on the failed track, keeps the queue, and
reports a Spotify problem. Loading alone does not reset the count. Playback,
a manual selection, a local-file failure or clearing the load state does.
A key refusal can occur on an authenticated session. The generic unavailable
event does not establish that signing in again will help. Desktop logs keep
MP3 demuxer errors but omit its per-frame warnings during failed probes.

The AP session and player have separate lifetimes. If the session becomes
invalid, Retune leaves current playback alone. Before the next Spotify load or
preload, it reconnects the session and installs it on the existing player,
preserving the current decoder, CDN download, cache handle, volume, output queue,
and playback position. Unexpected player-thread failure rebuilds the local
runtime and resumes from the millisecond position reported by the player. Explicit
backend and audio-setting changes may also replace the runtime.

If the AP session drops during a load (including its audio-key request), an
unavailable event gets one same-track retry after session refresh, before the
normal unavailable/advance policy. The reducer binds the retry to the current
generation, request, URI, and load intent; newer playback commands supersede it.
A second failure follows the normal error policy. Healthy-session failures and
local-file failures are not retried this way. Recovery does not clear the audio
cache. If the key request fails, librespot may still try an unencrypted
file. Failure of that fallback preserves the cached bytes. Only a decoder
failure with a key can evict a cache hit and retry the download.

A direct track selection or manual Next/Previous uses a replacement load on
the built-in Spotify player. The player discards queued samples from the
old track as it processes that command, reusing the output stream. Automatic
advance, repeat, session retry and backend restoration use ordinary loads so
the previous track can finish playing through a gapless boundary.

The built-in Spotify sink converts decoded PCM to float32 in reusable
storage. After queuing the audio it returns the original float64 allocation
to the active decoder. The device queue owns its samples independently.
The pinned librespot fork asks the sink whether it is full before decoding.
With half a second queued, the player arms a one-shot wake for the first
device buffer that leaves at most 350 ms. During the estimated last 500 ms
of decoder input, Retune raises that reserve to 475 ms so the controller has
time for a gapless handoff. The fork supplies the remaining duration when
known. The sink rechecks progress after arming to catch a concurrent read.
Commands, discard and device loss can wake it sooner. A 250 ms timeout covers a stalled device. Sinks without a compatible
waker can still poll. Retune's sink is never full while its device is
stopped or lost, because the player starts a sink, and writes to it, only when
it has room. Ordinary gapless transitions keep the same queue limit. Retune holds
the output immediately on pause. The player passes an explicit pause to
the sink so it keeps its queue even when a rapid resume has already released
the hold. If Play is already next in the command queue when the player
receives Pause during playback, it reports both transitions without stopping
the device. It never waits for a possible resume. Selecting another Spotify
track while paused keeps the device silent until the player discards the old
queue and starts the replacement. A pause during loading also pauses a sink
left running by a gapless transition. A natural stop drains
the last samples. The player discards the queue on its decoder thread
before seeking. This keeps a delayed caller from discarding the first
samples at the new position.

For built-in Spotify, Retune sends interactive seeks through the fork’s
`seek_latest` command. A consecutive seek or manual replacement can cancel
a pending position and wake a decoder blocked on a missing range. A new
seek can reuse the stream and downloaded bytes. The fetcher prioritizes
the first missing byte even if an earlier read already reserved that range.
The downloader merges adjacent pending ranges, serves the urgent byte,
then follows the playback cursor before returning to earlier holes.
An interrupted response gives back only its unpublished suffix.
Predictive preload hints allow cancellation across a press and release.
A manual switch, interactive seek or stop can also wake an ordinary packet
read waiting for network data. Pause, resume and automatic loads preserve
transport order. Explicit stops and manual handoffs to files discard pending
PCM on the player thread. Natural completion still drains the final samples.
Stopping releases speculative downloads as well as the current decoder.
Manual replacements can supersede a replay that is still seeking. The player
still publishes one request ID per load so the reducer can match each intent.
A scrub during startup keeps that ID. A repeat selection of the same URI
can reuse the opening stream while binding a new intent. Only the worker
owns the decoder. It accepts a new starting position while opening, and can
interrupt an uncached Spotify seek until it commits the result. After that,
a different target needs fresh positioning. Failed opens can retry. Changing
the session invalidates speculative work from the old credentials.
Both frontends share this behavior through retune-app. Spotify Connect
and local files keep their own seek paths.

The second primary press on an enabled Spotify library or playlist row sends a
best-effort hint to the existing built-in player before double-click release.
The host sends a typed `PreloadRequest` to the application. Inactive players
skip all source access. Playlist hints use the same account-authorized snapshot
as playback and check the original position and URI. Merged tracks resolve
through the current library. A warm URI index avoids scanning, while a cold
hint never builds one. Playlist-only tracks remain eligible.
The Next and Previous controls also hint on primary press. The controller
checks the displayed track ID and resolves the destination from active queue
order, including shuffle and repeat. Predictive and automatic targets read
identities without populating lazy queue metadata. Single selection and hover
do not fetch media. A canceled double-click can
still fetch audio, but only the normal play command can start it. Busy
controllers drop hints. The player has one preload slot. Once it suggests
an automatic preload, the reducer blocks predictive hints until the next
actual load. Stopping releases the download but leaves that guard in place.

A speculative decoder can fetch the ranges it needs to open the track.
Background read-ahead starts only on selection. The opening response can
finish while the decoder requests the final Ogg page, sharing one bounded
writer. At playback or resume the player multiplies the measured response
time by the prefetch factor. If that estimate reaches the startup buffer
duration, it requests the next window immediately without waiting for it.

Near the end of a track, librespot asks Retune to preload the next item. The
controller rejects stale generation, request, or URI signals, then selects the
next built-in Spotify track from the active queue order. Shuffle order is already
reflected there; repeat-all may wrap, while repeat-one, the end of a repeat-off
queue, and a transition to a local file do not issue a built-in preload. A ready
preload supplies the next load for gapless playback.

## Play history

The reducer records a play once when the configured 50%, 75%, 90%, or completion
threshold is crossed. Completion is a fallback for short or imprecisely reported
tracks. Skipping before the threshold does not increment the count. Playback
events are generation-scoped so late backend events cannot count or advance a
newer track.

The same generation-scoped reducer emits neutral listening facts when playback
starts, advances, seeks, or completes; it does not know about Last.fm or its
thresholds. `Services` and the Last.fm service track cumulative forward time,
use the original start timestamp, and decide eligibility for tracks longer than
30 seconds at `min(duration / 2, 240 seconds)`. Explicit seeks, discontinuous
position jumps, and stale backend events do not advance that listening total,
while completion is a fallback when no immediate eligibility decision was
observed. The shell handles Last.fm HTTPS, credential storage, queue
persistence, and retries for built-in Spotify, Spotify Connect, and local/tagged
overlay playback. Disabling scrobbling stops new requests and flushing without
deleting queued items; reconnecting or re-enabling drains the queue.

## Local files

`retune-audio` recursively scans supported audio extensions without following
directory symlinks, canonicalizes paths, probes decodability, and imports basic
tags, with the day or year of the release, without materializing embedded
pictures. Artwork is read on demand on a
blocking worker at any size, so tag I/O and media key base64
encoding stay off the async executor. The app artwork service uses a shared
512-pixel preview for small views
and native media controls. On macOS, ImageIO downsamples single JPEGs over
64 KiB with both sides at least 512 pixels, up to 8192 pixels per axis and
24 megapixels. The adapter honors orientation and returns only smaller
encodings up to 256 KiB. Other hosts, unsupported formats and failed conversions
use the original encoded bytes. The lightbox always requests the original.
The hard pre-parse ceiling currently covers ID3
PIC/APIC art in MP3 files, native FLAC PICTURE blocks, and MP4/M4A `covr` data.
The ceiling applies to the aggregate declared bytes of every embedded picture,
not only to each picture independently.
APE-tagged MPEG and comment-encoded FLAC pictures are rejected explicitly, as
are picture-capable AAC, AIFF, WAV, APE, Musepack, Ogg, Speex, and WavPack
containers until they have equally bounded parser paths. Moving a file leaves the old path unavailable until the user
relinks it with **File → Relink Music Folder…**.
Missing files fail cleanly and playback advances according to controller policy.
Audiobook chapter playback is not currently supported.

## Change guidance

Put shared queue and state-transition behavior in the controller/reducer, not in
individual backends. A new backend must translate its native signals into neutral
events and obey generation cancellation.
