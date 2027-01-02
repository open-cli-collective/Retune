# Library domain

`retune-core` is Retune's deterministic domain layer. It contains no filesystem,
network, async, Tauri, or UI code. Callers provide data and persist the result.

The host serializes writes and persists candidates before publication.
`retune_app::library::LibrarySession` owns the published snapshot, overlay
history and lazy URI index. Hosts can pin a browse snapshot before releasing
their lock. The snapshot only lends the catalog or clones its shared handle.
Replacing the catalog starts a new metadata revision.

`retune_app::browse::BrowseSession` scopes navigation and search history to a
source revision and catalog identity. Independent sessions can have equal
revision numbers. The text index can survive a source switch. A late search
cannot seed the next revision. The desktop owns its speculative startup worker
and response serialization. `retune_app::library_view::project_browse` borrows
the pinned snapshot and returns typed facets, rows or query matches together
with any playback and overlay deltas. Full rows borrow selected records.
Native readers can fetch individual rows with complete labels. Serialization
formats one row at a time and suppresses adjacent duplicate labels.
For a current source revision, the navigation index only materializes facet
labels affected by broader selections. A direct album selection needs no
replacement columns.

## Records and identity

`TrackId` is a stable local integer. A track's provider URI is its deduplication
identity; local imports use canonical `file://` URIs. A record contains its
source, category/artist/album/name overlay, duration, track/disc numbers, release
date, rating, play count, timestamps, kind, bitrate, and original provider category.
Tracks are enabled for sequential playback unless the overlay explicitly disables them.

Album identity is deliberately `(source, artist text, album text)`. Editing an
artist or album therefore re-parents a track, and normalizing two editions to the
same text merges their Retune album group.

## Relinking local music

Both players offer folder relinking after a full restore with missing music
and from the File menu. For each missing local URI the app checks suffixes
of the old path beneath the selected folder. It requires a unique, readable
file within the canonical folder. When a backup supplies a SHA-256 fingerprint,
the file must match it exactly, even if the library artist or title differs
from the embedded tags. Without a fingerprint, the app checks duration and
available title and artist tags and requires both tags for a filename alone.
Multiple candidates, reserved targets and collisions stay unresolved.
The preview is recomputed before applying. The domain replaces URIs together with their occurrences
in retained identities and merge history, then rebuilds aliases. Existing
IDs, ratings and counts survive. No audio is written or imported.

## Overlay rules

- Track rating overrides album rating; absent track rating inherits the album.
- The first category divergence records the provider category. The override
  marker is shown only while current and original categories differ.
- Provider upsert refreshes track/disc, release date, kind, bitrate, and provider category.
  It preserves overlay name/artist/album/rating and play history. `added_at` is
  backfilled when missing and takes the earliest credible discovered value; a
  later provider timestamp never moves it forward.
- Adding or merging deduplicates by URI. Existing overlay values win.
- Provider refresh preserves each track's playback-enabled overlay value.
- Shell callers read track records immutably. Core methods record plays, merge
  history with saturating counts and monotonic timestamps, and fill only missing
  technical metadata without exposing mutable identity fields.
- Projections compute effective ratings from their already-resolved canonical
  track record. Batch Get Info verifies dense ID hints directly and
  resolves sparse selections with the active-track lookup used by removals.
  Both batch edits and technical-metadata fills validate every ID before mutating.
- The application validates and applies single and batch Get Info patches.
  A single lookup follows merged identities. Batches require active IDs.
  The desktop emits a library invalidation even on an error if reconciliation
  published the edit. Rating-only changes preserve the metadata revision.
- Get Info details do not scan for completions. The application supplies
  distinct artists, albums, genres and per-source genre spelling from one
  browse snapshot. A client can offer its cached metadata revision. A match
  confirms reuse without scanning or returning lists. The importer can request
  genres alone without materializing artists or albums.
- Restoring replaces the library after validating the imported envelope.

For live plays, star clicks, and enabled toggles the owner prepares a small
absolute `TrackState` against an immutable snapshot. The write gate spans
persistence and publication. After commit, the owner drops its read
reference and applies the state with
`Arc::make_mut`. Readers holding the old snapshot keep their original values.
The core exposes live tracks as an indexed, iterable `Tracks` collection.
Snapshots share 128-record pages. Updating a shared row copies its page and
keeps untouched pages shared. Each record stores its ID and listening state
inline and holds a shared `TrackMetadata` reference. Rating, enabled, and play
updates leave the original metadata allocation intact. Text and technical
metadata edits detach the affected record on demand. Structural edits may
repack the collection. Loading, local import and provider upsert share exact
category, original category and kind combinations within each batch. The
temporary lookup drops at the batch boundary. Editing a shared combination
detaches just that track.
Album ratings and archived decisions have separate copy-on-write owners.
A live play shares both, even in libraries with substantial merge history.
The portable format remains one ordered array of records. Loading streams
that array directly into pages before validating the library identities.

Album edits persist one keyed value and notify only inheriting rows.
Archived tracks use full replacement. See [persistence](persistence.md) for
checkpoint and recovery rules.

Overlay edits never mutate source-file tags or Spotify metadata.

Library and playlist views share fixed-height row windowing. The complete
ordered data remains available for queues and range selection; only visible
rows plus the focused row mount in the DOM. Playlist identity remains the
upstream entry index, including duplicate URIs. Keyboard reveal and pointer
insertion operate on the complete order, independently of mounted row indices.

