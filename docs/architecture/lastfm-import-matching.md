# Last.fm import matching

This document is the durable reference for how Retune turns Last.fm source rows
into Spotify album and track targets during historical import and incremental
reconciliation. It describes decision policy and ownership; UI layout belongs
in the React importer and Spotify transport policy belongs in the
[Spotify domain](spotify.md).

## Collection review

The portable picker resolves provider links, verifies source membership,
applies one or many choices, shares exact matches and handles release
conversion and reranking. The host owns provider requests and persistence.

The portable review layer computes coverage, ambiguity, unique contributions
and per-track preview statuses from cached albums and the review session.
The portable page builder accepts the import session and pending jobs.
It verifies queue row offsets against source IDs and falls back to a scoped
lookup when a page has moved. It projects live metadata from a browse
snapshot and a saved-membership interface, checking the Spotify account.
The desktop supplies snapshots and owns synchronization.

## Review batch edits

The portable review layer checks ownership and historical count locks for
count-mode changes. It validates combined batch sources and options before
editing the session, retaining source order and the lowest requested page.
A duplicate or missing source rejects the change. The host serializes edits
against apply jobs and persists the resulting session and mappings.

## Import status

The portable status projection combines historical progress with a separate
incremental sync status. The host supplies its Spotify cooldown type.
Suspended imports retain the matched play total while hiding saved account
identifiers, download history, defaults and remaining work. An untouched
review can report the source count directly until a decision, archive or
pending apply requires per-row checks. The portable session owns metadata,
suspension and resume transitions. The host validates credentials and cache
files, and persists a suspension even when resume reports a username mismatch.

The portable history checkpoint validates the requested page and filters
the snapshot cutoff before caching. The host moves the page to a blocking
writer. After the cache and manifest writes, only the checkpoint summary
crosses back into session mutation. A changed owner, cutoff, cache identity,
page count or cursor cannot receive the old acknowledgement. The portable
aggregation step orders the cached plays, builds source rows and review
batches, and checks snapshot identity before publication. The host can
retain the returned clustering index for later incremental updates.

## Review drafts

The page sends editable controls instead of persisted options. The host
returns those controls at save and supplies selected IDs once at acceptance.
The portable review controls identify the import, account, page and ordered
source membership using an opaque in-process scope. This checks freshness,
independently of account authorization. A save resolves mapped actionable
rows from live data and retains completed history choices. Acceptance uses
only the explicit mapped selection plus that history and rejects stale rows.

The portable draft edit validates the active account, phase and requested batch
before changing its options or name. It reports whether anything changed,
including an initial account binding. Rejected edits leave the session intact.

Draft saves acknowledge publication and emit the existing invalidation event.
Importer progress is read through the status command. Detail pages carry
only the requested review and keep the owner ID private to the Rust library
metadata check. Opening or prefetching a detail never recalculates progress.

The portable page builder places actionable rows with missing tracks first,
preserving source order within both groups. It builds shared candidate
suggestions only for those missing matches.

Rows matched to the same release search share a candidate list in memory.
Editing candidates detaches just that row. Selections and track overrides
always belong to individual rows. Each saved file is self-contained. After
journal replay, each batch can reuse its first release list for
rows whose ordered candidates and metadata are equal.

In a serialized detail page the first owner carries the full list. Later
rows sharing it carry an empty candidate array and a zero-based
`candidatesFrom` index into earlier rows on that page. The gateway resolves
the reference before filtering or sorting, including pages embedded in
acceptance receipts. Treat resolved lists as immutable.

The portable review draft classifies original page rows once. Mapped and
unmapped work, the selected album and skip or restore intent
travel as page-relative indices and an action. A host resolves indices before
sorting. Completed history selections remain in Rust. Row decisions always come from the latest page. Local controls keep
uncommitted option edits without copying the page into a second decision map.

After validating an apply, retune-app derives the next step from actionable
membership in the frozen plan. Partial acceptance stays on the batch unless
the user archives the remainder. Full acceptance advances. The desktop
returns that step only after durable enqueue or retry. Completion and
failure continue to arrive independently through importer events.

The Rust review session tracks overlapping decisions and accepts across
hosts. It drops speculative navigation and prepared replies on overlap in
either completion order. The session holds no locks across I/O, and cancellation
after dispatch leaves the turn active through the write and notification.
Enqueue and retry also retain the worker wake. Ignore Artist and Restore
invalidate again after reconciliation, which can publish a second change.

For queue decisions, `commitImportReview` checks the open request before
writing and publishes the change after the decision. The review controller
returns the saved state and reopens the queue against the caller's confirmed
revision. A missing replacement means the host should read again. Projection
failure cannot turn a successful mutation into a reason to resubmit it.
The state-only `reviewImportBatch` remains available.

The portable worker borrows the claimed plan from its saved stage through
upstream, local, mappings and decision effects. The host validates accounts,
runs effects and durably checkpoints each success before the worker proceeds.
A failed effect or checkpoint stops execution. Only a completed decision
permits removal. A retry resumes at the persisted stage.

Detail reads, acceptance and frozen-job verification use the same scoped
source lookup. It validates every requested ID and the representative
artist and album before returning rows in batch order.

The portable count projection resolves history and locked modes only for
groups displayed in review. A single row with multiple spellings still
needs those controls. A standalone row with one spelling skips both scans.

History aggregation limits batch lookups to current rows and saved history
selections that could match a requested track. It still checks the owning
batch's options, completed status and legacy album fallback. An explicit
collection conversion suppresses implicit release matches.

## Local review search

The portable `ReviewSession` owns the selected batch and its neighbors for
the current revision, sort, query and archive view. An active cursor wraps and
skips completed rows. Archive navigation stops at either end. When a filter
hides the selection, its rank still anchors movement. A filter request with a
selected page resolves neighbors from the same search membership, so the
host need not request focus separately. Navigation in both views waits for an outstanding cursor when needed and
discards superseded replies. Even an unchanged queue can replace its cursor
without recreating navigation entries. The UI can use the
returned neighbors immediately while optimistically hiding pending edits.

