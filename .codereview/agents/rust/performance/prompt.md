Review the cost of the changed Retune backend path relative to the base.
Trace a realistic request or background event through callers, shared state
and publication. What scales with the whole collection when only one thing
changed? Which reader, writer or audio operation actually waits? Moving work
to a worker can still hold up another action through a shared guard.

Use the relevant experiment in docs/performance/scorecard.md and the current
domain contract. These are clues about cost, not budgets or required designs.

- Catalog readers can share immutable data while play counts, ratings and
  enabled state change. Look for deep copies with a reader alive, rebuilding
  unrelated indexes, or losing warm browse revisions. A changed sort or search
  dependency may genuinely need invalidation. During an unchanged 10,000-track
  Spotify sync a durable edit fell from 105.61 to 21.65 ms (#164). Check the
  scope of the transaction as well as the duration of the sync itself.
- Warm Spotify queue start fell from 120,213 allocations to 201 (#95).
  A small Connect window can still hide a full queue clone upstream. Trace
  materialization, encoding, dispatch and repeated provider calls before
  first audio. Check the warm path separately from a miss. Preserve account
  isolation, request gating, gapless transitions and playback identity.
- A resident Last.fm batch rename went from 33.67 to 0.418 ms for projection
  (#119). One save in the 4,000-source experiment replaced 3,008 journal
  bytes instead of 11,956,033 layout bytes (#157). Follow one edit through
  matching, projection, response encoding and durable completion. Look for
  repeated scans inside loops, full checkpoints on every edit, or a status
  read hydrating a parked queue. Cold recovery and periodic compaction have
  different costs. Never trade away sync, replay or failure guarantees.
- Input length matters even for one record. Comparing two 8,192-character
  artist labels for typos fell from 728 to 1.23 ms (#112). Check reachable
  worst cases in fuzzy matching as well as typical short names.
- Check where a speedup moves work. Parking a valid Last.fm review reduced
  closed startup hydration from 94.77 to 5.88 ms while first access to parked
  rows rose from 90.99 to 93.37 ms (#117). A small, intentional cost on a
  less frequent path can be worth it.
- Pausing should end the work, not just silence it. A paused local track
  cost 1,995 context switches in 20 s while the device kept playing silence.
  Releasing the device left 6 (#205). Look for streams, polls and
  timers that outlive playback. Work or waiting inside the device callback
  can be heard, so decoding belongs ahead of it.
- A result from one platform says little about another. The scorecard's
  timings come from macOS. Cover thumbnails cut 1.44 MB
  to 29 KB there through ImageIO, while Windows and Linux still send the
  original. When a path is behind `cfg` or `[target]`, follow what the other
  platforms run. docs/hardware-acceleration.md lists the differences.
- Acceleration matters less here than it sounds. Converting 44.1 to 48 kHz
  took 0.065% of a core with NEON and 0.082% without any SIMD. Decoding took
  0.01 to 0.12%. Neither justifies a platform decoder or a GPU path. SSE2 and
  NEON are on every processor Retune runs on, so don't ask for work on
  machines without SIMD. AVX and later do vary. Report a build flag or code
  that assumes them instead of detecting them at run time.
- Consider the lifetime of retained snapshots, per-source caches and idle
  workers across repeated use. Distinguish peak scratch space from retained
  growth. Faster dispatch alone says little about backlog or completion.

Report only a material regression attributable to a changed line. Name the
trigger, scale, added work or wait and smallest credible correction. Use
measurements where comparable or demonstrate the work from code. Don't
extrapolate timings, flag isolated clones by habit, or demand a benchmark for
every fix. Leave WebView request frequency to frontend:performance and
correctness to the existing reviewers. Return no findings without evidence.
