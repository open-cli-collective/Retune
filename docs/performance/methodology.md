# Controlled performance comparisons

Use the [historical scorecard](scorecard.md) to look up individual optimizations. Use
[the study tools](../../scripts/performance) to compare two revisions on one host.
Start at `a0cc4e6`, the parent of the first responsiveness change. The initial
current endpoint is `3e2692a7`. Record the exact deployed revision separately when
comparing a release.

The [first comparison](webkit-search-v1.md) used harness `7ec9a7c2` and
20 alternating pairs. All 61 checks passed on AC with the same idle runner.
The [sample file](webkit-search-v1.json) replaces the temporary VM name with
`worker-1`. Regenerate the table with
`python3 scripts/performance/report.py docs/performance/webkit-search-v1.json`.

## Conditions for a valid run

These controls target the Apple Silicon Mac Relay workstation. Install Python
3.11+, Git, Node and npm, Tart and GitHub CLI. The host needs read access to the
organization's Actions runner status while the relay is online. Run from the
repository root. Only build trusted revisions.

```sh
python3 -m unittest discover -s scripts/performance
python3 scripts/performance/conditions.py
```

- AC must be connected. A ready relay needs a recent local heartbeat, a running
  Tart VM and a matching GitHub runner that is online with `busy=false`. A paused
  relay must have no running relay VM. Unknown or transitional states fail closed.
- The guard rejects detected compiler and runner processes. For native trials
  it also rejects combined Apple VM and Spotlight activity at or above 75% of
  one CPU core. This additional check now applies to browser runs as well.
  During long trials the guard waits up to five seconds between local checks.
  It rechecks the runner at trial boundaries and on the first check after
  30 seconds. Monitoring gaps above 20 seconds or a change of VM invalidate
  the run.
- These are sampled checks. They can miss brief events or unrelated work. For
  publishable comparisons also keep other agents, indexing and heavy apps idle,
  use stable power and thermal conditions, and record the display configuration
  for visible window tests. The scripts never pause the runner or change power settings.

Keep all study directories under a folder ending in `.noindex`. This requests
Spotlight exclusion for the temporary sources, builds and media. The native
fixture uses relative symbolic links on macOS. The paths stay distinct in
the library while all tracks play the same silent WAV. Generating 50,000
hard links kept `mds` busy even under `.noindex` on the test Mac. Verify
background load before timing even when using this suffix. Copy results
out before deleting the study directory.

## WebKit search and clearing

Build both versions before timing. The preparation script uses Git archives,
each revision's npm lockfile and Vite production builds in isolated directories.
No installed Retune data or credentials are required. Use an existing
Playwright Core installation with its matching WebKit or install the test tools
outside the app workspace.

```sh
study=$(python3 -c 'import tempfile; print(tempfile.mkdtemp(prefix="retune-", suffix=".noindex"))')
npm install --prefix "$study/driver" --no-audit --no-fund playwright-core@1.58.2
export PLAYWRIGHT_CORE="$study/driver/node_modules/playwright-core"
node "$PLAYWRIGHT_CORE/cli.js" install webkit
python3 scripts/performance/prepare.py "$study/builds" --after 3e2692a7
python3 scripts/performance/run.py "$study/builds" "$study/results.json" --pairs 20
python3 scripts/performance/report.py "$study/results.json" > "$study/report.md"
```

For an untimed functional check, run `node scripts/performance/browser.mjs "$study/builds" before`
and repeat with `after`. Both should return empty duration maps. Timing uses
`run.py`, which checks the matching fixture source and bundle hashes. A failed
trial discards the whole comparison. Choose a fresh output path for each run.

Each pair runs the same headless WebKit build, alternating which revision goes
first. Each arm starts a fresh browser with separate en-US pages at 1280 × 800.
The runner serves only local assets. Both pages use simulated IPC. After the
expected starting rows appear and settle for 300 ms, the driver dispatches
one synthetic input per action.