The portable queue view owns a read-only snapshot, ordered navigation entries
and bounded row lookups by batch ID. Pending batches with every play still
outstanding need only an ID and play count. A filter response includes the
first 64 matching display rows. Display rows allocate no buffer for the
normalized source text held in the session. Entries include counts and eligibility so
selection and progress cover offscreen results. A revision and the session and
account identities scope each lookup. Mutations still check the live session.
The snapshot caches each requested order and sends a sequence of batch IDs
when the user changes sort. The four orders use lowercase Unicode artist keys, album for artist ties,
and finally batch ID. This makes ordering deterministic across hosts and can
differ from WebKit locale collation.

`retune-app` projects a space-delimited `sourceSearch` string for each queue
entry. It includes representative labels and the titles, alternate artists,
albums and scrobble variants of pending or skipped tracks in active batches.
Completed tracks do not contribute extra titles. Matching is case and accent
insensitive. Both sides fold Greek final sigma `ς` to `σ`, so `ΟΣ`, `ος` and
`οσ` match the same source. Each whitespace-separated term can match a different field in
the same batch, but a single substring cannot cross a field boundary.
The view combines the key with editable batch names, counts, flags and failure
details. The desktop adapter accepts an optional view request on
`lastfm_import_queue`. Open and filter queries are limited to 1,024 UTF-8 bytes and 32 whitespace-separated terms.
A blocking worker holds the resident session through view publication.
It copies apply jobs under the sync lock and releases that lock before projection.
A client may supply the revision of its last confirmed navigation index
when its query and order still agree. An unchanged response keeps that
revision. For at most 64 touched batches, remove hidden and replaced IDs,
then insert replacements in ascending final rank. Each replacement carries
its filter membership and display row. Unversioned requests, missed
revisions, owner changes and structural rebuilds receive a fresh index. The resident session tracks changes
since the previous projection. Replacements and structural edits start with a
full rebuild. Unchanged batches retain their projected search text.
Resident progress counts are computed in one pass and reused across reads
and display-only edits. Changes to decisions, archive status or play totals
invalidate progress. Active apply jobs supply live exclusions independently.
Up to eight changed entries can move within existing orders by binary search.
Larger changes discard affected orders for lazy rebuilding. Queued
jobs mask entries in the index, sort, filter and direct row lookups. Previous
and current failures are reprojected with the live retry deadline.
Batch-local edits accumulate at session publication. An apply records the
page resolved from frozen membership, which can differ from the original page.
Repeat reconciliation reports changed pages during its existing membership
check, including timestamp and spelling-only changes. Album and artist actions
that span multiple batches request a full rebuild. Scrolling
requests batch IDs around the viewport. The UI keeps up to 512 labels and
discards late filter and scroll responses. Parking drops the backend view.
Queue reads never contact Spotify.

## Review decisions after regrouping

Queued plans freeze batch membership alongside the selected stable source IDs.
The final decision must match one batch with the same membership and labels.
After regrouping, a legacy plan can move only to a batch consisting exactly
of its selected rows. Legacy batch-wide effects require that exact match
even on the original page. Queue visibility, failures, retry, options
and archive effects follow that verified batch. Persisted job IDs remain
unchanged through retry so the worker resumes its checkpoint. New work
on a reused page receives a distinct worker ID. Combining batches checks
all frozen and committed rows, including split batches. A shared desktop
transition lock spans validation through publication for Combine, Accept,
Retry and each Accept All step. It precedes the persistence writer lock.

The portable preview builds match requests and unique entity totals using
a single source lookup per pass. The desktop releases its session lock
before each provider request.

The portable bulk planner skips contiguous completed or archived batches
without intermediate writes. It rechecks the account and target after
automatic matching before advancing the cursor. The portable job owner
publishes the actual index and optional job together, including skipped
targets and end of input. Preview totals exclude inactive selections.

A failed legacy partial batch with matching labels and selected rows on
its original page offers a selected-only retry. The queue explains the
reduced scope. Explicit retry clears both batch-wide flags while retaining
the worker checkpoint, so no completed provider work is replayed.

Startup retires a displaced failed final decision only when the matching
session already records all its rows as done and any requested archiving is
complete. Earlier stages, bulk jobs, ambiguous matches and account conflicts
stay queued for explicit recovery. This never resends requests or play counts.

## Ownership and invariants

`retune-app::lastfm::review` owns the portable session model, source identity,
clustering, batch lookup, deterministic candidate ranking, paginated review
queues and archive, restore, skip and ignore decisions. A stored batch
can be read directly without copying the full list. Legacy sessions can
still derive missing projections from the source rows. The resident importer
retains only numeric row offsets for paginated reads. Each lookup validates
the stable source ID against the current session. Parking drops these hints,
and all counts, matches and decisions are projected from live data.

The portable FIFO owns enqueue, claim, checkpoint, failure, retry and bulk
cursor transitions. The planner freezes selections, memberships, history
and mappings and validates final decisions. Successive accepts borrow pending
source decisions and batch options from earlier queued and running jobs.
The planner uses those overrides when selecting rows and resolving history
without copying unrelated matches. The host lends it a coherent session and job
queue, retains a residency lease through enqueue, and executes durable effects.

A host can call `retune_app::lastfm::storage::ImportStorage::new(root).load()`
on a blocking thread to recover transactions and load the full importer.
Hosts serialize writes per directory. Closed windows can opt into a verified
summary with `load_with_summary` and supply their own rate-limit type.
`retune_app::lastfm::importer` hosts the serialized runtime and Spotify calls.
The Rust service receives compact Last.fm `SourceRow` values, searches through the shared Spotify
client, persists candidates and choices in the import session, and projects an
`ImportPageView` to React. `retune-core` receives only resolved library mutations
and remains free of network, async, filesystem, Tauri, and matching concerns.

