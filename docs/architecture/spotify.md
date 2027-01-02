# Spotify integration

`retune-spotify` owns authentication, Web API transport, retry policy,
normalization, and the install-local Spotify music catalog. The desktop
provider composes it into sync, search, follows, library membership and
playback activation. `retune_app::playlist_remote` owns playlist validation,
Web API requests through the shared client, and cache reconciliation.
`playlist_lifecycle` sequences edits and sync, checks the Spotify session before publication, and signals changes after durable saves. Failed reads after writes invalidate the cache until sync. Album adds require complete ordered track lists and consume just the URIs. An owned save emits the change notification even after caller cancellation. Remote edits hold a shared session lease across requests. Library and playlist commits have separate write gates and can progress concurrently. Account replacement and invalidation require exclusive session access. Recovery requires a complete listing, and undecodable successful mutation responses require reconciliation. The shared client reports failures after a successful batch as ambiguous for the overall edit so the application can reconcile without replaying earlier batches. Recovery retains same-account local shadows.
`playlist_shadow` controls discovery timeouts, account visibility, refresh eligibility and partial failure handling. The desktop implements `ShadowReader` with librespot and forwards progress to the requesting window.

`retune_app::playlists::PlaylistSession` publishes immutable cache generations.
Uncertain writes block fresh reads until a confirmed publication. Recovery can
still inspect the local candidate. The application serializes mutations and coordinates restore through
`playlist_state::PlaylistStore`. The desktop supplies filesystem I/O. Sync pins the cache and indexes IDs once per refresh. Sidebar moves validate the complete permutation before applying it in place.
`retune_app::playlist_view` projects playlist membership and ordered rows,
supplements catalog metadata, and offers a preview callback for large lists.
Row tokens include process-local identities for both the playlist owner and
the library catalog. Replacing either invalidates a token even when the
revision counters coincide. The projected rows borrow text from both snapshots. The desktop serializes
the preview and final rows on the projection worker while both are pinned.
Only the encoded replies cross the desktop channel or command boundary.

## Authentication and tokens

Web API authentication uses Authorization Code with PKCE (S256), a loopback
redirect, state validation, and a bounded callback wait. Its grant covers the
library, playlist, and follow scopes needed by sync and browsing; `streaming` is
not a Web API requirement.

A version that asks for more scopes leaves older grants connected.
`ConnectionState::needs_reauth` then means that `missing_scopes` is not empty,
not that the connection is broken: whatever the granted scopes cover, such as
library sync, still works. The desktop notice names the features that need the
new permission and stays hidden while a sync runs. Retroamp keeps its Spotify
tab open and offers to connect again in place of the followed artists.

Built-in playback has a separate OAuth flow. Connecting an account starts it
right after the Web API grant, while the library syncs, unless a connected
device plays. A refusal keeps the account connected. The flow uses the current librespot
`SessionConfig` client ID, requests only `streaming`, and returns through the
same loopback listener at `/login`. The one-time access token is used to create
and verify a reusable librespot AP credential through login5, then only the
reusable credential is stored alongside the Web API token state. Web-token
refresh preserves it. A playback rejection clears only that credential; an
explicit Spotify disconnect clears the whole token record.

A successful Web API profile check retains the verified public profile ID in
the playback-credential slot even before built-in playback is authorized. A
playback rejection clears the reusable secret but retains that ID. Playback
authorization compares librespot's canonical username with this cached ID, so
renewing built-in playback does not depend on Web API quota availability. A new
Web OAuth grant clears both values and must reach `/me` once before this cached
path is available.

There is one shared `SpotifyClient`. Access-token refresh is coalesced behind a
refresh lock; a request that receives 401 refreshes once and retries once. The
public `client` facade keeps transport, request policy, wire models, and endpoint
implementations in separate source modules behind that single client and its
existing `Transport` seam.

`TokenStore` remains a synchronous boundary because native credential and file
stores may block. The client's asynchronous token loads and compare-and-replace
operations run on Tokio's blocking pool, so Web API requests and playback
commands do not hold the async executor during credential I/O.

PKCE code exchange and refresh share the configured low-level HTTP transport and
one form builder/response parser, but remain outside the Web API request gate,
cooldown, and request counts. The
shared token store commits backing-file and cache transitions under one
lifecycle lock. A refresh replaces tokens only while the access token it used
and the complete token record remain current. A same-grant playback-credential
change is preserved before refresh commits; disconnect or a replacement OAuth
grant wins over an old response. Playback authorization never carries its
credential across a failed token comparison. Refresh preserves the existing
refresh token when Spotify omits a new one. This follows
Spotify's [current refresh-token contract][spotify-refresh]. Token persistence
is described in [Persistence](persistence.md).

## Request discipline

All Web API requests pass through the client's shared request gate. The gate
serializes the wait and send boundary so concurrent callers cannot release a
thundering herd when a cooldown expires.

Rate-limit behavior distinguishes two conditions:

- Transient 429: honor `Retry-After`, share the deadline, and retry at most three
  times. A client waits at most five minutes; longer waits return to the app.
- Quota exhaustion (`error.reason == "QUOTA_EXCEEDED"`): return a typed quota
  error immediately and do not blindly retry. Preserve a supplied deadline, but
  never invent one.

Only GET requests retry transient 5xx responses, after one and three seconds.
Lazy HTTP client initialization failures occur before dispatch, so a failed
initialization leaves the remote playlist unchanged. Once dispatched,
PUT, POST, and DELETE transport failures or 5xx responses are typed as
`AmbiguousMutation`: the remote write may have succeeded, so callers reconcile
authoritative membership or playlist state before deciding whether to retry.
HTTP failures, rate limits, quota exhaustion, and ambiguous writes remain typed
through provider and importer boundaries; display text is never parsed into
policy.

The transport rejects response bodies above 8 MiB for Web API calls and 64 KiB
for OAuth token calls, including chunked bodies and error responses. It uses a
10-second connect timeout and a 30-second whole-request timeout. OAuth exchange
and refresh also enforce that 30-second bound at the shared token-request
boundary, including injected transports; the loopback callback separately
bounds accept and accepted-socket reads.

Content actions persist supplied `Retry-After` deadlines in the same cooldown
store so asynchronous import failures can show a local reset time and countdown.
That concrete store owns only `cooldowns.json`; content actions and importer
flows do not receive the unrelated artist-genre cache store. It serializes a
candidate cooldown map, atomically saves it, and only then publishes the live
retry policy, so a failed write cannot change in-process request decisions.

The `retune-app` membership session owns saved-album and saved-track writes,
the serialized async gate, published snapshot and failure reconciliation.
The desktop supplies the `spotify-library.json` store and restore policy. A
blocking worker retains the gate and any account guard through persistence.
The action layer supplies a local track or album edit after provider success.
For exact membership,
remote success is persisted there before the local materialized library is
committed. Ordinary callers use operations that acquire the gate internally.
The Last.fm apply path passes an owner-issued guard so its account recheck and
membership write remain one serialized critical section.
Membership serialization, atomic replacement, and fsync run on the blocking
pool; the owned gate publishes memory only after that write and survives caller
cancellation. Full sync similarly carries its session revision and library
transaction ownership through the blocking library commit.

The provider records request counts and typed cooldowns by endpoint family; persisted
cooldowns prevent relaunch from immediately repeating a blocked request.

Spotify library sync is scheduled automatically every 24 hours after each
completed or partial sync attempt; a connected fatal attempt persists the same
24-hour fallback before surfacing its error. The next scheduled deadline is
persisted in `settings.json` as a private field and is not part of the settings
view or patch contract. A known persisted cooldown is authoritative over that
daily deadline: a non-empty active cooldown replaces the saved next-sync
timestamp, an empty cooldown leaves the daily value in place, and an expired
timestamp is removed. Disconnect and sign-out do not clear either value. Startup
and the bottom status bar use the same effective deadline, and automatic resume
uses that exact deadline without additional jitter. The footer refreshes elapsed
and remaining times at minute transitions while visible and catches up when
shown again. This display timer has no role in scheduling sync.
Automatic startup and resume failures publish the payload-free `spotifySyncError`
main event, while a manual sync command returns its local actionable error copy.
When no sync is due, startup only refreshes playlists, or nothing at all when it
takes over from another frontend, which has just done so. If the refresh fails,
that is logged and the cached playlists stay in place without an error banner.

The shared client remembers the deadline Spotify supplied with a refusal, per
endpoint family and in memory only, and forgets it on the next success. Every
sync starts with `/me`, so while `/me` is refused the bottom bar disables Sync
now, shows when it becomes available, and no sync error is raised. A failed sync
retries at that deadline; a refused startup playlist refresh does not move the
scheduled sync. This refusal is not written to the cooldown store, whose quota
record would also stop artist browsing.

The shared cooldown store keeps one global Development Mode quota record under
`__global_quota__` plus transient records by endpoint family; legacy per-endpoint
quota records coalesce to the latest global deadline on load. Every cooldown
surface reads the effective persisted deadline. A successful network-backed search
clears only the global quota record; a persistent catalog hit does not. Transient
endpoint-family rate limits remain until their own deadline. The desktop exposes a
small `SpotifySyncStatus` snapshot and `spotify-sync-status-changed` invalidation
event. The event carries no status payload; the UI fetches the snapshot after an
invalidation so status reads use one authoritative path without duplicating
policy.

## Spotify browsing

`retune_app::spotify_browse` projects search results and album and artist pages.
The desktop pins the latest library and membership snapshots after provider I/O.
No catalog lock is held while rows are assembled. Search, artist and album requests check
the provider revision before projecting a response. Only a network search can
clear the quota cooldown. The application checks and records artist release
cooldowns through a host store and accepts a local deadline formatter. Desktop
cooldown reads and writes on these paths run on the blocking pool.