| View | Filter | Required result | After clearing |
| --- | --- | --- | --- |
| 4,000 library tracks | Track 3123 | Track ID 3124, one match | Track ID 1, 4,000 total |
| 8,000 review batches | Batch 8000 | Batch 8000, one match | 8,000 total |

The end point is one animation frame after observing the expected rows, with
the result checked again. This approximates presentation. It excludes physical
input, native IPC and display scanout. Artist sorting requires a native order
response on newer revisions and is excluded until a comparable harness exists.
The report gives medians and nearest-rank p95 for at least 20 pairs. Preserve
the raw JSON and the harness revision alongside the report. Keep these figures
outside the scorecard's fixed interaction totals.

## Native desktop comparison

The [first native run](native-v1.md) used harness `64cb8e95`. All 101 checks
passed across 20 alternating pairs on AC with the same idle runner. Main and
importer viewports were 1120 × 688 and 1320 × 808. The [samples](native-v1.json)
replace the temporary runner name with `worker-1`. Reproduce the table with
`python3 scripts/performance/report.py docs/performance/native-v1.json`.

Use a macOS desktop session with English UI, a working audio device and the
[desktop build prerequisites](../DEVELOPMENT.md). Allow the test windows to
stay visible and the session unlocked. The timed runner checks the active
console session before launching and throughout the trial. Each launch brings the main window and then the Last.fm window
forward. Keep the same screen, scale and refresh rate. Avoid interacting with
the test windows. The generated WAV contains silence.

```sh
study=$(python3 -c 'import tempfile; print(tempfile.mkdtemp(prefix="retune-", suffix=".noindex"))')
python3 scripts/performance/native_build.py "$study/native" --after 3e2692a7
python3 scripts/performance/native_run.py "$study/native" --check
python3 scripts/performance/conditions.py
python3 scripts/performance/native_run.py "$study/native" "$study/native.json" --pairs 20
python3 scripts/performance/report.py "$study/native.json" > "$study/native.md"
```

Builds use each Git archive's locked npm and Cargo dependencies, Vite's
native probe entry and the release desktop executable with Tauri's custom
protocol and development credential store. The script only instruments the
archives. It isolates the app identifier, adds a command for reporting
observations over stdout and teaches the original build to honor the same
`RETUNE_DATA_DIR` override as the current build. Both use real application
commands, Rust services and a fresh copy of the same persisted files per
launch. The untimed `--check` exercises both windows without recording
durations. Use the guarded runner for all timed comparisons.

Both builds have a synthetic Last.fm session matching the queue owner. The
archived Last.fm API endpoint uses an unsupported URL scheme to prevent
outbound requests. Each source has a saved empty match result so opening
the first batch needs no Spotify search. There are no Spotify credentials.
This covers local review and filtering. It excludes provider response time,
new matching, remote sync and streaming.

Each arm starts a new process with 4,000 tracks by default, descending play counts, a
4,100-entry playlist including 100 repeats and a saved version 2 review
session with 8,000 single-source batches. The OS file cache may be warm.
These are first opens of the supplied files. The run doesn't accumulate
application indexes across launches.

- Launch spans the host's call to start the executable through receipt of
  the first library row with the correct total. It excludes Launch Services.
- The main window searches for `Track 03123`, verifies the unique result
  (ID 3124), clears, sorts by plays in both directions, opens the playlist,
  returns to the library and double-clicks the first track. Playback ends
  timing at the Pause control. This does not establish first audible output.
- Opening the importer spans a host marker immediately before the open
  command through receipt of the queue count in the second window. Both
  cross-window and launch figures include the reporting overhead.
- The importer filters for `Batch 8000`, checks for a single matching batch
  and clears the filter. Within-window actions use synthetic DOM events
  after 300 ms of settling. The probe waits one animation frame after
  observing the expected state and checks it again. Physical display and
  hardware input latency remain outside the measurement.

### Scaling the library to 50,000 tracks