The desktop's `lastfm_import/commands.rs` is the sole Tauri and `AppState` shell. Each command
maps IPC values, resolves one importer `UseCases` bundle, makes one application
call, and adapts its result to typed events or output. The Tauri-free
`application` module adapts review, matching, incremental reconciliation and
durable apply operations to concrete Last.fm, library,
Spotify-membership, settings, cooldown, provider, and connection owners plus
narrow worker/event callbacks. Lower stages never receive `AppHandle` or
`AppState`.

The portable history driver chooses whether a persisted session resumes,
requires suspension, or stays idle. It sequences the metadata probe,
download windows, retry waits, aggregation, and progress publication. The
host retains a session lease per step, validates credentials and owns the
generation-aware request and timer effects. Progress-only events check the
live owner without projecting an unused status view.

The portable page coordinator owns up to four concurrent fetch tasks and
moves each parsed page directly into a descending checkpoint. Dropping
the coordinator aborts unfinished fetches, including the currently awaited
task. A failed fetch or checkpoint stops the window. History retry metadata
belongs to history downloads. Incremental retries and terminal errors use
the sync status path. Only a different connected account suspends an import.
Quitting or disconnecting Last.fm pauses a download at its checkpoint.

The portable import service orders history startup and sync preflight.
A concurrent sync observes status without starting another runner. The
active runner holds its claim through error publication and releases it
before producing the final view. Account checks, identity recovery,
scrobble settlement and durable reconciliation run through host operations.

The portable incremental sync planner decides whether to initialize,
pause on an account mismatch, resume a fixed window, start a padded range,
or update the poll timestamp. The host inspects only the required fields
under the sync lock and releases it before any network or filesystem work.
The planner validates descending page order before caching. After the durable
write, the host rechecks the username and the planner verifies that the
entire fixed range is unchanged before advancing the checkpoint.
The portable runner guard releases each exclusive slot on return, panic or
cancellation and then notifies the host to check for idle session parking.
The apply driver claims queued IDs, runs effects, reports completion against
the current page and checks for newly queued work after releasing its slot.
The driver passes over failed jobs and keeps working on the rest. A durable
failure can be explicitly retried during handoff. Storage errors stop the runner without a restart loop.
An idle queue skips bulk planning. Sync status writes skip identical values
only under the writer gates after recovery and version validation.

The portable job planner decides whether Accept All should stop, let the
queue drain, or plan another batch. Only the last case copies the cursor. The worker reads the job ID before claiming the frozen plan.

The Last.fm connector owns recent-track pagination policy and accepted-scrobble
receipt metadata. The importer depends on those connector models; the connector
does not depend on importer state. The application shell coordinates incremental
scheduling when authorization finishes or an account disconnects. Disconnect
retains the username-scoped import session and incremental snapshot cache; a
different authenticated username replaces that scoped state when sync resumes.

Snapshot and incremental cache IDs are one non-empty normal path component and,
when their identity inputs are available, must equal the recomputed ID. Cache
reads, writes, renames and cleanup independently
reject absolute, parent, root, empty, and symlink targets, so persisted state
cannot escape `lastfm-import-cache`. An invalid ID is recomputed without
touching the path it named. `Service` supplies the runner slots and owns the
serialized session transition; React observes progress and never starts a
parallel importer runner. Import and incremental retry waits remain owned by
that runner and select between their timer and the Last.fm service lifecycle
signal. Disconnect, reconnect, invalid-session replacement, and application
shutdown advance the lifecycle generation, wake sleepers, and prevent the old
generation from issuing another request. Closing the importer window does not
cancel checkpointed work.

After the host decodes the checkpoint and applies any structural layout,
`retune-app` refreshes cached release choices and restores absolute play
totals for the same owner and source membership. The same operation runs
at startup and when reopening a parked review. If match values change,
the host requires a full checkpoint before publishing another layout.

Sync readers share an immutable snapshot of committed state. Reconciliation
can aggregate its borrowed plays off the UI thread without retaining the sync
lock. Range reconciliation chains backlog and downloaded plays in order,
so a receipt can be consumed only once across both groups. A writer publishes
a replacement snapshot only after durable success.

The host recovers pending transactions and holds the persistence gate and
reader lease through the blocking reconciliation task. The `retune-app`
backlog reconciler checks both owners, updates parked counts, reloads when
needed and chooses between a repeat refresh, layout save and full checkpoint.
Structural changes become visible only after the save succeeds.
Applying existing mappings to the library requires a matching Last.fm user
and Spotify account on the backlog. The writer rechecks the binding and
checkpoint before staging the journal and before retiring it.

After transaction recovery, a closed importer with no queued applies can
start parked. A private, disposable summary identifies the checkpoint and
optional layout by file metadata. The portable parked review verifies the
ordered sources and recomputes matched plays from absolute backlog totals.
Exact repeats can be counted in first-appearance order without building rows.
Spelling variants or membership changes fall back to normalized aggregation.
Changed files, owners, membership or invalid summaries fall back to ordinary
hydration. Opening a review loads and validates the authoritative files.

When the importer window closes and no session lease, runner, or queued writer is
active, `retune_app::lastfm::residency` parks the large session while keeping its durable
session file and raw-page cache. Status reads use a compact cached view. Any UI
or background operation that needs session data reloads it under the serialized
persistence gate and checks its cache ID, Last.fm username, Spotify account, and
phase before borrowing sync state. Installation rechecks the parked identity. A missing or changed file returns an error and keeps
the cached owner visible; it is not treated as an absent session. Active work
and pending writes keep the session resident, and the writer tail retries
parking after it finishes. Retune drops the session outside its locks on a
blocking worker, releasing its ownership of that payload on every platform.
The allocator may keep those freed pages for reuse, so this does not guarantee a
lower process footprint or reclaim live WebView/graphics data. Retune does not
call forced allocator APIs or run a periodic garbage collector.

The matching boundary preserves these invariants:

- Spotify requests use the shared client, request gate, cooldowns, and
  install-local materialized catalog.
- Opening an already-matched batch, revisiting cached candidates, changing a
  cached choice, or adding/removing a cached collection album makes no Spotify
  request.
