# Last.fm interaction audit

Audited 2026-09-05 against `bdfc933`, using executable source and controlled tests. Repository documentation was not used as evidence of behavior. This is an audit; production behavior is unchanged.

Follow-up: [type-ahead performance audit](typeahead-performance-audit.md) measures autocomplete, filtering, search admission, and keyboard prefix navigation across both windows.

The frustration has a concrete cause: ordinary importer edits use a **save, then refresh, then re-enable** interaction model. The backend additionally performs full-session cloning and durable writes before acknowledging tiny edits. A background apply queue already exists, but it shares locks with foreground reads and edits, so putting work in that queue does not isolate the UI from it.

I would adopt your proposed contract for review metadata: acknowledge accepted intent in memory, keep unrelated controls usable, and persist asynchronously. The current implementation does not meet a 5 ms acknowledgement budget. A queue alone will not fix it if its admission path still clones the session, waits for Spotify, or saves to disk.

## Evidence and limits

At the audited revision, three opt-in tests mounted the real React importer with deferred IPC promises. They demonstrate actual control state and calls, not browser frame times:

1. Clicking Include immediately changes the checkbox, but disables queue navigation until **both** `lastfm_import_options` and the subsequent queue refresh finish. Pressing Space on the source row submits another options request while those mouse controls are disabled.
2. Exclusion updates before acknowledgement and keeps Undo enabled. Queue navigation remains disabled while the request is pending.
3. A collection preview's invalidation event invokes `lastfm_import_state`, `lastfm_import_queue`, and `lastfm_import_page`, even though the preview command itself returns the updated page.

The current notification tests cover the optimized path. A preview returned to the active editor now skips the duplicate page read. Notifications from another editor still trigger a full refresh.

An opt-in Rust benchmark calls the real service and filesystem stores in an optimized release build. Each fixture has three source rows per release, one album candidate per row, three tracks per candidate, and no queued jobs or network. Medians of three successive measurements on this Mac:

| Session | Compact JSON | Full snapshot clone | Build one page | Queue page, up to 1,000 batches | Change one genre and save | Repeat identical options |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 100 batches / 300 rows | 0.26 MB | 0.23 ms | 0.14 ms | 0.27 ms | 5.88 ms | 0.58 ms |
| 1,000 batches / 3,000 rows | 2.61 MB | 2.57 ms | 1.39 ms | 3.17 ms | 16.64 ms | 5.81 ms |
| 5,000 batches / 15,000 rows | 13.24 MB | 12.94 ms | 6.14 ms | 4.10 ms | 63.57 ms | 28.72 ms |

These are **service timings**, excluding Tauri serialization, frontend work, use-case account checks, lock contention, and refresh fanout. They are not measurements of your live import or predictions of its precise latency. Candidate-rich sessions can be much larger. The no-op still pays for clones and equality checks but skips disk persistence. The changed-options timing includes serialization and the atomic file save, not just physical disk time.

The existing `aborted_import_session_save_finishes_disk_and_memory_publication` test also exercises a held filesystem save: the in-memory state remains old until the write is released. This confirms the persistence-before-publication contract in executable code.

No live account was mutated. No browser profiler trace, real IPC p95, or measured before/after improvement is claimed. The user's estimated 40–50% frequency was not measured; the audit confirms widespread blocking pathways, not that percentage.

## Shared costs behind the action matrix

The matrix uses the following names to avoid repeating the same long chain in every row.

**Account gate.** `ensure_import_readable` clones the session; for Spotify-owned review it validates identity through `current_spotify_binding_is_current` and `current_account_binding`. Those routes acquire the Spotify membership mutex and take further snapshots. Exact cached membership avoids `/me`; incomplete membership can require an awaited identity request. Most mutations acquire the same mutex and hold it through their save. See [read validation](../crates/retune-app/src/lastfm/importer.rs), functions `ensure_import_readable` and `current_spotify_binding_is_current`, and [collection.rs](../crates/retune-app/src/lastfm/importer/collection.rs), `current_account_binding` and its callers.