Genre, artist and album columns use the same windowing hook. They retain the
selection anchor, first and last buttons, and last focused button with its
neighbors for prefix jumps and keyboard traversal. Range selection and
playback still use the complete ordered values.

Library search keeps a local draft and submits settled edits on the next task,
including single letters, replacements and clears. When edits arrive less
than 16 ms apart, only the latest pending draft is submitted after 12 ms
of quiet. Spotify keeps its 80 ms input delay and provider throttling.
The import queue filter retains its 20 ms delay. Browse allows one active
request and one replaceable pending request. Spotify search has separate
timers. The importer reuses normalized text by queue item identity within a
window. Edits must replace changed items so the search text stays current.

For unfiltered browse queries with reusable rows, the first nonempty search
builds a lowercase text index in the core. Field separators prevent matches
across title, artist, album, and category. The desktop keeps one index per
metadata revision, built outside the revision lock. Plays, star clicks, and
enabled changes reuse it. Selected views use already indexed text at the
matching storage positions. A cold or in-progress text index leaves these
views searching only the selected records. A metadata replacement gives new requests a fresh
slot so late workers cannot install stale text. Literal NUL queries and indexes
above the 32 MiB retained buffer budget use the field-by-field scan.

## Track removal and merge decisions

The `track_edits` module in `retune-app` owns merge previews and stale-history
checks, mutation sequencing, removal and restoration views, and playback
exclusions after a successful write. Hosts supply remote metadata lookup and
publish UI events.

`Library` owns persistent local removal and merge decisions. Removing tracks
copies only affected storage pages, archives complete records and hides them
from browse and ordinary queues. After deletion a page directory maps logical
positions to the remaining records. The wire format stays a flat sequence.
An archived source ID can still resolve for playback history, but destructive
operations require the exact live ID.
Provider refresh cannot recreate those identities. Removed tracks can be
restored with their original IDs, metadata, ratings, and history from the
Library's Removed tracks dialog. An explicit individual Spotify save or local
file import also restores a removed identity. Removal never deletes or edits an
audio file.

Manual merges accept two or more active entries of one media type and an
explicit target: an existing entry or a newly selected Spotify track. The
dialog recommends a recording supplied by a saved full album, then the highest
play count. Users review title/artist/album, resolve conflicting genres and
ratings, and choose Sum (default), Highest, or Custom play count. One dialog shows the recording
choices, editable surviving details, and a live source-to-result count preview.
Conflicting genre/rating choices and invalid custom totals block the Merge
action; choosing another recording reloads its defaults and freezes editing
until the preview returns. Merge retains
the earliest addition and latest play. It changes no Spotify membership or
playlist.

The incremental journal records ordered original IDs, the resulting track and
the merge timestamp. Recovery reconstructs the original rows from the exact
preceding state. New recordings retain their assigned ID and metadata without
another provider request. Undo and restore replay locally without queue effects.

The core keeps before/after records for each merge and resolves source URIs and
old local IDs to the target. Sync matches original identities without
re-materializing them or applying their provider metadata to the chosen
recording. Future local plays and Last.fm updates follow these aliases,
including into archived records, without restoring hidden entries. Explicitly
restored and merged targets stay when their album is removed.

The Last.fm apply plan in retune-app prepares local metadata and history edits.
The host runs them in its library transaction. Metadata edits deduplicate active
survivors while absolute history replay preserves the highest count. Batched
history resolves only requested URIs, preserving distinct plays that share a
survivor. Review album totals count those survivors once while coverage checks
all provider URIs. Manual backlog sweeps require an active target. Downloaded history
also follows removed survivors, without restoring them.

Undo reverses the latest merge of an active target. Original entries return;
later field edits and added plays remain on the chosen recording. A new target
disappears only if it has not changed since the merge. Nested merges undo in
order. Get Info separates source membership from play history and exposes
original merged recordings, a playback checkbox, and undo. It does not infer
Last.fm provenance for historical plays without stored evidence.

`library_track_commands.rs` adapts these operations to the existing atomic
library owner. Preview revisions cover selected records, the target, and their
album ratings. Commit rejects changed revisions instead of overwriting
intervening plays or edits. Spotify lookups happen outside the library lock;
local mutation and persistence run on blocking work. Removed and merged-away
IDs are excluded from the existing queue after the durable mutation.

`Services` composes the live `Library`, its filesystem store, write
gate, and long-running transaction exclusion as one concrete `LibraryState`.
Ordinary changes clone the current library, save the candidate, and only then
swap live memory. An unchanged candidate completes under the same mutation and
restore gates without writing or replacing the live value. Spotify membership receives a borrowed `LibraryOwner`
capability for that same boundary; it does not acquire unrelated application
state. Local import and multi-component restore use narrow owner-held exclusive
seams so their established transaction and lock ordering remains explicit.

Local import scans supported audio recursively without following directory
symlinks. Inaccessible or disappearing paths are reported individually while
supported files from accessible siblings continue through import. The number of
folders, files and nesting levels is not limited. Every path left out is logged
with its reason; the import summary lists the first 100. It also has the library
IDs of every file that could be read, and of those that were added, so a frontend
can show or play them.

## Last.fm historical import