- Accepted mappings and explicit manual choices outrank new heuristics.
- A heuristic may select only one strongest target. Equally strong distinct
  targets remain unresolved for the user.
- More than one Last.fm source row may map to the same Spotify track. Count
merging is intentional and independent of candidate ambiguity.
- Matching never changes Spotify membership. Only explicit import acceptance
  may save an album or tracks.

Last.fm state and queue projections read the shared cooldown store's authoritative
effective deadline rather than retaining endpoint-specific retry timestamps. A
rate-limited or quota-failed queue item projects that deadline, and clears its
stale retry time when the persisted cooldown expires or is emptied; ordinary
apply failures retain their own retry metadata. Searches still use the shared
Spotify client: only a network-backed search can clear the global Development
Mode quota, while a persistent catalog hit is side-effect free.

## Source shapes

Aggregation groups spelling variants into stable source rows while retaining
their raw names, play counts, and timestamps. Review batching is a deterministic
two-pass projection. Pass one keeps the historical exact `(artist, album)`
groups. Pass two merges only groups with pairwise support: compatible artist
credits need either a fuzzy album-title match or at least two matching tracks
covering 80% of the smaller group; different credits need both fuzzy album-title
support and at least three matching tracks with the same coverage. Distinct
numbered series entries never merge, including context-marked Roman numerals.
An empty-album row joins a named cluster only when its artist and track identify
exactly one cluster; otherwise it remains in `Singles`.

The typo index connects actual one-character insertions and adjacent
transpositions, including empty-album queries against named artists. Long
words are compared directly within compatible character lengths to avoid
copying a whole title for each possible edit.

The highest-play exact group supplies the cluster's representative artist and
album label. A cluster containing more than one exact group is collection-shaped
and retains all source album labels for disclosure and album-level review
actions. Persisted legacy batches with page-scoped choices or queued apply work
keep their page identity; untouched legacy batches are rebuilt without losing
row-scoped matches or decisions. Each batch also has an optional persisted
presentation name; older batches derive their display name from the source
album or `Singles`, while combined batches start as `Custom batch`. Review then
has two shapes:

- A non-empty Last.fm album is **release-shaped**. Retune searches for an album,
  compares the source track set with each Spotify release, and may select one
  release for the batch. Review retains `Change Album…` and also offers
  `Add Album…`; choosing it switches that batch to collection matching using
  the cached release candidate, without another Spotify request. The source
  album label remains visible, but the batch thereafter uses the collection
  album controls. Each selected album independently chooses full-album library
  membership; that choice does not affect the album union used for matching.
- An empty Last.fm album is **collection-shaped** and displayed as `Singles`.
  Retune matches each source row against individual tracks. The user may build a
  set of Spotify albums whose track union constrains and improves those matches.
  A literal album actually named `Singles` remains release-shaped.

Persisted batches preserve complete source clusters without a row-count cap.
The footer totals cover the entire loaded review queue, regardless of its text
filter. Imported batches require a completed batch status and all of its source
plays accounted for as imported; ignored, skipped, and merely queued batches do
not count as imported.
Queue projections report imported and remaining play totals separately so a
cluster containing completed rows does not present its full history as new
work. Settled filter edits project in the next task. Edits less than 16 ms apart
coalesce for 12 ms. Empty optional error fields and false queue flags are
omitted from the IPC response. Applied-filter echoes never overwrite newer
text or cancel its pending update, and keystrokes do not reconcile the visible review
draft on every character. The genre field likewise owns its live draft and
flushes it on blur or Enter and before any whole-options write or Apply; page
refreshes still merge authoritative rows with the current batch draft.
The transport adapter retains one in-flight save and only the newest queued
controls and address per draft scope. It never queues page rows. Acceptance supplies the complete current options, drops superseded queued
options for that batch, and waits for an already-started write before enqueueing.
`Accept` acknowledges the durable apply job without waiting for a full
queue refresh. Its batch stays visible with frozen choices and an applying
status while queue navigation remains available. Completion refreshes that page
directly if it is still selected; queue totals reconcile separately in the
background. Late completions never replace a newer selection, and failures keep
the existing frozen-choice retry path.
`genre_values` projects only distinct genres instead of constructing unused
artist and album suggestions. The visible batch is the unit of lazy Spotify
work and review. Review actions are batch-level skip/restore and ignore
operations. There is no per-row permanent exclusion mapping in the Last.fm
importer; source rows that need attention remain selectable until they are
mapped, skipped, ignored, or accepted. Batch ignores continue to persist their
account-bound reusable mappings, while artist-wide ignores and restore actions
still sweep applicable backlog immediately.

Archiving instead persists the batch's exact source row IDs in the import
session. Archived rows leave the active queue and bulk work without creating
ignore mappings, remain available in the Archives view, and can be restored;
if a rebuilt batch gains a new row, the whole batch returns to the active queue.

`Ignore batch` preserves the album-ignore rule for the automatic batch's source
album identities. The review advances immediately while the durable save runs,
with a pending-save count. A failed save restores only that batch to the queue
and reports the error without changing the current selection. Once pending
saves settle, one background refresh reconciles the queue.

The user may combine any two or more queue batches into one custom
collection-shaped batch without a row-count cap. Bulk row actions likewise
accept the whole custom batch. A mixed-artist batch is labeled
`Various Artists`. Combining preserves row decisions, matches,
compatible batch options, and any existing collection album choices;
whole-release mode becomes the per-album choice used by collections. Custom
batch membership is persisted and retained when incremental sync rebuilds the
remaining automatic batches. Skip affects exactly the custom batch's source
rows. Album- and artist-wide ignore are unavailable because the arbitrary
grouping does not represent one source entity.

## Search and cache boundary

For manual changes, `TrackPickerSearch` and `AlbumPickerSearch` validate the
source and prepare the provider request from a session snapshot. The host
fetches candidates and passes them back to the same plan to rank results
and retain previous selections. Account checks, cooldowns and durable
commits remain host responsibilities.