**Session save.** `Service::mutate_session` acquires the persistence gate, recovers any pending transaction, deep-clones the old session, clones it again for mutation, compares the full result, and clones the changed session for the blocking save task. Only after that task succeeds does it replace the in-memory session and return. The store serializes compact JSON and calls `atomic_write`, which writes, `sync_all`s, and replaces the file. File I/O is correctly off the async runtime, but the caller still waits. See [service.rs](../crates/retune-app/src/lastfm/importer/service.rs), `mutate_session`, and [store.rs](../crates/retune-app/src/lastfm/storage/store.rs), `ImportSessionStore::save`; [durable_file.rs](../crates/retune-app/src/durable_file.rs), `atomic_write_inner`.

**Review transaction.** Exclude/undo, skip/restore, ignore, and count-mode changes go through `mutate_review_state`. It clones session and mappings, writes a recovery transaction containing both, writes the session, writes mappings, clears the transaction, then publishes memory. This is stronger durability than a simple edit acknowledgement. Even a change that leaves mappings unchanged uses the transaction path if the session changed. Ignore actions can additionally reconcile the incremental backlog, clone the library, write a reconciliation journal, and rebuild review data. See `mutate_review_state`, `review_action`, `set_count_mode`, and `sweep_backlog_with_mappings` in [service.rs](../crates/retune-app/src/lastfm/importer/service.rs).

**Full refresh.** Frontend `refresh()` concurrently requests state and **all queue pages**, then requests the selected page. Queue pages are fetched sequentially in chunks of 1,000; a changed total can trigger one full retry. Every queue command passes read validation again. Each service queue page scans session rows and reconstructs batch metadata. `refreshQueueOnly()` still reloads state and the entire queue, but skips the selected page. See [LastFmImporter.tsx](../apps/desktop/src/LastFmImporter.tsx), `loadImportQueue`, `refresh`, and `refreshQueueOnly`.

**Page load.** `Service::page` is a computed projection, not an indexed record read: it holds the session mutex, obtains sync state, filters/clones batch data, scans source rows, computes required matches/count information, clones candidate payloads for rows, and constructs state/collection views. The public page command adds account validation and lazy matching. Cached collection pages still rerank, enter the session mutation path, and rebuild the page; an unchanged result skips the disk write, but not all cloning/comparison/computation. See [service.rs](../crates/retune-app/src/lastfm/importer/service.rs), `page`, and [coordinator.rs](../crates/retune-app/src/lastfm/importer/coordinator.rs), `lazy_match_page`.

**Busy scope.** The review pane has a `busy` flag and tells the root about page mutations. This disables queue navigation, sorting, bulk queue selection, and many review controls. It is not a blocked JavaScript event loop: typing in the queue filter, some focus movement, help, and certain dialog controls can still work. Root-only busy operations do not consistently disable the review pane. This uneven scope matters for correctness as well as perceived speed.

## Frontend action → backend work

Mouse and native keyboard activation share a handler unless a separate shortcut is identified below. “Local” means no importer IPC caused directly by that gesture; rerenders may still occur.

### Entry, download, and account controls