Last.fm import is an application boundary behind the `Service` facade in
`crates/retune-app/src/lastfm/importer.rs`. The facade re-exports the narrow
runtime surface; private `service`, `model`, and `store` modules own state and
persistence; `source` and `clustering` own ingestion and review grouping;
`matching`, `collection`, and `review` own candidate and page projection;
`apply`, `incremental`, and `reconciliation` own durable execution; and
`coordinator` and `application` own orchestration. The desktop's
`lastfm_import/commands.rs` owns Tauri adaptation.
The service holds the session lock while it clones a sync snapshot, then pure
review functions build queue and page command DTOs from the borrowed session
and owned snapshot. Those functions perform no filesystem or provider access.
Pure option, count-strategy, review-action, and match-selection transformations
return candidate records to the service for publication and persistence.
Persisted session, mapping, apply-job, and journal records remain owned by their
existing stores.
Ordinary review mutations publish the validated in-memory session first. A
service-owned ordered writer coalesces compatible metadata
snapshots and performs disk writes afterward, so ordinary controls do not wait
on filesystem latency; apply and recovery continue to use the durable journal.
Account binding is checked before provider work and again after network search;
membership guards are released before local metadata admission and durable apply
job handoff.
Read-only cooldown projections hydrate the shared cooldown store once, filter
expired entries in memory, and never rewrite the file. Mutating cooldown
operations normalize legacy quota keys before applying their update and retain
the existing atomic persistence boundary.
`retune-core` remains
a pure, deterministic mutation target. History is an absolute baseline: resolved source
counts use one reusable account-bound Sum, highest-played spelling Overwrite, or
Zero default across unlocked Spotify targets. Acceptance freezes the strategy
used by each selected target, then local play count takes the maximum of current and historical
values. `last_played_at` takes the latest relevant scrobble and `added_at` takes
the earliest; Zero never erases known Retune plays. Blank genre/rating options
are no-ops. Whole-album rating is stored as an album rating, while
selected-track mode stores explicit track ratings only.

Each page has two independent intents: import Spotify content and include
historical play counts. Both default on, at least one must remain on, and
whole-album is a separate page-level content mode for release-shaped batches. It
defaults on only when one Spotify album maps every included source track
one-to-one with no extra tracks; the user's persisted page choice then wins.
Collection batches instead keep matching and membership independent: every
album in the selected match set has its own `Add to library` toggle, and an
album already in the library defaults on. Pressed albums are saved in full;
resolved tracks not covered by a pressed album are saved individually. Content-only
acceptance saves membership and applies source `added_at` without changing
plays or `last_played_at`; counts-only performs no Spotify write and updates
only already-materialized matched Retune tracks.
Whole-album mode controls content membership; acceptance includes mapped,
actionable source rows independently of that option.

The importer’s “Show Spotify search terms” preference is session-level and is
restored on resume. Fuzzy disclosures are bounded to the visible persisted
`ImportBatch`; the target-wide count decision still includes completed source
rows from other batches. Last.fm rows with an empty source album are collection
rows, displayed as `Singles`, and are matched one track at a time. Ratification
prefers accepted mappings and manual choices, then the strongest unique local
title match from Spotify's already-scoped results. Exact normalized titles win
over near titles; saved Retune/Spotify membership and matching artist text rank
candidates within the same title tier but do not veto a match. The same rule
applies to the user's selected album set, and multiple candidates in the
strongest title tier remain ambiguous. Catalog comparison is
diacritic-insensitive. Near-title comparison ignores parenthetical annotations,
accepts bidirectional token containment, and uses token overlap only to order
otherwise equal candidates within the visible batch. It also tolerates one inserted or
missing character or one adjacent transposition in a single title token of at
least five characters. Generated track searches apply the
same parenthetical simplification rather than issuing a second Spotify request.

The Spotify metadata used for these comparisons remains owned by the shared
`retune-spotify` catalog. The core library consumes supplied records and never
reads or persists that machine-local cache, so overlay and Last.fm decisions
remain deterministic and portable.
Exact or near-title tracks found on multiple selected albums remain unresolved
until the user chooses an album-labelled candidate; the UI recommends one only
when its existing matched/unique album coverage strictly outranks the
alternatives. Collection review persists a V2,
batch-keyed cache of preview candidates and ordered selected album URIs; its
coverage is derived over the selected union, and cached add/remove/revisit
operations rerank without Spotify requests or membership writes. Search makes
one album request; the first Preview or direct Add fetches one album, while
cached operations make no request. Legacy album-shaped search terms refetch
only the incompatible rows. A non-empty source album literally
named `Singles` remains release-shaped.

The complete candidate precedence, normalization, release/collection ranking,
ambiguity, and count-merge rules are documented in
[Last.fm import matching](lastfm-import-matching.md).

Release-shaped batches compare source and Spotify album and track titles with
the same normalized contained-token rules used by collection matching. Retune
automatically selects the uniquely strongest supported relation among candidates
that either map every source row one-to-one or cover at least 80% of both the
source rows and the Spotify album's distinct tracks; equally strong releases
remain unresolved. Clean Spotify supersets can therefore be selected despite
extra tracks. Artist credit is
supporting metadata rather than a veto because soundtracks and compilations are
commonly credited differently across catalogs. Generated album searches elide
parenthetical annotations while retaining Spotify's album and artist filters.
Unmatched source rows remain available for individual review. Cached
unselected album results are reclassified locally on load and do not trigger a
new Spotify request. Manual album searches apply the same automatic selector
while preserving prior explicit track or album choices.