Manual track and album searches return the updated detail page. The picker
keeps its place without reloading the importer state, queue and page. Search
commits recheck for frozen work after provider I/O. A picker selection also
takes the review transition lock before staging the affected batch. This
keeps a late correction from changing an accepted batch or a failed job's
frozen choices. The portable batch patch includes matches shared with other
rows in that batch. Failed or unchanged selections publish nothing.


Release matching issues one bounded Spotify album search using generated
`album:` and `artist:` fields, then obtains complete candidate track lists for
local comparison. Generated album and track searches elide parenthetical
annotations. Search results are capped at ten candidates. Track search results retain the
Spotify API's returned order, including cached responses. Retune annotates
match strength and uses it to retain the strongest candidates when a local
album union exceeds the cap, without rearranging the retained list. A search
position is not evidence for automatic selection. Previously selected candidates
absent from a new search are retained after its results.

Matching candidates persist optional-by-default `trackDurations` in seconds,
aligned with `trackUris`; the track picker and ambiguous-match dropdown render
unknown durations as a dash. Ambiguous choices also show the cached track artist
so repeated titles on compilations remain distinguishable.
Search and cached album data supply those values without extra metadata requests.
Older import candidates remain readable with an empty duration vector. Collection
album JSON retains its existing flattened `trackDurations` property.

Collection-shaped batches with no representative album do not search Spotify
automatically. A named collection cluster lazily searches its representative
artist and album once, using only rows from that exact source group to evaluate
the release rather than requiring one album to cover the entire merged cluster.
The existing bounded release gate hydrates only the strongest title tier. A sole
supported release seeds the selected album union and reranks every row in the
collection locally; absent or ambiguous results remain manual. The attempt and
hydrated candidates are persisted even when no release is selected, so revisit
does not search again. No collection path issues automatic per-track searches.

The user can still add likely albums or explicitly change a track; the selected
albums' cached track union then drives local matching. Explicit collection-album
search accepts ordinary user text as well as Spotify field syntax. Search
returns album summaries. Text queries need no local membership index. Direct
album lookups check only the returned album against exact membership. Account
checks read the current identity without copying saved tracks or albums.
A pending preview or add captures the import cache ID, batch, representative
labels and ordered source IDs. After provider I/O the host rechecks the account
and excludes source rows owned by queued, running or failed apply jobs. Opening a failed job leaves its choices visible without
launching discovery or reranking. Accept All publishes its cursor under the same
review transition lock as collection edits, before starting its worker.
`retune-app` validates that target and the returned
URI, then updates the cache, selection and ranking in one session publication.
Automatic discovery and explicit search also reject replies for replaced
batches. Remove and whole-album changes return the validated album label
with the edit, avoiding another page lookup.
Collection matching reads a per-operation snapshot through `CollectionLookup`.
Local tracks use the browse catalog's URI index after alias resolution. Exact
Spotify snapshots supply saved tracks and a lazy index of saved album tracks.
A replacement snapshot starts with an empty index. Existing readers retain
their original revision without holding either lock. Detail pages use these
same indexes for live metadata and only consult Spotify for the page account.

For durable match results, `retune_app::lastfm::mutation` validates the owner,
phase, batch membership and album restrictions against a shared snapshot.
Changed matches use a generation-bound journal with periodic compaction
when possible.
First account binding always writes a full checkpoint. Picker and lazy
matching retain residency leases after releasing their source snapshots.
After a successful overlay save the worker can publish just the changed
matches. Concurrent snapshot readers keep the previous revision. A detached task holds the writer gate through save and publication,
so a cancelled request cannot leave memory behind disk.

Queued album operations stage changes in `retune-app` against one batch,
including its matching decisions, archived flags and conversion options.
The desktop persistence gate keeps the source revision stable until publication.
A no-op skips the writer. A concurrent reader keeps the old session via
copy-on-write. Durable previews still checkpoint before publication.

The first Preview or Add obtains the complete album,
after which preview, add, remove, revisit, and reranking are local. Opening a
cached collection page never resolves `/me`. Its candidates and mappings remain
scoped to the session's Spotify account ID, so an unknown or disconnected
membership snapshot still permits local reranking; an explicitly different
account suspends the session.

`retune-app` chooses the discovery tier, requests tracks sequentially through
the host's provider callback and classifies each release once against the
source rows. The host retains search provenance and the shared request gate.

For a manual text search, the application offers up to ten read-only release
summaries once if track retrieval is still pending after 60 ms. This deadline
spans all listings. The same in-flight request continues, and the first error
still ends retrieval. A preview never changes the review or enables selection.
The picker discards it when the request settles. Automatic matching and direct
album links skip previews.

Release search hydrates track lists only for summaries in the strongest
album-title tier. Known advertised track counts are ranked by proximity to the
source-row count, but a smaller release remains eligible because multiple source
rows may collapse onto one Spotify track. At most three summaries are hydrated,
in deterministic title/count/artist/provider order. Exact artist credits precede
loose compatible credits, which precede unrelated credits. An explicit album
query may hydrate a result outside the automatic summary gate.

Search and album/track observations also enrich the shared materialized Spotify
catalog. Exact search result identities persist there without expiry, scoped by
immutable Spotify account ID, so the same generated query can resolve locally
across import sessions, app restarts, and disconnect/reconnect cycles. The import
session separately persists the hydrated candidates and explicit choices needed
to resume the workflow. The catalog is machine-local and discardable; accepted
Last.fm mappings are portable profile data.

After a visible batch resolves, React requests one lookahead batch in the active
sort order. Retune does not match the entire queue eagerly. Accept All is the
explicit bulk exception and prepares remaining batches sequentially before its
counted confirmation.

## Title normalization and track selection

Catalog comparison is case- and diacritic-insensitive. Punctuation is ignored
for compact equality. Near-title comparison removes parenthetical annotations,
tokenizes alphanumeric words, and then considers bidirectional token
containment. It also tolerates one inserted or missing character or one adjacent
transposition in a token of at least five characters.

When mapping a source title within one selected release, Retune evaluates the
most specific evidence first:

1. compact normalized title equality;
2. normalized token-sequence equality after parenthetical removal;
3. one unique target whose compact title begins with the source title;
4. one unique bidirectional contained-token or tolerated-typo target.
5. for release-shaped rows only, retry after removing a dash-delimited trailing
   source artist or source album that exactly matches the batch metadata;
6. one unique best target sharing at least two tokens longer than three
   characters and at least half the meaningful tokens of the shorter title.
   Collection matching applies this final fallback across the selected album
   union and leaves equally strong distinct tracks ambiguous.

This ordering prevents a broad match from hiding a more specific edition. For
example, `Raise Your Banner (feat. Anders Fridén) [Single Edit]` selects
`Raise Your Banner - Single Edit` before the base `Raise Your Banner` track.
If the strongest stage still produces multiple distinct targets, the row stays
unresolved. Spotify qualifiers remain intact: repeated titles such as `Main
Theme (From "Jurassic Park")` and `Main Theme (From "Schindler's List")` tie
instead of collapsing to `Main Theme`.

Spotify album tracks include duration and Retune caches it for collection album
previews. Last.fm recent-play history does not supply source duration, so
duration is not a historical-import match signal unless a future cached source
provides it; Retune does not issue per-track metadata calls solely to obtain it.

Artist credit supports ranking but does not veto a release-shaped match.
Soundtracks, classical releases, featured performers, and compilations are
frequently credited differently across Last.fm and Spotify.

## Release matching

Each album candidate is classified from source-to-track coverage:

- **Best match**: every source row maps one-to-one and the source and Spotify
  track counts agree.
- **Superset**: every source row maps and the Spotify release has additional
  tracks.
- **Same songs**: at least half of the source rows map.
- **Unclassified**: insufficient track-set evidence.

Automatic selection considers only title-compatible classified candidates with
non-empty track lists. A candidate is supported when either every source row
maps one-to-one, or at least 80% of source rows map and those distinct targets
cover at least 80% of the Spotify release.

Supported candidates are ranked first by the number of source rows they match,
then by the fewest Spotify tracks. Retune automatically selects the sole
candidate with the strongest coverage and tightest scope. Thus an edition that
matches every source row wins over one that misses a row, and an 11-track
release wins over a 13-track release when both cover the same source rows.
Distinct releases tied on both measures still require a choice. Cached named
collection candidates are reevaluated locally under the same rule; explicitly
removing the selected album disables automatic reselection for that batch.
Release dates do not break remaining ties because Spotify describes that value
as the album's first release date, not a reliable edition or remaster date.

Selecting a release remaps every compatible source row against that release.
Rows not supported by its track set remain visible for individual review. Cached
unselected candidates are reclassified on load, so improvements to deterministic
matching apply without another Spotify request.

Release whole-album options are effective only while an album URI is selected;
stored settings cannot enable them for standalone track matches or an unselected
release. The checkbox and its keyboard shortcut follow the same eligibility.
Option edits update the UI immediately and save in order without locking review
or queue navigation. Acceptance drains earlier option writes before submitting
the current options. Background refreshes reconcile queue totals and count merges
without disabling review controls or replacing newer local option choices.

Manual album and track searches also accept canonical Spotify URIs,
`spotify://` links, and `https://open.spotify.com` share links. A pasted link
resolves that exact entity through the materialized catalog/shared client rather
than running text search. Explicitly choosing an exact album link may keep
unmatched source rows for individual review; it does not manufacture mappings.
The track picker first offers tracks already cached for the selected release or
selected collection album set, then offers global Spotify search as a fallback.
Choosing a cached track makes no Spotify request; Rust verifies that its URI
belongs to a currently selected album before persisting the mapping.
One explicitly chosen track candidate may be applied to multiple source rows in
the same review batch; each row keeps its own source identity and contributes to
the normal target-wide count merge. Choosing a track also shares its cached
candidate with unresolved, actionable rows in that batch. One distinct exact
normalized title-and-artist target is selected automatically; ties stay
unresolved. Existing mappings, manual choices, completed rows, and ignored rows
are preserved. Compatible weaker candidates are projected as suggestions and
require an explicit choice; those suggestions are not persisted into the
automatic candidate pool. Reopening or reranking a batch preserves this behavior
without Spotify requests. The same target-wide count merge includes the newly
resolved variants.

## Collection matching

During an edit, `retune-app` expands the selected album union once. Every
source row uses the same prepared titles and artists. All selected tracks
contribute to ambiguity before the ten-candidate display limit. Baseline
metadata wins URI collisions and retained choices keep provider order.


After assembling the detail rows and collection coverage, the host calls
`retune-app` to project picker hints once. A suggestion indexes the row's
candidate array. Ambiguous choices reference the cached album and track
positions and carry projected coverage and a recommendation flag. These
positions belong to the current page response only. The client sorts rows
for display and submits stable source IDs and Spotify URIs for validation.

The page also says how sure each row's match is and whether its release is a
strong match, so every host gives the same advice. A release is strong when it
is the best match or a superset, its artist is the same apart from case and
punctuation, and every row has a different track of that release. A track that
was only guessed rules it out. For a superset the page counts the extra
Spotify tracks. This is advice for the reader. It never accepts anything.


The selected collection albums form a deduplicated union of Spotify track URIs.
Accepted mappings and manual choices win first. Remaining rows prefer exact
normalized titles over near titles. Within the same title tier, existing Retune
or exact saved-Spotify membership and matching artist text improve rank but do
not override a stronger title.

A unique exact candidate can be selected automatically. A unique same-artist
near candidate belonging to the selected album union or existing library is a
visible suggestion, not an automatic decision. Multiple strongest target URIs
remain ambiguous and are shown with album labels. The UI may recommend an album
only when its projected matched and unique coverage strictly outranks the other
choices.

Rows that skipped automatic Spotify search still receive local match state from
the selected album union, so a unique exact album-track match does not require a
manual picker choice.