| Input / action | Path and work before completion | UI behavior and assessment |
| --- | --- | --- |
| Main status link, Preferences Import / Resume | `open_lastfm_importer` shows/focuses an existing window or builds a new webview. A new importer installs event listeners, loads appearance, performs a full refresh, loads genre suggestions when review mounts, and starts one-page lookahead. | Main app does not acquire a global busy state. Existing-window reuse is good. Initial review readiness still depends on the full refresh/page path. |
| Setup: content/history checkboxes | Update `pendingDefaults` locally; invalid “neither” intent is prevented locally. | Good: no per-click save. Persist only on Start. |
| Start / Resume / Retry download | `start_lastfm_import` → `UseCases::start`: reads account/settings and prepares/persists the session, then starts background `run_import`; frontend awaits command and full refresh. Downloading fetches historical pages, persists progress/raw cache, aggregates, and emits changes. | Good: does not await the entire historical import. Admission still waits for preparation/durability. The download button is busy until refresh completes; download phases intentionally show progress instead of review. |
| Preferences: Sync Last.fm plays | Main `syncLastfm()` calls `sync_lastfm_plays` without globally disabling the app. `UseCases::sync` settles pending import work and awaits the incremental run, including fetching/reconciliation and persistence. | Good frontend scope: only the sync action reflects `syncing`. Backend command returns at completion, unlike historical Start; its promise being long-lived does not itself freeze React. Could return an accepted-running state immediately for a consistent command contract. |
| Preferences: Connect / Finish | `connect_lastfm` obtains and saves a pending token before opening the browser. Finish exchanges the token, performs account transition/credential persistence, activates connection. | Only account action buttons use `lastfmBusy`; preferences navigation stays usable. Network is intrinsic to finishing authorization. This is not the main review bottleneck. |
| Preferences: Disconnect | `disconnect_lastfm` awaits account/credential cleanup and associated local state work. | Localized account busy indicator. Keep account correctness separate from relaxed review-draft durability. |
| Preferences: scrobbling checkbox, Cancel, Save | Checkbox is local draft; Cancel discards draft; preferences Save uses existing settings save path. | No importer session mutation per checkbox toggle. |
| Powered by Last.fm link, keyboard link activation | External-destination gateway opens the browser. | No importer recomputation. |
| Window close / reopen; resize; appearance events | Native window lifecycle; mounted effects unsubscribe on teardown. Reopening creates a fresh UI snapshot if the webview was destroyed. | Background import/apply lives in the app rather than the review component. Closing a window is distinct from quitting the app. Native window persistence was not performance-profiled here. |

Entry references: [App.tsx](../apps/desktop/src/App.tsx), `openLastfmImporter`/`syncLastfm`; [dialogViews.tsx](../apps/desktop/src/dialogViews.tsx), `Preferences`; [commands.rs](../apps/desktop/src-tauri/src/lastfm_import/commands.rs), Start/Sync/Open wrappers; [application.rs](../crates/retune-app/src/lastfm/importer/application.rs), `start`/`sync`; [lastfm.rs](../apps/desktop/src-tauri/src/lastfm.rs), account methods; [lib.rs](../apps/desktop/src-tauri/src/lib.rs), `finish_lastfm`/`disconnect_lastfm`.

### Queue navigation and selection

| Input / action | Path and work | UI behavior and assessment |
| --- | --- | --- |
| Filter typing, paste, clear | Local `filterImportQueue` over loaded queue; updates visible list/page position. | Good: no search IPC on each keystroke. Still scans the full loaded queue; large-queue frame cost is unmeasured. Filter remains enabled during mutations. |
| Sort: plays, artist, batch size, last played | Local `sortImportQueue`; changing the next candidate can trigger the lookahead effect. | No save command. Sorting is disabled by interaction busy even though the sort itself is local. |
| Queue checkbox; Select all filtered; deselect | Local set of batch IDs. | Good: no persistence. Controls are disabled during interaction busy. |
| Queue click or Enter | `openQueueItem` clears old page, starts `lastfm_import_page`, installs only the latest response. Cached path pays page-load costs; cold path waits for matching/search and save. | Queue remains navigable during a page load. Good latest-response protection. Mapping pane waits for data; local source rows could be shown before matching finishes. |
| Previous / Next batch | Computes target locally, then same page command. | Buttons are disabled during review busy. No separate lightweight cached navigation endpoint. |
| Queue ↑/↓, focus, Tab/Shift+Tab | Local highlight, focus, scroll, and pane navigation. Enter is what opens the highlighted batch. | Good: arrowing does not fetch every highlighted batch. Native disabled queue buttons limit access during mutations. |
| Queue S: skip/resume highlighted batch | Review transaction through `lastfm_import_review`, then `refreshQueueOnly`. | Busy through durable save and entire-queue refresh. Better than also reloading the selected page; still excessive for changing one queue item. |
| Combine selected | `lastfm_import_combine_batches` validates IDs and compatibility, combines rows/options/candidates, reranks a resulting collection, session save, returns page; frontend also reloads queue. | Whole interaction remains busy. Real batch computation is required, but selection/queue admission can be immediate with job progress. |
| Scroll queue | Virtual list renders visible rows plus overscan; passive scroll listener schedules state through `requestAnimationFrame`. | Good: bounded DOM for queue, ResizeObserver/listener cleanup exists. Virtualization does not eliminate full-queue fetching/filtering/sorting. |
| Automatic next-page lookahead | Same `lastfm_import_page` endpoint, at most one remembered transition; returned page is discarded, warming backend matches/cache. | Useful existing optimization. No foreground priority: cold lookahead can occupy the shared matching lock, delaying a different batch the user opens. No cancellation of superseded backend work. |