Track-match review mutations keep their existing account guards, atomic
persistence, and import-change event, while `lastfm_import_select_match` and
`lastfm_import_change_track` also return the affected `ImportPageView` for
direct installation on the visible page. Choosing a cached candidate does not
make a Spotify request. `lastfm_import_select_matches` applies a non-empty set
of candidates from one review batch in one atomic session write and returns the
same page projection; the collection UI uses it to ratify all currently valid
same-artist suggestions without issuing Spotify requests.

Failed asynchronous apply jobs persist Spotify's supplied retry deadline with
the frozen job. Review shows that deadline in local time with a live countdown;
quota errors without a Spotify deadline say so instead of inventing one.
The importer state also projects the earliest active persisted Spotify cooldown,
so the same deadline remains visible without a selected failure and after relaunch.

The visible review-page projection stably partitions actionable unmapped rows
(those without a track target) ahead of the remaining rows, preserving source order inside both groups. A
successful mapping therefore moves that row below any remaining work without
changing the persisted source order. For collection rows, a same-artist
`same-songs` track is never ratified automatically: the UI shows it through
SUGGESTED / Use This Track only when exactly one distinct target URI remains
after deduplication and the target is already in the library or belongs to a
selected album-match union. Wrong-artist, low-confidence, and multiple-target
near matches use the same album-labelled chooser; low-confidence matches remain
unresolved.

The source importer is V2. The historical worker in `retune-app` owns the probe,
retry policy and ordered cursor updates. Desktop provides session leases, atomic
publication, page storage and connector I/O. It records a fixed profile-bound `historyTo`, probes
Last.fm metadata once, downloads pages at the documented 200-row limit; Last.fm's
page total is oldest, so Retune moves toward page 1, and stores parsed raw pages under a snapshot-specific
machine cache. The metadata probe remains sequential. A single-page history checkpoints the
probe itself after the metadata save. A crash before acknowledgement resumes
at page 1. For longer histories,
bounded windows of four source requests are launched together and
processed/checkpointed in descending page order. Rows at or after `historyTo` are rejected before caching or
counting; the exact Last.fm username is recorded in the manifest and each page.
The manifest is authoritative: an orphan page file is harmless and may be
overwritten, while an acknowledged missing, corrupt or
metadata-mismatched page moves the cursor back to that page. The
manifest and session cursor remain a contiguous descending suffix; a failed
window retains its already-checkpointed prefix, discards lower in-memory
results, and resumes from the failed page. A process exit can therefore
refetch only the unfinished part of one window. Concurrent workers return
structured outcomes without mutating importer retry state; the ordered
coordinator persists one attempt for a retryable failure, waits at the capped
backoff, and re-enters from the failed cursor without advancing it. No aggregation happens until every page
is acknowledged. A blocking worker reads one validated page at a time, counts
exact spellings and their date ranges,
then sorts distinct variants and rows by their first occurrence with deterministic
ties. Failure on any page discards the provisional counts. Review is entered atomically (or Done when no rows remain)
and the cache is best-effort deleted. The `retune-app` publisher uses the
worker's leased snapshot. The worker checks the original Spotify binding as
well as Last.fm identity and cutoff. Errors apply only in the phase that failed. The connector holds its account lock through the
durable review write. An owner mismatch suspends only that same aggregating
snapshot. Graph installation and raw cache cleanup share the persistence gate
and require the committed review to still be active. A saved Downloading or Aggregating session
is claimed and resumed once by `Services` after Last.fm hydration using its
stored username and cutoff; Downloading remains Last.fm-only, while Aggregating
also checks the live Last.fm username before claiming the runner and suspends
with redacted state when a different one is connected. An account that cannot be
checked (signed out, offline, rate limited or still loading) is assumed to be the
same. A suspended review reopens on the next read once its accounts match; a
suspended download resumes at startup or when Last.fm reconnects. The owner is revalidated and held through the
aggregation transition and emitted state, so a connected-account change cannot
expose the completed snapshot. React only observes that work. An empty state
does not create one.

### Last.fm incremental reconciliation

The importer footer owns manual sync, incremental page progress, Last.fm reconnect,
and persistent recovery feedback. The backend projects the active range's actual
checkpoint counts independently of historical import progress; the footer polls
a lightweight sync-only snapshot while a sync runs, without matching or provider
requests. Completion releases the runner before publishing its final
snapshot. Failures from manual, startup, and reconnect syncs enter diagnostics.
Account identity does not depend on a complete saved-library snapshot: a known
Spotify account remains valid during partial library sync. Missing identity is recovered through the shared Spotify profile client under
the membership owner lock, without marking membership complete. Unavailable
identity and an actual account mismatch preserve the incremental checkpoint and explain how
to resume; neither silently rebinds existing history to another account.