Switching a release-shaped batch into collection matching is an explicit,
idempotent persisted mutation. It seeds the selected release into the cached
album set, clears only the release-level selected URI and persisted
whole-album option, and reranks through the same collection matcher. Accepted
mappings and explicit track choices are retained. The actual non-empty source
album is used for every subsequent collection command, so adding or removing
albums and revisiting the page remain scoped to that batch. Empty-album
collection batches and untouched release-shaped batches keep their existing
behavior.

Adding or removing an album reranks unresolved automatic rows locally while
preserving accepted mappings and explicit manual choices. Coverage summaries
are derived from the selected union, not from all search results. A separate
pressed `Add to library` state selects any subset of that union for full-album
membership and defaults on for albums already in the library.

The review UI groups already-selected library track matches by their Spotify
album as automatic contributors. These groups are informational: only albums
the user explicitly adds belong to the selected album union and can be removed
from the match set.

## Confidence, required work, and count merges

`Exact`, `Likely`, and `Low` describe evidence for the projected target; they do
not themselves change membership or play counts. An actionable row is
`Unmapped` when it has no supported Spotify track URI. Unmapped rows
are stably partitioned above mapped rows without changing persisted source
order.

Several source rows may intentionally resolve to one Spotify URI—for example,
plain, featured-artist, and tag variants of one recording. The target-wide
Sum/Use highest/Zero mode determines the historical count. The chosen default is
reused for unlocked targets across import sessions; accepting a target freezes
its mode. Completed source rows from other batches participate when they map to
the same target.

In the `ImportPageView` projection, `fuzzyGroups` remains scoped to the
current batch and carries only stable source IDs already present in `rows`, so
source details cross IPC once. `resolvedCounts` is the authoritative target-wide
result including eligible completed rows, resolved with the selected count mode.
Count projection determines collection shape once
per batch per request, reusing that result across completed source rows; it does
not rebuild the full review queue for every historical row. The review UI collapses contributing rows into one entry per target and review
state, with an expanded count flow. Its selection and track-picker actions
address all represented source IDs. Unmerge reveals original
rows for individual editing without changing mappings or count policy; this
display choice lasts for the current batch. Raw names already aggregated into
one source identity remain disclosure-only.

## Existing library metadata in review

Every application-level review page response adds live `libraryMatches` for the
selected tracks and albums from local library records and the account-scoped
membership snapshot. This projection performs no Spotify requests or writes and
is not persisted in matching candidates. Track and album membership are separate:
local tracks remain recognizable even when they are not individually saved;
known saved-album membership is authoritative, with complete local album contents
as the fallback when membership is unknown, consistent with the album browser.

The Spotify side of review displays existing library genres, play counts, and
ratings independently of Last.fm history and proposed import options. Track
ratings include album inheritance. Album plays are the total for its known local
tracks; an album rating is shown only when those tracks identify one local album.
Missing metadata stays absent rather than presenting an invented zero or rating.

A matched album's known genre prefills the import Genre. Multiple selected albums
must each have one known genre and agree before Retune suggests it; mixed genres
and the `Uncategorized` sentinel do not prefill. Saved non-empty import genres win,
and typing or clearing the field protects that draft from subsequent page
refreshes. A suggested genre is only applied through the normal explicit import
or options action. Ratings are displayed without preselecting an import rating.

### Queue snapshot lifetime

Each materialized list owns one revision, label cache and cursor through a
weak-key association. Active, archived, filtered and optimistic views inherit
their source snapshot. A new revision reuses unchanged navigation records at
the same rank. A record never references a previous label cache. Row reads
use the list they were rendered from, including during a concurrent refresh.

### Review notifications

A host may identify the calling editor with `Services::review_editor` for
collection and matching commands. Only a successful page replacement emits
`ImportDetailReturned` to an identified caller. The adapter sends the batch
number to that editor and a general invalidation to other windows. The editor
still updates queue totals and state and can skip the detail read if the batch
is still selected. Missing pages and anonymous callers use `ImportChanged`.
Editor identifiers are ephemeral routing hints and confer no authority.

### Resuming a review draft

A host can include transient `edits` in `getImportBatch`. The application checks
the projected account and batch scope before carrying controls and explicit
picks across a refresh. It keeps a typed genre, allows an untouched suggestion
to change, and clears whole-album intent when the album disappears. Stable
source IDs resolve to actionable row indices in gesture order. An explicit
empty selection stays empty. Without a selection the mapped rows are the
default. These inputs never write options or change what another editor sees.
Accept still validates the frozen choices against current data.

## Acceptance and reusable mappings

`Accept` freezes all mapped, actionable source rows into an account- and
session-bound archive apply plan. Source-row checkboxes are read-only mapped /
unmapped indicators; legacy inclusion choices do not gate unfinished mapped
rows. Completed rows never reapply, and
suggestions or ambiguous candidates require a mapping before acceptance.
Source-row selection is only for bulk mapping. The button enables as soon as
any actionable row is mapped and advances after the archive is acknowledged;
unmapped leftovers remain available for later review. The action does not
create ignore rules or mappings for leftovers. Full-album membership remains an
independent explicit option; it does not mark unmapped source history imported.
The existing persisted `selectedTrackIds` field records history participation
for completed rows and the mapped set for unfinished rows. Review derives the
latter from current mappings, while retaining completed membership so accepting
later leftovers preserves prior target-wide count contributions. Release
whole-album mode saves one album URI. A collection plan saves every pressed
album in full plus distinct resolved track URIs not covered by those albums;
unpressed albums still participate in matching. Counts-only mode performs no
Spotify membership write. The asynchronous
Rust worker then applies remote membership, local materialization and history,
metadata, reusable mappings, and review decisions in checkpointed order.

Accepted track mappings and permanent album/artist ignore decisions are reused
by incremental Last.fm reconciliation so later external-device scrobbles can be
applied without repeating review. Skip is temporary. Unmapped
rows do not silently create a mapping or import historical plays.

## Change checklist

When matching behavior changes:

1. Change the deterministic rule at its Rust owning boundary.
2. Add a focused regression using the smallest real-world shape that proves the
   decision and its ambiguity boundary.