`SpotifySession` keeps what it already loaded for the 32 most recently opened
artists, in memory only. Loaded releases are reused for an hour and follow state
for five minutes. Asking for a release page that is already loaded returns every
loaded page, so a view that comes back shows them all. A new session revision
drops everything, so accounts never share entries. Overlapping reads share one
request, failures are not remembered, and library membership is marked on every
read. Reuse comes before the cooldown check, so loaded releases still open while
Spotify refuses requests.

The list of followed artists has its own entry in the session, also for five
minutes, and following or unfollowing drops it before the write is sent. Reads
wait for the write, so a cancelled one cannot leave the old list behind.
Consecutive identical artist intents share a write while the first is in
flight in the same session revision. Artist intents and membership edits
have independent admission slots.
A confirmed unfollow patches the fresh list without extending its expiry.
A new follow needs a reload when the list lacks the artist. The browser
loads every page, 50 artists each, because Spotify's order is not by name. Pages
that repeat, or that promise more without a cursor, fail the read instead of
passing for a complete list. An account that connected without the follow
permissions gets a request to connect again and sends nothing.

Follow state has its own command. The artist page opens without it, and a failed
lookup affects only the Follow button. Frontends ask for it after the artist,
because the request gate sends one request at a time. There is no speculative
loading: it would spend quota on pages nobody opened.

## Explicit library changes

`retune_app::spotify_actions` sequences saves, history preservation, remote
removals and local reconciliation. The desktop supplies the membership store,
typed cooldown errors, playback exclusion and window events. Bulk saves watch the
provider revision while waiting for membership and fetching metadata. Before
writing they claim a nonblocking session read lease or abort on replacement.
Album edits and track removals also wait for membership before claiming their
lease. Queuing a credential writer cancels outstanding preparations even if
a sync is already waiting for membership. Importers that already
own the membership gate call the same locked save paths. The gate travels with
each blocking publication so cancelling a caller cannot expose a partial write.

## Sync and caching

The desktop starts the application service and translates progress into window
events. The application coalesces concurrent runs and owns a single retry timer.
Timer replacement and admission share one gate so an obsolete timer cannot
clear its replacement. The desktop owns membership presentation, artist cooldown
outcomes and Spotify navigation commands.

Saved tracks, albums, shows, episodes, and audiobooks are fetched sequentially.
The provider normalizes each batch and reports progress while collecting the snapshot. Progress events carry section and count data only. Track metadata stays with the provider until finalization. Core upsert preserves local overlay edits and merges `added_at`
using the earliest credible value. Spotify may return
alternate track URIs for the same album slot. The application collapses matches with
the same artist, album, disc, track, title, duration, and release date during
sync and explicit album adds, preserving the existing overlay record. This
fallback cannot depend on `linked_from`, which Spotify no longer returns in
Development Mode track responses.

`retune_app::spotify_sync` owns membership records, account reconciliation,
progress aggregation and candidate construction. Membership reconciliation walks ordered maps together and applies only edits made during the fetch. `SpotifySyncApplication` pins a baseline, checks the account and session,
runs the provider, validates account identity independently of partial or exact membership, rebases concurrent edits and coordinates durable publication.
The desktop supplies the provider, clock, Last.fm migration callback, event
sink and file adapters. Membership snapshots share immutable saved-album records, including their
track URI lists. Changing an album date detaches only that record.
Published state is read-only. After a durable edit, the writer updates an
unshared snapshot in place. With outstanding readers it detaches outside
the publication lock. Track edits preserve the album index, while album
edits and account replacements discard it. Sync prepares the recovery snapshot on a blocking worker and reuses the publication for identical membership or just its index for track-only changes. Each album generation lazily indexes album and track positions. Get Info, merge
previews, removed tracks and Last.fm reuse the same index. Hash collisions
are checked against the full URI. Album names retain map order and duplicate
occurrences within one album count once. Partial snapshots can display known
sources while Last.fm still requires exact membership.
The persisted formats are unchanged.
`MediaProvider` exposes one complete snapshot run. The provider owns sequential
section progress and explicitly finalizes buffered music after the section loop;
section order and the last section kind are not finalization signals.

After fetching finishes, a blocking worker owns the transaction guards while rebasing membership and building the candidate against the latest library. A
partial-but-valid snapshot commits its collected tracks and may resume later; a terminal provider or persistence error discards
the working library. Successful complete or partial runs commit exact Spotify
membership, the candidate library, and sync bookkeeping as one journaled
logical transaction. Startup rolls an interrupted transaction forward before
loading ordinary state. Runtime owns all three mutation gates through durable
completion and publishes their live snapshots only after every file is
coherent. A committed library change schedules Library invalidation before
later progress reporting or playlist work can fail.

Playlist rows and incomplete Spotify search results resolve merged URI aliases
against the active library. Album pages only expose active track IDs and ratings, including when matching an alternate release. An exact Spotify saved-track check still uses the
provider URI, so saving one edition never claims another is saved.