The first exact sync saves the account and `syncedThrough=now` together after
any previous account cache has been removed. Activation checks ownership again
under the import and connector locks and holds both through publication. It does not backfill
older post-enable history. Launch, reconnect, and the explicit “Sync Last.fm
plays” action each process one fixed half-open window. The query is padded for
Last.fm’s exclusive bounds and the exact window is filtered locally. Incremental
download reuses the historical parser in `retune-app`, 200-row pages, four-page downloader,
manifest/cache, retry protections, and oldest-to-newest checkpoints.
`retune-app` owns activation, window planning, the probe, ordered acknowledgements,
resumption and retry decisions. The adapter supplies generation-bound fetches,
interruptible waits and durable state publication. An explicitly empty
single-page probe (zero reported plays, no rows and no skips) persists the existing completed zero-page cursor. Resumed pages and
nonempty responses still write the raw cache before acknowledgement.
The source downloader never calls Spotify and does not aggregate until the range is complete.

Retune-origin scrobbles are represented by accepted local receipts and are
matched as a multiset, so they are not imported again. Every other accepted
mapped event increments its materialized Retune track additively and advances
`last_played_at` to the newest external timestamp; the historical play-count
threshold does not apply. An explicit track mapping wins over an album mapping.
Unknown or unavailable targets remain in the stable importer backlog, which can
accept later windows without blocking their download. Explicit accepted matches
and permanent album and artist ignore rules are reusable and sweep applicable
backlog occurrences; Skip is temporary. Accept archives a reviewed batch from
the queue and imports all mapped actionable rows; unmapped rows remain available
for later review. It does not require resolving the entire batch or checking
individual rows. No target is silently added
to the library: explicit reviewed content choices use the existing Spotify save
operations.

The pure reconciliation function in retune-app receives remote events, accepted
receipts, mappings/ignore rules, and available library URIs. It returns additive
increments, latest timestamps, unresolved events, and consumed receipts without
filesystem, HTTP, async, Tauri, or Spotify concerns. A before/after application
journal is persisted before the atomic library write and records checkpoint,
backlog, and receipt effects. Recovery applies the before state, finalizes the
after state, or exposes a typed conflict. The core can identify a logical
library using a versioned SHA-256 digest over the non-track fields and ordered
128-record blocks. Weak references to pages, decisions and album ratings allow reuse without retaining old
catalogs. Sparse and packed copies of the same library have the same identity.
The allocator cursor is normalized because reload derives it from surviving
IDs. Active, removed and archived identities remain covered. The indexed
writer serializes each logical block once and preserves the ordinary compact
JSON representation. Non-track fields stream through the same serializer.
A host can bind verified hashes to freshly decoded pages
before replay. Copy-on-write invalidates affected block identities.
The application stages mapped plays on a blocking worker and publishes one
statistics revision with the affected active positions after durable commit.
Removed survivors participate in storage and recovery without visible rows.

Review batches are stable 1-based `ImportBatch` pages that preserve complete
source clusters without a row-count cap, and command arguments must identify
the requested batch and its artist/album identity. Row actions also require a
source ID; album-level actions can operate without one. Queue summaries cross the IPC boundary as
bounded cursor/limit pages with `sourceCount`, not source IDs. Queued and
running apply jobs are omitted from the active projection; failed jobs reappear
with their frozen choices and an explicit retry action. A failed job never holds
up other batches: they can be accepted and applied while it waits. Its retry runs
after them, and recounts its play totals first unless they were already written,
so batches sharing a track keep each other's plays. Failed jobs lead every queue
order. The Last.fm poll retries them: once a Spotify limit ends, or otherwise
after a delay that grows from 5 to 60 minutes. A failed automatic retry updates
its row without a completion event, so it raises no alert. A failed Accept All job
stops Accept All; retrying it resumes from its saved bulk index, and starting
Accept All again skips failed batches. Accept All persists one
compact cursor and advances one durable apply job at a time; review choices are
locked while that cursor is active, including after restart.

Spotify matching is lazy. Opening a visible batch uses the shared client and
request gate, serializes duplicate requests, binds the Spotify account on the
first match, and caches the result. Once that page is visible, React requests
exactly the next batch in the active sort order as a one-item lookahead; an
overlapping foreground open joins the same importer lock and cached result.
Correctly cached collection batches reopen
without an API call; only legacy empty-album rows with album-shaped cached
search terms refetch. Collection album cards independently choose which matched
albums are saved in full. Accept All prepares all remaining
batches sequentially before
showing global unique album/track URI counts and awaiting confirmation. Unmapped
source rows remain available for later review; row decisions never remove a
track inherently materialized by a saved whole album.

Accepting one batch first persists a frozen, account/session-bound apply plan in
`lastfm-sync.json`; the command waits only for that atomic enqueue. A serial Rust
worker then saves upstream membership, materializes missing tracks, applies
idempotent history/metadata, persists reusable mappings, and finally commits the
review decision before removing the job. A process exit or failure leaves the
job at its last stage for safe replay; account changes suspend it without
applying to another profile. A Spotify limit postpones only the upstream save: the
worker adds any new tracks from the saved match details, queues the save in
`lastfm-deferred-saves.jsonl`, and carries on with the local stages. The
Last.fm poll sends waiting saves once the limit ends, and the importer header
shows how many are waiting. A batch with a track Retune has no saved details for
still fails and waits for Spotify. `retune_app::lastfm::deferred` decides when to
postpone, what to keep and what to send next. The host supplies the active
limit, the account check and the Spotify call. The UI advances from the authoritative queue after
enqueue and completion events never replace a newer selection.

