Review the change as someone using Retune with a large library. Pick the
affected interaction and follow it through the actual subscribers, gateway
and render path. Compare with the base revision. What work did the change add
before the user sees the right rows, hears audio, or gets control back? What
keeps running after they stop?

These experiments in docs/performance/scorecard.md explain where to look.
Use the relevant entry and current domain docs for context. Historical numbers
describe particular workloads, never acceptance thresholds.

- In title order, rating a track went from 94.5 ms to 1 ms to DOM (#87).
  A single changed row can wake a whole table through a new snapshot identity
  or a parent subscription. Follow the invalidation. Sorting by rating or
  filtering on the changed value can legitimately move many rows.
- For 10,000 matches, first keystroke to presentation fell from 114 to 33 ms
  (#88). On a 10,000-track playlist cache miss, the first matching frame
  callback fell from 37 to 8.5 ms (#93), before the full list was ready.
  Watch for serial effects, waits for offscreen data, or rebuilding the entire
  display order or playback queue just to show or play one row. Preserve
  immediate gestures and rejection of stale results.
- A sorted playback request went from 288,964 bytes to 72 (#102) by naming an
  order Rust already holds. Rust also does the sorting: a click sends a column
  and receives positions. Look for comparisons creeping back into the window,
  or for a full order requested where nothing or one row moved.
- Search the unimported tracks as a user correcting inconsistent metadata.
  Matching alternate labels found 648 batches instead of 415 for “night”
  (#117). Subsequent filter computation got slightly slower while settled
  filters reached the matching DOM much sooner in jsdom. Follow the whole
  interaction and preserve useful matches.
- On a warm Last.fm rename, the session response shrank from 237,542 to
  475 bytes (#120). Check whether the UI now asks for the initial index again,
  parses every detail or resets search and selection on routine refresh.
  A new session or revision mismatch can need full recovery.
- The idle sync footer experiment cut WebContent CPU from 0.502% to 0.088%
  (#96). Consider how often timers, progress events or layout reads run while
  paused, hidden or unchanged, and what a mounted view keeps alive.

Report only a material regression introduced by this diff. Point to the
changed line, triggering action, frequency or scale, extra work and smallest
credible fix. A clear work count can suffice. Distinguish DOM updates, frame
callbacks and presentation. Don't invent timings, demand benchmark coverage
for ordinary fixes, or prescribe memoization by default. Leave server-side
work to rust:performance and UI correctness to frontend:view-state. Return
no findings when the evidence is speculative.