The shell records exact music membership in the account-scoped
`spotify-library.json` state: individually saved track URIs and saved album
records (including their membership time and materialized track URIs). A
complete `/me/tracks` plus `/me/albums` sync replaces those membership sets, even
when podcasts or audiobooks did not finish. If either music section stops early,
the last complete state stays. An item Retune cannot read is left out and logged;
it does not make the sync partial or stop an album action.
Sync never deletes library tracks, including music no longer saved in Spotify.
Only removing a track or album in Retune does. Local removal decisions suppress re-materialization
even while Spotify continues to supply the source recording. Persistent merge
aliases and explicitly retained targets take precedence over inferred metadata matches. Local aliases never rewrite Spotify membership. Missing album dates use the same resolved recordings as sync, including matches first discovered in that batch.
Missing or incomplete exact state keeps the legacy local-presence fallback for
search UI membership flags. Get Info instead distinguishes known positives from
unknown membership and lists saved albums separately.

Explicit individual-track removal requires exact membership. It unsaves only
the requested track URI through the existing shared `DELETE /me/library`
operation. The local record is durably retained before the remote write so a
later sync cannot discard its history if local finalization fails. After
membership is durable, the local record moves to Removed
tracks if no saved source still references it; otherwise it stays visible and
is disabled for sequential playback. Merged aliases count as references.
An album-only track has no individual unsave action in the Library dialog;
the user may disable playback there without removing an album. Retrying an
already-unsaved track reconciles local state without another remote write.
Album removal retains its existing unknown-membership behavior. See Spotify's
[Remove Items from Library contract](https://developer.spotify.com/documentation/web-api/reference/remove-library-items).

One async membership gate serializes complete sync snapshots with explicit
album/track saves and removals, preventing a stale snapshot or concurrent
command from overwriting a completed Spotify write. Replacing the Web API OAuth
token first resets persisted membership to unknown before replacement tokens
enter the shared token store, then exposes the new connection and queries
`/me`, so state from a previous account is never projected under new
credentials. A new Web OAuth grant also clears reusable playback credentials;
the user must explicitly authorize built-in playback for that account. Playback
authorization holds the same gate while comparing librespot's canonical
username with the connected Web API user ID previously verified by `/me`, and
refuses to persist a credential minted for a different account. Legacy grants
without that cached ID fall back to `/me` once.

The current profile's immutable `account_id` is preferred for account binding
when Spotify supplies it; profile `id` is the compatibility identity when it is
absent. The optional `product` field is descriptive only and never gates
eligibility. Granted OAuth scopes are persisted and compared with the endpoint
requirements; missing required scopes produce typed reconnect policy, while a
legacy grant with no recorded scopes remains readable but is not assumed
complete.

Every paged endpoint follows nested `next` links until the advertised collection
is complete. Album and playlist content is complete only after all nested track
pages decode; skipped malformed items make exact reconciliation partial and
preserve prior unmatched membership rather than proving absence.

Search album and track rows expose their respective exact membership as
`inLibrary` when known. Album-page DTOs keep `savedAlbum` separate from
`contentComplete`, expose album `addedAt`, and mark each track
`savedIndividually`; album rating eligibility follows content completeness,
not saved-album membership. Local track IDs remain available for rating and
playback even when an individual Spotify membership is absent.

Album pages select artwork at least 640 pixels wide, falling back to the largest
available image, for both the header and the shared artwork lightbox. The page
reuses Spotify's supplied image URLs and dimensions; opening the lightbox makes
no extra Web API request. Search rows retain their smaller thumbnails.

Artist genres use an in-memory and persistent cache. Uncached artist lookups are
paced and capped per sync. New entries remain dirty in the long-lived store and
flush once after each sync on blocking work; partial or failed syncs keep accepted
entries, and a failed write remains dirty for the next flush. Artist discography initially requests albums and
singles ten at a time; the UI explicitly loads later pages, preserves earlier
pages, and deduplicates requests. Full sync alone composes the independent
`cooldowns.json` and `artist-genres.json` filesystem owners.

Artist pages expose Follow or Following only after the saved-state check
succeeds. A failed check makes the page unavailable with an explicit Retry;
late retries cannot replace a newer artist. Optional artist enrichment for
track normalization is supplied by cached artist genres during explicit track and
album actions. Uncached optional genres are left for the normal library sync, so
saving or removing content never waits for one artist request per track. Sync
retains its deduplicated, paced artist enrichment.

The shared client also owns a versioned `SpotifyCatalog` keyed by artist ID and
album/track URI. It stores exact search result identity by normalized request
query and immutable Spotify account ID; result pages contain entity keys and
pagination facts rather than duplicate payloads. Full artist, album, and track reads consult only complete
catalog records before token loading, request gating, and request counting;
incomplete records fetch normally and then accrete.
Overlapping track artwork lookups on one client share one track request by ID.
Complete catalog hits borrow the album images and copy only the selected URL.
The app selects an unchanged Spotify URL for each requested width. Only the
existing catalog survives completion, so a failed fetch can be retried. Search, saved-library,
artist-album, album, track, and playlist-track responses write observations
through the same client. Summary observations fill gaps, full observations
replace fields they supply, and a complete ordered album-track list replaces
partial membership atomically. Optional collections distinguish unknown from
known-empty. Retired local-hint and observed-URI JSON keys are ignored and have
no runtime catalog fields. The desktop
persists this cache as `spotify-catalog.json` with atomic replacement. The
catalog snapshot shares sorted pages of up to 128 entries. An observation
during a flush copies the page directory and only the affected leaves.
The serialized maps remain flat and sorted regardless of insertion order.
The player flushes
dirty generations every 30 seconds and at exit, and quarantines corrupt or
unknown versions. It is machine-local, excluded from backup, and has no TTL.
Disconnect and OAuth grant replacement retain it. A successful `/me` response
selects the search namespace for that immutable account ID, so changing accounts
cannot reuse the other account's market-dependent results and switching back can
reuse the earlier namespace. Entity metadata remains shared across namespaces.
Catalog generations advance only when an observation changes stored facts, and a
clean flush checks the generation before cloning or writing the catalog.
Startup constructs the client with an empty catalog and hydrates the persisted
snapshot on blocking work. Hydration and flush share one gate; the loaded value
installs only while the initial generation is untouched, so a concurrent client
observation wins instead of being overwritten. Successful installation
invalidates the Library projection, while load failure is surfaced by the shell.

## Search contract

Spotify search keeps one combined `artist,album,track` request and sends an
explicit offset with a limit of 10. This is the Development Mode maximum; the
client rejects query text above 4 KiB and offsets above Spotify's current 1,000
maximum before transport or catalog mutation. Before loading tokens or entering
the request gate, the client returns an exact account-scoped search hit from the
persistent catalog. Successful result identities, including empty pages, have no
expiry and survive app restarts and disconnects. The UI paginates later offsets
through the same `SpotifyClient` request gate, as
required by Spotify's [current search contract][spotify-search] and [migration
guidance][spotify-search-migration]. The desktop response exposes each result
group as `items`, `total`, and `nextOffset`. Type-restricted searches may omit
the other result groups; the shared client deserializes omitted groups as empty
pages so provider mapping remains uniform.