Apply failures preserve a closed code (`spotify-rate-limited`,
`spotify-quota-exhausted`, or `apply-failed`), display-only message, and optional
retry deadline from the typed Spotify response through the persisted job, queue
view, and completion event. Cooldown persistence is best-effort and does not own
that classification. Legacy failed jobs without a known code retain their
message, deadline, frozen plan, stage, and attempt and project as `apply-failed`.
The same failure is also projected as `problem`, a `UserMessage`, which replaces the
closed code, message and deadline once no frontend reads them.
Retune never derives policy by parsing display text.

Collection applies materialize missing local records from the
persisted selected-album preview cache before the Spotify membership write.
Only targets absent from that cache fall back to individual Spotify metadata
reads, so retrying a frozen cached job does not repeat `/tracks/{id}` requests.
Both full-album and individual-track writes call the shared Spotify membership owner;
the importer does not depend on Tauri command implementations. Its account
identity recheck and remote membership write share the same owner-issued guard.

Spotify saved-track and saved-album memberships are not core-library state.
The shell keeps those account-scoped memberships separately while materializing
their Spotify tracks here for playback, ratings, and play counts. A materialized
track may therefore be individually saved, referenced by one or more saved
albums, both, or neither.

## Browse projection

One `retune_app::Application` owns browse revisions, display orders and
per-source navigation history. The host pins a library snapshot and supplies
the same stats cursor when requesting a projection. Exact inspections leave
history unchanged. Navigation can repair filters, restore a saved selection
or report a typed history miss, and reconcile selected tracks. The desktop
keeps input limits, IPC decoding, startup job scheduling and JSON encoding.
Playlist reuse and playback resolve handles through the same facade. Queue
preparation pins the clicked order and catalog before returning a job that
can run after the user has switched sources, without holding a session lock.

Native hosts can subscribe to a `LibrarySession` before reading the initial
snapshot. The subscription coalesces publications and reports only metadata
and stats versions. The host uses its last applied cursor to pull changes
through the existing bounded row history. A replaced catalog requires a fresh
projection. No receiver retains old library rows. The desktop still delivers
its existing invalidations to React.

The search field owns its immediate edit buffer and coalesces updates to the
applied query. Delayed query echoes never replace newer text or cancel its
pending update. Only an explicit navigation reset clears the edit buffer.

Read-only browse, playlist and metadata projections take a shared reference
to one immutable library revision under the mutex, then release the mutex
before projecting. A writer prepares a separate candidate and publishes a new
revision at the existing persistence or recovery boundary. Readers already in
flight retain their original revision. Search filters the source and facet
intersection before computing stable sort keys. The query never narrows the
facet columns.

The optional core `BrowseIndex` groups storage positions by exact genre,
artist and album. A stable sort on normalized label ranks, disc and track
number establishes order within every group. The narrowest selection supplies
group order. The caller owns the source and metadata revision and reads
current records at those positions. The scan projection remains available
when the estimated storage exceeds the caller's budget or an offset cannot
fit in 32 bits. Only internal row, group and storage offsets are packed.
Track IDs and the public position API keep their original widths. The desktop shares
one build slot between startup and live navigation, with a 32 MiB estimate
limit. Changing source or metadata replaces that slot. Listening statistics,
ratings and enabled state continue to resolve from the current snapshot.

When the desktop gateway offers a complete source at the same revision
and the row history still covers its cursor, selected views send ordered IDs,
visible counts and only the columns affected by broader filters. The gateway
combines these with the updated source snapshot, never with the previous
selection. Explicit empty columns replace cached values. Overlay updates
supply the latest global edit count. Clearing all filters and text reuses the
complete source and its duration without walking the catalog. Full replies
remain self-contained. In full row tuples, null in an artist, album or category
slot repeats the preceding row's exact string in that column. The first row
always carries all three strings, including any empty labels. The gateway
expands repeats before publishing named track objects.

For a complete source, the gateway indexes a dense
range of safe integer IDs with one-based 32-bit positions. Zero denotes a
missing ID. Sparse ranges use a map, and duplicate or unsafe IDs prevent reuse.

For broad text matches, `retune-app` walks the indexed source order against a
temporary membership mask and marks the reply `sourceOrdered`. Search history
keeps storage order for locality. The gateway resolves these IDs directly and
checks monotonic positions. Sparse hits and unindexed sources keep the local
ordering fallback.

The three-column browser is a pure projection over `Library`. `Selection`
contains source/category/artist/album filters; `Facets` and visible tracks are
derived from it. Facets deduplicate borrowed exact values and cache normalized
sort keys before owning their result strings. Choosing a broader facet clears invalid narrower selections.
The browse index checks selected labels directly and tests artist and album
membership against the selected parent groups. Scan projections use the same
broadest-missing-facet rule and reuse the scanned columns when the selection
is valid. Search text never invalidates a selection.
Each view can hold a `LibraryNavigation` in `retune-app`. Its source, selection,
and query belong to that view. It reconciles and projects against one snapshot
and reports any reset alongside the corrected rows. Exact lookups through
`project_browse` preserve the requested filters. Interactive navigation falls back
hierarchically by clearing category, artist, and album for a missing category,
or artist and album for a missing artist or album. Interactive browse commands
opt in with `navigate`. A current reply's `selectionReset` updates the saved
selection and the matching view key together, avoiding a second IPC request.
`NavigationHistory` pins one reconciled nonempty facet selection per source in
Rust. The desktop keeps an optimistic copy for synchronous highlights and
pending edits. Unchanged facet arrays can use a numeric handle in `sel` across
source switches, searches and refreshes. Queries are never restored. A displaced
handle retries with explicit labels so windows cannot adopt each other's filters.
The gateway never retains the reset on cached rows. Context-menu lookups stay
exact so a stale facet cannot open an unrelated Spotify destination.
Alternate views should consume the same library rather than introduce another
canonical model.