Queue references: [LastFmImporter.tsx](../apps/desktop/src/LastFmImporter.tsx), `VirtualQueue`, `openQueueItem`, `skipQueueItem`, `combineSelectedBatches`, next/previous handlers, lookahead effect; [lastfmImportState.ts](../apps/desktop/src/lastfmImportState.ts), filtering/sorting/navigation/generation helpers; [application.rs](../crates/retune-app/src/lastfm/importer/application.rs), `combine_batches`; [review.rs](../crates/retune-app/src/lastfm/importer/review.rs), `combine_review_batches`.

### Review choices, metadata, exclusion, and acceptance

| Input / action | Path and backend work | UI behavior and bottleneck |
| --- | --- | --- |
| Include source checkbox / Space on source row | `persist(..., true)` → `lastfm_import_options` → account gate, validation/batch lookup, session save → full refresh. | Checkbox is optimistic; unrelated controls stay disabled through save **and refresh**. Confirmed by mounted test. No network is logically necessary for the edit with valid cached ownership. |
| Whole-album checkbox / Space on release header | Same full-options save and refresh, with local eligibility checks and backend whole-album validation. | Same excessive busy scope. Collection header Space explains per-album selection rather than invoking whole-release behavior. |
| Import content / include historical counts | Local intent validation; same options save plus full refresh. | Local checks are good. Full-session persistence and refresh for one boolean are wasteful. |
| Rating selector, including clearing | `persist(..., false)` → options save. | Local rating updates immediately; page and queue still disabled until save. Good: no explicit full refresh from this handler, and own mutation event is suppressed. |
| Genre typing / autocomplete / blur | Typing and choice are local draft; blur calls `persistGenre`, submitting the **entire** options object without awaiting in the UI. | Good immediate editing, but backend still performs full session save. No mutation-event suppression, so saved genre can provoke full refresh. An unchanged blur still pays no-op clone/equality cost. Whole-options requests need ordered/coalesced handling if overlapping edits become generally allowed. |
| Show Spotify search terms | Optimistic root flag → `lastfm_import_search_terms` → account gate, session save, state response. Own event may trigger full refresh. | A display preference disables queue/sort/bulk controls and rewrites import state. It should be local UI state or a deferred preference save. Root busy does not consistently lock the existing review pane. |
| Show/hide count merge details | Local expanded-target set. | Good: no backend call. |
| Count strategy: Sum / Use highest / Zero | `lastfm_import_count_mode` → account gate, scan locked targets, change session-wide default for unlocked merges and reusable mapping default, review transaction → full refresh. | Wider semantic change is intentional in code/UI, but acknowledgement waits for all persistence and refresh. It is not merely a row-local count toggle. |
| Click source background; Shift/Cmd/Ctrl-click; Select all rows; Clear selection | Local row-selection set/anchor only. | Good: transient selection is not persisted. Blocked during review busy. |
| Exclude glyph / X; Undo glyph / X; Reject selected | Immediate exclusion projection with `flushSync`, local queue counts, ID coalescing; next animation frame + timer flushes serial `lastfm_import_review` requests → review transaction. | Best existing mutation interaction. More excludes/undo can be queued while save is pending. Queue navigation and unrelated edits are still disabled; excluding the final row advances only after acknowledgement. No full queue reload on normal success; errors reconcile via refresh. |
| Skip/Resume Album or Batch button / S on mapping | `toggleAlbumSkip` → review transaction → full refresh → optional advance. | Busy for save and refresh. Queue S already demonstrates a narrower refresh alternative. |
| Ignore album / Ignore artist | Review transaction updates decisions and reusable ignored identities; may run backlog reconciliation and more persistence → full refresh and advance. | Potentially much more work than a skip. Should be an acknowledged background operation with visible scope/progress. Custom batches correctly disallow these broad ignore actions. |
| Accept Changes | Local selected/missing-match validation; `lastfm_import_apply` validates account, snapshots session/sync, constructs effective session and frozen apply plan, durably enqueues it; starts worker; frontend full refresh. | **Already queued**, so command does not await its own Spotify apply. But admission clones/builds/persists before ack, and refresh can contend with the worker that just started. |
| Accept & Next / A | Same enqueue path, then frontend projects acknowledged removal and awaits next page. Queue reconciliation is subsequently backgrounded. | Better than waiting for Spotify completion. Still busy through queue admission **and next-page load**, which can include cold network matching. Projection begins after acknowledgement. |
| Retry Apply / A on failed batch | Account validation and durable requeue of frozen plan, starts worker; frontend updates apply state. | Good: no duplicate custom retry plan construction in UI, and no explicit full refresh in handler. Still awaits durable admission/shared gates. |
| Accept All Imports… | `prepare_accept_all` enumerates the match plan and sequentially prepares batches through page/matching paths; computes entity counts. Frontend then awaits full refresh **before showing confirmation**. | Worst large-scope wait: potentially all cold searches, candidate hydration/ranking, repeated session work and saves before the dialog appears. Root busy covers queue/toolbar, but review pane gating is inconsistent. Show preparation immediately with progress/cancellation, then confirm computed result. |
| Accept All confirmation | Persist accept-all cursor, start background worker; frontend closes dialog and refreshes queue in background. | Backend worker reuse is good. `applyingAll` replaces the entire review pane and disables queue use for the duration. Cancellation before submit is local; there is no UI cancellation of the submitted run in this surface. |
| Invalid/no selection, unavailable import combination, done/ignored/excluded shortcuts | Frontend validates and reports locally where possible; backend also validates authoritative ownership, IDs, phase, matches, and frozen choices. | Good: many invalid actions avoid IPC. Preserve backend validation while changing acknowledgement timing. |