Each search keeps the first row per artist ID or album/track URI. A response
advances only groups whose next provider offset matches the request, including
siblings that share the cursor. Duplicates count toward the provider offset.
Native clients use `SpotifySearch` in retune-app. Desktop folds responses into
immutable groups and shares the native session's search-pages.json test cases.
Album and track rows carry exact membership flags from the local Spotify state
when available, otherwise the legacy local-presence fallback, so the explicit
Add action can render its current state without changing Spotify playback
behavior. Successful membership mutations are retained as search-level URI
overrides while navigating into album or artist pages, so returning to cached
results cannot restore stale action state.
Visible counts are transient UI state: All starts at five per group and a
filtered group starts at ten. Query changes discard results. Filter changes reset
visible counts but retain rows for the same query. A failed later page leaves
existing rows visible and can be retried for that group.

Last.fm source download and aggregation do not use Spotify or its account
gate. Opening a visible review batch lazily matches it through this same shared
client/request gate with official `album:`/`artist:` field filters and a limit
of 10, then fetches candidate tracks for set-overlap classification. Explicit
collection-album search passes the user's free-text or field-filter query through
the same provider and request gate; a search makes one album request and the
first Preview or direct Add fetches one album, while cached preview, add,
remove, and revisit operations make no request. An importer-wide async
lock serializes duplicate batch matches; cached revisits make no
matching/search request. After the visible batch resolves, React starts one
lookahead request for the next batch in the active sort order through that same
command and lock; it does not prefetch beyond that batch. A cached
Spotify-derived page is exposed without contacting Spotify unless a different
account is known to be connected. The first
successful match binds the session to Spotify `/me`; its final ownership check
and durable match mutation stay under the shared membership gate, and a later
identity mismatch suspends Spotify-derived work. Accept All is the explicit
sequential bulk exception: it sequentially prepares every remaining batch,
reports global unique album/track URI counts, and only then permits
confirmation and application. Review batches are stable persisted pages that
preserve complete source clusters, so matching, fuzzy disclosures, and command
source-ID validation never widen to an adjacent batch.

## Writes and playlists

Overlay metadata never writes to Spotify. Explicit content actions may save or
remove library items, follow/unfollow artists, and create or mutate playlists.
Album save/remove actions send only the album URI to the generic library
endpoint; track save/remove actions send only track URIs. Album actions still
materialize album tracks locally, while membership state remains independent.
Any operation containing a local-file URI fails before an HTTP request.
Bulk library writes accept any number of URIs and send
them in order-preserving groups of 40, matching Spotify's current
[save][spotify-save-library] and [remove][spotify-remove-library] limits. The
desktop track-add command additionally rejects malformed/non-track URIs before
reading managed state or creating provider/event effects.