Pass `--tracks 50000` to `native_build.py` with a fresh output directory.
Repeat the same check, run and report commands. The probe requires a
50,000-row library and checks that ID 50000 comes first when sorting by
ascending plays. The library still has 200 distinct artists and 400 distinct
albums. The playlist contains the first 4,000 URIs followed by the first
100 again. The query, matching track, media format and review session
remain the same. The build records the track count and a digest of the
size-specific probe alongside the binary and fixture digests.

Compare the two revisions within each size. The 4,000 and 50,000 studies
run separately, so changes between sizes include run-to-run variation.
The combined wait uses one occurrence of each action per launch and
excludes the settling intervals. It describes this particular workflow.

Use the [controlled 50,000-track comparison](native-50k-v1.md) for the
scorecard. Harness `46cfc000` reused the two release binaries from the
provisional run. The regenerated fixture matched the original after
normalizing its temporary path. Relative symlinks replaced hard links to
the silent WAV. All 101 checks passed with AC connected, an unlocked
desktop, the same idle runner, and the original combined CPU cutoff.
The [samples](native-50k-v1.json) use `worker-1` for the temporary VM name.
The original build had two clusters of startup times, roughly 484–524 ms
and 619–667 ms. This variation makes the launch median particularly
sensitive to the mix of trials.

The first [50,000-track comparison](native-50k-provisional.md) is provisional
and excluded from scorecard totals. Harness `8e1f66e6` ran with a temporary
change to the CPU guard. VM CPU had to stay under 75% of a core and Spotlight
under 200%, in place of the usual combined 75% limit. Across 163 local
readings including preflight, median Spotlight activity was 88.9% of a core
and median VM activity was 1.0%. The [samples](native-50k-provisional.json)
include those readings and use `worker-1` for the temporary VM name.
All 101 guard checks passed under these conditions. The standard runner
retains its original limit.

## Long-running process traces

Build the existing read-only macOS probe before sampling. Supply only PIDs
positively attributed to the test instance, including relevant helpers.
Use a new trace per workload and keep the process set constant.

```sh
clang -Wall -Wextra -Werror apps/desktop/performance/native-process.c -o "$study/probe"
python3 scripts/performance/resources.py "$study/probe" "$study/idle.jsonl" \
  --scenario foreground-idle --revision "$revision" --interval 15 --samples 120 "$pid"
```

A complete trace has one start record, an initial reading, the requested number
of intervals and a final `complete` record. Discard interrupted traces. Exit,
PID reuse, counter regression or lost preflight invalidates the series. Keep
foreground, minimized, playback, importer cycling and post-warmup idle separate.
Compare the same workload with the same attribution and sampling cadence.
A helper restart requires a new run. New helpers are not discovered automatically.

CPU is percent of one logical core. Footprint sums the supplied processes'
physical footprints. Keep each process's samples to inspect retention and
avoid interpreting the sum as unique allocations. Wakeups and disk bytes
are counter differences. These metrics cannot establish watts or battery life.

### Controlled idle, playback and pause

Use a trusted revision that exposes the desktop playback commands and
`services.player()`. The harness builds an isolated desktop executable with
a synthetic 50,000-track library. The first mounted row signals readiness.
A Rust command in the disposable build then waits on stdin between phases.
The host plays a single silent local WAV through the normal desktop playback
command and pauses it. This avoids driving hidden windows with a polling timer.
Keep the chosen screen lock state constant for the whole run.

```sh
study=$(python3 -c 'import tempfile; print(tempfile.mkdtemp(prefix="retune-", suffix=".noindex"))')
python3 scripts/performance/sustain_build.py "$study/app" --revision HEAD
clang -Wall -Wextra -Werror apps/desktop/performance/native-process.c -o "$study/probe"
python3 scripts/performance/sustain.py "$study/app" "$study/probe" "$study/session.jsonl"
python3 scripts/performance/sustain_report.py "$study/session.jsonl"
```