Review references: [LastFmImporter.tsx](../apps/desktop/src/LastFmImporter.tsx), `persist`, `persistGenre`, `run`, `runPageMutation`, `rejectRows`, `flushRejectedRows`, `apply`, `retry`, `handleNavigationKeyDown`, `prepareAcceptAll`; [collection.rs](../crates/retune-app/src/lastfm/importer/collection.rs), update/review use cases; [apply.rs](../crates/retune-app/src/lastfm/importer/apply.rs), `apply_page`/`enqueue_apply_plan`; [application.rs](../crates/retune-app/src/lastfm/importer/application.rs), apply/accept-all methods; [lastfm_import.rs](../crates/retune-app/src/lastfm/importer.rs), `prepare_accept_all_batches`.

### Matching and album dialogs

| Input / action | Path and backend work | UI behavior and assessment |
| --- | --- | --- |
| Change Track / E on a row; Change Album / E on release header; Map selected rows | Open local picker using loaded candidates. | Good: opening the picker itself does not fetch. Keyboard E can bypass the mouse busy restriction. |
| Picker query typing/paste; local track select; radio choice | Local picker state. | Good: searches are explicit, no request per keystroke. Query and Cancel remain available while waiting; results/native choice controls are disabled during parent busy. |
| Track Search / Enter in query | `lastfm_import_change_track`: account validation, snapshot/batch lookup, release membership gate during search, Spotify track search or direct track lookup, rank/preserve selection, reacquire ownership gate, save match, build returned page. | Busy across network, save, and full returned-page work. No additional explicit full refresh from this track handler. Search results could arrive independently of review persistence. |
| Album Search / Enter in query | `lastfm_import_change_album`: search album summaries, fetch tracks for candidates **sequentially** (up to ten in manual search), classify candidates, duplicate candidate lists into related source-row matches, session save, frontend full refresh. | Bigger request fanout and repeated payload than track search. Summary-first search already exists in the collection dialog and is a useful pattern to reuse. |
| Use This Track/Album; picker submit/native keyboard | Track picker uses one bulk `select_matches` even for a single row; album uses `select_match`. Account/batch/match validation, update selections, session save, build page, close picker after response. | No search needed for loaded valid choices. Still blocks through session save/page projection. Bulk selected-row mapping is good: one command for all rows. |
| Ambiguous-track dropdown; inline Use This Track suggestion | `select_match`, same save/returned-page path. | A single local candidate choice blocks unrelated controls. Can optimistically reflect selection and enqueue the patch. |
| Use N Suggestions | One `select_matches` request containing eligible suggestions → save/returned page. | Good batching rather than one IPC/save per row. Still inherits shared costs. |
| Add Album… on a release | `activate_collection`: validate source batch/account, collect membership/mappings, convert/rerank, session save, return page; only then open collection dialog. | Opening the management workflow waits on a persisted mode conversion. Render the dialog immediately and prepare conversion in background, or defer conversion to committed selection. |
| Manage Albums / Add albums on an existing collection; E on collection header | Open local dialog. Header-card Preview initializes it from a cached album. | Good: no initial search/preview request for that cached header opening. |
| Collection Search button / form Enter; pasted album link | `collection_search_albums`: validate, release membership lock around search; ordinary query returns up to ten summaries without hydrating every album. Direct album links load a complete album. | Good bounded summary-first search and localized loading. A network-source search emits importer invalidation, causing a broader refresh. Form handler lacks an explicit loading guard; submission can overlap through alternate event paths. |
| Collection result Preview, double-click, Enter/Space; Selected albums Preview | `collection_preview_album`: cached candidate lookup or complete album fetch; reacquire account gate; cache save if new; rerank (another mutation path), construct returned page/state. | Cold preview can cause two session saves. Cached preview avoids album fetch but still reranks and reconstructs. Own invalidation also triggers full refresh, confirmed by mounted test. Article keyboard/double-click and Selected albums Preview lack the disabled-button loading guard. |
| Add to album matches / Remove from result or preview | `collection_add_album`/`collection_remove_album`: fetch missing candidate if adding, validate ownership, update selected set, rerank, session save, return full page/state. | Dialog-local loading; result appears after acknowledgement. Own invalidation duplicates root refresh. On a successful preview-add, returns to results and restores scroll. |
| Remove from main selected-album card | Same backend remove; parent `busy` and mutation suppression, install returned page. | Avoids duplicate own-event refresh in this entry point, unlike dialog removal. Still disables unrelated controls. |
| Import full album checkbox on selected card | `collection_set_album_import`: validate selected album, update one boolean, session save, page/state projection. | Waits for returned page to display new choice. Parent event suppression avoids an additional explicit refresh. Prime candidate for immediate local acknowledgement. |
| Back to results / Cancel / Escape / close | Local dialog transition/unmount and focus restoration. | Good responsive exit; no backend cancellation. A late pending preview/search can still complete, and `openPreview` has no request-generation guard before its final transition. |
| Expand/collapse selected albums; merge sections; scrolling; dialog dragging; resize handles via pointer or arrows | Local React state or native details/scroll/CSS updates. | No importer IPC. Queue is virtualized; mapping rows, fuzzy details, and album previews are not. Large custom batches have unmeasured render risk from all rows and repeated array searches. Profile before adding virtualization there. |