The Library track list mounts the visible rows plus a small overscan and its
current keyboard row. Fixed row geometry preserves the full scroll extent and
row striping; keyboard navigation and prefix selection reveal offscreen targets
before focusing them. Selection, sorting, playback queues, and search continue
to use the complete result set. List items expose their position and total count
to assistive technology.

The UI keeps the last resolved projection visible while the same source and
facet selection is refreshed or its Library query changes. Source or facet
changes hide incompatible track rows until the new projection resolves.
Facet input starts a request during the event, batching the pending indicator
with the selection. The committed view effect uses the same key and revision
check so it can handle concurrent navigation without duplicating the request.
Only a current, directly requested facet reply commits synchronously when
its promise resolves. Search, startup and refreshes retain normal scheduling.
A single-flight browse boundary admits one request at a time, replaces queued
work with the latest query, and ignores late responses. Spotify-scope typing
does not issue or invalidate a local browse; source, facet, and revision changes
still refresh the local projection used when Spotify search is closed. Category
prefix candidates depend on source, artist candidates on source and category,
and album candidates on source, category, and artist, so a focused pane can
finish a prefix while its own selection request is pending. Double-clicking a
facet row waits for that exact projection, then starts the enabled projection as
a collection queue. Shuffle off starts at its first track; shuffle on shuffles
the whole scope before selecting the first track.

Right-clicking an artist or album value offers the corresponding Spotify
navigation before a separator and the column visibility controls. The action
reads the clicked value's local browse projection with the broader facet filters,
then uses a Spotify track from that group with the tracklist's destination
resolver. It does not depend on the selected track or change the facet selection.
Headers, All rows, and genre values offer only column visibility controls.

Playlist projections lazily build a URI lookup on the first nonempty read.
Each hash bucket links catalog positions. The index stores two machine words
per track and verifies the full URI against the reading snapshot, so collisions
cannot select another recording. Overlay and history writes share the index.
Replacing the catalog creates an empty index slot for the new generation.

## Track sorting

An explicit column sort uses that column as its primary key, followed by disc,
track number, artist, album, and category as stable tie-breakers (omitting the
primary key when it is already in that list). Sorting by track number treats
disc as the first key so multi-disc albums remain in playback order. A missing
disc number means Disc 1; other missing values remain last. The selected
direction applies to every key. Text comparison is locale-aware and
case-insensitive. With no explicit sort, the browse projection's
album/disc/track order is preserved.

`retune_app::track_order` owns these rules for the library, for playlists and
for every host. A host names a column, a direction and whether to ignore a
leading "The", and never compares tracks itself. Text is compared with ICU
collation in the system's language. It gave the same order as WebKit for
6,118 difficult titles in seven languages.

Comparing text is slow, so each text column is reduced once per catalog and
"The" setting to a rank for every row. Labels the collator considers equal
share a rank. A sort then only compares whole numbers. The desktop prepares
the ranks after sending its first view. Until then, the first click pays for
its own column.

A sorted view of the complete source keeps its rows in library order, so that
they keep their numbers, and adds a named order. `BrowseSession` holds that
order as 32-bit source rows. The window says which order it already has and
receives nothing when that is still right, one move when a single row changed
place, or all positions otherwise. The last two orders stay available, so a
click made just before a change still plays what was on screen. Changing the
catalog or source drops them. Orders that depend on ratings, plays or the last
play are computed again after such a change. Search results and filtered views
arrive already sorted.

The window shows the new column header at once and keeps the old rows until
the new order arrives. It applies an order only to the rows it was made for.
When one row changed, its array records that position against the exact
previous array using weak keys, so that only that row repaints.

A playlist is sorted with `playlist_order`, using the handle of the rows on
screen. The reply gives upstream positions, so repeated tracks stay separate.
The pane shows the header, rows and positions of an order together. Rows that
load while a sort is active appear only with their own order.

A settings confirmation matching the optimistic header click preserves the
active projection. Hydration still reconciles any selections in hidden panes.

## Library data subscriptions

After a rating, inclusion edit or library change event, a settled view requests
confirmed data through the same serialized browse queue used for navigation.
Only the latest request can publish. When the facets, album header, source
counts, duration and result size agree, the list can update independently.
Changes to that summary replace the whole view. The edit count is read from
the full snapshot. Pending navigations and playlists retain their regular
refresh path. Commands such as Play and Get Info read the current ordered
snapshot at invocation. The list subscribes to ordering, accessible labels
and drag/menu identity. Each mounted row reads its current content separately
so offscreen content changes do not require a list render. The projection
routes a confirmed replacement to its mounted position. After reorders or
batch edits it checks mounted positions for changed objects. The final
unsubscribe disconnects the projection from its source. The data session and projection have no UI or IPC
dependencies.

## Library selection

