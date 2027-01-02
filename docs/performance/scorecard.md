# Retune performance scorecard

Through [#206](https://github.com/open-cli-collective/Retune/pull/206) · 96 merged performance PRs since [#86](https://github.com/open-cli-collective/Retune/pull/86) · starting revision `a0cc4e6`

The original goal was to halve frontend latency. A 2,400 px local JPEG now reaches the macOS transport in **29,484 bytes**, down from **1,442,921**. Three simultaneous Spotify cover sizes share one track request. Decoding ten local audio fixtures through a 48 kHz stereo mixer takes **37.07 ms**, down from **42.21 ms**. After reopening an indexed 50,000-track checkpoint, the first mapped Last.fm sync takes **24.68 ms**, down from **50.20 ms**. Committing three mapped Last.fm plays to a warm 50,000-track library takes **30.97 ms**, down from **76.52 ms**. Applying 500 Last.fm play increments in memory takes **0.76 ms**, down from **56.80 ms**. Saving a Spotify track locally between checkpoints takes **4.09 ms**, down from **14.47 ms**. A warm two-track merge preview with 5,000 saved albums takes **1.42 µs**, down from **175.46 µs**. Reopening Get Info with unchanged metadata returns **4 bytes** of suggestion JSON, down from **418,898**. A single-track Get Info save takes **4.24 ms**, down from **25.99 ms**. Durable local merges, undos, removals and restores now take **4.55–4.97 ms** between checkpoints. The biggest player win was sorting 50,000 titles, which saved **1.50 seconds** per sort. Excluding 500 IDs from a 50,000-entry playback order takes **0.79 ms**, down from **50.83 ms**. Projecting a previously unseen 12-track Spotify album against a warm library takes **1.38 ms**, down from **70.38 ms**. Reordering 5,000 sidebar playlists takes **0.87 ms** locally, down from **19.30 ms**. Predictive playlist hints reuse the warm library index, and stepping no longer loads full track metadata to choose a preload target. A durable track toggle during an unchanged 10,000-track Spotify sync takes **15.36 ms**, down from **105.61 ms**. Streaming full Last.fm checkpoints cut peak footprint from **691 to 289 MiB** in an isolated five-save run. A suspended review stayed parked through all **25** background refreshes. The Last.fm importer now handles a repeat in **4.34 ms** and a new title in **93 ms** on a large resident review. Both previously took about six seconds. Restoring a large review takes **108 ms** in the full-load benchmark. With the importer closed, a valid summary brings startup status back in **5.88 ms**. Opening a 20,445-batch review now transfers **97% less JSON** on the windowed path. Warm single-batch refreshes now send **439–475 bytes** and take **0.012–0.025 ms** through backend JSON encoding. A cached single-source detail takes **0.056 ms**. Accepting a matched track takes **12.34 ms** through durable enqueue. Publishing a rating change or rename now takes about **1.25 ms**. Writing those edits against a stable checkpoint takes about **9 ms**. Reading and validating 100 cached Last.fm history pages takes **12.96 ms**, down from **25.83 ms**. A parked review with 20,000 plays across 1,000 titles reopens in **2.18–2.26 ms**, down from **8.22 ms**. Refreshing its count while parked takes **0.46 ms**, down from **2.16 ms**. Matching 5,000 local scrobble receipts takes **1.14 ms**, down from **9.05 ms**. On a review with 50,000 cached candidates, a repeated match takes under **0.1 ms** and a changed match takes **9.98 ms** through durable publication, down from **35.94 ms**. After 4,000 distinct match changes a subsequent single save now takes **9.98 ms**, down from **21.96 ms**. A full backend cycle of matching, accepting, opening the next item and refreshing the queue takes **22.45 ms**, down from **28.17 ms** with simulated Spotify replies. In WebKit the first frame with the next prepared review item now arrives in **30.5 ms** after Accept, down from **33 ms**. Choosing a manual track correction takes **0.252 ms** through backend response encoding, down from **11.845 ms**. In simulated slow release searches, Rust offers a read-only preview in **62–63 ms** after receiving summaries. Sharing ten release candidates across 30 rows cuts the page from **545 KB to 28 KB**. Loading ten such releases with their saved edits takes **2.94 ms**, down from **29.93 ms**.

## Cumulative results

| Workload | Actions | Before (ms) | After (ms) | Saved (ms) | Less time | Before / after |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Music player | 11 | 3,577.94 | 815.62 | **2,762.32** | **77.2%** | 4.39× |
| Last.fm importer | 9 | 21,896.82 | 243.74 | **21,653.08** | **98.9%** | 89.84× |

Each total counts **one of each action** in its section's first table. These are illustrative sums of published timings across different revisions and harnesses. Actual savings depend on what you do and how often. For example, the importer total includes three separate sync scenarios that each used to rebuild the queue. A normal poll takes only one path.

Use the linked PRs for sample counts, methodology and original measurements. Each row starts with its earliest comparable baseline. Later measurements replace earlier endpoints only for the same operation. The totals exclude component costs, alternate configurations and repeated measurements below the action tables. Percent saved is `100 × (before − after) / before`.

## Controlled native comparison

[PR #249](https://github.com/open-cli-collective/Retune/pull/249) compares `a0cc4e6b` and `3e2692a7` using the same eleven actions at both library sizes.

With 50,000 tracks, median combined wait fell **48.6%**, from **1,773.6 to 911.7 ms** across 20 alternating pairs of `a0cc4e6b` and `3e2692a7`. The combined p95 fell from 1,888.1 to 945.6 ms. Summing only the ten actions after launch within each trial gives medians of 1,221.4 and 546.5 ms, a 55.3% reduction. The playlist and review queue stayed at 4,100 entries and 8,000 batches. See the [50,000-track results](native-50k-v1.md), [samples](native-50k-v1.json) and [controls](methodology.md#scaling-the-library-to-50000-tracks).

### 4,000-track baseline

From `a0cc4e6b` to `3e2692a7`, the median combined wait for 11 actions fell from **1,395.9 to 857.8 ms (38.5%)** across 20 alternating pairs. Each launch contributes one sum of the 11 measured intervals, excluding settling delays. This gives each action one occurrence, so the result depends on this particular mix. It stays separate from historical totals.

Library search fell from 120.5 to 52 ms and Last.fm filtering from 131 to 34 ms. Playlist opening was flat, with a median paired difference of zero and p95 of 50 ms on both revisions. Playback ends at the Pause control. See the [native results](native-v1.md), [samples](native-v1.json) and [methodology](methodology.md#native-desktop-comparison).

## Background playback on a locked Mac

With 50,000 tracks and one silent local WAV, [#254](https://github.com/open-cli-collective/Retune/pull/254) defers hidden
React renders and keeps elapsed-only updates in the native event channel.
The [controlled comparison](methodology.md#hidden-playback-and-pause) covers
the desktop and three WebKit processes. These rates are separate from the
action latency totals.

| Phase | CPU before → after (% of one core) | Interrupt wakeups/s before → after | Fewer wakeups |
| --- | ---: | ---: | ---: |
| Idle | 0.005 → 0.005 | 0.61 → 0.61 | unchanged |
| Playing | 2.558 → 0.315 | 188.92 → 4.79 | 97.5% |
| Paused | 1.750 → 0.004 | 263.28 → 0.49 | 99.8% |

## Foreground playback memory

In [#254](https://github.com/open-cli-collective/Retune/pull/254)'s [longer visible-window comparison](methodology.md#foreground-progress-rendering),
WebKit's GPU process ended playback at **213.5 MiB** on `c1e9d49a` and
**14.2 MiB** on `74b6183e`, down **199.3 MiB (93.4%)**. It returned to
roughly 15 MiB on pause in both builds. The four-process totals ended
playback at 399.4 and 157.2 MiB, respectively. Idle footprints differed,
so the GPU process provides the clearest measure of the rendering change.
These observations are separate from the cumulative latency totals.

## Controlled WebKit comparison

Across 20 alternating pairs from `a0cc4e6b` to `3e2692a7`, median library search fell from **116 to 34 ms** and Last.fm review filtering fell from **132 to 32 ms**. These synthetic tests use simulated IPC and are excluded from the historical totals. See the [four actions and p95 results](webkit-search-v1.md), [samples](webkit-search-v1.json) and [methodology](methodology.md).

## Music player

| Action | Before (ms) | After (ms) | Time saved (ms) | Reduction | Evidence |
| --- | ---: | ---: | ---: | ---: | --- |
| Start to visible rows, Spotify configured and signed out | 635.5 | 435 | 200.5 | 31.5% | [#86](https://github.com/open-cli-collective/Retune/pull/86) |
| Sort by song title in WebKit | 1,620.5 | 125 | 1,495.5 | 92.3% | [#86](https://github.com/open-cli-collective/Retune/pull/86) |
| Return to library | 459 | 50 | 409 | 89.1% | [#86](https://github.com/open-cli-collective/Retune/pull/86) |
| Type first letter, 10,000 matches, to presentation | 114 | 33 | 81 | 71.1% | [#88](https://github.com/open-cli-collective/Retune/pull/88) |
| Clear search to presentation | 50 | 29 | 21 | 42.0% | [#88](https://github.com/open-cli-collective/Retune/pull/88) |
| Select artist, 100 tracks, to DOM | 16 | 2 | 14 | 87.5% | [#89](https://github.com/open-cli-collective/Retune/pull/89) |
| Rate in title order to DOM | 94.5 | 1 | 93.5 | 98.9% | [#87](https://github.com/open-cli-collective/Retune/pull/87) |
| Toggle enabled in title order to DOM | 92.5 | 1 | 91.5 | 98.9% | [#87](https://github.com/open-cli-collective/Retune/pull/87) |
| Open 10,000-track playlist on row cache miss to first matching frame callback | 37 | 8.5 | 28.5 | 77.0% | [#93](https://github.com/open-cli-collective/Retune/pull/93) |
| Start local playback from 50,000 tracks to first sample | 45.32 | 9.34 | 35.98 | 79.4% | [#90](https://github.com/open-cli-collective/Retune/pull/90) |
| Switch cached Spotify tracks manually to first sample | 413.62 | 121.78 | 291.84 | 70.6% | [#90](https://github.com/open-cli-collective/Retune/pull/90) |

Most library tests used 50,000 synthetic tracks on macOS. The original WebKit test used a synthetic adapter. Later native runs used release builds. DOM timing ends when the expected rows appear in the document. Presentation uses the second animation callback after the matching DOM update. A frame callback estimates a display opportunity. First sample ends at the audio engine, before speaker output.

### Where the time went

| Measurement | Before | After | Change | Evidence |
| --- | ---: | ---: | ---: | --- |
| Native search, 10,000 matches | 4.388 ms | 0.513 ms | 88.3% | [#88](https://github.com/open-cli-collective/Retune/pull/88) |
| Last key to presentation, 32 ms between keys | 112 ms | 26 ms | 76.8% | [#88](https://github.com/open-cli-collective/Retune/pull/88) |
| Narrow to one result | 61 ms | 28 ms | 54.1% | [#86](https://github.com/open-cli-collective/Retune/pull/86) |
| Initial title sort in the ordering benchmark | 56.48 ms | 5.7 ms | 89.9% | [#102](https://github.com/open-cli-collective/Retune/pull/102) |
| First column clicks to first frame callback | 31 ms | 11 ms | 64.5% | [#103](https://github.com/open-cli-collective/Retune/pull/103) |
| Repeat column clicks to first frame callback | 19 ms | 4 ms | 78.9% | [#103](https://github.com/open-cli-collective/Retune/pull/103) |
| Select all | 1,574 µs | 130 µs | 91.7% | [#102](https://github.com/open-cli-collective/Retune/pull/102) |
| Visible play count update to DOM | 88 ms | 1 ms | 98.9% | [#87](https://github.com/open-cli-collective/Retune/pull/87) |
| 30 consecutive play count updates to DOM | 2,697.5 ms | 3 ms | 99.9% | [#87](https://github.com/open-cli-collective/Retune/pull/87) |
| Durable play count and timestamp | 25.151 ms | 5.06 ms | 79.9% | [#88](https://github.com/open-cli-collective/Retune/pull/88) |
| Play count with populated URI index | 72.295 µs | 0.14 µs | 99.8% | [#104](https://github.com/open-cli-collective/Retune/pull/104) |
| Immediate Spotify sync recovery, 10,000 tracks | 89.92 ms | 80.31 ms | 10.7% | [#104](https://github.com/open-cli-collective/Retune/pull/104) |
| 10,000-track playlist, complete list ready on miss | 30 ms | 16 ms | 46.7% | [#93](https://github.com/open-cli-collective/Retune/pull/93) |
| Sorted playlist, queue ready | 13.19 ms | 7.62 ms | 42.2% | [#94](https://github.com/open-cli-collective/Retune/pull/94) |
| Playlist queue preparation, mapping hit | 861 µs | 20.9 µs | 97.6% | [#100](https://github.com/open-cli-collective/Retune/pull/100) |
| Spotify Connect URI window | 672.07 µs | 3.66 µs | 99.5% | [#95](https://github.com/open-cli-collective/Retune/pull/95) |
| Playlist prediction and dispatch, release to first sample | 144.26 ms | 29.76 ms | 79.4% | [#91](https://github.com/open-cli-collective/Retune/pull/91) |
| Warm Spotify replay, prediction disabled | 119.645 ms | 57.185 ms | 52.2% | [#92](https://github.com/open-cli-collective/Retune/pull/92) |
| Metadata lookup through file selection on replay | 58.203 ms | 0.135 ms | 99.8% | [#92](https://github.com/open-cli-collective/Retune/pull/92) |

Library navigation had matching rows at the first callback in **80/80** trials ([#89](https://github.com/open-cli-collective/Retune/pull/89)). On 10,000-track playlist cache misses the corresponding count rose from **0/36 to 36/36**. The preview is inert until the complete list arrives ([#93](https://github.com/open-cli-collective/Retune/pull/93)).

The three Spotify switch experiments used different starting events and cache conditions. The prediction trial had four samples per mode. Warm metadata reuse eliminated six metadata requests while all six audio-key requests remained. A first play still needs metadata. Combining these timings into a single playback speedup would count overlapping work.

### CPU, memory and data transfer

| Measurement | Before | After | Change | Evidence |
| --- | ---: | ---: | ---: | --- |
| Startup peak native memory | 360 MiB | 202 MiB | 43.9% | [#86](https://github.com/open-cli-collective/Retune/pull/86) |
| Idle native CPU after playback stops | 0.352 % of one core | 0.037 % of one core | 89.5% | [#96](https://github.com/open-cli-collective/Retune/pull/96) |
| Idle WebContent CPU with sync footer | 0.502 % | 0.088 % | 82.5% | [#96](https://github.com/open-cli-collective/Retune/pull/96) |
| Paused native wakeups per second | 12.46 /s | 2.77 /s | 77.8% | [#96](https://github.com/open-cli-collective/Retune/pull/96) |
| Native and WebContent physical footprint | 172.81 MiB | 160.08 MiB | 7.4% | [#96](https://github.com/open-cli-collective/Retune/pull/96) |
| Rust catalog allocations retained | 18.57 MiB | 14.98 MiB | 19.3% | [#96](https://github.com/open-cli-collective/Retune/pull/96) |
| JavaScriptCore gateway heap | 19.64 MiB | 15.4 MiB | 21.6% | [#96](https://github.com/open-cli-collective/Retune/pull/96) |
| Playlist cache retained | 14.03 MiB | 8.24 MiB | 41.3% | [#96](https://github.com/open-cli-collective/Retune/pull/96) |
| Warm Spotify queue start | 120,213 allocations | 201 allocations | 99.8% | [#95](https://github.com/open-cli-collective/Retune/pull/95) |
| Sorted playback request after confirmation | 288,964 B | 72 B | >99.9% | [#102](https://github.com/open-cli-collective/Retune/pull/102) |
| Full library JSON | 20.91 MB | 11.71 MB | 44.0% | [#86](https://github.com/open-cli-collective/Retune/pull/86) |

Cached search results for 10,000 matches shrank from **4.23 MB to 48.9 KB**. A rating update shrank from **7.23 MB to 163 bytes** ([#86](https://github.com/open-cli-collective/Retune/pull/86)). React stopped building **10,000 playback records** on playlist render ([#94](https://github.com/open-cli-collective/Retune/pull/94)). Peak memory, retained allocations and process footprint measure different things.

**Tradeoffs.** Single-row selection took 2 → 3 ms to reach the DOM with the second frame unchanged at 33 ms ([#87](https://github.com/open-cli-collective/Retune/pull/87)). Playlist cache decoding took 7.88 → 8.37 ms ([#96](https://github.com/open-cli-collective/Retune/pull/96)). Saving a changed default setting took 8.97 → 10.01 ms ([#104](https://github.com/open-cli-collective/Retune/pull/104)). The playlist queue moved more work into Rust while reducing total preparation time.

### [#140](https://github.com/open-cli-collective/Retune/pull/140) · Current-session diagnostics

| Earlier log entries | Before (ms) | After (ms) | Isolated rerun after (ms) |
| ---: | ---: | ---: | ---: |
| 0 | 0.543 | 0.543 | 0.256 |
| 50,000 | 138.364 | 0.476 | 0.263 |

Release medians for `audit_current_diagnostics`, 11 samples after one warmup per case. Both synthetic logs end with 100 current entries. The first after run overlapped workspace checks. The isolated rerun shows how little prior history now affects parsing. Timings exclude reading the file and rendering Preferences. This component stays outside the fixed action totals.

### [#142](https://github.com/open-cli-collective/Retune/pull/142) · Local artwork cache writes and concurrent hits

| Starting entries | First write before → after (ms) | Next writes before → after (ms) | Median change |
| ---: | ---: | ---: | ---: |
| 0 | 9.93 → 10.87 | 8.02 → 8.94 | 11.4% slower |
| 1,000 | 28.20 → 26.68 | 26.86 → 8.98 | 66.6% faster |
| 5,000 | 96.78 → 99.41 | 94.08 → 9.95 | 89.4% faster |

Release `audit_artwork_writes` uses distinct cache misses, synthetic 4 KiB covers, one initial write and a median of 21 subsequent writes with atomic replacement and sync. Excludes image decoding and UI. First writes, periodic recounts and eviction still scan. Small-cache times vary with filesystem sync. A cached hit during a deliberately blocked extraction previously timed out after two seconds and now completes in 0.181 ms (11-run median including thread startup). The timeout is a contention test, not a typical user wait.

### [#143](https://github.com/open-cli-collective/Retune/pull/143) · Local artwork eviction at capacity

| Full cache entries | Median before → after (ms) | p95 before → after (ms) | Mean before → after (ms) | Median reduction |
| ---: | ---: | ---: | ---: | ---: |
| 100 | 14.97 → 10.85 | 16.92 → 12.15 | 14.31 → 10.78 | 27.5% |
| 1,000 | 24.98 → 10.17 | 28.00 → 12.78 | 25.23 → 11.00 | 59.3% |
| 5,000 | 89.86 → 9.94 | 96.98 → 11.92 | 90.71 → 11.72 | 88.9% |

Release `audit_artwork_eviction` fills a scaled byte budget with 4 KiB synthetic covers and forces one eviction per write. Each row covers 129 consecutive misses after the initial scan, including two scheduled recounts, atomic replacement and sync. At 5,000 entries the first write took 100.99 → 98.11 ms and the maximum subsequent write took 100.66 → 131.13 ms. Full scans still cost time. This workload excludes image decoding and presentation and stays separate from the under-budget measurements in #142.

### [#206](https://github.com/open-cli-collective/Retune/pull/206) · Sorting in the backend

| Click on, 50,000 tracks | Before | After |
| --- | ---: | ---: |
| Title | 60 ms | 7.1 ms |
| Artist | 101 ms | 6.9 ms |
| Plays | 306 ms | 7.3 ms |
| Title, nothing prepared | 60 ms | 32.0 ms |

Synthetic tracks, ignoring a leading "The". Before is the middle of three runs of the old React comparison code in JavaScriptCore, each a median of nine. After is the release `measure_sorting` median of eleven, from the request to finished JSON, plus a separate 4.2 ms JavaScriptCore median for parsing the reply and looking up its rows. Neither includes IPC transport, React or drawing, so these stay outside the action totals. The old code also prepared title, artist and album orders while the app was idle. A click after that only looked up rows, so those clicks are now slower by a few milliseconds.

Rating a track in title order takes 0.16 ms in the backend and sends 198 bytes. In rating order it takes 3.04 ms and sends 216 bytes. A new order sends 289,004 bytes, and an unchanged one 100 bytes. The window no longer sends a complete order back.

### [#205](https://github.com/open-cli-collective/Retune/pull/205) · Postponed Spotify saves

| Waiting saves | Any sync write, before | Any sync write, after | Postpone one save | Remove one sent save |
| ---: | ---: | ---: | ---: | ---: |
| 0 | 9.99 ms | 10.00 ms | 4.16 ms | 4.04 ms |
| 100 | 10.68 ms, 88 KB | 10.05 ms, 194 B | 4.75 ms | 4.04 ms |
| 1,000 | 11.58 ms, 878 KB | 9.97 ms, 194 B | 4.87 ms | 4.07 ms |
| 5,000 | 15.12 ms, 4.4 MB | 9.97 ms, 194 B | 4.16 ms | 4.89 ms |
| 20,000 | 32.00 ms, 17.7 MB | 9.95 ms, 194 B | 4.85 ms | 4.25 ms |

Medians of three alternating release runs against `c98258d` on macOS with concurrent workstation activity. 15 samples per case before and 25 after, using synthetic three-track plans in temporary directories. Before, postponing or removing a save was itself a full sync write. Now each appends one record to a separate journal. With few waiting saves, disk synchronization dominates and sync writes barely change. `audit_waiting_saves` excludes Spotify requests and UI and stays outside the fixed totals.

### [#205](https://github.com/open-cli-collective/Retune/pull/205) · Returning to a Spotify artist

| Step | Requests, before | Requests, after | Header ready, before | Header ready, after |
| --- | ---: | ---: | ---: | ---: |
| Open an unfamiliar artist | 3 | 3 | 400–600 ms | 200–400 ms |
| Back to the artist from an album | 2 | 0 | 200–400 ms | 0 ms |
| Reload one extra release page after going back | 1 | 0 | – | – |
| Open a known artist while Spotify refuses requests | 2, page fails | 1, page opens | – | 0 ms |

The headless `spotify_navigation` tests assert these request counts on every run. Times are simulated at 200 ms per request and count only requests, so they show waiting saved rather than real latency. Ranges depend on which of two simultaneous requests goes first. The last row assumes releases loaded within the hour and an expired follow state. A click during a sync waits for at most the one request already in flight, so requests have no priorities. IPC and rendering are excluded, and all of this stays outside the fixed totals.

### [#205](https://github.com/open-cli-collective/Retune/pull/205) · Closed windows released

| macOS native process | Tauri 2.11.5 | Tauri 2.13.1 |
| --- | ---: | ---: |
| Native windows alive after closing every importer window | 23 after 22 closes | 1 after 4 closes |
| Footprint change while reopening the importer | +0.6 MiB per open | None (82.3 to 81.6 MiB) |

`tao` 0.35.3 retained each new window twice and released it once, so every closed importer or Preferences window stayed in memory with its AppKit objects. A 46-minute run of an isolated release app covered local playback, library search, playlists, Spotify artists and albums, and the importer, using fake Spotify and Last.fm servers. On repeated content the native process grew steadily while WebKit's processes leveled off. A two-minute run without the importer kept no extra objects. The after column comes from about four minutes of reopening, and Preferences was not opened in either run. The per-open figure divides total growth by importer opens. This stays outside the fixed totals.

### [#191](https://github.com/open-cli-collective/Retune/pull/191) · Artwork delivery and reuse

| Component | Before | After |
| --- | ---: | ---: |
| Local transport or sidebar response | 1,442,921 B | 29,484 B |
| Full-resolution lightbox response | 1,442,921 B | 1,082,171 B |
| Warm transport lookup through response preparation | 1.100 ms | 0.058 ms |
| Warm sidebar lookup through response preparation | 0.998 ms | 0.067 ms |
| Full-size lookup through response preparation | 0.995 ms | 0.369 ms |
| New cover, disk hit through response preparation | 1.100 ms | 11.609 ms |
| Repeated album art, current track evicted | 1.100 ms | 0.954 ms |
| WebKit decode and 128 px canvas draw with readback | 39 ms | 3 ms |
| Spotify requests for three simultaneous sizes | 3 | 1 |
| 1,000 warm Spotify cover lookups | 294.13 µs | 52.33 µs |

Medians of three runs on macOS with concurrent workstation activity. Release Rust measured 101 samples per case with the original on disk. The first ImageIO call took 15.9–22.0 ms. Clearing the current preview isolates reuse by album content. A separate hidden WKWebView decoded the original data URL or thumbnail blob and drew to canvas (31 samples per case, input already in JS). Full-size blob decode and draw took 35 ms. These measurements exclude IPC transit and window paint. Spotify uses a yielding fake transport and 101 batches of 1,000 catalog hits. These overlapping components stay outside the cumulative totals.

The local fixture was a 2,400 × 2,400 JPEG. The thumbnail path uses macOS ImageIO. Windows and Linux keep the binary original. The full-resolution lightbox uses the original on every platform.

### [#205](https://github.com/open-cli-collective/Retune/pull/205) · Audio output

| `retune` with a 320 kbps 44.1 kHz MP3 on a 48 kHz device | Before | After | Change |
| --- | ---: | ---: | ---: |
| CPU time, playing 40 s | 0.47 s | 0.26 s | −45% |
| Context switches, playing 40 s | 5,747 | 3,010 | −48% |
| CPU time, paused 20 s | 0.18 s | under 0.01 s | |
| Context switches, paused 20 s | 1,995 | 6 | −99.7% |

| 44.1 to 48 kHz, signal over distortion | Before (linear) | After (FFT) |
| --- | ---: | ---: |
| 1 kHz tone | 62 dB | 136 dB |
| 10 kHz tone | 20 dB | 136 dB |
| 19 kHz tone | 5 dB, and 5.7 dB too quiet | 136 dB |
| CPU, share of one core | 0.057% | 0.062% |

macOS ARM64 release builds at volume 0. Playing is the median of three runs, with both builds running at the same time. Paused is one run of each and excludes the first second. Tones were converted without a device. Spotify output also changes from 16-bit samples after volume, which left 36 dB for a quiet passage at 10% volume, to the device's own format, usually 32-bit float. Its CPU use was not measured. Without RustFFT's NEON code the same conversion takes 0.082% of a core instead of 0.065%, the median of 15 conversions of three minutes of stereo in a separate harness. Symphonia's SIMD option decodes a three-minute AAC or Vorbis file 13–14% faster and leaves the other formats unchanged. `audit_local_pcm` now measures conversion to a different sample rate where the rows below measured a mixer. No interactive scorecard totals change.

### [#189](https://github.com/open-cli-collective/Retune/pull/189) · Local audio conversion and playback

| Local audio workload | Before (ms) | After (ms) | Change | Faster pairs |
| --- | ---: | ---: | ---: | ---: |
| Probe all ten files | 1.360 | 1.194 | −12.3% | 7/10 |
| Open through first sample, ten files | 1.247 | 1.152 | −7.6% | 7/10 |
| Resume at 1 s through first sample, nine seekable files | 1.397 | 1.238 | −11.4% | 7/10 |
| Decode all ten files through EOF | 20.231 | 17.868 | −11.7% | 10/10 |
| Decode through 48 kHz stereo mixer, ten files | 42.215 | 37.066 | −12.2% | 10/10 |
| WAV through mixer | 2.926 | 2.385 | −18.5% | 10/10 |
| FLAC through mixer | 3.239 | 2.842 | −12.3% | 10/10 |
| AAC in M4A through mixer | 3.866 | 3.393 | −12.2% | 10/10 |
| MP3 through mixer | 4.232 | 4.185 | −1.1% | 8/10 |
| Vorbis resume | 0.334 | 0.356 | +6.8% | 3/10 |

Ten alternating macOS ARM64 release pairs of `audit_local_pcm` comparing ef76431 and 504725b. Each process warmed up each operation and timed it 11 times per CC0 fixture. Totals are medians of per-run sums of the file medians. The last five rows are individual examples. The mixer runs without an audio device. These measure offline elapsed time, excluding output hardware, UI and Spotify. Probe, opening and resume are noisier than full playback. No interactive scorecard totals change.

| Stereo conversion, 1,024 frames (ns) | Original buffer + copy | Reused Symphonia buffer | Direct interleaving | Change vs original |
| --- | ---: | ---: | ---: | ---: |
| Signed 16-bit | 872.44 | 672.06 | 111.81 | −87.2% |
| Signed 32-bit | 919.23 | 714.10 | 234.33 | −74.5% |
| Float 32-bit | 1,178.62 | 873.60 | 108.31 | −90.8% |

Release `audit_conversion` rotates three implementations over 21 timed batches of 2,000 packets after warmup. Each value is the median batch time divided by 2,000. The isolated numbers include conversion and output storage only.

### [#184](https://github.com/open-cli-collective/Retune/pull/184) · Catalog ingestion and sync

| Local operation | Before (ms) | After (ms) | Change |
| --- | ---: | ---: | ---: |
| Add a new recording | 2.132 | 0.138 | −93.5% |
| Upsert a merged-away URI | 2.131 | 0.138 | −93.5% |
| Insert 12 recordings individually | 25.381 | 1.435 | −94.3% |
| Bulk upsert 500 recordings | 5.079 | 3.280 | −35.4% |
| Prepare sync, 1,000 missing album dates | 16.543 | 10.083 | −39.1% |
| Prepare sync, 1,000 known album dates | 9.637 | 9.019 | −6.4% |

`audit_alias_ingestion` starts with 50,000 tracks and one two-track merge. `audit_alias_sync` prepares 10,000 tracks across 1,000 albums. Both use seven alternating release pairs with seven samples per run. Values are medians of run medians. These in-memory components exclude network, persistence and rendering and stay outside the cumulative action totals.

A follow-up `audit_spotify_browse` check on 50,000 records measured 12-track album projections. Unmatched URIs took **0.662 ms** versus **1.308 ms** (49.4% less time). Warm exact hits held at **2.42 µs** and cold hits took **0.611 ms** versus **0.600 ms**. Seven alternating release pairs used 15 samples per run. This fixture measures general fallback cost. Separate regression tests cover merged and hidden recordings.

### [#181](https://github.com/open-cli-collective/Retune/pull/181) · Spotify membership writes

| Local operation | Before | After | Change |
| --- | ---: | ---: | ---: |
| Save track | 14.47 ms | 4.09 ms | −71.8% |
| Remove track | 14.40 ms | 3.94 ms | −72.6% |
| Save ten-track album | 14.32 ms | 4.11 ms | −71.3% |
| Remove album | 14.45 ms | 4.26 ms | −70.5% |
| Save track with pinned reader | 13.81 ms | 5.42 ms | −60.7% |
| First album lookup after track save | 690.92 µs | 0.71 µs | −99.9% |
| Reload after 42 edits | 11.36 ms | 11.08 ms | −2.5% |
| Track save triggering compaction | 14.47 ms | 14.72 ms | +1.8% |

Seven paired release runs alternated order with 50,000 saved tracks and 5,000 ten-track albums on temporary storage. Values are medians of per-run medians for routine operations and one sample per run for reload and forced compaction. The baseline rewrote the full snapshot on every save. The new path appended 63 bytes for one removal against a 4.98 MB checkpoint. Treat small differences in reload and compaction as noise.

`audit_membership_commits` covers local persistence, file sync and publication. Spotify network time, materialized library edits and rendering are excluded. These component timings stay outside the cumulative action totals.

### [#180](https://github.com/open-cli-collective/Retune/pull/180) · Spotify source membership

| Backend operation | Before | After | Change |
| --- | ---: | ---: | ---: |
| First source lookup on a fresh snapshot | 110.50 µs | 549.54 µs | +439.04 µs |
| Warm source hit | 93.83 µs | 50.5 ns | −99.95% |
| Warm source miss | 90.58 µs | 13.0 ns | −99.99% |
| Warm two-track merge preview | 175.46 µs | 1.42 µs | −99.2% |
| Warm projection of 100 removed tracks | 844.46 µs | 12.17 µs | −98.6% |
| Build Last.fm album membership index | 2.245 ms | 0.542 ms | −75.9% |
| 1,000 warm Last.fm yes/no probes | 17.71 µs | 25.75 µs | +8.04 µs |
| Clone saved-album state | 1.109 ms | 68.83 µs | −93.8% |
| Estimated index buffer storage | 3,176,256 B | 2,065,536 B | −35.0% |

Eleven paired release runs alternated `daf13bb` and `5a4fef5`. Each timing is the median of 11 run medians with 11 samples per run. The fixture has 5,000 albums, 50,000 unique track URIs and no individual saves. Warm source hits and misses repeat one URI, batched in groups of 1,000 on the new path for timer resolution. Last.fm probes mix hits and misses. These are local operations excluding network, IPC and paint.

The first source lookup now builds the shared index. About six single hits per snapshot cover the initial cost on this fixture. If Last.fm already built it, source queries reuse it immediately. The old estimate counts hash set capacity times string size plus URI buffer capacities. The new estimate counts vector capacities for heads, links and album handles. Both exclude allocator overhead, the underlying membership records and process memory outside the index.

### [#179](https://github.com/open-cli-collective/Retune/pull/179) · Get Info opening and autocomplete

| Workload | Before | After | Less time |
| --- | ---: | ---: | ---: |
| Project track details and encode JSON | 2.059 ms | 1.04 µs | 99.95% |
| Collect all suggestions and encode JSON | 12.738 ms | 5.953 ms | 53.3% |
| Reopen with unchanged metadata, through JSON | 12.675 ms | 42 ns | >99.99% |
| Collect importer genres and encode JSON | 2.042 ms | 0.651 ms | 68.1% |
| No-match keystroke to DOM, 20,000 sorted artists | 0.92 ms | 0.56 ms | 39.1% |

Seven paired release runs on 50,000 synthetic tracks with 20,000 artists, 10,000 albums, 100 genres and empty Spotify membership. Rust timings are medians of nine-sample medians, excluding IPC, scheduling and paint. The 42 ns measures a revision check and encoding `null`. Details fell from 1,531 to 430 bytes. Source genre spellings moved into the first suggestion reply, which grew from 418,898 to 420,028 bytes. Repeat replies fell from 418,898 to 4 bytes. One suggestion set stays in the requesting gateway.

Typing used the mounted React test in jsdom, median of three five-event medians after initial setup. A separate Node microbenchmark of a single clicked ID skipped a 50,000-row selection scan costing 0.47 ms. These component measurements do not establish click-to-paint latency.

### [#178](https://github.com/open-cli-collective/Retune/pull/178) · Durable Get Info saves

| Selected tracks | Before | After | Less time |
| ---: | ---: | ---: | ---: |
| 1 | 25.99 ms | 4.24 ms | 83.7% |
| 100 | 27.01 ms | 4.12 ms | 84.7% |
| 1,000 | 27.06 ms | 4.94 ms | 81.7% |
| 10,000 | 28.88 ms | 6.87 ms | 76.2% |

Twelve paired release runs alternated the original save path at `c989fed` with `9e0dbfe`. Each cell is the median of 12 five-save medians. Each run changed album text and alternated setting and clearing ratings on consecutive IDs in a temporary 50,000-track library. Measurements include disk sync and backend publication. They exclude IPC and painting. Reload matched the published library after each selection size.

The 10,000-track median hides checkpoint costs. Across 60 saves, 36 journal appends took **5.94 ms** at the median and 24 checkpoints took **27.33 ms** at the median. The mean across both paths was **14.75 ms**. The journal holds up to 20,000 Get Info targets. Sparse selections and long text can hit byte limits sooner.

### [#177](https://github.com/open-cli-collective/Retune/pull/177) · Durable structural library edits

Retune now persists local track decisions in the existing checksummed library journal. The app supplies a resolved decision under the write gate. Replay preserves row order across structural changes and uses the original merge target, timestamp and identity without contacting Spotify. The desktop store still waits for file sync before successful publication.

| Durable edit on 50,000 tracks | Before | After | Less time |
| --- | ---: | ---: | ---: |
| Merge two tracks | 21.32 ms | 4.55 ms | 78.7% |
| Undo merge | 21.08 ms | 4.91 ms | 76.7% |
| Remove one track | 21.07 ms | 4.97 ms | 76.4% |
| Restore one track | 21.02 ms | 4.90 ms | 76.7% |

We ran 20 pairs of release benchmarks, alternating the baseline (`bc278a4`) and the reviewed code (`5a44eac`) after competing performance tests stopped. Each cell reports the median of 20 five-cycle medians. Timings cover desktop backend work through durable publication on a temporary library with an empty queue. They exclude preview, provider calls and painting.

Across 20 runs of 64 alternating removals and restores, median run p50 was **4.92 ms** and median run p95 was **5.14 ms**. Edit 65 wrote a full checkpoint in **22.55 ms** (median). The 32 KiB journal limit can trigger an earlier checkpoint. Median reload took 22.74 ms with a clean checkpoint and 42.07 ms with 64 journaled edits. That is a **19.33 ms** increase at the structural limit in this fixture. Reload always ran after the clean measurement, so the difference includes any timing effects from the preceding writes. The slowest reloads were 28.08 ms and 44.16 ms respectively.

### [#176](https://github.com/open-cli-collective/Retune/pull/176) · Local track decisions and playback exclusions

| Local work on 50,000 tracks | Before | After | Change |
| --- | ---: | ---: | ---: |
| Resolve two active IDs | 1.203 ms | 0.125 µs | −99.99% |
| Preview a two-track merge | 3.466 ms | 0.178 ms | −94.9% |
| Merge into the first selected track | 3.370 ms | 4.63 µs | −99.86% |
| Remove two tracks | 2.100 ms | 2.75 µs | −99.87% |
| Undo merge | 584 µs | 3.46 µs | −99.4% |
| Project 100 removed tracks | 6.363 ms | 1.030 ms | −83.8% |
| Restore one track | 0.709 µs | 0.959 µs | +0.250 µs |
| Exclude 500 IDs from playback order | 50.83 ms | 0.789 ms | −98.4% |

Release medians of 11 samples in `audit_track_edit_library` and `audit_track_edit_queue` against the original code with the harness at `09134ec`. The synthetic catalog has 5,000 saved albums. The two selected tracks start halfway through a packed catalog with IDs matching positions. Sparse IDs can require a scan. Each edit retains an older snapshot. Preview and Removed Tracks include obtaining membership from an already published snapshot. Queue measurements cover filtering the pinned order, including batch lookup construction. These are overlapping component timings before persistence, IPC and paint, so they stay outside the cumulative interaction totals. The restore algorithm is unchanged.

The final run used one test thread. Separately, `audit_track_edit_publication` ran five cycles with a temporary desktop overlay, empty playback queue and no network calls. Medians through durable publication were **20.18 ms** for merge, **20.08 ms** for undo, **21.00 ms** for removing one track and **20.92 ms** for restoring it. Reload matched the final live library. These absolute timings have no pre-change baseline.

### [#175](https://github.com/open-cli-collective/Retune/pull/175) · Spotify browsing and explicit library edits

| Local work with 50,000 tracks | Before | After | Less time |
| --- | ---: | ---: | ---: |
| Mark search results with complete membership | 1.453 ms | 0.792 µs | 99.95% |
| Mark search results before a complete sync | 2.564 ms | 0.703 ms | 72.6% |
| Project a known album, fresh URI index | 2.857 ms | 0.742 ms | 74.0% |
| Project a known album, warm URI index | 2.857 ms | 2.833 µs | 99.9% |
| Project an unfamiliar album, warm URI index | 70.38 ms | 1.383 ms | 98.0% |
| Match unfamiliar tracks during an album save | 41.04 ms | 3.542 ms | 91.4% |

Release medians of 15 samples after warmup on synthetic data. `audit_spotify_browse` compares the original code at `a5b0215` with the new projection. Search marks ten albums and ten tracks, including the previous membership copy. Known albums use the final 12 library records. Unfamiliar albums have 12 unknown URIs and no matching titles. The fresh-index case starts a new library session per sample. `audit_save_matching` compares the extracted matcher at `11e9a2f` with the title prefilter. Timings exclude Spotify requests, durable writes, IPC and rendering. These component costs stay outside the cumulative interaction totals.

### [#174](https://github.com/open-cli-collective/Retune/pull/174) · Spotify library sync orchestration

| 10,000 saved Spotify tracks | Before | After | Less time |
| --- | ---: | ---: | ---: |
| Rebase membership, unchanged | 2.199 ms | 0.132 ms | 94.0% |
| Rebase after 10 removals and 10 additions | 2.161 ms | 0.124 ms | 94.3% |
| Prepare unchanged candidate | 15.38 ms | 9.77 ms | 36.5% |
| Unchanged preparation through publication | 27.12 ms | 23.43 ms | 13.6% |
| Toggle enabled during unchanged sync | 20.92 ms | 14.78 ms | 29.4% |
| Prepare changed candidate | 19.03 ms | 11.74 ms | 38.3% |
| Changed preparation through publication | 94.25 ms | 91.97 ms | 2.4% |
| Toggle enabled during changed sync | 98.76 ms | 96.36 ms | 2.4% |
| Construct and aggregate 200 progress batches | 1.232 ms | 0.625 µs | 99.95% |

Release `audit_sync_contention` against `02f88c3` with the same harness, five alternating runs per build after other tests finished. Medians of medians with 21 rebases and nine durable operations per case per run. The toggle persists an edit on a concurrent thread. Changed sync still pays for the three-file journal. Its small timing differences overlap across runs.

Separate `audit_sync_progress` medians over 21 samples cover building and aggregating counts for 200 batches of 50 synthetic tracks. Network time, IPC and paint are excluded. These overlapping operations stay outside the cumulative interaction sums.

After review, candidate preparation moved to a blocking worker. Five follow-up release runs including the handoff measured **9.80 ms** for unchanged preparation, **23.02 ms** through publication and **15.36 ms** for the concurrent toggle. Changed sync measured **12.13 ms**, **87.23 ms** and **91.94 ms** respectively. These are separate confirmation runs. The alternating comparison above predates the handoff.

### [#173](https://github.com/open-cli-collective/Retune/pull/173) · Playlist lifecycle and mutation orchestration

| Release fixture with 5,000 playlists | Before | After | Less time |
| --- | ---: | ---: | ---: |
| Reverse sidebar order, including candidate clone | 19.301 ms | 0.871 ms | 95.5% |
| Match 5,000 summary IDs, including index construction | 18.626 ms | 0.196 ms | 98.9% |
| Project the newly created playlist | 165.291 µs | 42 ns | >99.9% |
| Acquire the sync base | 254.458 µs | 41 ns | >99.9% |

`audit_playlist_lifecycle` reports medians of 15 warm release samples with synthetic empty playlists and reversed IDs. These are separate local operations. Network time, durable writes and rendering are excluded. The last two rows isolate work avoided by projecting one row and pinning an immutable generation. The cumulative interaction totals stay unchanged.

### [#172](https://github.com/open-cli-collective/Retune/pull/172) · Predictive preloading and transport preferences

| Playlist hint lookup in 50,000 tracks | Before | After |
| --- | ---: | ---: |
| Warm index, first row | 2 ns | 10 ns |
| Warm index, last row | 88.72 µs | 10 ns |
| Warm index, playlist-only miss | 84.43 µs | 10 ns |
| Cold index, last row | 129.77 µs | 87.07 µs |
| Cold index, playlist-only miss | 102.74 µs | 83.17 µs |
| Indexed rows materialized for a fresh two-row step hint | 2 | 0 |

Release `audit_transport_playlist_lookup` reports the median of 25 batches of 100 repeated URI lookups. The warm path reuses the existing index. Cold hints still scan without building one, so timing differences there may reflect system load. First-row scans are cheaper than hashing. Nanosecond timings are approximate. These are lookups only, excluding playlist access, dispatch, network and audio. The row count is a structural comparison covered by a lazy queue test.

| Apply Repeat, in-memory settings store | Before | After |
| --- | ---: | ---: |
| Unchanged, default layouts | 1.00 µs | 0.125 µs |
| Unchanged, 250 custom layouts | 175.88 µs | 0.125 µs |
| Changed, default layouts | 9.67 µs | 9.83 µs |
| Changed, 250 custom layouts | 271.96 µs | 264.96 µs |

Release `audit_transport_preferences` compares the shared controller before and after skipping unchanged settings copies. Median of 11 paired runs of 25 commands per case. Unchanged commands still check recovery and retry live application. Changed preferences still normalize, validate, save and publish. There is no claim of faster filesystem writes or first audio.

### [#171](https://github.com/open-cli-collective/Retune/pull/171) · Native playback request resolution and execution

| Resource resolution, warm URI index | Before | After | Less time |
| --- | ---: | ---: | ---: |
| First library row | 0.25 µs | 0.13 µs | 50.0% |
| Last library row | 114.71 µs | 0.17 µs | 99.9% |
| Last playlist-only row | 160.92 µs | 75.46 µs | 53.1% |
| Last 20 library rows | 740.38 µs | 1.50 µs | 99.8% |
| Mixed 5,000 rows | 1.765 ms | 0.738 ms | 58.2% |
| Explicit 50,000 library rows | 9.253 ms | 5.784 ms | 37.5% |

Release `audit_playback_resolution_costs` medians of seven runs with 50,000 library and 50,000 playlist rows. The baseline uses the original scan with the same warm index available. Sub-microsecond results are approximate. These are explicit resource requests, distinct from normal indexed library playback. The fake provider test also verifies that two identical misses use one fetch instead of two.

| Native request through missing-authorization effects | Median | p95 |
| --- | ---: | ---: |
| Filtered library, 100 rows on worker | 18.13 µs | 22.25 µs |
| Same selection resolved inline | 13.04 µs | 16.08 µs |
| One explicit resource | 16.92 µs | 21.33 µs |
| Reversed 10,000-row playlist, cold mapping after login claim | 1.768 ms | 1.969 ms |
| Same playlist, warm mapping on direct start | 42.04 µs | 49.75 µs |

25 release runs of the offline headless host per configuration. The filtered selection took 28.0% less median time with inline resolution. Playlist measurements include different starting conditions and are separate observations. No IPC, live sign-in, network or first audio is timed.

### [#170](https://github.com/open-cli-collective/Retune/pull/170) · Pending playback and authorization retries

| Sorted playlist, authorization on advance | Before | After |
| --- | ---: | ---: |
| Webview playlist reads including initial display | 2 | 1 |
| Webview play commands including initial start | 2 | 1 |
| Webview pending prompt checks on advance | 0 | 1 |

| Offline native host, 25 release runs | Median | p95 |
| --- | ---: | ---: |
| Defer 10,000 positions, admit login and reclaim order | 2.333 µs | 2.750 µs |
| Play through missing authorization, 100 tracks | 44.13 µs | 105.79 µs |
| Check connection and claim authorized retry | 0.208 µs | 0.375 µs |
| Retry through another missing authorization prompt | 8.58 µs | 13.00 µs |

The desktop interaction fixture counts commands after subscription. Each main window subscription also checks once for an existing prompt. The native host checks that the positions allocation survives login and exercises the real controller with empty credentials. The first prompt took 50.50 µs in #168 and 44.13 µs here, with p95 rising from 57.04 to 105.79 µs. No first-prompt speedup claimed. Retry uses the warmed controller. Timings exclude IPC, network, browser sign-in and audio startup.

### [#168](https://github.com/open-cli-collective/Retune/pull/168) · Native playback and Spotify lifecycle

| Offline native workflow | Median | p95 |
| --- | ---: | ---: |
| Project 50,000 tracks and index source positions | 3.049 ms | 3.485 ms |
| Search and select | 1.572 ms | 1.907 ms |
| Prepare 100-track queue | 5.46 µs | 5.92 µs |
| Configure and replace client, reject stale work | 10.96 µs | 13.50 µs |
| Play request through missing-authorization effects | 50.50 µs | 57.04 µs |
| Remove configured provider | 2.29 µs | 2.75 µs |
| Missing file through asynchronous error callback | 98.25 µs | 113.04 µs |
| Simulated completion and in-memory play count through drain | 30.38 µs | 35.46 µs |

25 fresh invocations of the release `headless` example on macOS after one warm-up. Each stage reports its own elapsed time, with nearest-rank p95. The controller uses empty in-memory credentials and no output device. The host supplies synthetic completion and listening facts. Times exclude process startup, catalog generation, temporary directory setup, real authorization, UI, network, disk persistence and audio output. These new baselines stay outside the fixed totals.

### [#164](https://github.com/open-cli-collective/Retune/pull/164) · Library edits during Spotify sync

| 10,000 saved Spotify tracks | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| Toggle enabled during unchanged sync | 105.61 ms | 21.65 ms | 79.5% |
| Unchanged sync, preparation through publication | 101.32 ms | 29.32 ms | 71.1% |
| Unchanged candidate preparation | 25.67 ms | 15.59 ms | 39.3% |
| Toggle enabled during changed sync | 105.46 ms | 99.47 ms | 5.7% |
| Changed sync, preparation through publication | 101.23 ms | 95.26 ms | 5.9% |
| Changed candidate preparation | 25.71 ms | 18.61 ms | 27.6% |

Release `audit_sync_contention`, five interleaved runs of nine samples per case, medians of medians against `62ffba0` with the same harness. A concurrent worker reads the published snapshot and toggles the first track as preparation begins under the library transaction. The changed case also updates a different track’s genre. Each sample verifies the reloaded library. Snapshot acquisition stayed around 42 ns. Edit timings include the durable write. Sync timings exclude network, account checks, membership reconciliation and UI. The operations overlap.

In an earlier run, an experiment with concurrent component writes reduced the changed-sync edit from 100.54 to 97.81 ms. We kept sequential writes to avoid additional failure paths for this small difference.

### [#228](https://github.com/open-cli-collective/Retune/pull/228) · Spotify playback and output backpressure

Retune `f2ed4ba3` with librespot `d64750b` compared with Retune `dea1fe86` and [the pinned fork through def6853](https://github.com/rianjs/librespot/compare/d64750b...def6853). These figures include the earlier decoder and download changes picked up with the pin.

| Median per 60 s of playback | Main | Integrated | Reduction |
| --- | ---: | ---: | ---: |
| Cached interrupt wakeups | 5,736 | 5.5 | 99.9% |
| Cached context switches | 20,170 | 3,558.5 | 82.4% |
| Cached process CPU | 809.39 ms | 366.47 ms | 54.7% |
| Streamed interrupt wakeups | 5,787.5 | 32.5 | 99.4% |
| Streamed context switches | 20,857.5 | 4,404.5 | 78.9% |
| Streamed process CPU | 801.93 ms | 560.24 ms | 30.1% |

Two release runs per arm in reverse orders on Apple Silicon. The harness compiled each revision’s player, Retune sink, resampler and CPAL output. It used generated six-minute stereo Vorbis noise with synthetic metadata and key responses, zero stream gain, and either a private cache or a localhost range server. Opening and tail ranges arrived immediately. Middle responses delivered 8 KiB every 70 ms. The 60 s windows started after warmup. Both arms consumed the same total sample count per mode with zero short buffers. CPU readings are provisional due to varying background work.

Including startup, each streaming trial made 79 → 3 range requests. From load dispatch to 20,000 interleaved samples consumed at 48 kHz, the median was 7,463.5 → 300.5 ms. Main exceeded the initial five-second startup limit twice. Both arms then used a 30-second limit. The timing includes about 208 ms of playback and 20 ms polling granularity. The server magnifies the cost of the old midpoint probes. Live Spotify, physical speaker latency and the UI are outside the measurement.

Each pair below identifies the Retune and librespot sources in that order. The harness combined them independently of the manifest pin. For experiments built from working copies, the hashes identify the commits containing the measured code.

| Experiment | Earlier | Later |
| --- | --- | --- |
| 50 ms polling vs device signaling and steady gain | `aadc7cce` / `40b6054` | `f7d81d3d` / `d87b4c3` |
| Render loop | `e7eef3e9` / `d87b4c3` | `f7d81d3d` / `d87b4c3` |
| First callback allocation | `aadc7cce` / `40b6054` | `5811be8d` / `d87b4c3` |
| Pause, resume and seek | `f7d81d3d` / `d87b4c3` | `879ae5f3` / `a27848d` |
| Gapless handoff | `aadc7cce` / `40b6054` (polling), `879ae5f3` / `a27848d` (uniform reserve) | `d99a4298` / `c54c0b6` |
| Slow opening batches | `879ae5f3` / `a27848d` | `d99a4298` / `def6853` |

These separate experiments stay outside the fixed interaction totals.

- Against the 50 ms polling version, median cached interrupt wakeups fell from 5,334.5 to 5 in five minutes. Four-minute HTTP context switches rose from 15,824 to 16,883.5 despite fewer interrupt wakeups. CPU results varied by run.
- A steady-gain 2,048-frame stereo float render including ring writes fell from 5.34 to 0.35 µs. Pre-initializing the queue mutex moved a 64-byte first-use allocation off the device callback.
- In 150 back-to-back pause/play pairs the median until both events arrived fell from 624.918 to 0.054 ms. Normal pauses took 60.35 → 63.07 ms and ordinary seeks 6.09 → 6.88 ms. An 8 ms injected caller delay caused post-seek audio loss in 124/150 trials before serialization and 0/150 after.
- With a 400 ms delayed gapless handoff, a uniform 350 ms reserve produced 16 short buffers over 39 transitions. Raising the final reserve to 475 ms restored zero, matching polling. Both policies delivered all 57.6 million samples in separate ten-minute tests with 0–240 ms handoffs.
- With slower 8 KiB HTTP fragments, three-second outages and 180 ms decoder stalls, two four-minute runs produced 19 and 18 short buffers before progressive opening batches. Both repeats produced zero after the change.

### [#245](https://github.com/open-cli-collective/Retune/pull/245) · Spotify streaming and cache follow-up

Retune `8c5cdd02` → `66853be7`, [librespot 4063529 → 2934cc0](https://github.com/rianjs/librespot/compare/4063529...2934cc0). The [experiment report](audio-cache.md) has the four direct comparisons, profiles, controls, individual commits and tradeoffs. These supplemental measurements overlap the next section and stay outside the fixed totals.

| Operation | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| Ordinary open, 160 ms response | 509.86 ms | 446.63 ms | 12.4% |
| Repeat selection during opening, same link | 512.54 ms | 266.44 ms | 48.0% |
| Five startup seeks, 55 ms response | 1,399.78 ms | 909.15 ms | 35.1% |
| Requests for that burst | 20 | 11 | 45.0% |
| Five startup seeks, delayed metadata and key | 1,165.66 ms | 600.33 ms | 48.5% |
| Bytes sent during a five-second pause, 55 ms response | 8,123,810 | 279,325 | 96.6% |
| Mean requests through cache completion after four seeks | 83 | 56 | 32.5% |
| Inventory and index, 10,000 files, directory-entry metadata reuse and path moves | 30.51 ms | 23.87 ms | 21.8% |

The first five rows use both measured endpoint builds with a shared loopback bandwidth limit and a silent Retune sink. The remaining rows isolate changes. An ordinary 55 ms open remained flat at 183.80 → 185.44 ms. During two pairs of full-file seek runs, short callbacks in the eight post-seek windows fell from 110 to zero. Mean time to the first post-seek write was flat. Pausing delays full cache completion, and a speculative end-page read can cost extra bytes on a skipped track.

In the first three seconds, 27 of 40 constrained starts on the original fork had at least one short callback (185 total). Immediately before the final refill fix, 29 of 40 did (226 total). The measured build at `2934cc0` had zero in 40. The fast control had zero in ten on each revision. The original runs were separate. The latter two alternated. A 360 ms skip on the 180 / 95 ms profile cost one additional request and 8 KiB. The measured build at `2934cc0` completed a six-minute track with repeated three-second outages and eight pauses, then replayed from a byte-identical cache without another request.

### [#245](https://github.com/open-cli-collective/Retune/pull/245) · Reusing Spotify opens and keeping cache accounting consistent

Retune `8c5cdd02` → `a4b617ce` and [librespot 4063529 → 03b49c1](https://github.com/rianjs/librespot/compare/4063529...03b49c1). Exploratory release runs on Apple Silicon, AC power, with other build, VM and indexing activity. These supplemental measurements share work with other rows and stay outside the fixed totals.

| Cold operation | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| Same-track hint during opening, target bytes sent | 261,686 | 130,843 | 50.0% |
| Second selection while opening, 55 ms response delay | 185.94 ms | 125.91 ms | 32.3% |
| Five startup seeks, 55 ms response delay | 1,382.39 ms | 1,130.09 ms | 18.3% |
| Same burst, target range requests | 20 | 15 | 25.0% |
| Second selection while opening, 160 ms response delay | 502.02 ms | 335.31 ms | 33.2% |
| Five startup seeks, 160 ms response delay | 3,456.18 ms | 3,097.57 ms | 10.4% |
| Five startup seeks, delayed metadata and key | 1,196.03 ms | 850.09 ms | 28.9% |
| Five startup seeks, 300 ms response delay | 6,727.51 ms | 6,083.86 ms | 9.6% |

The release harness drove the fork's player with Retune's sink, resampler and silent 48 kHz consumer. A loopback HTTP range server supplied six minutes of seeded noise. Measure from the second selection or first scrub until the first observed sink write after the target Playing event. This excludes UI and physical device latency. A burst targets 40, 60, 80, 100 and 137 seconds, 42 ms apart. The two playback builds used the same harness, differing in the player through `09b6cf0`. Retune already filters most active hints, so the first row primarily covers direct player callers.

Medians of 13, 9, 9 and 5 alternating pairs respectively. Response delay / pacing per 8 KiB / time before acting were 55/4/55, 160/11/165, 30/3/140 and 300/26/410 ms. The third profile also added 85 ms of metadata work and a 180 ms key response. Ordinary cold selections showed no clear gain. They took 182.41 → 184.06 ms and 496.03 → 504.55 ms in the first two profiles. The first attempted fix locked the destination too early and increased bytes in the 55 ms burst. Interrupting the worker's seek through handoff kept a single opening request and reduced median target traffic from 695.8 to 687.8 KiB.

Correctness checks included five request boundaries and eight destination positions. Across 40 groups the first five decoded packet timestamps, lengths and sample hashes agreed with the reference, including a return to the original target. Switch and stop cases emitted no stale target packets. Tests targeting the eighth and eleventh requests originally fired after the initial position was already playing. Those cases were excluded and repeated at an initial position still seeking at both boundaries. A separate run of 240 two-second synthetic tracks with repeated hints and 400 ms handoffs consumed all 46,543,936 samples with zero short buffers.

A seek during opening no longer announces a second request ID. Selecting another track from pause also keeps the old queue muted until the cut. With 0/2/20 ms injected between caller release and dispatch, the baseline silent callback took old samples in 0/3/12 of 12 switches respectively. The paired fix in `03b49c1` and `a4b617ce` had zero in all three groups. The injected delay models an adverse scheduling window. Its frequency in ordinary use is unknown.

| Cache operation | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| Eviction index, 10,000 synthetic paths | 4,098,416 B | 2,442,424 B | 40.4% |
| Insert those paths, index only | 3.535 ms | 1.395 ms | 60.5% |
| Open directory and collect 10,000 IDs | 34.950 ms | 30.598 ms | 12.5% |
| Read 10,000 quality records | 1.166 ms | 0.403 ms | 65.4% |
| Read 50,000 quality records | 5.691 ms | 2.090 ms | 63.3% |
| Clear 41 of 4,096 files and count survivors, no live session | 18.028 ms | 12.589 ms | 30.2% |

The index benchmark used 21 alternating pairs with the extracted eviction structure and a counting allocator. Bytes are live allocation requests for the structure alone. The directory test used the actual cache and inventory modules, 256 buckets of empty files, seven alternating runs of 15 warm scans. Quality reads used seven alternating runs of 13 reads per size with deterministic mixed IDs. A 50,000-record read took 3.320 ms after just the ID change. Reserving space and reading rows directly brought it to 2.090 ms. No change to the file format, generation checks or syncs. Clearing used five pairs of five trials. The live path still rescans so it can include concurrent publications.

Four concurrent publishers raced across four IDs with a 4,000-byte cache limit. In three pairs of 200 trials, stale index totals fell from 376/600 to 0/600. Ordering final renames and removals increased median time for 200 contested trials from 764 to 999 ms. Ordinary operations stayed close in 15 pairs of 128 samples on a sparse 8 MiB download with a separate open reader. Median publication took 112.1 → 113.0 µs, a cache hit 10.17 → 10.27 µs and removal 683.1 → 683.6 µs. The lock excludes payload copies and cache hits.

### [#245](https://github.com/open-cli-collective/Retune/pull/245) · Spotify audio cache publication and quality tracking

Retune `d530c0c4` → `5146482d` with [librespot e18adbf → 4063529](https://github.com/rianjs/librespot/compare/e18adbf...4063529). These background operations stay outside the fixed interaction totals.

| Operation | Before (ms) | After (ms) | Time saved |
| --- | ---: | ---: | ---: |
| Publish 1 MiB | 1.025 | 0.143 | 86.0% |
| Publish 8 MiB | 5.132 | 0.119 | 97.7% |
| Publish 32 MiB | 21.335 | 0.149 | 99.3% |
| Open a 10,000-file audio cache | 43.167 | 35.841 | 17.0% |
| Add a quality record to 100 IDs | 8.997 | 8.059 | 10.4% |
| Add a quality record to 10,000 IDs | 17.039 | 8.968 | 47.4% |
| Add a quality record to 50,000 IDs | 50.977 | 8.969 | 82.4% |

Release builds on Apple Silicon, AC power, temporary directories, concurrent build and VM activity. Exploratory median of run medians with alternating order. The publication comparison used three pairs of 13 samples per size, with the playback reader still open. It measures the synchronous cache operation on the same volume, excluding download, scheduling and file verification. An atomic move avoids a full payload copy. If moving fails, the cache still copies the payload into a staging file before replacement.

Five Retune pairs used 11 opens per run (10,000 empty entries across 256 buckets, warm filesystem, no eviction) and 21 additions per starting size. Each addition changed one file ID. The first addition upgrades the old snapshot. The rest write a bounded set of new IDs. At 50,000 IDs, those 21 saves serialize 2,159,451 bytes instead of 45,159,933, based on the record layout. This excludes filesystem metadata. Full snapshots also occur on compaction, pruning or expanding the mask of a shared snapshot entry. All writes preserve file and parent synchronization.

### [#231](https://github.com/open-cli-collective/Retune/pull/231) · Interactive Spotify seeks and track changes

[librespot changes](https://github.com/rianjs/librespot/compare/def6853...e18adbf) with Retune `0afe241a` → `36dd46c4`. These are exploratory measurements on battery with other processes active. They stay outside the fixed interaction totals.

The release harness used Retune’s built-in Spotify sink, converter and a silent 48 kHz consumer. A localhost range server served six minutes of synthetic Vorbis noise. Metadata and key responses were synthetic and immediate. Times run from the last command to the first observed increase in samples written after the target Playing or Seeked event. This can include a later write and excludes device latency. No live Spotify or frontend timings are implied.

**Cold destination.** Five trials per build in alternating order. Every response waited 35 ms and every 8 KiB fragment waited 4 ms. A switch interrupted a seek to 226 s after 65 ms. The hinted switch also included a preload 30 ms before the load. Values are medians.

| Operation | Before | After |
| --- | ---: | ---: |
| Cold switch without a seek | 139.20 ms | 139.52 ms |
| Switch during seek | 373.80 ms | 137.76 ms |
| Six immediate selections during seek, final target | 375.08 ms | 140.07 ms |
| Hinted switch during seek | 339.60 ms | 138.13 ms |
| Single uncached seek | 299.20 ms | 263.37 ms |
| Switch to first request for the new track during seek | 232.88 ms | 1.82 ms |
| Last successful old-track server write after switch | 236.85 ms | 5.11 ms |
| Old-track bytes written after switch | 296 KiB | 16 KiB |
| Unused hint, bytes written in 900 ms | 1,159,937 B | 130,843 B |
| Selecting a ready hint | 0.45 ms | 0.41 ms |

Server writes can include in-flight data. Counts cover the command through 80 ms after the observed sink write except for the separate 900 ms hint window. The six-selection test checked all six request IDs. Direct cold starts and ready hints were effectively unchanged.

**Blocking reads.** Five earlier and five later trials with immediate prefix and tail responses and 12 ms per 8 KiB in the middle. The replacement seek landed at 137 s. The burst included six intermediate positions. A separate three-pair starvation test delayed the old track’s first middle range by 850 ms per fragment.

| Operation | Before | After |
| --- | ---: | ---: |
| Second uncached seek | 9,784.11 ms | 790.69 ms |
| Eight-position scrub | 14,102.18 ms | 783.01 ms |
| Seek events per burst | 8 | 1 |
| HTTP requests per burst including startup | 30 | 10 |
| Switch while seeking | 401.46 ms | 2.40 ms |
| Switch during a stalled ordinary packet read | 650.80 ms | 5.85 ms |

**What changed.** Promoting the decoder’s first missing byte brought the burst to 4,294 ms. Coalescing queued scrubs brought it to 1,445 ms. Waking the active read brought it to 1,087 ms. Publishing smaller batches through the Ogg probe window reduced the wait further. These timings overlap and cannot be added.

- Across five pairs, interrupting a manual replay at a nonzero position reduced a subsequent switch from 712.48 ms to 2.36 ms. Pause, ordinary seek and automatic load remain ordering barriers.
- Explicit stop releases preloads. In five pairs with a queued output and a speculative load, cutting the queue reduced time to Stopped from 575.19 ms to 0.13 ms. Automatic completion still drains the output. Across 16 cached synthetic tracks with 400 ms handoff delays, all 3,102,930 interleaved samples reached the silent consumer. No output buffer ran short between the first and last end events.
- Holding back speculative read-ahead and finishing the opening response alongside a demanded end-page probe avoided a duplicate prefix request. In two high-latency runs with 300 ms responses and 110 ms per 8 KiB, waiting for the next decoder read after selection produced 14 and 15 short output buffers over 3.2 seconds. Priming on selection produced zero in both runs.
- We rejected fixed random-access probes that increased request counts and an eager end-page request that saved about 18 ms on direct loads but increased requests from 10 to 15 over a sequence of 50 ms skips. The latter experiment ran during compilation. Treat its timing as directional.

## Last.fm importer

| Action | Before (ms) | After (ms) | Time saved (ms) | Reduction | Evidence |
| --- | ---: | ---: | ---: | ---: | --- |
| Filter importer in WebKit | 154 | 50 | 104 | 67.5% | [#86](https://github.com/open-cli-collective/Retune/pull/86) |
| Project all 20,445 batches across 21 pages, cold | 86.7 | 30.4 | 56.3 | 64.9% | [#105](https://github.com/open-cli-collective/Retune/pull/105) [#106](https://github.com/open-cli-collective/Retune/pull/106) |
| Construct cached release detail | 155.34 | 0.06 | 155.28 | >99.9% | [#108](https://github.com/open-cli-collective/Retune/pull/108) [#121](https://github.com/open-cli-collective/Retune/pull/121) [#122](https://github.com/open-cli-collective/Retune/pull/122) |
| Accept a matched row through durable enqueue | 175.92 | 12.34 | 163.58 | 93.0% | [#105](https://github.com/open-cli-collective/Retune/pull/105) [#121](https://github.com/open-cli-collective/Retune/pull/121) [#122](https://github.com/open-cli-collective/Retune/pull/122) [#126](https://github.com/open-cli-collective/Retune/pull/126) |
| Prepare offline match requests and distinct counts | 1,207.09 | 42.81 | 1,164.28 | 96.5% | [#107](https://github.com/open-cli-collective/Retune/pull/107) |
| Skip 20 completed batches and clear durable cursor | 1,354.09 | 8.99 | 1,345.1 | 99.3% | [#107](https://github.com/open-cli-collective/Retune/pull/107) |
| Check unchanged backlog | 6,485.68 | 1.51 | 6,484.17 | >99.9% | [#109](https://github.com/open-cli-collective/Retune/pull/109) |
| Update resident review for one unresolved repeat † | 6,170 | 4.34 | 6,165.66 | 99.9% | [#110](https://github.com/open-cli-collective/Retune/pull/110) [#111](https://github.com/open-cli-collective/Retune/pull/111) [#113](https://github.com/open-cli-collective/Retune/pull/113) |
| Add a new title to an existing release in a warm review † | 6,108 | 93.29 | 6,014.71 | 98.5% | [#110](https://github.com/open-cli-collective/Retune/pull/110) [#112](https://github.com/open-cli-collective/Retune/pull/112) [#113](https://github.com/open-cli-collective/Retune/pull/113) |

The review benchmarks used isolated copies of a 38,319-row session with 20,445 batches. They measure local work. Accept ends at durable enqueue, before Spotify calls. The filter row comes from the earlier frontend fixture. For mapped plays, three remote listens now add three plays directly to the library without opening review. Polling and the submission grace period still affect when the change appears ([#109](https://github.com/open-cli-collective/Retune/pull/109)).

† These two comparisons span releases of the same backlog audit. The runs start with 800 plays across 400 sources. Later runs process seven repeats before adding a new title instead of one. Treat these as directional endpoint comparisons. The repeat fell from 6,170 → 156.6 → 4.61 → 4.34 ms. The new title fell from 6,108 → 1,974 → 302.07 → 93.29 ms. Both exclude the separate sync checkpoint.

### [#188](https://github.com/open-cli-collective/Retune/pull/188) · Reusing recovery fingerprints after restart

| Local operation | Before (ms) | After (ms) | Change | Faster pairs |
| --- | ---: | ---: | ---: | ---: |
| 10k first mapped sync | 28.86 | 23.27 | −19.4% | 8/8 |
| 50k first mapped sync | 50.20 | 24.68 | −50.8% | 8/8 |
| 50k warm mapped sync | 26.33 | 25.00 | −5.1% | 4/8 |
| 50k first empty sync | 9.64 | 9.68 | +0.5% | 4/8 |
| 10k full checkpoint | 19.00 | 18.24 | −4.0% | 13/16 |
| 50k full checkpoint | 21.21 | 27.73 | +30.8% | 0/16 |
| 10k startup file load | 12.83 | 12.86 | +0.2% | 5/16 |
| 50k startup file load | 30.04 | 30.05 | <0.1% | 7/16 |
| 50k file load + first mapped sync | 80.48 | 54.57 | −32.2% | 8/8 |
| 50k save + file load + first mapped sync | 101.76 | 81.74 | −19.7% | 8/8 |

Eight alternating macOS release pairs of `audit_incremental_transaction`, d6da082 and 71893d9. Each fixture writes a full checkpoint, records a local play in another block, drops the owner and reopens startup files. Cold means the first sync of that new session with a completed cached page. Three mapped listens update one recording. The test checks counts and reloads durable state. No network, UI, OS cache flush or fixture setup is timed. Other workstation activity continued.

Save and file load pool the empty and mapped fixtures. Combined timings are medians of per-fixture sums. Warm timings use 11 subsequent windows per run. Percentages use unrounded samples. The 50k index adds about 16.4 KiB. Full saves consistently cost more, while startup file loading and warm sync showed no consistent change.

In a separate 100k-track writer experiment, streaming reduced median peak process footprint from **98.63 to 46.17 MiB** (−53.2%). Five alternating process pairs of `audit_indexed_checkpoint_sink` with macOS `/usr/bin/time -l` compared buffering and streaming the same indexed format. Each process wrote three 19,400,191-byte checkpoints. This isolates the writer. Background transactions remain outside the interactive totals.

### [#185](https://github.com/open-cli-collective/Retune/pull/185) · Incremental mapped play transactions

| Completed Last.fm window | Before (ms) | After (ms) | Change | Faster pairs |
| --- | ---: | ---: | ---: | ---: |
| Three mapped plays, 10,000 tracks, first | 47.83 | 35.98 | −24.8% | 5/6 |
| Three mapped plays, 10,000 tracks, warm | 56.42 | 30.13 | −46.6% | 6/6 |
| Three mapped plays, 50,000 tracks, first | 72.09 | 60.93 | −15.5% | 5/6 |
| Three mapped plays, 50,000 tracks, warm | 76.52 | 30.97 | −59.5% | 6/6 |
| Empty, 10,000 tracks, warm | 13.27 | 13.49 | +1.7% | 3/6 |
| Empty, 50,000 tracks, warm | 12.59 | 13.31 | +5.8% | 1/6 |

Release `audit_incremental_transaction` on macOS, comparing 2f5095e and bc17548. Six alternating pairs after excluding the initial pair that overlapped the headless build. Other workstation activity continued. First is the median first window per fresh fixture, including initial fingerprint construction. Warm is the median of six run medians with 11 subsequent windows each. Percentages use unrounded timings.

Each synthetic window starts with a completed cached page and an existing durable library. Timing includes validation, reconciliation, persistence, receipt pruning, cache cleanup and review refresh. Network and fixture setup are excluded. The audit checks counts, cleared journals, no review work and library equality after reload. Empty windows bypass history persistence and showed a small slowdown. As in [#151](https://github.com/open-cli-collective/Retune/pull/151), background transactions stay separate from interactive totals.

### [#184](https://github.com/open-cli-collective/Retune/pull/184) · Applying history to merged tracks

| Last.fm local application | Before (ms) | After (ms) | Change |
| --- | ---: | ---: | ---: |
| Increment one recording | 0.128 | 0.128 | −0.3% |
| Apply one absolute count | 0.120 | 0.126 | +4.9% |
| Set genre and rating for one URI | 2.036 | 0.120 | −94.1% |
| Increment 12 URIs | 1.417 | 0.701 | −50.6% |
| Apply 12 absolute counts | 1.374 | 0.734 | −46.6% |
| Set genre and rating for 12 URIs | 2.008 | 0.732 | −63.6% |
| Increment 500 URIs | 56.800 | 0.762 | −98.7% |
| Apply 500 absolute counts | 57.820 | 0.744 | −98.7% |
| Set genre and rating for 500 URIs | 2.078 | 0.755 | −63.7% |

`audit_alias_history` targets the end of a synthetic 50,000-track library after merging the final two tracks. The single URI is an alias. Larger batches include both identities. Seven alternating release pairs, each with seven samples, report the median of run medians. Percentages use unrounded times. Single-count differences were within 6 µs. Library cloning, storage, provider requests and UI are excluded. These component timings stay outside the cumulative totals.

### Persistence, restart and edge cases

| Measurement | Before | After | Change | Evidence |
| --- | ---: | ---: | ---: | --- |
| First 1,000 batches, warm | 3.24 ms | 0.55 ms | 83.0% | [#105](https://github.com/open-cli-collective/Retune/pull/105) [#106](https://github.com/open-cli-collective/Retune/pull/106) |
| All pages, warm | 86.7 ms | 27.29 ms | 68.5% | [#105](https://github.com/open-cli-collective/Retune/pull/105) [#106](https://github.com/open-cli-collective/Retune/pull/106) |
| Repeat including durable sync | 160.63 ms | 14.35 ms | 91.1% | [#111](https://github.com/open-cli-collective/Retune/pull/111) |
| Repeat with importer closed, review only | 208.31 ms | 0.7 ms | 99.7% | [#111](https://github.com/open-cli-collective/Retune/pull/111) [#113](https://github.com/open-cli-collective/Retune/pull/113) |
| New title including sync checkpoint | 1,824.94 ms | 102.72 ms | 94.4% | [#112](https://github.com/open-cli-collective/Retune/pull/112) [#113](https://github.com/open-cli-collective/Retune/pull/113) |
| Typo comparison, 8,192-character artist labels | 728 ms | 1.23 ms | 99.8% | [#112](https://github.com/open-cli-collective/Retune/pull/112) |
| First new title after service restart | 1,176 ms | 90 ms | 92.3% | [#114](https://github.com/open-cli-collective/Retune/pull/114) |
| First new title when a full checkpoint is required | 1,320.33 ms | 226.01 ms | 82.9% | [#114](https://github.com/open-cli-collective/Retune/pull/114) |
| Review hydration | 229.34 ms | 108.16 ms | 52.8% | [#114](https://github.com/open-cli-collective/Retune/pull/114) [#116](https://github.com/open-cli-collective/Retune/pull/116) |
| Decode review checkpoint | 119.83 ms | 48.15 ms | 59.8% | [#116](https://github.com/open-cli-collective/Retune/pull/116) |
| Refresh cached release selections | 76.38 ms | 34.32 ms | 55.1% | [#116](https://github.com/open-cli-collective/Retune/pull/116) |
| Peak process memory in backlog audit | 992 MiB | 846 MiB | 14.7% | [#110](https://github.com/open-cli-collective/Retune/pull/110) |

Restart figures cover nine service restarts per build. The first structural update reads a 3.84 MB graph on demand. Saving the graph during initial import cost 16 ms. Missing or invalid graphs still require a cold build of about 1.3 seconds. The paired hydration rerun in [#116](https://github.com/open-cli-collective/Retune/pull/116) measured 232.44 → 108.16 ms. The table keeps the original baseline. Peak process footprint for isolated decoding and refresh rose from 283.86 to 289.45 MiB. The warm new-title and post-restart tests have separate baselines.

### Closed startup and search

| Measurement | Before | After | Change | Evidence |
| --- | ---: | ---: | ---: | --- |
| Closed service hydration | 94.77 ms | 5.88 ms | 93.8% less | [#117](https://github.com/open-cli-collective/Retune/pull/117) |
| Closed service ready and parked | 131.83 ms | 5.89 ms | 95.5% less | [#117](https://github.com/open-cli-collective/Retune/pull/117) |
| First access to parked rows | 90.99 ms | 93.37 ms | 2.6% slower | [#117](https://github.com/open-cli-collective/Retune/pull/117) |
| Build and encode 20,445 batches | 26.49 ms | 32.03 ms | 20.9% slower | [#117](https://github.com/open-cli-collective/Retune/pull/117) |
| Queue JSON | 8,078,180 B | 7,264,710 B | 10.1% smaller | [#117](https://github.com/open-cli-collective/Retune/pull/117) |
| First filter to matching DOM | 44.33 ms | 7.36 ms | 83.4% less | [#117](https://github.com/open-cli-collective/Retune/pull/117) |
| Subsequent settled filters to matching DOM | 27.66 ms | 7.24 ms | 73.8% less | [#117](https://github.com/open-cli-collective/Retune/pull/117) |

Closed startup uses a previously parked checkpoint with no pending jobs.
Medians cover 15 restarts per build. Missing or stale summaries still require
full hydration. The separate search experiment uses React in jsdom with
20,000 simulated batches, three first filters and 27 subsequent edits per
build. The original WebKit action above retains its own baseline.

The first Node filter for “night” across 19,617 active batches fell from
23.29 to 1.79 ms. It now finds 648 batches, up from 415, because the filter
includes pending titles and alternate scrobble labels. Subsequent filter
computation across mixed queries rose from 1.46 to 1.63 ms.

### Windowed review queue · [#118](https://github.com/open-cli-collective/Retune/pull/118)

| Measure | Before | After | Change |
| --- | ---: | ---: | ---: |
| Queue responses on open | 21 | 1 | 95.2% fewer |
| Full display rows on open | 20,445 | 64 | 99.7% fewer |
| Queue response JSON | 7,265,925 B | 237,465 B | 96.7% smaller |
| Rust projection and JSON encoding | 31.19 ms | 29.24 ms | 6.3% less |
| First queue response through matching DOM | 27.83 ms | 22.27 ms | 20.0% less |
| First filter through matching DOM | 8.95 ms | 6.54 ms | 26.9% less |
| Subsequent settled filters through matching DOM | 8.21 ms | 7.87 ms | 4.1% less |
| Artist order and JSON within the same snapshot | 3.22 ms first | 0.090 ms repeat | 97.2% less |

Rust medians cover nine warm iterations on the same 38,319-row copy, including
page envelopes. The initial window includes a full navigation index. Searching
for “night” and encoding the result IDs and first 64 rows took 0.58 ms.
Fetching and encoding 64 rows by ID took 0.028 ms.

The DOM measurements use 20,000 synthetic batches, pre-encoded JSON and a
mock gateway in jsdom. Twelve paired runs alternate which path goes first.
Each path has 12 opens, 12 first searches and 108 further edits. Rust execution,
native IPC and WebKit paint are excluded. The new JSON parsing boundary differs
from #117. These measurements stay separate from the cumulative actions.

### Incremental review projection · [#119](https://github.com/open-cli-collective/Retune/pull/119)

| Resident review operation | Full rebuild | Incremental | Less time |
| --- | ---: | ---: | ---: |
| Queue refresh with no edits | 34.06 ms | 0.412 ms | 98.8% |
| Rename one batch | 33.67 ms | 0.418 ms | 98.8% |
| Update one play count and timestamp | 33.69 ms | 0.421 ms | 98.7% |
| Archive or unarchive one batch | 33.59 ms | 0.428 ms | 98.7% |
| Recompute progress after invalidation | 12.51 ms | 4.34 ms | 65.3% |

The queue rows measure projection through JSON encoding **after** each edit.
Three release runs used an isolated 38,319-source, 20,445-batch review.
Medians include nine warm samples per case per run. Each incremental response
matched the paired full rebuild byte for byte. First opens and structural
replacements still rebuild. The progress row compares the previous three
scans with one pass. Unchanged reads reuse the counts.

A separate warm service benchmark for status and queue together took 0.264 ms
including serialization. It ran without the intervening full rebuild, so its
cache conditions differ. These figures exclude writes, account checks, native
IPC and rendering. They do not change the cumulative actions.

### [#120](https://github.com/open-cli-collective/Retune/pull/120) · Last.fm review session

| Warm refresh | Full index | Session | Full JSON | Session JSON |
| --- | ---: | ---: | ---: | ---: |
| Unchanged | 0.2505 ms | 0.00038 ms | 237,542 B | 129 B |
| Rename | 0.2499 ms | 0.0236 ms | 237,542 B | 475 B |
| Play count and timestamp | 0.2549 ms | 0.0253 ms | 237,542 B | 475 B |
| Archive toggle | 0.2595 ms | 0.0116 ms | 237,523 B | 439 B |

Both paths used the same incremental projection and cursor code. The control requested a full index. Three paired release runs measured projection through JSON encoding on a copy of a 38,319-source, 20,445-batch review. Medians cover nine warm iterations per run. Each reconstructed index matched its full counterpart.

Separately, parsing and applying a synthetic 20,445-entry index in Node took 1.100 ms versus 0.0021 ms for an acknowledgment and 0.646 ms for a rename (median of three run medians, 31 warm samples each). These timings exclude writes, native IPC and painting. Refreshes are supporting measurements outside the fixed action totals.

### [#121](https://github.com/open-cli-collective/Retune/pull/121) · Review drafts and acceptance

| Operation | Before | After | Less time |
| --- | ---: | ---: | ---: |
| Accept through durable enqueue | 22.576 ms | 13.275 ms | 41.2% |
| Selection membership, 250 rows | 0.0383 ms | 0.0116 ms | 69.6% |
| Selection membership, 1,000 rows | 0.503 ms | 0.042 ms | 91.7% |
| Selection membership, 5,000 rows | 14.15 ms | 0.331 ms | 97.7% |

The existing release acceptance audit ran three times per stage with three isolated enqueues per run on a copy of a 38,319-row, 20,445-batch session. The median fell to 16.945 ms after dropping the unused status response, then to 13.275 ms with narrower history lookup. This ends before Spotify work. The cached detail audit took 12.88 ms across 18 warm reads and made no provider calls. The action table keeps the original published baselines.

Selection timings are Node medians of 31 alternating synthetic samples with all rows selected, including index construction and membership checks. At 20 rows both paths took about 0.003 ms. These component measurements exclude IPC and rendering.

### [#122](https://github.com/open-cli-collective/Retune/pull/122) · Scoped review detail

| Local operation | Before | After | Less time |
| --- | ---: | ---: | ---: |
| Cached release detail | 12.881 ms | 0.056 ms | 99.6% |
| Accept through durable enqueue | 13.275 ms | 11.773 ms | 11.3% |

On the same 38,319-source, 20,445-batch review, removing aggregate status took the cached detail median to 8.172 ms. Restricting count work to visible groups took it to 1.754 ms. Portable row construction and scoped source lookup brought it to 0.056 ms. The serialized detail hash stayed identical after removing the unused status field.

Three release runs measured six warm reads each for one cached release without provider calls. This fast path has a single source and no count controls. Multi-source collections and network searches have different costs. Accept uses the median of nine isolated enqueues and excludes Spotify work. Neither measurement includes IPC or paint.

### [#123](https://github.com/open-cli-collective/Retune/pull/123) · Last.fm draft edits

| Edit | Before | After | Less time |
| --- | ---: | ---: | ---: |
| Publish a rating change | 69.59 ms | 1.25 ms | 98.2% |
| Publish a rename | 58.61 ms | 1.24 ms | 97.9% |
| Rating through writer completion | 214.49 ms | 108.62 ms | 49.4% |
| Rename through writer completion | 213.40 ms | 97.62 ms | 54.3% |

The release audit alternated edits in an isolated 38,319-source review. Each median covers five warm samples after one warmup. Every iteration waited for the queue to drain and verified the saved value by reloading the file outside the timed interval. Publication includes scheduling the writer. The longer measurement includes publication, so the two timings cannot be added. Neither includes IPC, UI updates or external account checks.

In-place publication alone took 1.15 ms for either edit, with writer completion at 157.09 ms for a rating and 155.07 ms for a rename. Sharing the immutable snapshot with the writer reduced completion time further. A reader that remains active through an edit can still trigger copy-on-write. These additional operations are outside the fixed scorecard totals.

### [#124](https://github.com/open-cli-collective/Retune/pull/124) · Last.fm draft persistence

| Isolated review operation | Full checkpoint | Draft overlay | Reduction |
| --- | ---: | ---: | ---: |
| Bytes written per warm edit | 84,377,495 | 137,252 | 99.84% |
| Rating, direct store call | 100.16 ms | 9.05 ms | 91.0% |
| Rename, direct store call | 100.47 ms | 8.95 ms | 91.1% |
| Rating through observed writer drain | 102.27 ms | 14.18 ms | 86.1% |
| Rename through observed writer drain | 103.31 ms | 14.18 ms | 86.3% |

Release medians on an isolated 38,319-source review, five warm samples per edit after one warmup. The direct comparison writes the same session first in full and then as a draft in a separate temporary store. The service comparison checks for drain every 10 ms and includes publication, which stayed near 1.2 ms. Each service iteration reloaded and compared the entire session outside the timed write. Median store reloads were 53–54 ms before and about 52 ms after. Treat that small difference as noise. These timings exclude IPC and rendering and do not contribute to the fixed action totals.

As a separate check, an optimized Rust harness called the desktop atomic writer with synthetic buffers on the same Mac. Alternating 128 bytes and 137,252 bytes for 31 warm replacements each gave median times of 9.87 ms and 9.92 ms. The writer syncs the file and parent directory. Reducing the payload further showed little benefit on this machine.

### [#125](https://github.com/open-cli-collective/Retune/pull/125) · Last.fm navigation ownership

| Navigation work | Before | After |
| --- | ---: | ---: |
| Filter and focus requests for a settled nonempty search with a selection | 2 | 1 |
| Successor calculations after acknowledged acceptance | 2 | 1 |

These are operation counts from the call paths. The 500-row interaction test checks that the winning filter issues no follow-up focus request. A separate test verifies concurrent reads share one pending cursor. No end-to-end latency claim or change to the fixed totals.

### [#126](https://github.com/open-cli-collective/Retune/pull/126) · Last.fm draft controls

| JSON command arguments | Before | After |
| --- | ---: | ---: |
| Save options, 1 mapped row | 216 B | 187 B |
| Save options, 1,000 mapped rows | 35,181 B | 187 B |
| Accept all 1,000 mapped rows on one page | 70,242 B | 35,248 B |

Node JSON serialization used synthetic 32-character source IDs, batch 1, Artist, Album, Rock, rating 4, content and counts enabled and whole album off. The new scope is 16 characters. These sizes exclude transport framing. The desktop also stops returning unused status on save.

On the isolated 38,319-source review, the median through durable enqueue was 12.339 ms (nine release samples, 11.291–14.653 ms) versus the earlier 11.773 ms. The first run of this change measured 12.457 ms across nine samples. Both runs exclude IPC, painting and provider calls. The consistent benefit here is smaller requests. The fixed action total uses the final run.

### [#127](https://github.com/open-cli-collective/Retune/pull/127) · Last.fm collection previews

| Coverage projection | Before | After | Less time |
| --- | ---: | ---: | ---: |
| 1,000 sources, 8 cached albums, 4 selected | 1,058.349 ms | 11.896 ms | 98.9% |

The existing release audit uses synthetic titles with 25 tracks per album, five timed samples after a warmup. Ranges were 1,051.543–1,063.964 ms and 11.735–15.219 ms. Both runs returned 100 matched rows, 900 unresolved and zero ambiguous. A separate test compares the optimized ranking with the existing matcher for 3,276 combinations of titles, spellings and preview splits. This measures local coverage and preview calculation, excluding provider calls, IPC and rendering. It is outside the fixed totals.

### [#128](https://github.com/open-cli-collective/Retune/pull/128) · Last.fm picker selection

| Picker operation | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| One track | 0.7928 ms | 0.1898 ms | 76.1% |
| 64 tracks in one batch | 39.5367 ms | 0.2190 ms | 99.4% |

Release `audit_picker_selection` on 5,000 synthetic batches, median of five runs after one warmup. In-memory selection only, excluding fixture cloning, storage, provider calls, transport and rendering. These separate diagnostics do not change the fixed importer workload.

### [#129](https://github.com/open-cli-collective/Retune/pull/129) · Last.fm picker hints and candidate pooling

| 1,000-row operation | Before | After |
| --- | ---: | ---: |
| JS suggestion and ambiguity checks per render | 3.293 ms | 0.078 ms |
| Rust picker hints per page projection | — | 0.170 ms |
| Serialized rows when all have suggestions | 570,361 B | 585,361 B |
| JS candidate pool for 1,000 selected rows | 0.977 ms | 0.078 ms |

Synthetic diagnostic timings, excluding IPC, React rendering and paint. Node 26 medians for three suggestion passes and one ambiguity pass over 100 selected tracks across four albums (10 samples), and reverse-order candidate pooling with 100 distinct URIs (51 samples). Release `audit_picker_hints` measures Rust projection separately (10 samples). Each suggestion adds 15 JSON bytes here. Rows without hints omit the fields. Ambiguities carry additional album and track positions plus ranking data. The fixed importer workload is unchanged.

### [#130](https://github.com/open-cli-collective/Retune/pull/130) · Manual Last.fm search preparation

| Manual search setup | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| Track | 0.88683 ms | 0.00542 ms | 99.4% |
| Album | 0.08263 ms | 0.05358 ms | 35.2% |

Release `audit_picker_search_setup`, medians of 31 samples after warmup. A three-track release is first in 5,000 synthetic batches with cached labels. The baseline uses the extracted plans before lookup optimization. Later source positions, missing batch metadata and wider releases can take longer. Excludes provider calls, candidate ranking, persistence, IPC and paint. These measurements are outside the fixed importer workload.

### [#131](https://github.com/open-cli-collective/Retune/pull/131) · Collection discovery and account checks

| Local operation | Before | After |
| --- | ---: | ---: |
| Classify 3 releases against 25 source rows | 0.16146 ms | 0.08075 ms |
| Read exact Spotify account ID with 50,000 saved tracks | 1,120.708 µs | 0.041 µs |

Release diagnostics `audit_discovery_classification` and `audit_collection_identity` compare both paths in process, with 11 and 21 timed samples respectively after warmup. Classification asserts identical candidate lists. Identity measures only the uncontended guarded ID read including disposal of the original snapshot copy. Text searches also skip one unused full collection membership build. No network, storage, IPC or paint is timed. These diagnostics are outside the fixed importer workload.

### [#132](https://github.com/open-cli-collective/Retune/pull/132) · Atomic collection previews

| Uncached album preview | Before | After |
| --- | ---: | ---: |
| Session mutation passes | 2 | 1 |
| Test-store median | 12.414 ms | 11.155 ms |
| Observed range | 10.209–12.656 ms | 9.682–12.216 ms |

Release `audit_collection_preview_commit`, 1,000 synthetic rows, 25 album tracks, 11 timed samples after warmup with fresh temporary stores. The test harness waits for durable writes. Production previously queued the first mutation, so the overlapping ranges do not establish an end-to-end speedup. The combined preview still awaits persistence. Excludes Spotify, IPC and paint. Outside the fixed importer workload.

### [#133](https://github.com/open-cli-collective/Retune/pull/133) · Selected album reranking

| Local reranking | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| 1,000 source rows, 4 selected albums, 100 selected tracks | 380.584 ms | 12.476 ms | 96.7% |
| Observed range | 376.619–390.350 ms | 12.268–12.674 ms | |

Release `audit_selected_album_rerank`, five timed runs after warmup on synthetic titles, 8 cached albums total. Both paths produced 100 mapped rows and 10 candidates per row. This measures the initial in-memory rerank, excluding fixture cloning, membership construction, persistence, provider calls, IPC and paint. The separate ranking test checks 252 combinations against full candidate ranking and ambiguity detection. The fixed importer workload is unchanged.

### [#134](https://github.com/open-cli-collective/Retune/pull/134) · Shared collection membership snapshots

| Last.fm membership lookup | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| First lookup | 15.84 ms | 2.44 ms | 84.6% |
| Warm median | 15.21 ms | 0.0059 ms | 99.96% |

Release `audit_collection_membership_lookup` checks 100 tracks and one album against 50,000 local tracks, 50,000 saved tracks (25,000 overlapping) and 10,000 saved-album tracks. One cold run and 11 warm samples include snapshot preparation and drop. Excludes network, persistence and UI. The lazy Spotify index retains one URI per distinct saved-album track until its snapshot is released. Detail pages also reuse these indexes. Fixed workload totals are unchanged.

### [#135](https://github.com/open-cli-collective/Retune/pull/135) · Batch-scoped collection edits

| Single album import toggle | Before | After |
| --- | ---: | ---: |
| Median in-memory edit | 12.165 ms | 0.0797 ms |
| Observed range | 11.973–16.861 ms | 0.077–0.094 ms |

Release `audit_collection_session_edit` with 5,000 unrelated batches and 50,000 unrelated candidates, 11 samples after warmup. Staging, change detection and publication cost 99.3% less with an unshared session. A concurrent reader still forces copy-on-write. Excludes locking, persistence, page projection and UI. Fixed workload totals are unchanged.

### [#136](https://github.com/open-cli-collective/Retune/pull/136) · Incremental full-album choice persistence

| Durable full-album checkbox save | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| Median | 25.91 ms | 9.45 ms | 63.5% |
| File bytes written per edit | 16,951,618 | 148 | >99.99% |

Release `audit_collection_choice_save` alternates one explicit choice on the 5,000 unrelated batch fixture from #135. Eleven timed saves after warmup, including atomic replacement and sync, followed by a full reload equality check. Observed ranges were 25.05–26.21 ms and 8.94–11.40 ms. Bytes are serialized file lengths, excluding filesystem metadata. Background save timing excludes queueing, rendering and network. Fixed workload totals are unchanged.

### [#137](https://github.com/open-cli-collective/Retune/pull/137) · Portable review pages and batch edits

| Review operation | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| Three-track detail after opening the queue | 0.0860 ms | 0.0130 ms | 84.9% |
| Combine two one-track batches | 0.7780 ms | 0.0850 ms | 89.1% |

Release `audit_portable_page`, medians of 21 samples after warmup on 5,001 batches with 50,000 unrelated candidates. The detail path reuses verified queue offsets from the first page. The combine path now retains unaffected batches in place. Excludes fixture setup, queue opening, live metadata, I/O and rendering. Fixed workload totals are unchanged.

### [#138](https://github.com/open-cli-collective/Retune/pull/138) · Portable incremental sync planning

| Local incremental sync checks | Before | After |
| --- | ---: | ---: |
| Five control reads with 25,000 unresolved plays | 6.595 ms | 0.515 µs |
| Partial Spotify account identity, 50,000 saved tracks | 1,153.83 µs | 0.0222 µs |

Release medians after warmup. `audit_sync_control_reads` measures worker, account, owner, checkpoint and active-window reads over 11 samples. The new path includes planning a current window. `audit_collection_identity` checks incomplete membership in 21 samples. The optimized paths average 1,000 repetitions per sample to resolve sub-microsecond timings. Excludes network, disk and UI. Fixed workload totals are unchanged.

### [#139](https://github.com/open-cli-collective/Retune/pull/139) · Portable import status and history checkpoints

| Import status and page handling | Before | After |
| --- | ---: | ---: |
| Uncached status projection, 25,000 untouched sources | 31.135 µs | 0.0763 µs |
| Explicit full-page clones from history checkpoint entry through cache serialization | 3 | 0 |

Release `audit_fresh_status`, median of 21 samples after warmup with 100 projections apiece. The shortcut applies to undecided reviews without archives or pending jobs. Excludes queue population, disk, networking and rendering. Page copies are source-level counts. The host now moves the owned page and serializes a borrowed reference. File and directory sync are unchanged. Fixed workload totals are unchanged.

### [#141](https://github.com/open-cli-collective/Retune/pull/141) · Borrowed Last.fm worker plans

| Frozen rows | Four plan copies | Borrowed dispatch | Full plan copies per run |
| ---: | ---: | ---: | ---: |
| 12 | 6.176 µs | 0.013 µs | 4 → 0 |
| 1,000 | 178.393 µs | 0.007 µs | 4 → 0 |

Release `audit_plan_dispatch`, median of 31 groups of 100. Compares the previous clone loop with portable dispatch using ready effects and checkpoints. Nanosecond timings are near the measurement floor. Excludes claim, persistence, network and effect work. No change to durable acceptance totals.

### [#144](https://github.com/open-cli-collective/Retune/pull/144) · Importer worker lifecycle and unchanged status checkpoints

| Worker control path | Before | After |
| --- | ---: | ---: |
| Two unchanged sync status clears | 19.803 ms | 0.064 ms |
| Empty queue and final pending check | 152.792 µs | 0.084 µs |

Release `audit_worker_controls`, 23-sample medians on an isolated initialized store. Identical status values avoid two rewrites after recovery and locking. The idle path skips entering a bulk review transaction with no cursor. The new measurement includes runner claim and release. Excludes scheduling, network and actual apply work. Sub-microsecond timings are sensitive to measurement noise.

### [#145](https://github.com/open-cli-collective/Retune/pull/145) · Portable history and sync orchestration

| History progress preparation | Before | After |
| --- | ---: | ---: |
| Live owner check and preparation for one invalidation | 0.967 µs | 0.893 µs |
| Discarded status views per notification | 1 | 0 |

Release `audit_progress_notification` on a synthetic one-row review, median of 31 groups of 100. Three repeat runs after the change measured 0.651–0.722 µs. This small component excludes event delivery, UI refresh, networking and persistence. History startup, retries and sync preflight now run through host interfaces.

### [#146](https://github.com/open-cli-collective/Retune/pull/146) · Ordered Last.fm page handoff and cancellation

| Four pages of 200 plays each | Before | After |
| --- | ---: | ---: |
| Median ordered handoff | 136.125 µs | 41.958 µs |
| p95 ordered handoff | 139.625 µs | 45.208 µs |
| Deep copies of parsed pages | 4 | 0 |

Release `audit_page_handoff`, 51 synthetic windows. The benchmark dispatches four concurrent tasks and consumes their prepared pages through ordered in-memory checkpoint callbacks. Excludes parsing, network and durable writes. The coordinator now cancels unfinished fetches on drop.

### [#147](https://github.com/open-cli-collective/Retune/pull/147) · Portable Last.fm storage and validated page reads

| Validated Last.fm history read | Before | After | Less time |
| --- | ---: | ---: | ---: |
| 4 pages, median | 1.901 ms | 1.041 ms | 45.2% |
| 4 pages, p95 | 4.253 ms | 1.261 ms | 70.3% |
| 100 pages, median | 25.829 ms | 12.960 ms | 49.8% |
| 100 pages, p95 | 27.041 ms | 15.936 ms | 41.1% |

Release `audit_storage_reads`, one warmup and 21 timed reads per size on synthetic files with 200 plays per page. Half the rows precede the history cutoff. Includes manifest and page validation, JSON decoding and filtered collection. Excludes writes, networking and rendering. The 100-page median was 12.958 ms before relocating the optimized reader to `retune-app`. This separate fixture leaves the cumulative action sets unchanged.

### [#148](https://github.com/open-cli-collective/Retune/pull/148) · Last.fm review parking and reopening

| Warm review, median | Before | Reuse spellings | Portable residency | Three quiet reruns |
| --- | ---: | ---: | ---: | ---: |
| Reopen, 20,000 plays over 1,000 titles | 8.222 ms | 3.062 ms | 2.165 ms | 2.175–2.257 ms |
| Reopen, 20,000 plays of one title | 6.825 ms | 1.797 ms | 0.717 ms | 0.851–0.914 ms |
| Reopen, empty | 0.144 ms | 0.141 ms | 0.132 ms | 0.171–0.310 ms |
| Park, 1,000 titles | 0.769 ms | 0.635 ms | 0.667 ms | 0.686–0.708 ms |
| Park, one title | 0.094 ms | 0.086 ms | 0.074 ms | 0.087–0.137 ms |
| Park, empty | 0.075 ms | 0.073 ms | 0.069 ms | 0.090–0.137 ms |

Release `audit_residency`, synthetic files, one warmup then 31 cycles per fixture. Reopening runs through the first leased snapshot, including checkpoint read and restoring counts. Parking includes summary persistence. The initial final run overlapped compilation. On three reruns after compilation, mixed reopen p95 was 2.508–2.717 ms (baseline 8.571 ms) and parking p95 was 0.766–0.845 ms (baseline 0.837 ms). Empty-review times varied and sometimes regressed. No claim of faster scheduling, UI rendering or cold startup. The fixed cumulative workloads are unchanged.

### [#149](https://github.com/open-cli-collective/Retune/pull/149) · Last.fm backlog reconciliation and parked counts

| Backlog to published review | Before | Shared snapshot | Portable coordinator with parked counts | Less time |
| --- | ---: | ---: | ---: | ---: |
| 800 plays, unchanged | 0.453 ms | 0.388 ms | 0.399 ms | 11.9% |
| 800 plays, open repeat | 0.415 ms | 0.370 ms | 0.375 ms | 9.6% |
| 800 plays, parked repeat | 0.394 ms | 0.344 ms | 0.088 ms | 77.6% |
| 20,000 plays, unchanged | 2.366 ms | 1.409 ms | 1.417 ms | 40.1% |
| 20,000 plays, open repeat | 2.205 ms | 1.280 ms | 1.241 ms | 43.7% |
| 20,000 plays, parked repeat | 2.157 ms | 1.178 ms | 0.464 ms | 78.5% |

Release `audit_backlog_sync`, median of three run medians, one warmup and 31 samples per case. Synthetic starting backlogs span 400 and 1,000 titles respectively. Repeat cases append one play per iteration. Includes transaction recovery checks and publication, excludes sync-file writes, networking and UI. Each sample checks the absolute total and residency. At 20,000 plays the median parked p95 fell from 2.266 to 0.488 ms. This fixture is separate from the fixed cumulative workloads.

### [#150](https://github.com/open-cli-collective/Retune/pull/150) · Last.fm receipt matching and pruning

| Receipt workload | Before | After | Less time |
| --- | ---: | ---: | ---: |
| Match 8 | 7.46 µs | 4.25 µs | 43.0% |
| Match 500 | 0.897 ms | 0.141 ms | 84.3% |
| Match 5,000 | 9.045 ms | 1.143 ms | 87.4% |
| Match 500 plus 20,000 unresolved plays | 13.825 ms | 2.678 ms | 80.6% |
| Prune 8 with a durable write | 9.806 ms | 9.802 ms | 0.0% |
| Prune 500 with a durable write | 10.338 ms | 9.455 ms | 8.5% |
| Prune 5,000 with a durable write | 16.162 ms | 9.660 ms | 40.2% |
| Unchanged checkpoint, 5,001 receipts | 1.059 ms | 0.009 ms | 99.2% |
| Map 20,000 plays after receipt misses | 10.062 ms | 2.890 ms | 71.3% |

Release `audit_receipt_scaling`, median of three run medians with one warmup and 11 samples per case. Synthetic local events arrive in reverse ledger order. Matching includes the receipt snapshot. Pruning retains one boundary receipt and includes atomic file replacement and sync. The extra 20,000 plays have no mapping rules. In that run the same 500-receipt prune went from 9.680 to 10.009 ms (+3.4%). Small durable changes are within observed run variation. The intermediate snapshot build matched 5,000 in 0.700 ms, faster than the final rerun.

The separate release `audit_receipt_misses` fixture uses 1,000 repeating titles with track, album and ignore rules, one warmup and 21 samples. Excludes network and rendering. Neither fixture changes the fixed cumulative workloads.

### [#151](https://github.com/open-cli-collective/Retune/pull/151) · Portable Last.fm incremental transactions

| Completed Last.fm window | Before | After | Less time | Faster pairs |
| --- | ---: | ---: | ---: | ---: |
| Empty, 10,000 tracks | 15.48 ms | 12.41 ms | 19.8% | 5/6 |
| Empty, 50,000 tracks | 22.98 ms | 12.29 ms | 46.5% | 6/6 |
| Three remote plays of one mapped track, 10,000 tracks | 56.42 ms | 56.23 ms | 0.3% | 3/6 |

Release `audit_incremental_transaction`, median of six run medians per revision, alternating which binary ran first. Each run used one warmup and 11 timed synthetic windows per case. Timing starts with a completed cached page and includes validation, reconciliation, durable writes, receipt pruning, cache cleanup and review refresh. It excludes network and fixture setup. Each window checks the persisted checkpoint, exact play count and absence of review work.

The 50,000-track empty window improved in every pair. The mapped result was within filesystem noise. These background transactions are tracked separately from the interactive totals.

### [#152](https://github.com/open-cli-collective/Retune/pull/152) · Portable Last.fm incremental downloads

| Incremental runner | Before | After | Less time | Faster pairs |
| --- | ---: | ---: | ---: | ---: |
| First activation | 18.29 ms | 9.68 ms | 47.1% | 12/12 |
| Fresh poll, one explicitly empty page | 63.95 ms | 32.69 ms | 48.9% | 12/12 |
| Resume one pending page, empty response | 45.49 ms | 45.05 ms | 1.0% | 8/12 |

Release `audit_incremental_download` with a fake Last.fm executor, temporary files and real durable writes. Twelve pairs of before/after binaries alternated which ran first. Each figure is the median of the twelve run medians, with one warmup and 11 timed syncs per case. The timer covers the incremental runner through completion, including parsing, cache I/O, reconciliation and checkpoint publication where applicable. Fixture setup and network latency are excluded.

Activation issues no request. Each poll issues one request. The resume fixture already has a persisted page total, so it exercises the ordinary cache path. These background operations overlap the transaction measurements in #151 and stay separate from the interactive totals.

These measurements include the account lock added during review. A previous 12-pair run before that fix measured 46.38 → 47.72 ms on resumption. Given the reversal and wide filesystem variation, there is no clear speedup for that path.

### [#153](https://github.com/open-cli-collective/Retune/pull/153) · Historical Last.fm downloads and shared response parsing

| Historical import | Before | After | Less time or work |
| --- | ---: | ---: | ---: |
| Parse 200 tracks | 33.89 µs | 24.52 µs | 27.6% |
| Single page, empty, through Done | 53.55 ms | 53.92 ms | −0.7% |
| Single page, 20 titles, through Review | 66.64 ms | 65.89 ms | 1.1% |
| Requests for a single-page history | 2 | 1 | 50% |

Release `audit_history_download`, median of six run medians per revision with alternating execution order. The parsing fixture measures conversion from an existing JSON value including dropping the output, using 31 timed groups of 100 parses after warmup. Each import case measures 11 runs after one warmup, from the started session through aggregation and publication. The fake Last.fm executor returns a single page. Temporary stores use real durable writes. Setup and network time are excluded.

This measures the historical runner separately from the interactive scorecard totals. The one-request saving applies only when the probe reports exactly one page.

Parsing improved in every pair. Local end-to-end changes were small and mixed. The fake transport does not measure network latency saved by removing the second request.

### [#154](https://github.com/open-cli-collective/Retune/pull/154) · Streaming Last.fm aggregation and review publication

| Cached history through published review | Before | After | Less time | Faster pairs |
| --- | ---: | ---: | ---: | ---: |
| 40,000 plays, 400 titles, distinct timestamps | 68.452 ms | 59.745 ms | 12.7% | 6/6 |
| 40,000 plays, 400 titles, eight plays per timestamp | 74.327 ms | 60.375 ms | 18.8% | 6/6 |
| 4,000 plays, 4,000 unique titles | 70.982 ms | 70.889 ms | 0.1% | 4/6 |

Release `audit_history_publication`, six alternating pairs of binaries. Each figure is the median of six run medians with one warmup and seven timed imports per case. Synthetic 200-play pages are prewritten in reverse chronological order. Timing includes page reads and validation, aggregation, clustering, owner checks, durable session publication, cluster cache installation, raw cache retirement and backlog refresh. Fixture creation, network and UI are excluded. Each run checks phase, title count, summed plays and cleanup.

For the 40,000-play cases the scan holds at most one 200-play decoded page alongside 400 exact spelling summaries. The former path collected all 40,000 decoded plays before sorting. These record counts describe the scan only. These operations stay separate from interactive totals.

| Peak memory across the three synthetic workloads | Before | After | Less memory |
| --- | ---: | ---: | ---: |
| Maximum resident set size | 82.89 MiB | 34.19 MiB | 58.8% |
| macOS peak memory footprint | 70.68 MiB | 21.98 MiB | 68.9% |

Separate macOS `/usr/bin/time -l` runs, median of four alternating process pairs per metric using the same two release binaries. Both peaks fell in every pair. Each process includes test setup, fixture buffers, all three cases and cleanup. These measures overlap and describe the test process only. They do not measure Retune at idle or WebKit.

Both repeat-heavy workloads improved in every pair. The all-unique case was essentially unchanged.

### [#155](https://github.com/open-cli-collective/Retune/pull/155) · Last.fm review match publication

| Last.fm match publication | Before | After | Less time | Faster pairs |
| --- | ---: | ---: | ---: | ---: |
| Repeat identical result | 12.365 ms | 0.070 ms | 99.4% | 6/6 |
| Reject foreign source | 10.967 ms | 0.069 ms | 99.4% | 6/6 |
| Change one match and checkpoint | 37.204 ms | 36.031 ms | 3.2% | 6/6 |

Release `audit_review_mutation` on a resident synthetic session with 5,000 extra batches and 50,000 cached candidates. Median of six run medians per binary, alternating order within pairs, one warmup and eleven timed calls per case. Each call submits one result to the last batch. Timing covers the desktop service through return, including durable save for changed matches. It excludes fixture construction, provider requests and UI.

Repeated and rejected matches avoid copying the session. Real changes still copy and checkpoint the full session, with only a small measured improvement. These cases stay separate from the fixed interactive totals.

### [#156](https://github.com/open-cli-collective/Retune/pull/156) · Incremental Last.fm match persistence

| Last.fm match publication | Full checkpoint | Incremental save | Plus copy-on-write | Total change |
| --- | ---: | ---: | ---: | ---: |
| Change one match and persist | 35.937 ms | 20.957 ms | 9.978 ms | 72.2% less time |
| Repeat identical result | 0.070 ms | 0.075 ms | 0.075 ms | 7.4% more time |
| Reject foreign source | 0.066 ms | 0.071 ms | 0.073 ms | 9.3% more time |

Release `audit_review_mutation` from #155, six runs per binary in all six orders, one warmup and eleven timed calls per case per run. Medians of run medians, percentage changes calculated before rounding. Each call targets the last batch on a resident synthetic review with 5,000 extra batches and 50,000 cached candidates. Timing includes service validation, durable writes when needed and publication. It excludes setup, reload verification, provider requests and UI. No external reader retains the session.

Each step improved changed matches in all six runs. The final save replaced 3,026 bytes of review data against a 16,951,593-byte base (99.98% fewer application bytes than rewriting the checkpoint). Each timed edit replaces the same source. The overlay grows with distinct changed sources and a retained snapshot can require a session copy. The two no-write cases rose by about five and six microseconds. These measurements stay separate from the fixed interactive totals.

| Changed sources since checkpoint | Overlay bytes | Single source save |
| ---: | ---: | ---: |
| 1 | 3,022 | 10.00 ms |
| 100 | 298,933 | 10.01 ms |
| 1,000 | 2,989,033 | 13.00 ms |
| 4,000 | 11,956,033 | 22.03 ms |

Release `audit_match_overlay_growth`, median of five run medians with one warmup and eleven timed saves per size. The fixture groups the target sources into one batch and seeds the changes before timing edits to its first source. Each case checks the complete session after reload. This separate experiment varies both batch size and overlay size.

### [#157](https://github.com/open-cli-collective/Retune/pull/157) · Last.fm match journal and periodic compaction

| Single match save after distinct changes | Previous | Journal | Time change |
| --- | ---: | ---: | ---: |
| 1 | 9.97 ms | 9.95 ms | −0.2% |
| 100 | 10.00 ms | 10.08 ms | +0.8% |
| 1,000 | 13.03 ms | 10.00 ms | −23.3% |
| 4,000 | 21.96 ms | 9.98 ms | −54.6% |

| Work including compaction | Previous | Full checkpoint experiment | Match journal |
| --- | ---: | ---: | ---: |
| Initial 4,000-source batch | 25.32 ms | 42.10 ms | 25.38 ms |
| 64 batches of 64 changes, summed | 1,102.71 ms | 933.98 ms | 833.73 ms |
| 95th percentile batch | 21.99 ms | 51.30 ms | 23.95 ms |
| Slowest batch | 24.33 ms | 54.17 ms | 27.03 ms |

Release `audit_match_overlay_growth` and `audit_match_overlay_growth_sequence`. Six runs per binary across all six orders. Each value is the median of the six run statistics. Synthetic resident sessions have 50,000 cached candidates. Timings include validation, durable writes and publication. Setup, reload verification, provider calls and UI are excluded.

The first test seeds one batch then changes the first source eleven times after one warmup. The 4,000-source save replaced 3,008 journal bytes versus 11,956,033 layout bytes. The second test changes 4,096 distinct sources. The journal compacted 16 times per sequence, with a median of run-level upper medians of 20.82 ms. Both the 4,000-source edit and the sequence total improved in every run. The sequence took 24.4% less time overall, with an 8.9% higher p95 and 11.1% higher maximum. The discarded full checkpoint experiment compacted at 1,024 sources or 2 MiB. These growth tests stay outside the fixed interactive totals.

### [#158](https://github.com/open-cli-collective/Retune/pull/158) · Successive Last.fm review actions

| Successive Last.fm review actions | Before | After | Less time |
| --- | ---: | ---: | ---: |
| Match and prepare next batch | 13.185 ms | 10.797 ms | 18.1% |
| Accept through durable enqueue | 13.309 ms | 10.854 ms | 18.4% |
| Open prepared page | 1.190 ms | 0.460 ms | 61.3% |
| Refresh queue window | 0.544 ms | 0.273 ms | 49.9% |
| Complete backend cycle | 28.17 ms | 22.45 ms | 20.3% |

Release `audit_review_progression` with 10,000 single-track album batches, fake Spotify search and album responses, and a fresh temporary store per run. Each run starts with the first page open, then advances 12 times. The first advance warms up the sequence. Pending jobs accumulate to exercise review while the worker is busy. Each run verifies 26 provider requests and 12 persisted jobs.

The six builds ran 12 times each in rotating forward and reverse order. Each figure is the median of run medians. Stage medians are independent. The cycle is measured directly, with lookahead, acceptance, next open and queue refresh serialized. All four stages and the full cycle improved in all 12 baseline-to-final comparisons. Cycle medians after each change were 27.25 ms for scoped search planning, 25.58 ms with borrowed pending history, 24.98 ms with prepare-only lookahead, 24.76 ms with scoped visibility checks and 22.45 ms with grouped job resolution.

Timings include matching, synchronized match saves, durable enqueue, detail and queue response encoding. They exclude live network delays, background apply effects, IPC transport, React rendering and WebKit paint. Lookahead can overlap user activity, so this is a backend workload measurement. It stays separate from the fixed interactive totals.

### [#159](https://github.com/open-cli-collective/Retune/pull/159) · Accept to next review frame

| Accept to next item | Before | After | Change |
|---|---:|---:|---:|
| Median click to new detail in DOM | 29 ms | 27 ms | 6.9% faster |
| Median first animation frame with new detail | 33 ms | 30.5 ms | 7.6% faster |
| p90 first animation frame with new detail | 41 ms | 36 ms | 12.2% faster |
| Median following animation frame | 50 ms | 46 ms | 8% faster |
| Advances with an empty review frame | 27/100 | 0/100 | 27 fewer |
| Separate detail opens after Accept | 100 | 0 | 100 fewer |
| Queue focus requests | 100 | 0 | 100 fewer |
| Queue opens | 200 | 100 | 50% fewer |
| Median Rust apply handler including response construction | 13.39 ms | 15.53 ms | 2.14 ms more |

Production React importer in headless WebKit with 10,000 single-track batches from `audit_review_progression`. A temporary Playwright bridge connected the UI to a release Rust test process over JSON lines. Each version ran ten times with fresh stores, reversing order between pairs. Each run discarded the first advance and measured ten prepared advances. Every run reached the expected artists in sequence. Timings pool the 100 measured clicks per version.

The probe clicked Accept after lookahead, observed the next artist in the DOM and sampled animation frames through the following frame. Animation frames approximate paint timing. Physical display timestamps were unavailable. Counts cover that same interval. Rust now builds the prepared detail in the apply handler, trading a larger receipt for one less round trip. Both versions synchronized real writes. The fixture simulated Spotify, omitted background apply execution and invalidation events, and replaced Tauri transport. This WebKit workload stays separate from the fixed totals and the backend-only cycle in #158.

### [#160](https://github.com/open-cli-collective/Retune/pull/160) · Manual Last.fm matching and correction

| Manual correction | Before | After | Change |
|---|---:|---:|---:|
| Choose another track through encoded detail | 11.845 ms | 0.252 ms | 97.9% faster |
| Choose the same track again | 12.362 ms | 0.303 ms | 97.5% faster |
| Changed choice through writer completion | 38.883 ms | 10.322 ms | 73.5% faster |
| Repeat a cached track search | 0.194 ms | 0.199 ms | 2.3% slower |
| Importer calls to show manual album results | 4 | 1 | 75% fewer |

Release `audit_manual_correction` exercised the production queued path on 5,000 additional batches with 50,000 candidate slots. The initial query filled ten choices for the unprepared target. Each run alternated between two tracks and repeated each choice. The fixture checked one provider request and verified the final choice after reload. Four builds ran six times each in alternating forward and reverse order. Each figure is the median of six run medians with nine timed iterations after warmup.

Batch-scoped edits alone reduced the changed-choice median to 0.245 ms, with the writer finishing at 27.884 ms. The journal brought completion to 10.314 ms before the final picker changes. The completion metric includes response time and polling the writer at 1 ms intervals. Choices remain asynchronous. Cached searches include owner and frozen-job checks and exclude network latency. Their run ranges overlap. The album call count comes from a separate React interaction test. These measurements exclude Tauri transport and paint and stay separate from the fixed interactive totals.

### [#161](https://github.com/open-cli-collective/Retune/pull/161) · Manual release search previews

| Simulated delay per listing | Previously waited for all ten | First summary callback | Earlier |
| --- | ---: | ---: | ---: |
| 25 ms | 278.50 ms | 62.31 ms | 77.6% |
| 100 ms | 1,030.15 ms | 63.03 ms | 93.9% |

Five release runs of `manual_discovery_latency`, median from receipt of ten summaries in Rust. The previous delivery point is the complete result from the same runs. With immediately ready listings the result took 8.5 µs and skipped the preview. These synthetic fixtures isolate scheduling with empty track lists. They exclude initial Spotify search, IPC, persistence and paint. The time to choose still depends on full retrieval.

### [#162](https://github.com/open-cli-collective/Retune/pull/162) · Shared release candidates

| 30 Last.fm rows × 10 editions × 30 tracks | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| Distinct candidate list allocations retained by matches | 30 | 1 | 96.7% |
| Finish manual release matching | 740 µs | 262 µs | 64.5% |
| Prepare review page | 511 µs | 43 µs | 91.6% |
| Encode page JSON | 339 µs | 24 µs | 92.8% |
| Page bytes | 544,881 | 28,101 | 94.8% |
| Parse and resolve page in Node | 705 µs | 47 µs | 93.4% |
| Encode self-contained match records | 337 µs | 338 µs | Flat |
| Match record bytes | 538,761 | 538,761 | Unchanged |

Release `audit_release_sharing` compared main at `e79a32a` with shared lists. Each Rust figure is the median of nine alternating runs of 21 samples. Node 26 parsed the corresponding JSON replies in 401 alternating samples after 50 warmups, including gateway reference resolution on the new path. The expanded pages compared deeply equal. Percentages use unrounded times. Measurements exclude Spotify, disk I/O, IPC transport and paint. Allocation counts refer only to retained candidate lists.

### [#167](https://github.com/open-cli-collective/Retune/pull/167) · Suspended review polling

| Suspended review, 80.46 MiB checkpoint | Before | After |
| --- | ---: | ---: |
| First backlog refresh per process, median | 108.62 ms | 6.42 µs |
| Checkpoint reloads across 25 refreshes | 25 | 0 |

Release `measure_suspended_refresh` on macOS. Five interleaved processes per version, each starting with a disposable copy of a suspended checkpoint and an empty incremental backlog for its owner. Each process performed five refreshes with the window closed. The timing row uses only the first call from each process (105–115 ms before, 4–17 µs after). The reload row counts all calls. The measured region excludes setup, parking, network and sync-state writes. This is outside the fixed action totals.

### [#166](https://github.com/open-cli-collective/Retune/pull/166) · Full checkpoint memory and native workflows

| Offline checkpoint workload | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| Peak process footprint, load and five saves | 691.42 MiB | 289.22 MiB | 58.2% |
| Durable full save | 94.78 ms | 69.93 ms | 26.2% |
| Checkpoint size | 80.46 MiB | 80.46 MiB | Unchanged |

Five interleaved release processes per version on macOS, one standalone checkpoint copied into fresh temporary storage per process. Median of five peaks from `/usr/bin/time -l` and 25 save times per version. Peak ranges were 690–692 and 287–290 MiB. Both ran the same initial headless harness at `47406b8` and `4b595eb`. Load medians stayed within 0.4 ms. This isolates ordinary saves. Cross-file transactions, WebKit, live account work and playback were excluded.

Seven separate native host runs gave medians of 2.87 ms to project 50,000 synthetic tracks and build source positions, 1.49 ms to search and select, and 3.83 µs to prepare a 100-track queue. The offline review took 67.46 ms to load, 34.03 ms to open after load and 0.69 ms to filter. These are backend timings without rendering, network or audio output. They stay outside the fixed action totals.

### [#163](https://github.com/open-cli-collective/Retune/pull/163) · Shared release storage

| Ten 30-track releases, ten editions each | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| Checkpoint bytes | 5,434,409 | 259,564 | 95.2% |
| Compacted edit bytes | 5,386,237 | 214,590 | 96.0% |
| Durable checkpoint save | 19.50 ms | 15.61 ms | 20.0% |
| Load checkpoint alone | 15.65 ms | 1.65 ms | 89.4% |
| Durable 300-source edit | 13.97 ms | 10.51 ms | 24.8% |
| Load checkpoint and edits | 29.93 ms | 2.94 ms | 90.2% |

| Smaller reviews | Durable edit before → after | Load with edits before → after |
| --- | ---: | ---: |
| 30 tracks, ten editions | 10.78 → 10.63 ms | 5.28 → 1.20 ms |
| 12 tracks, three editions | 9.26 → 10.20 ms | 0.97 → 0.71 ms |

Release `audit_release_storage`, median of five alternating runs of 11 samples against `dcef0a3`. Synthetic reviews in temporary directories, warm filesystem cache, complete file and parent synchronization. Each edit changes the search term on every source. Load includes file reads, decoding, validation and replay through the store. These timings exclude provider calls and UI. Small saves were mixed, including a 0.94 ms regression. The larger fixture crosses the 256-source compaction threshold.

A sparse 12,012-row experiment saved just 1.5% of bytes and slowed decoding from 21.57 to 34.11 ms by losing parallel reads. With the density guard both cases write identical 11,467,017-byte maps and decode in 15.04–15.20 ms on a separate run. These fixtures stay outside the fixed totals.

### [#255](https://github.com/open-cli-collective/Retune/pull/255) · Accept before the next queue label loads

| Last.fm review operation | 82068489 | 5ebeb045 |
| --- | ---: | ---: |
| Blocking reads after Accept, next page ready | 2 | 0 |
| Blocking reads with a stale prepared page | 2 | 1 |
| Row sorts during a rating and genre edit | 2 | 0 |
| Patch one entry in a 20,445-entry index | 0.649 ms | 0.536 ms |
| Build the full index | 1.092 ms | 1.173 ms |
| First frame with next editable detail, 8,000 batches | 23.5 ms | 22 ms |

Ten alternating WebKit pairs with immediate simulated replies gave a median paired saving of 0.5 ms, within frame variation. Unlike #159, this fixture withholds the next label and excludes native work. The queue timings are medians of three 31-sample Node runs per version. The mounted tests count blocking reads separately from background refresh and lookahead. These measurements leave the cumulative totals unchanged.

### [#256](https://github.com/open-cli-collective/Retune/pull/256) · Review refreshes and playlist maintenance

| Operation | Before | After |
| --- | ---: | ---: |
| Apply a stable one-entry patch in a 20,445-batch queue | 0.540 ms | 0.024 ms |
| New navigation row objects for that patch | 20,445 | 1 |
| Parse and build the full queue | 1.151 ms | 1.110 ms |
| Confirm an unchanged queue | 1.92 µs | 2.25 µs |
| Distinct row objects across five overlapping revisions | 102,225 | 20,449 |
| Extra JS heap for four older revisions after 600 edits | 11.92 MiB | 0.62 MiB |
| Redundant detail reads after a collection preview in the same editor | 1 | 0 |
| Automatic frontend shadow requests on authorization and four timer ticks | 5 | 0 |
| Acquire a settled playlist snapshot, 1,000 headers (debug) | 100.04 µs | 0.38 µs |

The one-entry patch takes **95.6% less time**. Full loads and unchanged reads are effectively flat. Node/Vitest compared `21b81997` with the new queue implementation using three runs per arm, five warmups and 31 measured samples per run. Values are medians of run medians. The host was on AC with the runner ready and passed the load checks before and after each accepted run.

The retention test edited 600 successive rows, held the last five arrays, then dropped four and forced GC. Three runs per arm gave the same object counts and heap deltas. Both arms released all old arrays. This measures overlapping revisions in V8, not long-running WebKit RSS.

A mounted interaction test counts detail reads. A virtual clock covers authorization, four 15-minute intervals, disconnect and reconnect. The periodic checks now run in Rust. The snapshot microbenchmark alternates both paths in one Rust debug binary with 31 measured pairs after five warmups. It excludes Spotify I/O and copies no track bodies in either arm.

### [#257](https://github.com/open-cli-collective/Retune/pull/257) · Review controller and catalog snapshots

| Operation | Before | After |
| --- | ---: | ---: |
| Follow-up state and queue reads per isolated Archive or Ignore | 2 | 0 |
| Visible batches when Archive and recovery both fail in a two-batch fixture | 1 | 2 |
| Clean catalog blocking jobs per hour, full player | 120 | 4 |
| Clean catalog blocking jobs per hour, on-demand host | 120 | 0 |
| Snapshot acquisition, 20,000 tracks | 1.460 ms | <0.001 ms |
| First edit while the snapshot is held | 0.88 µs | 22.50 µs |
| 20,000 artwork-presence lookups | 2.817 ms | 2.977 ms |
| Build the synthetic catalog from observations | 7.84 ms | 9.52 ms |
| Repeated dirty save including file sync | 12.81 ms | 10.09 ms |
| Peak process RSS during those saves | 99.80 MiB | 18.33 MiB |

The mounted desktop probes replay the same interactions on `70354a88` and the working tree committed as `7f92f399`. The baseline used a copy of the new mounted tests. The blocking job counts use 120 simulated 30-second ticks. The four remaining dispatches check player checkpoints. The timer still runs.

Catalog probes used the original implementation at `70354a88`, shared pages as committed in `4ea28de3`, and the buffered writer as committed in `262e2fe1`. The runs preceded those commits. The temporary harness copied the snapshot test into the baseline and exercised the two serialization paths directly in retune-spotify, outside the application store. Catalog experiments used three alternating runs per arm on AC with the runner idle and load checks at both boundaries. Only the Spotify crate was compiled at opt-level 3 in the test profile. Snapshot and lookup medians use 31 samples after five warmups. Builds ran once per process. A single copy-on-write catalog moved the full copy onto the first edit, so the final design shares bounded leaves. It trades some bulk insertion and lookup time for much shorter lock holds during saves.

The save probe changed one track per iteration in a synthetic 20,000-track catalog, cloned, validated, serialized to a temporary file and called sync_all. Times are medians of three run medians with 15 samples after two warmups. Peak RSS is the median of process peaks. With shared pages alone it was 88.84 MiB. Streaming accounts for most of the memory reduction. This excludes rename and parent directory sync and measures a test process, not the entire player.

A guarded macOS release trace at `262e2fe1` used the 50,000-track fixture and a silent local WAV. The player and three WebKit helpers ended three pauses at 225.8, 225.9 and 225.8 MiB. First play briefly reached 426.3 MiB, including 215.5 MiB in the GPU process. Subsequent playing peaks were 226.6 and 226.7 MiB. These are observations from one short run (2 seconds of warmup and three 2-second intervals per phase). Longer runs failed the load guard and were discarded. No long-term memory saving is inferred.


### Follow-up architecture experiments

These comparisons isolate work within the integration branch. The local runner was busy, so these are deterministic counts and storage calculations. They do not measure elapsed time, energy or total resident memory.

| Operation | Before | After |
| --- | ---: | ---: |
| Redundant reads after an isolated decision's delayed notification [#258](https://github.com/open-cli-collective/Retune/pull/258) | 2 | 0 |
| Required state and queue reads on another editor's change during save [#258](https://github.com/open-cli-collective/Retune/pull/258) | 0, stale | 2, detail refreshed |
| Distinct deadlines for 136 staggered timer requests [#259](https://github.com/open-cli-collective/Retune/pull/259) | 136 | 120 |
| ID map entries on dense and sparse 129 and 128 track fixtures [#259](https://github.com/open-cli-collective/Retune/pull/259) | 129 and 128 | 0 and 1 |
| Private position slots per native all-music list, 50,000 tracks [#260](https://github.com/open-cli-collective/Retune/pull/260) | 50,000 | 0 |

The event probes compare against `4f7cc42e`. The deadline fixture aligns a fixed set of requests. Remote polls can wait less than 30 seconds longer to preserve their minimum intervals. The ID fixture removes the penultimate row. The native list comparison uses `3b161290` before and `a50318b5` after. The experiment removes the first track from 50,001, opens two lists, and verifies that both pin the same source index. Each avoids 400,000 bytes of position elements on a 64-bit host. The shared index stays alive for the lifetime of its readers. Filtered and sorted lists still retain their own order.

### [#261](https://github.com/open-cli-collective/Retune/pull/261) · Reactive native views

| Operation | 49d0c576 | 6aca0bd2 |
| --- | ---: | ---: |
| All-music update, 4,000 songs, one play, rich rows projected | 4,000 | 1 activity patch |
| Two plays and a rating on one ID before a reader catches up | Full refresh on play invalidation | 1 activity patch |
| Additional live track lookups for a playlist with two library occurrences and one external row | 2 | 0 |

Work counts follow the previous full-page and per-occurrence paths and the new native cursor and pinned playlist tests. Retroamp still scans its local song IDs to apply the patch and retains presentation data for grouping and search. These are work counts, not timing measurements.

### [#262](https://github.com/open-cli-collective/Retune/pull/262) · Headless review and importer worker lifetime

| Operation | Before | After |
| --- | ---: | ---: |
| 4,000-batch first response, serialized JSON | 50,647 B | 317 B |
| Navigation entries returned | 4,000 | 0 |
| Batch labels returned | 64 | 1 |
| Scheduled polling while waiting on a continuously active worker | 20/s | 0 |

The deterministic payload test compares open with current on separate cold projections of the same synthetic queue. Both return the same selected batch and neighbors. The smaller response is for clients that only show one batch. Poll counts come from the 50 ms loop and its event-driven replacement. A paused-clock regression covers handoff and a short job entirely inside the grace period.

### [#263](https://github.com/open-cli-collective/Retune/pull/263) · Sharing the running app and limiting retained work

| Resource or operation | Before | After |
| --- | ---: | ---: |
| Generic JSON trees built for a successful RPC result and envelope | 2 | 0 |
| 4,000-track queue, temporary collected row storage on this Mac | 384,000 B | 0 B |
| Full list replies per stalled connection, upper bound | 256 | 2 |
| Reserved first-window snapshots in CLI and Retroamp per open | 1 | 0 retained |
| Candidate positions in the cache release fixture | 4,000 | 0 |

The queue test at `81f3ded0` measured 4,000 × 96 bytes of row storage on this Mac, excluding spare capacity, the final output string and all other allocations. The list limit covers listTracks, listPlaylistTracks, getQueue and listNames. A blocked writer test puts getPlayer ahead of the waiting third list. The cache test checks handle lifetime and identical results after rebuilding. A two-client test delivers all 80 updates to one reader and reports 16 missed to the other with a shared 64-event history. These are resource counts and limits. The machine was busy with other builds, so no wall-clock or RSS claims.

### [#264](https://github.com/open-cli-collective/Retune/pull/264) · Borrowed Retroamp songs and activity refreshes

| Work or storage | a3c5b00a | b8168f89 |
| --- | ---: | ---: |
| 4,000 songs, IDs scanned on one play in a stable view | 4,000 | 0 |
| 4,000 songs, owned UI song slots | 1,120,000 B | 0 B |
| 50,000 songs, owned UI song slots | 14,000,000 B | 0 B |
| 4,000 songs, retained normalized text buffers | 4,000 | 1 |
| Text predicates per song without facet selections | 4 | 1 |

A temporary size probe on this Mac measured 280 bytes per old Song. The byte figures multiply that size by row count, excluding string contents, spare capacity and other storage. The new view keeps a shared snapshot, list order, group positions and one search buffer with one end offset per row. The scan fallback retains owned application tracks. These figures describe the removed presentation vector and code paths, not process RSS or elapsed time.

### [#265](https://github.com/open-cli-collective/Retune/pull/265) · Native song navigation and presentation

| Operation | a04b6966 | 5990b673 |
| --- | ---: | ---: |
| Complete 4,000-track sort, temporary ID map entries | 4,000 | 0 |
| Complete sort, full browse projections to recover positions | 1 | 0 |
| Restore last playlist among 4,000, playlist IDs cloned | 4,000 | 0 |
| Group scans to draw both genre and artist totals | 2 | 0 |

Counts follow the production paths and 4,000-entry tests. The sidebar still compares borrowed IDs linearly. Group totals come from the grouping pass, and sorting still builds a position order. No latency claim or change to the cumulative timing sum.

### [#266](https://github.com/open-cli-collective/Retune/pull/266) · Native playback from the displayed songs

| Play click | a2e6a92a | d05ac46c |
| --- | ---: | ---: |
| 4,000-track full library, frontend TrackRef entries | 4,000 | 0 |
| 111 results within 4,000 sorted tracks, frontend TrackRef entries | 111 | 0 |
| Three-entry playlist with a repeated recording, frontend TrackRef entries | 3 | 0 |
| Two matching entries within that playlist, explicit references | 2 | 2 |

Counts are the lengths of the removed reference vectors on tested paths. The plain source uses its revision. Sorted or filtered orders can still carry positions, including 111 positions for the filtered library fixture. Queue resolution and final playback storage remain. No claim about click-to-audio timing.

### [#268](https://github.com/open-cli-collective/Retune/pull/268) · Spotify search, artist pages and track actions

| Work per operation | Before (9b2bc5b1) | After |
| --- | ---: | ---: |
| Add or Save from 1,000 search tracks, track URI copies before calling add or save_track | 1,002 | 1 |
| Same action from 1,000 album tracks | 1,001 | 1 |
| Play from the same rows, queue entries | 1,000 | 1,000 |
| Overlapping test page, duplicate artist and album rows in Retroamp | 2 | 0 |
| Desktop replay of the same shared response, groups rebuilt | 3 | 0 |
| Artist header at end of pagination, release rows inspected per render | All | 0 |
| Data task handles retained per open page after N reads | N | At most 1 |

These are operation counts from the code paths and synthetic fixtures. Native searches pay for an index key per unique row. Desktop still copies and indexes each advancing group. Artwork has a separate task slot. No live Spotify timing, network cancellation or process memory claim.

### [#270](https://github.com/open-cli-collective/Retune/pull/270) · Spotify navigation and concurrent browse reads

| Deterministic scenario | Before (bb096317) | After |
| --- | ---: | ---: |
| Loader invocations for 32 overlapping calls with one key | 32 | 1 |
| Loader invocations for four distinct keys across revision, query and offset | 4 | 4 |
| Retroamp search jobs scheduled by 32 identical submits before completion | 32 | 1 |
| Additional reads to reopen the current results | 0 | 0 |

Baseline counts follow the unconditional call sites before coordination. The new counts use a yielding synthetic loader and native history tickets. These counts exclude underlying provider caches, network traffic and wall time. The table shares work only within a session. Distinct processes remain independent. Overlapping callers still receive owned results. These operation counts do not change the cumulative latency totals.

### [#273](https://github.com/open-cli-collective/Retune/pull/273) · Desktop Spotify navigation and playback restoration

| Mounted desktop flow | Before (6fc5c0ef) | After |
| --- | ---: | ---: |
| Initial search + play + Library + return, search commands | 2 | 1 |
| Additional search commands on return | 1 | 0 |
| Local route commands on return | 0 | 1 |
| Rows displayed after editing to a new one-match query | 0 | 1 |
| Playback commands through return and edit | 1 | 1 |

Measured with the same mounted App sequence, mocked Tauri replies and fake timers advanced past the debounce on both revisions. Counts are commands at the desktop boundary. A provider cache can satisfy search commands locally. No live Spotify, latency or cumulative timing claim. Opening a detail inside the Spotify view and pressing Back each make one local route call. Direct entry from Library initializes the path locally. The route payload scales with the path and query, independent of result and queue size. Play adds no route call.

### [#274](https://github.com/open-cli-collective/Retune/pull/274) · Spotify membership coordination across frontends

| Work per scenario | Before (ee72cb75) | After |
| --- | ---: | ---: |
| Temporary catalog URI keys for one known track in the 50k fixture | 50,000 | 0 |
| Playlist metadata lookups for that save | 1 | 0 |
| Write bodies for 32 overlapping identical single saves in one session | 32 | 1 |
| Desktop pending-track registries on an album page | 2 | 1 |

These are operation counts. The baseline follows the previous unconditional paths. The Rust fixture covers active, merged, removed and missing tracks with and without a built index. A cold lookup can still scan the library. The concurrency test counts synthetic work invocations for both failure and a subsequent successful attempt. Actual provider calls depend on local state. No live account writes or wall-clock estimates.

In the mounted desktop test, two saves completing during an unrelated album read required one album command total. When both tracks were on the album, the read and a single refresh took two commands total.

### [#275](https://github.com/open-cli-collective/Retune/pull/275) · Spotify views, account changes and playlist editing

| Work per fixture | Before (a4c2527a) | After |
| --- | ---: | ---: |
| List page requests on the next visit after an unfollow, two-page cache | 2 | 0 |
| Additional desktop album reads after a retained track is unsaved | 1 | 0 |
| Additional Retroamp album reads after the same edit | 1 | 0 |
| Cached artist visits retained after disconnect, one visit with no other owners | 1 | 0 |

Operation counts from fake transports and mounted or native view tests. Baseline album counts follow the previous unconditional refresh after a matching local edit. The original follow-list expiry still forces two page requests. A lost track ID still causes one desktop refresh. Stale remove and reorder attempts made zero provider requests. No live account writes or timing extrapolation.

## Updating this record

For each performance PR, link its opening measurements in the relevant table. Keep the original baseline and source links when updating a comparable endpoint. Put different fixtures, timing boundaries, regressions and additional experiments in the supporting evidence. Keep the action sets fixed for trend comparisons. If the set changes, label the new version and recalculate both sides.

Sum the before and after columns separately, subtract for time saved, then divide the totals for the ratio. Round only at the end. Update the coverage line and first paragraph. CI and release work, standalone upstream changes and unmeasured claims are outside this scorecard.