Each phase defaults to 15 seconds of warmup and 18 intervals of 10 seconds.
To test retention across repeated transitions, add `--cycles 5` to the
collector command after rebuilding the instrumented app. It measures idle
once, then alternates playback and pause on the same track in the same
processes. Compare the ends of successive paused windows to separate
one-time setup costs from growth. Keep playback below the one-hour fixture
duration, including warmups. The report validates each pause and resume
and prints each cycle separately.

The collector identifies one new WebContent, GPU and Networking process.
It checks the group between phases and after the app exits. Keep other WebKit
apps stable to avoid ambiguous attribution. Reject incomplete traces. Screen
lock state and the webview's initial visibility are recorded separately.

The extended macOS probe reads the kernel's cumulative per-process energy
estimate when available. Mean attributed power in mW is the change in
nanojoules divided by elapsed seconds and one million. This excludes costs
outside the measured processes, such as display and audio hardware. The sum
cannot predict whole-machine battery drain. Check for advancing counters on
the target Mac before interpreting zero readings. Compare like workloads on
the same hardware. Footprint peaks are sampled and can miss short spikes.

#### Locked-screen baseline at 8efbcd25

One AC-powered run with the relay ready passed 86 guard checks. The webview
started hidden. With 50,000 tracks, use `--warmup 10 --interval 5 --samples 12`
to repeat the one-minute observation per phase. Totals cover all four processes.

| Phase | CPU (% of one core) | Wakeups/s | Attributed mW | Start / peak / end MiB |
| --- | ---: | ---: | ---: | ---: |
| Idle | 0.006 | 0.89 | 0.011 | 206.9 / 206.9 / 202.9 |
| Playing | 2.682 | 187.42 | 3.154 | 208.7 / 208.7 / 204.6 |
| Paused | 1.874 | 262.54 | 2.047 | 204.5 / 204.5 / 204.5 |

The desktop host accounted for 262.17 wakeups/s on pause. A separate
diagnostic sample caught WebKit display refresh callbacks in the host while
the file worker was parked. The follow-up below isolates the hidden rendering path.


#### Hidden playback and pause

Compare `8efbcd25` with `3905fafb` using the commands above and
`--warmup 10 --interval 10 --samples 18`. The Mac was on AC with the
screen locked and the webview hidden. Each accepted trace passed 176
environment checks with the runner idle. Each row covers three minutes
after warmup in one run per build, including transient spikes.

| Phase | Build | CPU % | Interrupt wakeups/s | Attributed mW | Start / peak / end MiB |
| --- | --- | ---: | ---: | ---: | ---: |
| Idle | Before | 0.005 | 0.61 | 0.003 | 208.3 / 208.3 / 204.2 |
| Idle | After | 0.005 | 0.61 | 0.003 | 207.5 / 207.5 / 203.5 |
| Playing | Before | 2.558 | 188.92 | 2.483 | 209.1 / 209.1 / 204.4 |
| Playing | After | 0.315 | 4.79 | 0.496 | 208.4 / 208.4 / 203.8 |
| Paused | Before | 1.750 | 263.28 | 1.362 | 204.3 / 204.3 / 204.2 |
| Paused | After | 0.004 | 0.49 | 0.002 | 203.6 / 203.6 / 203.5 |

In short diagnostic builds, bypassing the React pause update alone reduced
paused wakeups from 265.15/s to 1.33/s. With the actual render deferral
(`b48ae6a5`), all three 20-second paused windows averaged 0.68/s.
Playback still produced 187–190/s. Coalescing elapsed-only updates before
delivery to the hidden webview addressed the remaining playback cost.

The combined build held about 4.6 MiB more than its settled footprint for
the first half of playback. WebKit GPU and content footprints fell during
one interval that averaged 44 wakeups/s. In both builds, the group ended
pause within 0.1 MiB of its own idle endpoint. The native host alone ended
about 1 MiB above idle. This workload covers minutes of local playback.
Visible windows, Spotify streaming and multi-hour retention need separate
measurements.

