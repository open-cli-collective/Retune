# Persistence

The desktop and application stores share bounded reads, atomic writes and
durable removal in `retune_app::durable_file`. Its tests inject failures into
the same implementation.

`retune_app::store` owns the app-data file formats and `retune_app::startup`
opens them. Every host passes its application-data directory to
`startup::load`, which finishes an interrupted Spotify sync or restore before
it reads the library, settings, membership and playlists. The desktop uses the
platform application-data directory.

Only one process may have a directory open, because each keeps its state in
memory and replaces whole files. `startup::load` takes an exclusive lock on
`retune.lock` before it reads or repairs anything, `Services` holds it until
the process ends, and a second process gets an error. A file system without
locks only logs a warning. Versions from before this lock do not take it.

Snapshot writes and journal compaction use a shared primitive that creates a unique,
same-directory temporary file without truncating an existing writer, syncs it,
atomically renames it into place, and on Unix syncs the containing directory
after the replacement. Windows serializes the final replacement and requests
write-through because simultaneous `MoveFileExW` calls can reject one another.
Open, write, sync, and rename failures leave the previous destination intact;
a post-rename directory-sync error reports failure even though the replacement
may already be visible. Owners reconcile the exact disk candidate or prior
value after that error and latch when the result is ambiguous. Secret
temporaries are created with mode 0600 on Unix before any bytes are written;
legacy secret permissions are repaired through the open descriptor before
their contents are read.