Matching references: [LastFmImporter.tsx](../apps/desktop/src/LastFmImporter.tsx), `ImportPicker`, `CollectionAlbumDialog`, `ImporterRow`, picker handlers, selected album cards; [collection.rs](../crates/retune-app/src/lastfm/importer/collection.rs), all search/preview/add/remove/activate/select functions; [review.rs](../crates/retune-app/src/lastfm/importer/review.rs), `rerank_collection_session`/`collection_match_view`; [matching.rs](../crates/retune-app/src/lastfm/importer/matching.rs), ranking and candidate construction.

### Keyboard and background-event cross-check

Native buttons, checkboxes, radio buttons, selects, labels, and forms use their native activation paths. The importer reserves shortcuts only on its navigation targets, preserving typing and ordinary modal controls. Mapping ↑/↓ and Tab move focus locally; Enter enters native controls; Escape leaves control mode or closes a dialog; `?` opens the local legend. Queue ↑/↓ differs from Enter as described above. There is no separate importer file-drop, paste-to-import, or row-reorder backend pathway; paste is input text, and drag handlers here move/resize presentation.

The busy mismatch is real: mouse controls use `disabled`, but mapping Space/S/A and E do not first check `busy`. X does go through `rejectRows`, which explicitly permits only its own pending rejection stream. Concurrent actions can make the first request's `finally` clear a shared boolean while a second is still active. This is a code-verified race risk; the mounted Space test proves duplicate admission, not a specific lost edit. Merely removing `disabled` everywhere would expand this problem.