Explicit track saves reuse validated display metadata from the native playlist
cache, including caches loaded after a restart. Existing library identities are
indexed once per action. Playlist page requests include track/disc numbers and
album release dates and populate complete track catalog records; metadata version
2 causes older owned-playlist caches to refresh at the next playlist sync.
Only tracks absent from these caches require individual Web API track reads.
The removed Development Mode multi-track endpoint is not used. Metadata reuse
does not imply saved membership: explicit saves still use the shared membership
owner and its batched writes, atomic persistence, and overlay preservation.

Each playlist snapshot shares an immutable, exact-length slice of Spotify
metadata with edit candidates. Refreshing one playlist replaces its slice
without copying the metadata for every other playlist. The on-disk format
remains an array of records. When the ordered URI list exactly matches
metadata, including duplicate occurrences, both views share the same slice.
Reordering moves only positions, leaving prior snapshots and metadata intact.
On reload, a differently ordered list of the same length can reuse metadata
when every URI resolves. Missing or incomplete metadata keeps explicit URIs.
The cache always serializes both arrays, regardless of in-memory storage.

Spotify is canonical for owned-playlist content. Reordering uses snapshot IDs to
detect concurrent changes, then reloads stale state. Ordinary Web API sync only
requests contents for owned or collaborative playlists. Other playlists can be
explicitly **shadowed** using the separately authorized librespot metadata path;
shadows never write to the source playlist.

`retune_app::shadow_playlists::Reader` opens a short-lived metadata-only session using the
shared token store's verified playback credentials. It creates no audio player
and shuts down even on cancellation. Discovery pages the account's saved
rootlist, including saved Discover Weekly and Release Radar playlists omitted
by the public API. It does not discover unsaved recommendations. A discovery
candidate carries its account ID, which is rechecked before shadowing.

A shadow stores complete ordered track URIs, display metadata, the source
revision, account, last successful/attempted refresh times, and last error in
`playlists.json`. Existing files default to no shadow. PlaylistState's existing
atomic commit gate owns these writes; a Spotify session revision check rejects
results after disconnect or account changes. Web API sync preserves same-account
shadows even when omitted upstream and cannot overwrite their native revision
or counts. List/track commands hide or reject shadows from another account.

The full player checks on playback authorization and on the first shared 30-second
maintenance boundary at least 15 minutes after each check completes. It parks while disconnected and skips provider work when
nothing is due. The window still checks when opening a shadow. Snapshots
become due after six hours, with 15-minute backoff after failure; a manual
Refresh bypasses that age check. Shadow fetches run one at a time under their
own gate. Preflight waits for an in-flight mutation, borrows a shared snapshot
and releases the mutation gate before provider work. Only publication needs a
writable copy of the current playlist records. Each result is then applied to the latest cache, skipping shadows removed
meanwhile. Complete metadata is required before replacement.
Partial/truncated lists, unsupported non-track items, and metadata failures keep
the last successful snapshot and report an error. Metadata for unchanged track
URIs is reused. Missing unique tracks are fetched sequentially in batches of 50
through librespot’s existing extended-metadata client, with response identity and
completeness checked before committing. Playlist order and repeated tracks are
retained. Command-scoped IPC channels report resolved playlist entries to the
initiating view; completion is shown only after the atomic save. Failures never
replace the previous snapshot with partial results. Refresh never changes the playback controller's current queue.
`Stop shadowing` removes only Retune's cached copy; it does not unfollow Spotify.
Shadows appear under **Shadowed playlists**, with a ◐ hint and a read-only status
showing their last successful refresh. All content mutation guards remain in
force because shadows are never owned playlists.

List and track reads share the published immutable cache. A track read checks
shadow ownership and projects rows from the same snapshot, without copying
unrelated playlists or holding the cache lock across the credential lookup.

The desktop gateway keeps up to eight recent row sets (25,000 rows total)
per window. Each open still asks Rust to validate the playlist ID, cache
authority and shadow account. Only a matching playlist generation, library
metadata revision and stats revision permit a null rows reply. An empty array
replaces old rows. Revisions are process-local and never persisted.

On a row miss the gateway can offer its complete browse source revision and
stats cursor. Rust checks both against the library snapshot and returns IDs
for matching source rows that need no Spotify supplements. The gateway
resolves them against the exact immutable snapshot offered before IPC,
preserving duplicates and order even across concurrent browse changes.
Other library rows retain their full playlist projection. Tracks outside the
library use an eight-field Spotify tuple. The gateway restores the default
library fields for those tracks, including a null ID and no rating.