The [listening journal](#recovery-and-portability) commits one checksummed
record at a time in an existing state slot. Recovery ignores a short final
write and rejects a corrupt complete record.

The portable `retune_app::persistence::LibraryState` serializes library
mutations, pins the previous snapshot for readers, and publishes verified
checkpoints or incremental edits. Its restricted `LibraryOwner` lets
integrations mutate data without controlling restore. The host implements
`OverlayStore` for checkpoint and journal I/O and supplies the same
`WritePolicy` to settings and library sessions. Both check that policy after
waiting for exclusive access. Failed writes that reached disk reconcile
memory to the verified candidate and still report the original error.

Play-count writes canonicalize merged URIs and reuse a warm catalog URI
index. A cold source keeps its linear lookup without allocating a new index.
Plays on removed recordings still use the checkpoint path. For structural
changes the application supplies the validated candidate and the local edit
to the store under the same write gate. The default store implementation
saves a complete checkpoint. If reconciliation confirms the candidate after a
save error, the application still applies its playback exclusions and the
desktop invalidates the main window. The caller receives the original error.

## Complete migration archives

The file table below describes exclusions from the older portable **Export
Library** format. **Back Up Retune** in either player uses the separate
`retune_app::archive` format. The ordered playback worker acknowledges a
barrier. Idle checkpoint maintenance runs before collecting two matching
durable snapshots. Each replays the current state slot. Active cross-file
transactions and disagreement between reads abort export. A v1 deflated ZIP
contains the standalone library, preferences excluding volume, repeat, Spotify client ID and the
next sync deadline, Retroamp pane and list choices without window geometry,
playlists, Spotify membership, artist genres and the optional Last.fm files.
The latter include the full session and its matching sidecars, cache pages
and manifests, mapping decisions, sync cursor and backlog, deferred saves,
receipts and pending submissions. Audio, credentials and derived indexes
are excluded. The ZIP and expanded contents each have a 2 GiB limit.

After comparing both snapshots, explicit backups stream each readable local
track once to compute SHA-256. The optional `local-file-sha256.json` maps
stable track IDs to 32-byte digests and is limited to 64 MiB. A restored digest
survives a subsequent backup if that track is offline. Safety copies preserve
any existing index. Restore validates the index without opening audio files
and clears stale indexes when restoring older backups. Relinking checks the
candidate bytes both at preview and at confirmation. Replacing a library
from JSON clears the index during journal replay because the replacement
can reuse IDs for different tracks.

The manifest names each component with its length and SHA-256 digest. Archive
readers accept only known entries and verify the component formats in a
temporary directory. After confirmation the player writes the verified bytes
to `restore-pending.zip` and quits. The next startup holds the folder lock,
recovers earlier transactions, saves a verified safety ZIP and renames pending
to `restore-applying.zip`. Idempotent replacement removes obsolete components
and state slots before installing the snapshot. Startup replays an interrupted
application before ordinary loads. The destination keeps its volume, repeat mode and Spotify
client ID. `restored-lastfm.json` blocks session reuse until explicit sign-in.
It holds the required username or JSON null when any account can connect.
Dormant mappings retain their own account checks without restricting sign-in. The
original scrobbling preference survives that first reconnect.

## Files

| File | Contents |
| --- | --- |
| `library.json` | Version 2 checkpoint including removed records and merge history |
| `library-state-{0,1}.json` | Active generation's ordered library edits since the checkpoint |
| `settings.json` | UI, sync, and playback preferences |
| `playlists.json` | Playlist metadata/content cache |
| `retroamp.json` | Which parts of Retroamp are open, how large they are, the library's tab, lists and columns, and where the windows are for each set of monitors; written by Retroamp itself, excluded from backup |
| `handover.json` | What was playing, for the frontend that the user switches to and no other program; mode 0600 on Unix, read once, ignored after 30 seconds, excluded from backup |
| `frontend-opening` | Empty; exists while the frontend that was used last starts. If it is still there at the next start, that one crashed and the main one opens |
| `cooldowns.json` | Typed Spotify endpoint cooldowns |
| `artist-genres.json` | Persistent Spotify artist-genre cache |
| `spotify-catalog.json` | Versioned machine-local Spotify artist, album, and track catalog; excluded from backup |
| `spotify-library.json` | Account-scoped exact Spotify saved-track and saved-album membership |
| `spotify-sync-journal.json` | Recoverable membership/library/settings transaction for a successful Spotify sync |
| `tokens.enc` | Encrypted release OAuth token state |
| `dev-tokens.json` | Development token state; mode 0600 on Unix |
| `dev-lastfm-session.json` | Development Last.fm session; mode 0600 on Unix |
| `lastfm-pending-token.json` | Short-lived Last.fm authorization token; mode 0600 on Unix |
| `lastfm-scrobbles.json` | V2 ordered pending queue plus accepted local-scrobble receipts; excluded from backup |
| `lastfm-import.json` | Versioned, account-bound Last.fm snapshot/review session; excluded from backup |
| `lastfm-import-layout.json` | Structural edits, drafts or match data tied to one import checkpoint, excluded from backup |
| `lastfm-import-matches.json` | Optional match journal tied to a compacted match generation, excluded from backup |
| `lastfm-import-summary.cache` | Disposable parked Last.fm review status and incremental source labels, capped at 2 MiB and excluded from backup |
| `lastfm-import-clusters.cache` | Disposable account- and snapshot-scoped clustering index, excluded from backup |
| `lastfm-import-cache/` | Disposable V2 parsed-page cache and authoritative manifests; excluded from backup |
| `lastfm-mappings.json` | Account-bound reusable track/album mappings and permanent ignore rules; optional in backup |
| `lastfm-sync.json` | Machine-local incremental checkpoint, active range/cache, backlog/journal, and the account/session-bound review-apply queue; excluded from backup |
| `lastfm-deferred-saves.jsonl` | Append-only journal of Spotify saves waiting for a limit to end; absent when none wait; excluded from backup |
| `lastfm-review-transaction.json` | Temporary redo journal for session/mapping review changes and cross-file Spotify account-ID migration; excluded from backup |
| `restore-journal.json` | Mode-0600 recoverable multi-file backup replacement journal; removed after completion |

Files that hold the user's data have no size limit: settings, library,
playlists, Spotify membership and catalog, artist genres, the scrobble queue,
Last.fm import files, backups, and the restore and sync journals. Spotify
credential and token files stay limited to 1 MiB.

Missing files use each format's documented empty/default state. Corrupt or
unsupported library, token and Spotify catalog/membership files are quarantined
when their owner has a safe recovery
state, with the reset or reconnect condition surfaced to the user.
Last.fm session, mapping and sync files are repaired one entry at a time
(`lastfm::storage::repair`). An unreadable entry is logged and left out, the
rest is kept, and the original is copied to a `.before-repair-*` sibling. Only a
file that is not valid JSON, has another format version, or lacks its identity
fields is renamed and replaced. Sync status tells the user in both cases.
Settings,
playlist, cooldown, artist-genre, backup, and restore-journal failures are
reported to their caller or recovery coordinator instead of being silently
discarded. Quarantine renames the evidence to a unique sibling and never writes
a replacement over it during the failing load.

The persisted model, public view, patch limits, normalization, validation
and Last.fm profile rules live in `retune_app::settings`. The host supplies
the clock and reads and writes the existing JSON representation.

Startup validates and normalizes existing settings in memory without rewriting
the file. Only a missing settings file creates and atomically saves defaults;
ordinary settings mutations persist normalized values through the same owner.

`cooldowns.json` and `artist-genres.json` have separate concrete filesystem
owners. Full Spotify sync receives both; content actions and importer policy
receive only cooldown persistence. Their filenames and JSON formats are
unchanged.

`language` in `settings.json` is an opaque choice of the user for all frontends,
or `null` for the system's language. It is only checked for its length, never
interpreted, and like other preferences of this machine it is not in backups.

`settings.json` retains `next_spotify_sync` as a serde-defaulted private Unix
deadline. It is written with the rest of settings but is omitted from
`SettingsView` and `SettingsPatch`, so the frontend cannot accidentally edit the
automatic schedule. Completed and partial Spotify attempts record the next
24-hour deadline; a connected fatal attempt records the same fallback before its
error is returned. An active persisted cooldown overrides it; an empty cooldown
leaves the daily value in place, and expired deadlines are cleared on
observation. Disconnect and sign-out do not clear this scheduling state.

`cooldowns.json` stores transient rate limits by endpoint family and one global
Development Mode quota record under `__global_quota__`. Reads remove expired
records and legacy per-endpoint quota records are coalesced to the latest global
deadline atomically on load. An active global quota dominates transient family
records; without it, callers use the relevant or earliest transient deadline.
Callers use that effective persisted deadline for sync gating, Last.fm retry
projections, and the Spotify status snapshot. Network-backed Spotify search
clears only the global quota record, while a persistent catalog hit leaves all
cooldown records intact.

The official Tauri window-state plugin manages the main native window's size,
position, and maximized state in machine-local application state. Its lifecycle
handles restoring and saving this state; it is not part of backup/export.

The Preferences Bug tab reads the current rotating application log directly.
A startup marker limits the viewer to the current process session. View filters
do not change the report window: Copy Logs and Email include session entries
through the final warning or error and omit trailing informational entries.
Email support is compiled from optional `RETUNE_SUPPORT_EMAIL`; missing local
configuration disables only Email, and the frontend never receives the address.

The token record has an optional reusable built-in playback credential containing
the librespot username and AP authentication bytes. Its absence is the default,
so older token files remain readable. Release builds keep it inside encrypted
`tokens.enc`; on Unix, development token files retain the existing mode-0600
boundary.
Refreshing the Web API token preserves the playback credential. Playback
rejection removes only this field, while explicit Spotify disconnect removes the
whole token record. Replacing the Web OAuth grant clears the playback credential
because the new grant may belong to a different account. It is machine-specific
and never belongs in backup/export.

The synchronous `TokenStore` API is retained for native startup and other
blocking callers. `SpotifyClient` runs token loads and compare-and-replace
operations on Tokio's blocking pool before publishing the resulting token state
to its request path.

Built-in Spotify playback maintains an `audio-cache` directory. Cache data is
disposable; library and settings files are not. Local embedded artwork uses a
separate `artwork-cache` directory capped at 512 MiB. It stores raw image bytes
keyed by the local track URI and source-file length/modification time. Only the
native media controls adapter needs a data URL. This cache is disposable and excluded
from backup/export, and its budget does not reduce the audio cache's separate
limit. That limit is the `audioCacheGb` setting, 1–500 GiB with a default of 2.

The retune-app artwork service checks library membership and owns the disk
cache. `Services::artwork` returns the image of a local file or the link to a
Spotify cover, and runs file reads on a blocking worker.
The transport, sidebar and OS controls share one in-memory preview by URI and
source stamp, including a successful lookup with no picture. Errors are retried.
Requests above 512 pixels use the original directly.
On macOS the cache also retains up to 16 generated JPEGs (4 MiB total maximum)
keyed by SHA-256 of the original artwork bytes. Songs with the same cover
share a thumbnail without assuming a shared title or album ID implies a match.

The single cache owner shares a byte estimate across clones. It
recounts on the first write, after invalidation, a failed write or a directory
timestamp change, and at least every 64 writes. When eviction requires a
scan, it remembers the next 64 candidates in oldest-first order. Before removing a
candidate the writer checks its file type, size and modification time.
A changed or exhausted list triggers a fresh scan if space is still needed.
Cache entries are atomically replaced by the owner.
Out-of-band in-place edits can escape directory timestamp detection until
the next recount. During a concurrent miss, hits can read complete entries
without waiting for the writer. Both paths recheck the source stamp. Only
the serialized writer removes stale entries or extracts and stores artwork.

Backup export clones the library, settings, and playlist cache under one owner
lock at a time, releasing each before acquiring the next, then fetches Last.fm
mappings and performs serialization and atomic replacement off the async
executor. A failed export preserves an existing destination. Backup replacement
validates every included component before writing. A versioned journal records the
exact before and after value for each included component before the first data
file changes. Startup examines an Applying journal before ordinary loads: every
current value must equal its recorded before or after value, otherwise recovery
reports a conflict and writes nothing; a valid mixture rolls forward to all
after values in the same order. The journal is atomically marked Complete before
best-effort cleanup, so a leftover completed journal is cleanup-only and cannot
overwrite later user changes. Missing optional backup components are untouched,
merge remains library-only, and user-visible change events are delayed until
all replacement files and the Complete marker are durable. Settings, playlist,
and library refreshes are then attempted independently, so one shell-side
notification failure cannot suppress the others or reclassify the durable
restore as failed.
A failed journal begin is accepted for recovery only when an existing Applying
record exactly matches the intended transaction. Even an identical Complete
record may belong to an earlier restore followed by intervening edits.

`retune_app::backup` owns the portable envelope and multi-owner runtime
coordination; the desktop owns the file dialogs and asks before a replacement. The portable `retune-app::transaction` module coordinates
commit, startup and immediate recovery for restore and Spotify sync. After a
successful begin, a missing or mismatched journal blocks further mutations.
Cleanup runs under the transaction gates before refresh callbacks can start
another restore. Exact recovery
matches and replays one decoded record. `retune-app::restore` and
`retune-app::spotify_sync_commit` own versioned JSON, component checks and file I/O.

Version 2 library envelopes preserve local track decisions in an optional
`decisions` object: removed full records, merge before/after records, and retained
URI identities. The flattened alias index is rebuilt and validated on load,
not serialized. Version 1 imports default to no decisions; newer envelopes are
rejected by older apps rather than silently losing merge history. Portable
backup and restore include these decisions as library data. Additive merge
preserves existing identity groups and imports only disjoint incoming groups,
remapping every active and historical local ID consistently. Removing a track
does not discard album ratings needed by its archived record or merge journal.

Runtime restore uses the same ordered file writes as startup recovery. Each
included live snapshot is published once, after the Complete marker is durable.
A failed partial restore leaves the previous live snapshots in place until
recovery succeeds.

If a runtime replacement fails after the Applying journal is durable, Retune
immediately rolls the journal forward while the library, settings, playlist,
and Last.fm mapping owners are still exclusively held, then reconciles their
live values from the journal without writing them again. If that roll-forward
also fails, a shared in-process latch rejects later mutations of those four
owners before they can persist a third value; restarting performs the existing
startup recovery before constructing fresh mutation owners.

`retune_app::spotify_sync` coordinates schedule-only and journaled publication.
The host implements `SyncStore` for file probes and the durable three-file journal.
The sync task owns the transaction guards until publication even if its caller is cancelled.

The playlist mutation gate stays with the save job through publication even if the caller is cancelled. An uncertain disk replacement requires reconciliation before another edit.

The playlist cache retains Spotify display metadata for every fetched track,
including disc/track numbers and album release date. Older caches deserialize
with defaults and are refreshed once before snapshot-based fetch skipping resumes.

`spotify-library.json` is separate from `library.json` and is not included in
portable backup or restore. Its minimal shape is `SpotifyLibraryState`:
`account_id`, `complete`, `saved_tracks` (track URI to optional `added_at`), and
`saved_albums` (album URI to `SavedAlbumRecord`). Each saved album record stores
`uri`, `name`, `artists`, `release_date`, `album_type`, `added_at`, and
`track_uris`; artwork and popularity are deliberately omitted. Legacy plain JSON loads directly. Full saves and compaction atomically replace
the file with a versioned generation header, a compact JSON snapshot and a
bounded journal (32 KiB). Older builds cannot read this new local format. Sync verifies the framed checkpoint fits the size limit before writing its recovery marker, reserving room for any replay generation. When only unframed JSON fits, legacy recovery and direct saves retain plain JSON without an append cursor. Completed sync markers never replay membership.
Each provider-confirmed edit appends JSON with a CRC covering generation,
byte offset and payload, then syncs the file before publication. Only an
unterminated final edit is ignored. Recovery from a torn tail, migration and
overflow checkpoint the next edit by atomic replacement. Full sync, rollback
and account reset replace the journal along with its snapshot.
Missing or incomplete state is unknown and does not authorize destructive
reconciliation until a complete sync establishes the exact account state.
Its narrow filesystem store is composed with the in-memory state and async
mutation gate by the Spotify membership owner; cooldown and artist-genre
persistence remain separately owned.

After a completed first sync, if the next library and membership exactly
equal their published snapshots and both backing files exist, only the
schedule needs publication. The host releases the library transaction
before saving the schedule through the settings owner. The catalog,
browse generation and membership indexes remain live.
Other complete or partial Spotify syncs write a mode-0600
`spotify-sync-journal.json` containing exact before/after membership, library,
and settings values before changing any of those files. Each current value must
match its recorded before or after value during recovery; a valid mixture rolls
forward to all-after before normal startup loads. Runtime holds the membership,
library-transaction, and settings gates until the journal is complete, then
moves the three committed snapshots directly from the journal into their
live owners. Caller cancellation cannot cancel
that owned commit. If immediate recovery cannot restore coherence, the shared
mutation latch rejects later writes until restart recovery succeeds.

`spotify-catalog.json` is a versioned `SpotifyCatalog` V1 wrapper containing
deterministic artist-ID, album-URI, and track-URI maps plus exact search-result
identity keyed by normalized request and immutable Spotify account ID. Search
pages reference catalog entities instead of duplicating their payloads. Saved
membership, ratings, plays, and Last.fm decisions remain elsewhere.
Unknown versus known-empty collections and entity/relationship completeness are
explicit; only validated Spotify IDs and URIs form identity. The shell constructs
the shared client with an empty catalog and loads the persisted catalog on an
owned blocking hydration task. The loaded snapshot installs only if the live
catalog generation is still the startup baseline; observations made while disk
parsing runs therefore win. Hydration installation and periodic/exit flushes
share the catalog flush gate, and successful installation publishes a Library
invalidation so catalog-backed projections refresh. Load failures are reported
without flushing the empty startup value over the source file. On clean ticks a nonblocking generation check skips the blocking job.
Contention still dispatches it. Player checkpoint checks and the exit drain
run independently of catalog dirtiness. A missed timer skips catch-up bursts.
Catalog JSON streams into a 64 KiB buffer on the temporary file. Its flush
must succeed before file sync and atomic replacement. Dirty generations are written with atomic replacement at most every 30 seconds and at exit, and
corrupt or unsupported files are quarantined. It is excluded from backup and has
no expiry. Disconnect and OAuth grant replacement retain it; `/me` selects the
search namespace belonging to the authenticated account.

Large compact Last.fm review checkpoints (at least 8 MiB on machines with four or more
available CPUs) can decode batches, rows and three match ranges concurrently.
The desktop adapter validates the sections with Serde and falls back to
whole-file decoding for other shapes or failed splits. A layout may load
alongside its checkpoint, but validation of the base precedes applying
any layout. The V2 wire format and size limits are unchanged.

`lastfm-import.json` is `LastFmImportSessionV2`. It stores the immutable
`historyTo`, an optional `downloadedThrough` timestamp, Last.fm username,
nullable Spotify `/me` account ID, snapshot cache ID, descending page cursor,
downloaded/total pages, totals, retryable error and attempt, session defaults
for the two independent intents (content and historical play counts) plus
whole-album mode, compact aggregated rows, decisions, stable 1-based
`ImportBatch` pages that preserve complete source clusters, serde-defaulted
archived source IDs, batch options, match results/candidates/selected URIs, a
reusable default plus frozen Spotify-target-to-Sum/Overwrite/Zero map, and the
session-level search-term display preference. Match candidates include the
backward-compatible serde-defaulted `inLibrary` projection (`false` for older
sessions); it is cache-derived membership UI state, not a new acceptance or
mapping decision. Last.fm pages are written atomically as parsed
raw-page files; the manifest is written only after the page file and is the
authority for recovery. The manifest and every page record the exact Last.fm
username as well as cutoff/page metadata, so punctuation-distinct accounts
cannot share a snapshot. Unacknowledged orphan files are ignored/overwritten.
Collection review additionally stores the serde-defaulted, batch-keyed
`collectionAlbumMatches` map: cached Spotify album previews, selected album
URIs in selection order, and serde-defaulted per-source provenance for only the
candidate URIs injected by a selected-album rerank. Coverage, per-track match
status, and whole-album readiness are derived projections and are not persisted.
For a non-empty release-shaped batch, the presence of its map entry is also the
durable opt-in marker for collection matching. Activation seeds the currently
selected release from session-cached match data, clears only album-level
selection and whole-album state, and preserves accepted mappings and explicit
track choices before reranking. The source album remains the command key; the
collection projection therefore survives restart with its selected albums and
mode intact. Converted batches reject whole-album options and apply plans.
Preview/add/remove mutations use the same serialized read-modify-write and
atomic replacement path; legacy V2 sessions load an empty collection map and
treat the new provenance as empty, retaining the existing release-shaped
behavior. This session state is excluded from backup/export along with the rest
of `lastfm-import.json`.
`downloadedThrough` is serde-defaulted for older V2 JSON and remains absent
until a valid checkpointed timestamp is available; loading an older session does
not scan cached pages to backfill it. It advances monotonically with ordered
page checkpoints and is exposed alongside `historyTo` to the importer UI.
When an acknowledged page is missing, corrupt or has mismatched metadata, the
cursor moves back to it. Later pages in the unbroken readable run are kept and
the play totals are recounted from them. The sequential
metadata probe retains its existing retry helper. Concurrent page workers make
one logical request after Last.fm's capped internal retry is exhausted and
return structured outcomes without mutating importer state; the ordered
coordinator persists one retry attempt and waits at the capped delay before
re-entering from the failed cursor without advancing it. No raw page is aggregated until the manifest is complete; review
entry is committed atomically before best-effort cache cleanup, whose failures
are logged without misreporting committed work. Account reset or replacement
deletes the old account cache before committing the new sync identity and
propagates cleanup failures. Session and cache
files use mode 0600 on Unix. Unknown
session versions are set aside and never applied. This machine/account state
is deliberately outside normal backup/restore, like `spotify-library.json` and
the scrobble queue.

`lastfm-scrobbles.json` is `ScrobbleLedgerV2`: the legacy array migrates to
`pending`, while successful code-0 submissions add corrected metadata, submitted
metadata, and timestamp receipts. Reconciliation consumes receipts and remote
events as multisets; ignored or rejected submissions do not create receipts.
Receipts are pruned only after the corresponding reconciliation commit.
`retune-app` removes exact occurrences in ledger order and expires timestamps
strictly before the checkpoint. An unchanged ledger needs no replacement.
Readers and the blocking ledger writer share immutable receipt snapshots.
The V2 file still serializes accepted receipts as an ordered JSON array.

The connector is composed immediately in an explicit Loading state, then an
owned startup task hydrates its credential, pending-token, and ledger stores on
the blocking pool before atomically publishing Ready. Commands project the
loading state and reject mutations until that publication; hydration completion
emits the ordinary connector state and starts deferred importer work. This
deliberately supersedes the older SOLID audit's single-phase-construction wording:
native credential stores may block, and TAURI-016 requires the main window and
unrelated startup work to remain responsive while they load. The stable
`lastfm::Service` facade owns that lifecycle; `connection/api.rs` owns signed request
execution, `connection/store.rs` owns credential and ledger persistence, and
`connection/listening.rs` owns generation-scoped eligibility and receipt decoding.
Fake request executors replace only transport, so authentication, scrobble, HTTP
status, and JSON tests exercise the same parameter/signature/response path as
release requests.

`lastfm-mappings.json` is account-bound and stores explicit source-track to
Spotify-track mappings, source-album mappings with normalized target track
names, the reusable count-merge default, and permanent ignored-album and
ignored-artist rules. Per-row Last.fm exclusion is not persisted; an unresolved
source row remains available until it is mapped, skipped, ignored, or accepted.
Explicit track mappings win over album mappings. Skip decisions are not stored
there. Completed V2 historical sessions idempotently backfill accepted choices.
An unreadable mapping is left out and the rest are kept. A file that cannot be
repaired is renamed before fresh mappings are used, and sync status says so.
Review actions and default count-mode changes that update both the import
session and reusable mappings first write `lastfm-review-transaction.json`,
then replace both files and remove the journal. Spotify account-ID migration
uses the same redo record for the session, incremental state, and mappings.
`retune-app::lastfm::ReviewTransaction` orders all three write paths and
recovery. The desktop supplies `ReviewFiles` for durable replacement. An
omitted session or incremental state leaves its file and live owner untouched.
Before writing a review journal, the desktop validates each component and
encodes its JSON once. The journal streams those bytes into the atomic
temporary file, checks its size before replacement, and reuses the same
bytes for component writes. Mapping and sync writes enforce their read limits.
ID migration checks the parked session owner before loading the historical
rows. Only a matching session participates in the journal.
Startup and the next serialized mutation roll any surviving record forward
before accepting a third value. Disk work runs on the blocking pool, and an
owned completion publishes all corresponding in-memory snapshots together even
if the initiating command is cancelled.
Options and batch names are validated in retune-app under the desktop's
persistence gate and resident session lock. The host updates one display
entry and marks the queued writer dirty without a cancellation point.
An unchanged value schedules no write. The session writer shares the immutable resident
snapshot under the same gate. A reader that outlives a write keeps its own
view through copy-on-write. The file and recovery format stay unchanged.

Interactive review changes publish to memory first and mark one coalesced
writer dirty. The writer takes the shared persistence gate before reading the
latest live session and mappings and holds it through the transaction, so a
concurrent durable mutation waits for the disk operation rather than being
overwritten by an older queued snapshot. If the session was invalidated before
that flush, the writer persists the current mappings without recreating the
invalid session. A failed queued save blocks further importer writes until
startup recovery succeeds; any surviving review journal is replayed then.

`lastfm-sync.json` stores the Last.fm/Spotify identities, `syncedThrough`,
`lastSyncedAt`, one fixed padded download range and cache identity, stable
unresolved backlog, sync error, and the before/after application journal. The
first activation records `syncedThrough=now` and does not backfill. A range is
locally filtered to `[syncedThrough, cutoff)` and is not applied until every
page is cached. The `retune-app` transaction module commits windows without
library changes directly to the sync file. Ignore-only backlog sweeps use the
same single-file boundary after checking owners, checkpoint, backlog and
pending work. For mapped plays it retires receipts only after the final
checkpoint is durable. The journal accepts legacy beforeLibrary/afterLibrary
snapshots or a historyV1 batch with SHA-256 identities for both complete
logical library states. Recovery on the before state verifies the replayed
result before publishing it. Finish pending syncs before downgrading. Both
formats record checkpoint, backlog and receipt effects before writing the
library checkpoint or appending to the selected state slot. Recovery
finalizes only an exact before or after match and reports a typed conflict for
anything else. Disconnect or Last.fm account replacement clears this machine
sync state and receipts but preserves owner-bound mappings; Spotify identity
mismatches suspend safe application. Sync state is
repaired the same way and keeps its checkpoint. An invalid active range is
dropped and fetched again. A file that cannot be repaired is renamed and reset,
so the next sync starts at its current activation time.

`lastfm-deferred-saves.jsonl` holds the Spotify saves a limit postponed, one
JSON record per line after a version line. Postponing appends the save and
sending it appends its ID, each synchronized before Retune acts on it. Neither
these changes nor ordinary sync checkpoints rewrite the other waiting saves. The
file is atomically rewritten once dead records outnumber the waiting ones by 64,
and removed after the last send. An unterminated last line was never
acknowledged and is dropped. A repeated postponement is ignored, and sending a
save again after a crash is harmless. Unreadable records are repaired like the
other Last.fm files. Saves belong to a Spotify account, so they outlive a
Last.fm account change. Account-ID migration rewrites this file before its
cross-file transaction, and every full Spotify sync repeats the migration.
Loading moves `deferredSaves` out of a `lastfm-sync.json` from an older version,
writing the journal before clearing the old list. Older versions do not read the
journal, so send waiting saves before downgrading.

For unresolved repeats, the committed backlog in `lastfm-sync.json` is the
source of current review totals. The session file can lag those totals.
Startup and parked reload project absolute counts, dates, variants and
automatic representatives from the backlog for the exact Last.fm and Spotify
identities and unchanged source membership. Replaying twice is idempotent.
For membership changes, `lastfm-import-layout.json` atomically replaces the
incremental rows, source keys, batch layout and archive membership. It lists
surviving keys for decisions, matches, options and collection previews. Each
layout stands alone against the full checkpoint, so removing and re-adding a
source cannot resurrect an old choice. Load applies the layout before replaying
absolute totals. Ordinary full saves serialize through a 128 KiB
buffer into the atomic replacement file.
Cross-file transactions continue to reuse encoded components.
A fresh random `reviewCheckpoint` field in the V2 file binds
each layout to one exact base. Full writes and journal replay replace the base
before removing the previous layout, which is ignored on a generation mismatch.
Older versions left some synced songs in the history under their incremental
IDs. A new play of one gets an ID of its own, and a layout that used the same
ID for both is repaired on load. Any other incomplete or duplicate membership
makes the layout unusable: it is copied to a `.before-repair-*` sibling and
removed, the checkpoint loads without it, and sync status says so. The same
goes for a bad match journal, which leaves the layout in use. A layout or
journal that cannot be read from disk stops the load and changes nothing,
because it may be readable next time. If hydration or a parked
reload changes cached album selections, the next structural change writes
a full checkpoint so those values survive an unmatched addition.
For draft-only changes the same file holds a complete set of page options
and batch names plus explicit full-album choices against that exact generation.
Only toggles on selected albums qualify. Older overlays inherit checkpoint
choices, and older clients ignore pending album toggles. The application validates the
draft before applying it. A switch between structural and draft changes
writes a full checkpoint, so neither can discard the other. Older builds
that expect structural layouts cannot read a pending draft overlay.
Match edits use a third, mutually exclusive variant of the same file. Small
edits retain the latest complete result for each changed source. At 256
distinct sources the layout becomes a compacted match snapshot with its own
random generation. Later changes go into `lastfm-import-matches.json`, a
journal of absolute results bound to that generation. Repeated edits to one
source replace its entry. Each save atomically replaces one file with the
same file and directory synchronization as a checkpoint.

At 256 distinct pending sources, or when the combined sizes would exceed
the overlay limits, the writer merges the current edit and prior results
into a fresh match snapshot. The old journal stays authoritative until the
layout commits. Its generation then becomes stale. It can be overwritten by
the next edit or removed with the layout on a full save. A journal for the
active generation replays after the compacted results. Both layers validate
membership, uniqueness and collection restrictions. A malformed journal
is set aside like an unusable layout, and the compacted results under it stay.
If a save fails, including after rename during parent
sync, the service blocks further mutations before releasing the writer gate.
Restart reloads the surviving generation. Closed-window summaries include
the journal identity.

Manual picker choices use the existing asynchronous session writer. Publication
makes the correction visible before disk completion. Under the persistence gate,
the writer combines changed source IDs and saves their latest complete match
results through the same journal. Combining a draft with match changes requires
a checkpoint. Binding a new account or changing collection state also requires
a checkpoint. The writer latches recovery on failure. Provider search results
and Accept still use their synchronous durable commit paths.

Release listings may also be shared within one file. A match overlay or
journal can replace its array with an object containing `sharedV1`. A
checkpoint can replace its source map with a one-element array containing
that object when at least one quarter of its matches reuse listings and
the source IDs exactly reproduce the map keys. Sparse checkpoints retain
the parallel map decoder. Each entry pairs a zero-based owner index with
a match. A row either owns its list or carries an empty list and points
directly to an earlier owner whose first candidate is a release. Readers
reject chains, forward references and duplicate source IDs. Reference
resolution shares immutable listings. Each row retains its own choices.

New readers accept legacy records. Older builds cannot read shared records
and can quarantine a shared checkpoint on downgrade. Finish outstanding
reviews before downgrading. Recovery journals contain the same session
representation as the checkpoint. No references cross file boundaries.

Earlier clients reject the compacted variant. Switching variants or saving
matches with an outstanding queued draft compacts the session into a new
checkpoint. The journal and layout share the existing overlay size budget.
Legacy untagged sessions, account binding, other queued edits and layouts larger than
16 MiB or the base fall back to a full checkpoint. A parked importer keeps up to 1 MiB of incremental
source labels and completion flags so repeat plays can refresh the matched
count without loading the session. Larger or invalid summaries fall back to
normal reload.

The portable `retune-app::lastfm` journal checks checkpoint and backlog
identity and decides whether to replay a library update. Recovery checks the
saved transaction and account identities again before clearing it. Even an
already visible after-image gets a fresh durable checkpoint during recovery.
A failed file sync can leave readable bytes in the operating system cache. The host
moves a saved sync snapshot directly into memory under the mutation gate.
Journaled library replacement and snapshot cleanup execute on the blocking pool;
the library transaction remains owned until the atomic write and memory
publication finish, so cancellation leaves a recoverable before-or-after state.

`lastfmScrobblingProfile` is persisted in settings and is accepted only when
its trimmed username is non-empty and `startedAt` is positive. Settings load,
save, and export restore all validate this boundary.

The portable `SettingsSession` in `retune-app` owns the mutation gate, immutable
settings snapshots, patch effects, and recovery after a failed save. It uses the
shared file store and recovery latch. Spotify sync and
restore take the same exclusive transaction before installing a journaled
value. Readers share the current snapshot while a worker saves the next one.

The session serializes every runtime mutation from the latest
in-memory value through normalization, validation, atomic replacement, and the
memory swap. User-visible changes then emit targeted `settings-changed`
invalidations to the main and Preferences windows in the same serialized operation; private bookkeeping changes remain eventless.
Once a settings save starts, an owned completion retains the mutation gate
through the durable write and memory swap even if the invoking command is
cancelled.
Frontend commands send field patches or playback intents instead of persisted
snapshots. The desktop serializes the public view directly from a shared snapshot so
playlist layouts need no intermediate copies. The public settings view omits
`spotifySyncCompleted`, `lastFullSync`, and `lastfmScrobblingProfile`; those
remain native bookkeeping in the unchanged `settings.json` format. The Preferences window reads the public settings view. The importer
reads the narrow appearance payload and subscribe to
`appearance-changed` rather than loading the settings record.
The existing lowercase `playbackBackend` and `repeat` bytes are closed enums;
missing values default to `local` and `off`, while unknown or case-changed
values are rejected at deserialization. Repeat remains a live playback intent,
not a generic settings patch.

`settings.json` carries the exportable optional
`lastfmScrobblingProfile` (`username`, `startedAt`). Missing legacy profiles
are backfilled on the first successful enable/import; the same username keeps
its cutoff across toggles, while a different username replaces it. A successful
live validation keeps the completed V2 session, profile, and recovery backup;
the backup is restored only when validation fails or rollback is required.
Every session read-modify-write is serialized from its in-memory snapshot
through JSON serialization, blocking atomic replacement, and the in-memory
swap. Raw-page writes and aggregation are kept off the async runtime, and the
session cursor is rechecked after a page write before acknowledgement.
Suspended account-bound reads are redacted rather than exposing the previous
owner.

Column layout is UI state in `settings.json`: the Library has one order, width map,
and hidden-column list. Playlists have independent metadata-column order, width,
and visibility overrides keyed by Spotify playlist ID; absent playlist keys mean
the default layout (fixed Spotify order `#`, Song, Artist, Album, Time, Rating,
Plays, Genre). The legacy `playlistHiddenColumns` map remains readable and
portable. Restoring a playlist aspect to its default removes that playlist's
override instead of storing redundant defaults.

## Spotify audio cache

The audio cache contains complete encrypted Spotify audio files keyed by
Spotify `FileId`. A cache miss downloads ranges into a sparse temporary file;
the completed file moves into `audio-cache` by atomic rename. If the move fails
(for example, across volumes), the player stages a copy beside the destination
before replacing it. Readers opening a file ID cannot see a partial copy.
Publication and eviction run on a blocking worker. A bounded cache and its
clones serialize final renames, removals and eviction accounting. Downloading,
copying to a staging file and reading a cache hit stay outside that writer
lock. The player store keeps a weak reference to the shared index. If a
publication outlives its session, reopening rebuilds that same index under
the writer lock with the new limit. A clear also uses this index when the
writer is the last owner. Active staging paths are registered under the
lock and excluded from inventory and deletion until the copy is published
or discarded. Once the last cache handle drops, the index is freed.

Each path has one eviction record containing access time and size.
Equal timestamps favor reclaiming the larger file first. A missing file
releases its budget. Other deletion failures keep the record for a later
retry and report the error.

The cache limit is the `audioCacheGb` setting. When a completed file pushes it over the
limit, the least-recently-used entries are removed until it fits. Hits update the
in-process access order. After relaunch, that order is reconstructed from
filesystem access time, with modification or creation time as fallbacks.
The scan reads metadata from each directory entry and moves its path into
the eviction index. A symlink or unexpected change to a non-file at the
metadata check aborts inventory before eviction. Access times give an
approximation of playback history.

Cache identity is independent of Retune's library and search projections. Both
reuse the same entry when Spotify resolves them to the same `FileId`; a different
audio format or quality may resolve to a different file. The cache is disposable
and excluded from backup and restore.

Cached files are named by `FileId` alone, so `audio-cache-qualities` beside the
cache records which quality settings play each file, taken from the format list
of every played track. A format that several settings fall back to belongs to all
of them. Files without a record are never counted or cleared as another quality.
Quality-specific operations recognize cache IDs only when the directory contains
two hex digits and the filename contains the remaining 38. Other names still
count toward total usage.
Records for files no longer cached are dropped when a session opens the cache.
A snapshot starts with a generation identifier. Older snapshots without one
are read as before and upgraded on the next change. New IDs accumulate in
`audio-cache-qualities.delta`, an atomically replaced file of up to 128 rows.
Only a matching generation is applied. The next addition beyond that limit,
pruning, or expanding the quality mask of a snapshot entry writes a new full
snapshot. This makes the old delta harmless even after interruption. Losing
a delta can leave new IDs unidentified until playback, but cannot hide an
additional quality for a shared snapshot entry. Failed writes trigger a full
snapshot retry on the next record or prune. Both files use the same file and
parent synchronization as other atomic app-data writes.

## OAuth token security

Release builds encrypt `tokens.enc` with authenticated encryption. A random file
key is stored in the platform-native credential store under service
`com.rianjs.retune` and account `token-file-key`: macOS Keychain, Windows
Credential Manager, or Linux Secret Service. A legacy native token entry is
not migrated; installations that still have only that retired format must
authenticate again. An in-process cache avoids repeated credential prompts. The
keyring mock backend is not enabled for release targets.

Debug builds and local bundles built with the `dev-token-store` feature use the
development token file. On Unix, Retune creates and checks that file with mode
0600. A legacy file with broader permissions is repaired through its open file
descriptor before any credential bytes are read; failure to establish mode 0600
aborts the load. Ordinary release bundles never enable that feature and retain the
encrypted-file/native credential-store boundary.

Missing token files mean disconnected. Malformed development JSON, truncated
or invalid encrypted data, and ciphertext that cannot authenticate with the
current credential-store key are one typed corruption condition, distinct from
ordinary filesystem or keyring failure. Startup quarantines that token file to
a timestamped `.corrupt-*` sibling, starts disconnected, and presents a
reconnect notice without overwriting the evidence. Backing-file and in-process
cache changes are serialized together; refresh responses commit only while the
grant they started from remains current.

Last.fm release session keys use the native credential store with service
`com.rianjs.retune` and account `lastfm-session`. Any data folder other
than the desktop's own has its own account, which adds a hash of its path, so
connecting there leaves the desktop's session alone. The
username is stored beside
that credential value and is never sent to the frontend except as connected
account display state. Debug builds and local bundles use
`dev-lastfm-session.json`. Authorization request tokens use the short-lived
owner-only pending-token file. Pending scrobbles and accepted receipts are
written atomically oldest-first to the V2 ledger, sent in batches of at most 50,
and pending items are removed after an
accepted/ignored response (including ignored code 3). The queue is
machine/account state and is intentionally omitted from backup and restore;
each queued scrobble carries its non-secret owning Last.fm username. Session and
app-identity failures preserve it for reconnect, while permanent request
rejections remove and log the affected batch. Reconnecting as the same username
preserves and drains the queue; a different username clears it durably before
installing the new session. Ownerless or mixed legacy queues are never flushed
and are cleared during account reconciliation. Disconnect clears the durable
queue before clearing session or pending authorization state; a failed queue
clear leaves the active account connected.
A token that Last.fm reports as expired or unknown is removed, so the next step is
a new sign-in. One that is not allowed yet is kept. An answer that arrives after
the user disconnected or started another sign-in is dropped.

Last.fm runtime mutations snapshot queue/account state under the persistence
serialization mutex, perform filesystem and credential-store work in blocking
tasks, and commit only when the snapshot is still current. This keeps queue
ordering and account isolation intact without holding the async runtime mutex
across local I/O; failed queue writes or clears retain the corresponding
in-memory state.

## Recovery and portability

The library store reads standalone v1/v2 libraries and migrates on the first
write. A checkpoint adds a leading `retune_state` generation to the v2 envelope.
Its low bit selects a state file. Under the library write gate, a full
checkpoint syncs an empty state in the inactive slot while serializing the catalog.
It waits for the sync before atomically replacing the checkpoint. Cleanup
of the obsolete slot is best effort. Only the referenced
generation is live, even after an interrupted replacement.

Players started with `Background::Full` also consolidate outstanding edits after
24 hours and on clean shutdown, including handover to another player. The
existing catalog worker checks after its first 30-second interval and then
every 15 minutes. The modification time of `library.json` supplies the age,
so every full replacement resets the clock across launches. Shutdown ignores
the age after waiting up to three seconds for playback persistence. If the
drain fails or times out, the checkpoint can miss late writes. Shutdown
waits for running maintenance and prevents queued jobs from reopening the
folder. On-demand commands skip library maintenance.

Maintenance runs on a blocking worker and yields to active syncs, imports,
library transactions and writes. The recovery latch still applies. An empty
slot needs no rewrite. A nonempty compacted base counts as dirty even with
no later frames. Under the write gate the store reloads the durable library,
replays the selected slot, then uses the same atomic checkpoint replacement
as a full save. This leaves the live session and its subscriptions alone.
Busy or failed attempts can retry at the next check. An interrupted shutdown
can still leave edits in the active slot. Use Backup/Export for portable
copies, even when the checkpoint is recent.

Live plays, star clicks, album ratings, enabled toggles, local removals,
restores, merges and merge undos append to the
selected slot under the write gate. The first line is a compact JSON snapshot.
Each subsequent line contains an eight-digit CRC32 of the generation, byte
offset (both little-endian u64), and JSON payload, followed by that payload
and a newline. Only complete lines replay. A malformed complete record fails
closed. The writer calls `sync_all` before publication. The already durable
directory entry stays in place. If writing or syncing fails, the owner reloads
and reconciles the actual state just as for a failed replacement.

The next edit atomically rewrites the compacted state when the last line
is incomplete, a legacy snapshot lacks a final newline, or appending would
exceed the 32 KiB journal or 512 KiB slot limit. Compaction preserves the
previous file until replacement and never truncates a live slot in place.
Each album edit uses the full album key and a nullable
rating so clearing a checkpoint rating survives restart. Track rows are
strictly sorted JSON tuples of position, ID, enabled flag, rating, play count,
and last-played timestamp. All six fields are required. Absolute values make
replay idempotent. Above 512 KiB the store folds those values into a new
checkpoint. Checkpoints with at least 1,024 tracks can carry a final
`retune_blocks_v1` string. It contains base64 block hashes and a SHA-256
checksum over the emitted bytes through the separator before the checksum.
The desktop uses the existing ring dependency for hardware acceleration.
The portable model retains its own SHA-256 implementation for replay.
The library store streams active rows one logical block at a time into a buffered
temporary file. Removed tracks and archived merges stream through a 64 KiB
buffer. For large catalogs a four-entry queue overlaps encoding with the
file write. Each queued chunk is capped at 64 KiB. The inactive slot must finish its durability barriers before
the catalog writer can publish the new generation.
The optional index is bounded to 4 MiB.
A missing, unrecognized or mismatched index falls back to normal hashing.
Startup verifies the index alongside deserialization, binds it to the new
pages before replaying the active slot and transfers the cache into the
application session. Recovery still computes its own independent digest.
Portable exports and state slot formats stay unchanged. A Last.fm batch stores absolute play totals and last-played times
in one checksummed frame. Replay validates every active or removed position
and track ID before changing any row. A history append that encounters a torn
tail or exceeds the slot budget rolls over through a full checkpoint. Older
builds may reject history frames. After the first structural or history
record, every later record replays
in order against the resulting track positions. Compaction or torn-tail repair
across this boundary writes a complete checkpoint through the inactive slot.
The 65th structural operation also checkpoints to bound sparse catalog scans
on cold start. A single oversized operation checkpoints as one transaction.
Older builds may reject a slot containing structural records. Make a portable
backup before downgrading.

Get Info journals one shared metadata patch and its target IDs, including
explicit rating sets or clears. It uses the same ordered replay and limits
as structural edits. Consecutive selections store a first ID and count after
checking every ID. Sparse selections preserve their exact list. A journal
holds up to 20,000 Get Info target rows across all edits. New escaped text
above 256 KiB when repeated per target uses a full checkpoint.
Backup restore and sync still use full checkpoints. Missing, invalid,
or mismatched active state stops loading. Invalid legacy libraries retain the
timestamped quarantine and recovery notice.

Use Backup/Export before downgrading or transferring a library. Older releases
read only the checkpoint and cannot see subsequent state-file edits.

Backup/export produces JSON or gzip containing the core library plus portable
settings, playlist cache, and optional `lastfmMappings`. Restore validates and
replaces the library, restores mappings dormant until their Last.fm and Spotify
identities match, and applies exported portable settings/playlists after
confirmation. Merge is additive library-only: it ignores exported settings,
playlists, and mappings, deduplicates by URI, and preserves existing overlay
values. Checkpoints, receipts, active downloads, journals, and pending review
are never exported.

Machine-specific credentials and Spotify client configuration are not portable
backup data.

Atomic replacement uses `rename` on Unix-like platforms. Windows uses one
reviewed `MoveFileExW` FFI call with replace-existing and write-through flags;
the unsafe boundary receives only live, nul-terminated UTF-16 path buffers.

## Change guidance

Persist only state that must survive relaunch. Keep caches reconstructible, use
atomic replacement for new state files, and define migration/default behavior in
tests whenever a serialized shape changes.

Startup recovery and the initial overlay, membership, playlist, settings, and
cooldown reads run together on the blocking pool. The shell publishes their
results only after all reads succeed; application commands wait at the shell
dispatcher until initialization finishes. Existing valid settings are read without
a redundant save; missing defaults still use atomic persistence.

### Saved messages

A problem that is saved keeps its English text in the field that always had it:
`syncProblem` of the Last.fm sync state, `error` of an import job and of a shadow
playlist, and `message` of the importer's `retryableError`. Its code and values are
beside it, in `syncProblemReason`, in `errorReason`, or as `code` and `args`. Older
versions of Retune read only the text. Without a code, or with one that this version
does not know, a message has the code `other`. This needs no new file version.

### Shadow playlist cache

`playlists.json` entries may contain an optional `shadow` record with the Spotify
account, successful/attempted refresh timestamps, and last refresh error. Absent
records retain legacy playlist behavior. Shadow track lists and display metadata
use the existing playlist atomic store; no audio is downloaded to this cache.
Failed refreshes persist their status while retaining the last complete content.


The Library preference `ignoreLeadingThe` is persisted as a boolean, defaulting
to false for new and legacy settings. It changes presentation sorting only;
track names, library identities, and stored playlist order are unchanged.