`lastfm-import-changed` normally triggers a full refresh. Parent-owned review mutations suppress their own invalidation and explicitly reconcile; genre saves, search-term changes, and dialog-owned collection operations do not consistently use that suppression. Successful apply events refresh the selected batch only when appropriate; failures refresh queue/state and show structured errors. Generation checks prevent many stale responses from replacing a newer page, but discarded requests still consume backend work. The main app separately reloads importer state for its status bar on invalidation, adding another reader of the same account gate.

## Priorities and smallest useful changes

| Priority | Finding | Smallest useful direction | Proof required after a fix |
| --- | --- | --- | --- |
| P1 | Foreground reads/edits share Spotify membership mutex with network apply | In `UseCases::run_apply_effect`, capture validated account/generation and necessary data, perform network outside the mutation mutex, revalidate before local publication. Reuse the release-and-revalidate pattern already present in collection search. Preserve shared request-gate/rate-limit behavior. | Hold a fake upstream response indefinitely; cached page, draft edit admission, and navigation must still proceed; switching account must reject stale publication. |
| P1 | Metadata acknowledgement is full-session durable commit | Publish a validated small patch in memory, mark dirty, let one existing-service-owned writer coalesce and atomically save snapshots afterward. Return a small accepted revision. Do not create a second full durable command journal merely for draft edits. | With filesystem save deliberately stalled, ack still meets budget and newest draft stays visible; eventual write contains latest intent; failures are visible and retryable. |
| P1 | UI disables unrelated work through save plus refresh | Use local draft projection and a small pending state scoped to the affected batch/action; keep queue/focus/filter/sort usable. Unify keyboard and mouse admission. Avoid allowing stale whole-options snapshots to overwrite newer fields: use patches or ordered per-batch coalescing. | Mounted deferred-save tests cover repeated edits, keyboard/mouse parity, navigation away, late responses, and failure reconciliation. |
| P1 | One metadata edit reloads the import universe | Use returned page or update the affected row/queue summary; coalesce invalidation refreshes. Genre/search-term edits should not invalidate matching. Align collection-dialog commands with the existing parent mutation/event pattern. | One action has one reconciliation path; assert IPC counts for state/queue/page, including own events and background apply completion. |
| P1 | Accept All preparation blocks before showing a dialog | Open preparation UI immediately and run matching in the background; keep progress/cancel visible; confirm the prepared result afterward. Existing accept-all worker can still handle apply. | A held search must leave preparation UI and unrelated navigation usable; cancelled/superseded preparation cannot reopen or confirm stale results. |
| P2 | Cached page reads clone/recompute and can write | Separate reading a prepared batch from refresh/reranking; inspect owner/phase through a small snapshot; index rows by stable ID; rerank only when relevant candidates/membership/mappings change. | Cached navigation performs no persistence or network and bounded work proportional to visible batch; correct invalidation when relevant input changes. |
| P2 | Speculative lookahead blocks foreground cold matching | Keep one-page lookahead, but yield/skip it while foreground work is pending; deduplicate same-batch requests without holding one importer-wide lock across unrelated network work. | Hold prefetch for B, open C: C must not queue behind B solely because of the lazy-match mutex. |
| P2 | Album search hydrates many candidates serially | Reuse summary-first collection search; hydrate selected/previewed candidates, keeping matching requirements explicit. | Assert request count, match-quality behavior, and result-first latency with delayed candidate requests. |
| P2 | Full-session clones inflate every boundary | Replace metadata-only `snapshot()` calls with narrow reads first; avoid duplicate candidate album payload per source row when measured session size warrants the model change. | Repeat release benchmark across sizes and report memory, allocation and latency changes. Candidate-storage changes need persisted-format migration tests. |
| P3 | Large custom review batches may render expensively | Measure actual WebKit rendering; first remove repeated per-row searches by deriving shared lookup data once. | Browser profile proves the hotspot and before/after frame cost. No rendering speedup is verified by this audit. |