For large sidebar opens (4,096 tracks or more), the gateway can request
a 64-row preview. Rust emits it during the same authorized projection,
then returns the complete list even if preview delivery fails. The preview
reserves the playlist height and remains inert while loading. Sorting,
playback, mutations, totals and the recent playlist cache require complete
rows. Late previews cannot replace a completed or superseded request.

An open playlist keeps its rows, selection and context menu while a newer
revision loads. Reloaded rows move them by URI and occurrence. Reordering and
removal stay disabled until that revision arrives, because they send positions.
A row that plays a local file also carries `playlistUri`, the Spotify item used
when adding it to another playlist.

One concrete `PlaylistState` owns the current cache, its filesystem store, and
one global async mutation gate. The gate spans the latest cache snapshot,
remote operation, atomic save, memory swap, and change event for every mutation
and sync. Mutations therefore commit in gate order, and a failed save leaves
the in-memory cache unchanged. Backup restore uses the same owner through a
narrow restore guard while preserving the multi-component lock order.
An owned save completion retains that gate through persistence and publication
after command cancellation. If a command is cancelled while a remote mutation's
outcome is still unresolved, its operation guard marks the cache
non-authoritative so a later mutation must refresh it first.

Playlist failures remain typed through reconnect policy. A 403 while the
stored grant is missing required scopes becomes `ReconnectRequired`; every
other failure retains its original Spotify error. The shell renders the
reconnect hint and notifies once by matching that variant, never by comparing
response or display text.

The Last.fm importer reuses this shared client only for visible-batch matching
and explicit content acceptance. Automatic release matching uses the official
`album:`/`artist:` field filters with a limit of 10, then fetches candidate album
tracks for overlap classification; track rematching uses a direct `track:`
search. Import album acceptance calls the same reusable album operation as the
main UI and sends one album URI. Import track acceptance calls the reusable
track operation and sends only selected track URIs. The generic
`PUT /me/library` path is used; deprecated timestamped track-save endpoints are
not used.

## Contract changes

Spotify endpoints, scopes, quotas, and eligibility rules are external contracts.
Before changing them, verify current official Spotify documentation and cover
the transport policy with fake-response tests. Do not bypass the shared client
for a one-off endpoint.

## Compatibility/research record — 2026-08-11

This is an upstream compatibility change, not a correction to Retune's Web API
OAuth flow. Retune previously passed its developer-app access token directly to
a librespot session presenting Spotify's built-in client identity. That shortcut
was less idiomatic than persisting the reusable AP credential, but it worked on
2026-08-08. On 2026-08-10 login5
started returning `FaultyRequest(INVALID_CREDENTIALS)` while the same account
could still sync, browse, and search through the Web API. Music Assistant
reported the same ecosystem-wide [incident][ma-incident] and shipped [its fix][ma-fix]
that day:
Spotify now rejects a playback credential minted under an application's own
client ID when librespot presents Spotify's built-in client identity.

No corresponding Spotify announcement was found. The conclusion therefore
rests on Retune's logs, the independent Music Assistant incident and fix, and
the current librespot 0.8 authentication path. The remedy is to authorize
playback separately with librespot's current `SessionConfig` client ID, verify
the resulting reusable credential through login5, and retain Web API tokens
unchanged. This flow was also checked against Spotify's current [PKCE][spotify-pkce],
[scope][spotify-scopes], and [loopback redirect][spotify-redirect] guidance.
Login5 is an undocumented private protocol; its [librespot authentication
history][librespot-auth] is evidence, not an official contract. This boundary must be verified
again if Spotify or librespot changes it; do not collapse playback authorization
back into the Web API grant. No librespot version or fork change is required.

[spotify-pkce]: https://developer.spotify.com/documentation/web-api/tutorials/code-pkce-flow
[spotify-refresh]: https://developer.spotify.com/documentation/web-api/tutorials/refreshing-tokens
[spotify-scopes]: https://developer.spotify.com/documentation/web-api/concepts/scopes
[spotify-redirect]: https://developer.spotify.com/documentation/web-api/concepts/redirect_uri
[ma-incident]: https://github.com/music-assistant/support/issues/6043
[ma-fix]: https://github.com/music-assistant/server/pull/5568
[librespot-auth]: https://github.com/librespot-org/librespot/pull/1309
[spotify-search]: https://developer.spotify.com/documentation/web-api/reference/search
[spotify-search-migration]: https://developer.spotify.com/documentation/web-api/tutorials/february-2026-migration-guide
[spotify-save-library]: https://developer.spotify.com/documentation/web-api/reference/save-library-items
[spotify-remove-library]: https://developer.spotify.com/documentation/web-api/reference/remove-library-items

Native artist pages use `SpotifyReleases` to serialize reads, retry a failed
offset and count saved releases once per URI. The host holds one artwork task
and one data task per open page. A new album read supersedes the previous
response handler without cancelling shared provider work.

`SpotifyTracks` borrows search or album rows in display order. Add and Save
target one URI. Play materializes the queue at the chosen index. Only album
details expose individual save status, so a search hit already in the library
cannot be used to remove an individual save.