3. Verify cached revisits do not add Spotify requests.
4. Update this document when precedence, thresholds, persistence, or API usage
   changes.
5. Exercise the affected importer journey in the installed desktop app.

### Cached detail reads

`retune-app` validates the visible batch and classifies matching work on borrowed
rows. Desktop keeps a residency lease across account checks and projects the
current page only when returning it. After acquiring the shared matching
lock, desktop asks `retune-app` to recheck visibility, frozen jobs and
matches against the latest revision. Only rows needed for the search
leave the session. No session lock spans provider work. Lookahead and Accept
All use the prepare-only intent. They run matching and report invalidations
without projecting or transferring a page. A subsequent open reads current
queue position, review controls and library metadata.

On Accept a host can send the active queue revision, sort, query and localized
state words in `next`. Before enqueue, `retune-app` checks the resident owner,
batch identity and cached cursor under nonblocking locks. On a match, an
advancing receipt includes that revision, the accepted page ID and the next
display row, even outside the loaded window. A null next row ends this search.
A missing advance hint leaves navigation to the host. Explicit neighbor keys
remain supported. After durable enqueue the receipt carries the authoritative
review step and optionally a fresh projection of the neighbor. The ready-only
projection in `retune-app` excludes search, seeding and collection reranking.
Desktop verifies both owners against an exact membership snapshot, skips
busy locks and gives the optional read five milliseconds. A blocking worker
projects from shared snapshots outside the session and sync locks. A missing
page never changes the result of an enqueue. React verifies the destination
against the projected queue and falls back to normal navigation on a miss.

### Incremental plays

`retune-app::lastfm::reconciliation` consumes accepted local receipts once each,
using a timestamp index. At shared timestamps, corrected and submitted
names refer to the same ledger entry. The earliest remaining match wins.
Reconciliation honors ignores, resolves exact track mappings before album mappings, adds each
remaining mapped play, and groups unresolved events for review. A pass
reuses mapping outcomes for up to 4,096 exact artist, album and title
spellings. Receipt matching always precedes this lookup for each play.
Only mapped targets consult the catalog URI index. The completed range
reader validates pages against the captured sync
snapshot, filters the padded interval and sorts on a blocking worker.
Downloaded ranges also check archived identities on an index miss. A mapping
sweep is limited to the visible catalog. The application transaction module
coordinates both paths and journal recovery under one reconciliation lock.
The portable downloader owns incremental page checkpoints. Desktop supplies
account identities, transport, storage and notifications.

The full player polls connected Last.fm accounts on the first shared 30-second
maintenance boundary at least five minutes after the last poll. The catalog,
playlist shadows and importer share a clock phase. Each worker waits independently
so slow I/O cannot stall another worker or accumulate missed polls. A new checkpoint
starts at activation, then new windows end ten minutes behind wall time to allow
for submissions timestamped at playback start. Older offline submissions that
arrive after their window closes can still be missed. Saved ranges retain their
original boundaries. Error 33 pauses polling until manual retry or restart.
Mapped plays publish library revisions directly. An unchanged unresolved
projection preserves review state, including archived and custom batches.

When the ordered incremental source identities and original artist, album and
track labels stay identical, repeat plays update totals, dates and variants
in place. Automatic collections use the same representative selection as full
clustering. Custom labels stay intact. Changed titles, additions, removals and
incomplete batch membership still rebuild the review. A portable layout plan
copies only clustering inputs, retained keys and batches needed for custom
pages, names or choices. The host builds and saves it off the async runtime
before updating the resident session under the persistence gate. The desktop service keeps
one in-memory candidate graph in `retune-app` with an 8 MiB payload budget.
Matching artist, album and ordered track labels allow reuse of candidate
edges and pairwise merge decisions. Albumless artist queries are streamed
one at a time. Only compatible links fit for reuse count toward the budget.
Overflow drops the whole cache and leaves the current clustering intact. Up to four changed groups
can be reindexed with their possible partners. Larger changes or a cold cache
build the complete index. Both paths run the same deterministic named merge. Singles attachments
are reusable only with identical group labels, named membership and ordered
Singles titles. Changed named tracks invalidate their cluster and all other
candidates of any affected Singles artist, in processing order. Both paths
preserve custom pages and presentation names.

Initial history aggregation seeds the graph while constructing review batches.
The host publishes it after the review commits.
The host reads a disposable clustering snapshot on the first structural
reconciliation only. Startup, repeats and unchanged polls do not read it.
An 8 MiB file limit, checksum over the format version, exact owner, snapshot
identity and payload, and validation of graph indices guard reuse. The
algorithm version must change when matching or clustering semantics change.
The file includes source labels, so desktop writes it atomically with private
permissions. Missing, stale or damaged data falls back to normal clustering.
A failed cache write never invalidates a committed review.
Track changes within one release reuse the previous disk snapshot. A change
to a second group or the set of group labels refreshes it.

The desktop shares a speculative advance for Ignore and Archive. Pending
overlays never become a confirmed patch base. A rejected write drops its
overlay even if recovery also fails. A lone reply can replace the confirmed
queue only while the view and base still match. Overlapping decisions
reopen once after the final acknowledgment and never replay a write.
An Accept acknowledgment uses the latest saved rows and live pending IDs
for its destination. This also covers an earlier Archive or Ignore that
settles before Accept, even if React has yet to render that change.

### Waiting for importer work

The importer owns the lifetime of review turns, downloads, syncs, retries and
apply handoffs. Each holds a counted lease through completion or cancellation.
`import_finished` subscribes to that count and waits for 150 ms of continuous
quiet, including jobs that begin and end between observations. The wait is
for worker completion. It does not replace the durability gates or exit flush.

The `current` queue request shares the sidebar's eligibility, search, ordering,
cursor and cooldown projection. It returns the queue revision, a cursor
and at most one selected item.
It omits index, matches and patch arrays, including on a cold read. Moving
between rows alone preserves the sidebar revision. The request can also be
used as the validated follow-up view on a coordinated review decision.