#### Visible-window follow-up

A separate unlocked run of the combined build started with a visible
document. With `--cycles 5 --warmup 6 --interval 4 --samples 2`, total
footprints at the ends of the five playing windows were 364.8, 363.1,
364.0, 363.8 and 364.4 MiB. Paused endpoints were 236.3, 236.3, 236.8,
237.1 and 238.5 MiB. The first transition from playing to paused released
119.1 MiB in the WebKit GPU process. The native process ended the first
and last pauses at 81.8 MiB. WebContent grew from 133.5 to 135.7 MiB
across those pauses. Five transitions cannot distinguish retained caches
from a leak. The collector recorded initial webview visibility and checked
the screen lock periodically, so foreground rates are exploratory.

Forcing a separate layer on the progress row left the GPU footprint at
132.0 MiB at the end of the first playing window. Bypassing playback
updates in React in a diagnostic build kept it at 15.5 MiB through
playback. This implicates the rendering path without identifying a single
element. Both experiments were discarded.

#### Foreground progress rendering

On the same Mac in a later session, the control used more GPU process
memory than in the visible-window follow-up. Compare within this session.
A disposable build based on `c1e9d49a` used 50,000 tracks and silent local
playback. The webview had to start visible and a visibility-change listener
invalidated the run on hide. AC power, an idle runner and the background
activity checks applied to every accepted run. Each phase used six seconds
of warmup and two four-second intervals.

| Diagnostic change | WebKit GPU at end of playback (MiB) |
| --- | ---: |
| Original | 213.7 |
| Hold both labels and seek position still | 14.8 |
| Update only the labels | 214.0 |
| Update only the seek position | 213.6 |
| Disable title animation | 213.6 |

Moving prepainted digits and the seek fill with CSS transforms kept the
native range input and the per-second position updates. In a second
diagnostic build, the prototype, control and repeated prototype ended
playback at **14.8, 213.4 and 14.8 MiB** respectively in the GPU process.
The four-process totals were **208.5, 398.8 and 208.2 MiB**. These are
physical footprint samples, not dedicated video memory or a leak estimate.
The implementation uses one translated seek fill with a six-pixel end
cap in place of the prototype's two separately translated pieces.

The mounted transport test also counts title reads after mount across three
elapsed updates. Moving the subscription into the position row reduced
those reads from four to zero while preserving both clock labels and seek
input behavior. This is a work count, not a timing comparison.

For the longer check, the final implementation (`74b6183e`) ran first,
followed by the original rendering path (`c1e9d49a`) in the diagnostic
build. Both used the same 50,000-track fixture and local WAV. Each phase
had six seconds of warmup and eight measured intervals. The temporary
collector waited nine seconds between playback samples and one second
between idle or paused samples. Both runs passed 51 environment checks,
kept the webview visible and paused at 79 seconds after about 73 seconds
of measured playback.

| Metric | Original | Final |
| --- | ---: | ---: |
| WebKit GPU at idle end (MiB) | 14.7 | 14.0 |
| WebKit GPU at playback start / peak / end (MiB) | 214.8 / 214.8 / 213.5 | 18.4 / 18.4 / 14.2 |
| WebKit GPU at pause end (MiB) | 14.8 | 14.2 |
| Four processes at idle end (MiB) | 195.3 | 172.6 |
| Four processes at playback end (MiB) | 399.4 | 157.2 |
| Four processes at pause end (MiB) | 198.7 | 156.9 |
| Playback CPU (% of one core) | 3.023 | 2.673 |
| Playback interrupt wakeups/s | 209.90 | 201.38 |

After the initial sample the final GPU footprint stayed at 14.19 MiB
at all eight playback samples, including the minute boundary. The original
stayed above 213 MiB until pause. The native and WebContent footprints
also varied between launches. One run per build limits conclusions about
total memory, CPU and wakeups. This comparison covers local playback on
macOS with the synthetic library.