The first four fixes address the everyday “click, then wait for permission to click again” experience. They do not require a new broker, database, generalized task framework, or queue per field. An in-process service-owned patch queue/coalescing writer is enough to start. Existing apply jobs can remain the mechanism for explicit content actions.

The durability tradeoff should be explicit: accepting draft metadata in memory can lose the latest unflushed edits on a crash. That matches the requested preference. Atomic file replacement can remain in the background. Keep account boundaries, input validation, and duplicate-apply/play-count protection: those are separate concerns from whether a genre checkbox waits for `fsync`. A 5 ms timer cannot make disk I/O deterministic; do not put a full serialization/save attempt in the acknowledgement path and assume it will finish inside that timer.

Proposed acceptance target: local visual feedback without waiting for IPC; in-memory admission p95 ≤5 ms with no disk/network dependency; independent navigation usable while searches/applies/saves are held; eventual persistence failures surfaced without rolling back newer accepted edits. Measure event-to-paint separately from command receipt-to-ack, and test normal releases plus large custom collections. Those targets are recommendations, not achieved performance claims.

## Reproduction

The diagnostic cases reuse existing test fixtures. They are opt-in characterization, not production fixes or tests requiring known defects to remain forever.

From the repository root:

```sh
rtk proxy cargo test -p retune-desktop --lib --release audit_lastfm_interaction_costs -- --ignored --nocapture
rtk proxy cargo test -p retune-desktop --lib --release aborted_import_session_save_finishes_disk_and_memory_publication -- --nocapture
```

From `apps/desktop`:

```sh
rtk proxy npm test -- -t 'Last.fm detail notifications'
```

Benchmark source: [integration_tests.rs](../crates/retune-app/src/lastfm/importer/integration_tests.rs), `audit_lastfm_interaction_costs`. UI probes: [interactions.test.tsx](../apps/desktop/test/interactions.test.tsx), `Last.fm interaction audit`.

Validation: all 95 frontend helper/gateway tests and all 19 mounted interaction tests passed, including the three audit probes. The optimized service benchmark and held-save publication test passed. Frontend production build and strict lint passed. Rust formatting and strict Clippy checks passed.