Each library navigation has an independent selection of track IDs and a range
anchor. The track list subscribes to this snapshot. Keyboard shortcuts and
commands read the current selection on demand. Refreshes preserve the session,
while changing source, playlist, facet, query or playback origin replaces it.
Large ranges and Select All pin only the ordered IDs and their dense or sparse
position index. Membership checks use bounds and toggle exceptions, so sorting
cannot change a prior selection. Short ranges can skip index construction.
Commands filter the current rows in display order.

`retune-app::track_selection::TrackSelection` owns native gestures and reconciles
IDs and the anchor with projected rows. Desktop gestures publish synchronously
through a local session. Refreshes piggyback up to 256 selected IDs on `navigate`
and Rust returns only corrections. Larger selections intersect locally to avoid
expanding a full range for IPC. A correction can only affect the snapshot that
requested it. Neither gestures nor reconciliation require an extra command.
Ordering and selection have no React or Tauri dependencies. Focus, scrolling
and modifier key handling belong to the UI.

## Serialization

Core exports use version 2 JSON envelopes and optionally gzip at the application
boundary. Version 1 remains readable. Import rejects duplicate IDs and URIs,
conflicting merge journals, and cyclic or dangling aliases, and recomputes the
next local ID across active and archived records. Additive backup import keeps
existing identities and decisions; conflicting incoming merge groups are
skipped as a whole. Disjoint groups retain their journals with consistently
reassigned local IDs.
Application backup adds settings and playlist cache data around the core
envelope; see [Persistence](persistence.md).

## Change guidance

Keep provider translation out of this crate. New behavior belongs here only when
it can be expressed and tested as a deterministic transformation of library
state.


The Library preference “Ignore leading ‘The’ when sorting” defaults to off.
When enabled, the backend sorts artist/album browser values, the default
library artist/album groups, and explicit song/artist/album column sorts using
the name after a case-insensitive leading `The` plus whitespace. Display names,
selection identities, the narrowest selected facet's group order, disc/track
order, and canonical playlist order remain intact. Keyboard navigation and
prefix search use the same sorted browser values as the rendered columns.

Native lists pin the same catalog indexes as their browse snapshot. An exact ID
first checks its storage slot. A miss builds one shared map of displaced IDs,
which survives overlay edits and expires with its catalog. Resource batches
resolve merged URIs through the shared URI index while retaining the requested
provider URI. Single cold URI requests avoid building that index.

A native host can subscribe with `Services::library_changes` before loading
a list. Keep a separate `TrackList::cursor` for each materialized view.
`track_updates` coalesces the bounded history into absolute activity values
by ID. Apply these to all matching occurrences. A missed window, changed
catalog or activity-sensitive order or filter requires reopening the list.
The cursor owns no tracks and advances only on a successful patch. Queue,
playlist membership and settings notifications remain independent.

Native clients that borrow rows can use `Services::library_songs` or
`playlist_songs`. A `SongList` borrows display fields from the pinned list
on demand. Its `refresh` replaces just the snapshot when the catalog identity
and order are stable. This also covers repeated playlist entries and readers
that missed more than the row history. Reopen on `None`, including for the
scan fallback, activity-sensitive views after changes, or a new catalog.
Playlist membership and settings still require independent invalidation.

`SongList::groups` evaluates the query once per list entry, then narrows the
remaining positions by genre, artist and album. Retroamp searches
genres when the pane or column is enabled, even if the column does not fit. It excludes the placeholder
for missing genres. The application repairs selections as choices disappear. Positions preserve
display order, so a client can locate the same occurrence by binary search.
Grouping skips inherited rating lookup. Displaying a song includes it.

Search text uses one UTF-8 buffer and a byte end per entry. Offsets isolate
adjacent songs, even for multi-byte lowercase expansions. The first query
builds it on demand. Retroamp calls `prepare_search` during loading to build
the text on the blocking pool. Activity refreshes reuse that buffer. Play
and selection restoration look up IDs and URIs directly, without resolving
album ratings.

Each native `SongBrowser` owns its source, order, pane choices and grouped
results. Navigate clears the old rows immediately. The most recent
`begin_read` issues the only ticket accepted by `finish`. Late replies,
including failures, cannot replace a newer list. A refresh while a read is
pending requests another load. When panes change, the host calls
`visible_facets` to clear hidden selections. On finish or filter it supplies
the current query and focused track. The query's `search_genre` flag controls
only whether the text search examines genres.
The returned positions are zero-based. Reordering restores by URI and
original position when available, then by URI. Labels, scrolling and the
extra row for “All” belong to the window.

For a complete native source without a query or facet restrictions, sorting
returns source positions directly. Apply played and rating filters to those
positions after sorting. This skips the facet projection and ID map. The
source and its revision stay pinned for playback. Text and facet restrictions
continue through the shared inspection path.

A native sidebar resolves its current playlist by borrowed ID after each
playlist refresh. Choosing an unavailable playlist leaves the current view
intact. The frontend owns the section headings and their row offsets.

The browser captures a playback request when a user clicks. A complete
library view uses the pinned plan. A filtered view translates its increasing
display positions through the plan, keeping repeated and sorted rows in
order. Playlist requests use the pinned playlist revision and a full
permutation. A playlist subset or scan-only library uses explicit track
references. All paths use the existing playback controller.
