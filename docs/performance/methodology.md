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
- The guard rejects detected compiler and runner processes. It checks local
  conditions at most five seconds apart during long trials, rechecks the runner
  at trial boundaries and every 30 seconds during extended sampling, and rejects
  monitoring gaps above 20 seconds. A different VM invalidates a run.
- These are sampled checks. They can miss brief events or unrelated work. For
  publishable comparisons also keep other agents, indexing and heavy apps idle,
  use stable power and thermal conditions, and record the display configuration
  for visible window tests. The scripts never pause the runner or change power settings.

## WebKit search and clearing

Build both versions before timing. The preparation script uses Git archives,
each revision's npm lockfile and Vite production builds in isolated directories.
No installed Retune data or credentials are required. Use an existing
Playwright Core installation with its matching WebKit or install the test tools
outside the app workspace.

```sh
study=$(mktemp -d)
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