### Overlapping browse reads

Each Spotify session coordinates overlapping search pages by authorization
revision, trimmed query and offset, and albums by revision and Spotify ID.
The first caller reads provider data and handles search quota success. Each
caller rechecks the revision and projects its own current library membership.
Completed requests and errors leave the table. Cancellation lets a remaining
waiter initialize the read, and the last cancellation removes the entry.
Artist pages keep their existing per-artist coordination.

Native hosts keep one `SpotifyHistory` per window. Only a successful current
search returns to the results root and moves its text to the front of the
eight distinct recent queries. Reopening that first entry reuses the existing
rows. Opening a detail, returning home, going back or disconnecting retires
a pending search. This deliberately scopes navigation independently of the
shared provider reads. Desktop retains an immutable copy of the route at playback launch and
uses the Rust transition to interpret it. Later navigation invalidates pending
route replies. The playing URI targets only the restored album or result row.

Retroamp stores the per-page rows, artwork and response tasks in the native
history. Selecting the current search restores its text and selection without
a read. Switching to a followed artist starts a new detail path. The desktop
and Retroamp both use the same session read coordination through Services.

The stateless `resolveSpotifyRoute` request uses the same history transitions
for open, Back and playback-origin restore. A window can keep multiple saved
paths without sharing a mutable cursor with other windows. The request carries
route entries and the query. No search rows, artwork or playback queue cross
this boundary, and route resolution performs no provider reads.

Restoring Spotify playback reuses the launch search snapshot instead of
starting the debounced first-page request. The snapshot survives navigation
within that view. A query edit, source or scope change, direct destination,
playlist selection or disconnect clears the restoration so new results can
replace the launch rows. The route is resolved only on navigation or reveal.
Starting playback still captures its path locally.

### Spotify route limits

The shared route resolver allows 4 KiB per query, up to 128 detail entries
including the new entry for Open, and 512 UTF-8 bytes per identifier, URI
or highlight.
The desktop dispatches this command asynchronously.

Interactive track saves check the active catalog and archived identities before
looking at playlists. They borrow an existing browse URI index when warm and
scan without building a catalog-wide set when cold. Batch scratch space scales
with the request. Only missing URIs go to playlist metadata lookup, which stops at the last
required hit before taking the membership gate. Preparation rechecks the
catalog under the gate to handle concurrent changes. Provider
writes, membership persistence and local restoration still use the original
requested identities.

### Interactive membership writes

Each Spotify session shares the outcome of consecutive identical single-track
or album edits while the first is in flight. The key includes the provider
revision, direction and any supplied album metadata. A different interactive
edit or a bulk request breaks the chain. The existing membership gate still
serializes the work, including against importer writes. Only the leader runs
the commit, playback cleanup and change notification. Waiters receive the same
IDs or error. Losing the leader interrupts waiters without replaying a write
that might already have reached Spotify. No completed result is cached.

Retroamp retains one GPUI reply task per pending URI across page changes.
Disconnect drops those callbacks independently of the service work.

Desktop search keeps pending URIs and their requested directions above the
query-specific results, artist releases and album controls. Query changes
reset the confirmed overrides while pending operations retain their labels. Desktop
and Retroamp apply the reactive browse rules below. A read in progress checks all edits that
completed during the read and requests at most one follow-up for those edits.
Back and reopen retain the pending state. A failed edit rolls back just
that URI without refreshing the page.

### Position edits

Desktop requires the generation from the playlist queue for reorder and remove.
A missing handle reloads the rows without replaying the edit.
After preceding mutations settle, the lifecycle checks that generation,
ownership and item coverage before copying the playlist cache or starting a
remote write. Even a change elsewhere in the playlist cache may invalidate a
generation. Reject stale positions and reload instead of retrying them.

### Account changes

Connection snapshots carry a process-local `sessionRevision`. A new revision
retires artist caches immediately and fences replies from previous sessions,
including connected-to-connected replacements. Desktop and Retroamp discard
pending browser callbacks and navigation on replacement. The revision never
identifies an account and must not be persisted.

### Reactive browse views

Single-track, album and artist writes publish `SpotifyChanged` once from the
Rust leader. Consumers filter by session revision. Track changes carry the
exact provider URI, saved flag, active or removed local ID and enabled flag.
When the displayed local ID survives, update enabled state on that ID and
individual membership only on the exact URI. A new or lost identity needs a
fresh projection, as does saving or removing the displayed album. Keep
`LibraryChanged` for catalog consumers and bulk saves. After a missed event,
read a fresh snapshot. A view notification failure never retries a write.

A preparation revision can be retired before credential persistence. The public
revision advances on committed grant replacement, sign-out or client ID
reconfiguration. Each publishes the updated connection to existing views. Connection
reads share the commit gate with credential writers. The worker performing
the token write retains exclusive access through publication. Disconnect
retires any interim artist entries again when the credential clear commits.
