# Spotify streaming and cache measurements

These experiments cover Retune's built-in player. They measure the Rust playback path, including the application sink and resampler. Spotify Connect, local files, the UI and physical device latency are outside the measurement.

## How to read the results

The release harness used a silent 48 kHz consumer, a local HTTP byte-range server, synthetic track IDs and six minutes of seeded noise. It substituted the metadata, key and transport endpoints. No Spotify account, real music or installed cache was involved. The synthetic file had 12,523,003 bytes including its prefix. The bitrate setting controls the player's estimate of buffer size. Actual encoded bytes per second vary.

Runs used Apple Silicon on AC power with other builds, indexing and VM activity. Treat the timings as exploratory. Trials alternated order. Request counts include canceled requests that reached the server. Byte counts are successful server writes and can include data still in flight. A short callback means the silent consumer requested more samples than were ready. Consecutive short callbacks can represent one interruption.

These measurements overlap one another. Use the direct comparison for overall changes and the individual experiments to understand why. Results stay outside the fixed interaction totals in the [scorecard](scorecard.md).

## Combined results

The Retune changes from `8c5cdd02` through `66853be7` include the [fork changes from 4063529 through 2934cc0](https://github.com/rianjs/librespot/compare/4063529...2934cc0). The [subsequent review fix](https://github.com/rianjs/librespot/commit/ac9ff31) coordinates late writers and staging files across cache reopens. The tables retain the measured revision before that fix. The direct comparison uses a common sink with both fork revisions. The queue receives a selection for another URI after 48,000 samples have been written for a setup track. The target has no cached audio. All HTTP responses share one paced link. Times run from the selection, repeated selection or first scrub until the next observed sink write after the target Playing event.

The harness used the 320 setting. The fixture used FFmpeg's seeded 44.1 kHz noise source (seed 123, amplitude 0.08), two channels and the native Vorbis encoder with a 160k target. The encoded file's actual rate was about 278 kb/s. The four profiles below specify response delay, pacing per 8 KiB and time before repeating or scrubbing, all in ms. The key profile adds 85 ms for metadata and 180 ms for the key.

| Profile | Paired trials | Ordinary open | Repeat while opening | Five startup seeks | Target requests for seeks |
| --- | ---: | ---: | ---: | ---: | ---: |
| 55 / 4 / 55 | 11 | 183.80 → 185.44 | 188.17 → 127.09 | 1,399.78 → 909.15 | 20 → 11 |
| 160 / 11 / 165 | 9 | 509.86 → 446.63 | 512.54 → 266.44 | 3,539.34 → 2,426.07 | 20 → 11 |
| 30 / 3 / 140, delayed key | 9 | 331.06 → 271.67 | 330.89 → 129.07 | 1,165.66 → 600.33 | 17 → 12 |
| 300 / 26 / 410 | 7 | 1,007.18 → 838.57 | 985.25 → 424.71 | 6,530.95 → 4,551.62 | 19 → 11 |

All entries are medians. The burst targets 40, 60, 80, 100 and 137 seconds, 42 ms apart. The ordinary open on the first profile is effectively unchanged. The repeat and burst rows benefit from reusing an open stream, canceling obsolete seeks and adapting the size of new requests. They cannot be added together.

A separate run before the final buffering change (through 36150af) measured 191.45 → 191.24 ms for the first ordinary open, 1,434.62 → 939.23 ms for the first burst and 517.95 → 269.85 ms for a repeated selection on the second link. The variation across runs is a reason to treat small timing differences cautiously.

## Foreground end-page requests

The Ogg reader needs the end of the file to prepare playback. Once a foreground open has taken 80 ms, requesting the last page as soon as headers arrive can overlap it with the beginning of the file and outstanding key work. Fast opens never wait for a threshold. A preload hint, replacement of a still-opening track, cache hit, overlapping short file or passthrough stream skips the speculative request.

The tradeoff is one possible extra request on a track skipped before the decoder would have asked. Five consecutive switches, each 220 ms apart on the delayed-key profile, took five requests and 327,680 bytes for the intermediate tracks before the change. Overlapping on every slow open took ten requests and 654,215 bytes. Excluding replacements of pending tracks brought it to six requests and 392,987 bytes. These are medians from five runs. At 285 ms between switches the new tracks could already begin playing, so the additional guard no longer helped. Both builds made ten requests and bytes rose from 327,680 to 654,215.

### Cancellation, retry and decoded output

The decoder check used five destinations (0, 501, 44,500, 213,000 and 323,000 ms), interrupting a 137-second open on request 1, 2, 6 or 9. Each of the 20 cases had 14 runs across both versions. For each destination, the first five packet timestamps, sample counts and sample-bit hashes matched the reference. Returning to a previous selection matched the corresponding baseline sequence. Stopping or switching produced no packets from the abandoned selection.

A separate 48-run test failed the first end-page request with HTTP 429, HTTP 503, a wrong offset or a truncated body. Both versions retried exactly once and produced the same first five packets. All 12 rate-limited runs respected the one-second retry delay, with at least 1,115 ms between attempts.

## Keeping the first few seconds playing

[2934cc0](https://github.com/rianjs/librespot/commit/2934cc0) addresses a gap about a second into playback. The decoder could play a buffered Ogg page without reading again. A quick first byte made the connection look fast enough to wait, even when the rest of the next page arrived slowly. On play or resume the downloader now requests its usual window early when the measured rate is below twice the nominal byte rate and the reader has less than its startup buffer available. The previous high-latency rule still applies.

Each cell counts **starts with a short callback / total short callbacks** over the first three seconds of ten starts. The final two builds alternated order. The original branch was run separately on the same profiles. All three used the 320 setting.

| Response / pacing per 8 KiB | Original 4063529 | Before refill change 36150af | Final 2934cc0 |
| --- | ---: | ---: | ---: |
| 180 / 95 ms | 6 / 32 | 8 / 74 | 0 / 0 |
| 187 / 84 ms with ±30% jitter | 8 / 36 | 6 / 23 | 0 / 0 |
| 240 / 113 ms | 8 / 93 | 8 / 94 | 0 / 0 |
| 100 / 145 ms | 5 / 24 | 7 / 35 | 0 / 0 |
| 55 / 4 ms control | 0 / 0 | 0 / 0 | 0 / 0 |

The final full-track check used the jitter profile with a three-second outage starting at fragment 88 and every 277 fragments thereafter, plus eight 15-second pauses. Playback delivered all 34,560,000 samples. The silent consumer had no short callbacks before the end event. The downloaded bytes matched the fixture and replay at 137 seconds made no further requests. Both original full runs also passed. One of two runs immediately before the refill fix had three short callbacks. A single long run alone could have missed the problem.

### Cost of skipping immediately

At 180 / 95 ms, stopping 35 ms after the first consumer advance added one GET (two to three) with the same 130,843 bytes sent. At 360 ms it added 8,192 bytes. The 55 / 4 ms and 228 / 8 ms controls kept two requests each at 100 ms. Each comparison used seven pairs. The rule can also start a third request where a gap was unlikely, as observed at 35 / 125 ms.

I tested the buffer check separately with 90-second low-pass filtered noise at about 161 and 94 kb/s. The reader had 41,472 and 50,167 bytes left in the prefix, respectively, compared with 26,467 on the 320 fixture. A throughput-only rule unnecessarily started a third request on both lower rates. Checking the available prefix kept both at two requests in five pairs per setting with a 360 ms cutoff. A more aggressive rule adding estimated refill time to response delay also made an unnecessary request at 228 / 8 ms.

## Rapid switching

The comparison from [4063529 to 03b49c1](https://github.com/rianjs/librespot/compare/4063529...03b49c1) isolates player and fetch changes with a common cache implementation. Two runs per version each executed 1,000 cycles. Each cycle issued seven replacement selections, including a repeated target, with a mix of hints, seeks, stops and pauses. The harness waited for the intended track and observed output before a 465 ms rest. Response delay was 50 ms and each 8 KiB fragment took 5 ms.

| Total per version | Before | After |
| --- | ---: | ---: |
| Distinct selection IDs | 14,000 | 14,000 |
| ID announcements | 15,000 | 14,000 |
| HTTP requests | 14,783 | 11,037 |
| Requests starting at offset zero | 12,330 | 8,666 |
| Bytes sent | 352,502,512 | 329,949,936 |
| Unavailable events | 0 | 0 |
| Open file descriptors 500 ms after stop, each run | 9 | 9 |

A seek during opening previously emitted a redundant announcement. Dropping it keeps the binding between selection and request intact. Removing the rest between cycles eventually hit the client's own rate limiter on both builds. The first rejected target in one instrumented pair came at zero-based cycles 113 and 224. This is a stress observation. The client rate limit is unchanged.

## Pause and resume

[a2a1f71](https://github.com/rianjs/librespot/commit/a2a1f71) suspends automatic backfill. It allows active and explicitly requested ranges to finish. Five pairs per profile at the 320 setting measured median bytes sent while paused.

| Response delay / pacing per 8 KiB | Pause begins / lasts | Before | After |
| --- | --- | ---: | ---: |
| 55 / 4 ms | 1.6 / 5 s | 8,123,810 | 279,325 |
| 14 / 2 ms | 0.75 / 5 s | 12,072,672 | 1,510,979 |
| 180 / 95 ms | 1.6 / 8 s | 655,360 | 655,360 |

The last profile was still serving an existing request throughout the pause. On the first profile, median resume to first consumed sample was 7.03 → 5.89 ms, with no short callbacks in the following seven seconds. Disabling the streaming read window during a paused seek performed poorly with a 3.5-second outage on resume. Requesting a separate buffer fixed those gaps but nearly doubled request count. Keeping the normal window avoided that penalty.

Two full runs per version used 120 ms responses, 53 ms per fragment and eight 15-second pauses. Mean bytes sent during pauses fell from 7.19 to 1.36 MB. Each run delivered all 34,560,000 samples, had no short callbacks before the end event, published a byte-identical file and replayed without a new request. The cache completed later. Process CPU time over 480 seconds increased from 1.18 to 1.31 seconds on average. These two pairs do not establish a power saving.

## Playing through seeks

[8451a7f](https://github.com/rianjs/librespot/commit/8451a7f) serves demand first, follows the playback cursor and returns to older holes later. [621fcf8](https://github.com/rianjs/librespot/commit/621fcf8) combines adjacent pending ranges without bridging downloaded data. Seeking formerly promoted the first missing byte, then resumed unrelated work even when the decoder needed the next range.

The isolated ordering test at the 320 setting used two sequences of seeks to 137, 58, 280 and 226 seconds. Each observation counted short callbacks over 16 seconds beginning 120 ms after the first post-seek sink write. This excludes the seek itself.

| Response / pacing | Short callbacks before | Following the cursor | Mean seek to first write before → after |
| --- | ---: | ---: | ---: |
| 300 / 51 ms | 124 | 0 | 3,544 → 3,555 ms |
| 180 / 95 ms | 134 | 0 | 4,976 → 4,965 ms |
| 55 / 4 ms | 0 | 0 | 217 → 195 ms |

For a complete download, two pairs used 300 / 51 ms and a last destination of 152 seconds. Each seek had a 14.5-second observation window. The combined version through 621fcf8 reduced requests from 84 and 82 to 56 and 56. Short callbacks in the eight windows fell from 110 to zero. Mean seek to first write was essentially flat at 3,355 → 3,366 ms. The new order transferred more within those windows (16.81 → 18.63 MB across each pair of runs), and slightly less overall (25.56 → 25.46 MB). All four completed cache files matched the fixture byte for byte.

### A smaller publication interval did not make the cut

I tried allowing a partial batch after 25 ms instead of 100 ms for the first 96 KiB when the reader was waiting there. Each profile had 18 seeks per build. With 300 / 51 ms pacing, mean seek to first write improved from 3,802 to 3,721 ms. With 180 / 95 ms it improved from 5,244 to 5,108 ms. But at 55 / 4 ms it rose from 167 to 219 ms and requests rose from 61 to 74. Neither build had a short callback in any post-seek observation window. The branch keeps the 100 ms interval.

## Cold seek sizing

[376a583](https://github.com/rianjs/librespot/commit/376a583) learns how much the reader consumes between jumps. A blanket increase to the minimum request hurt smaller pages and bandwidth-limited links. The selected policy only enlarges a fresh probe after observing a long read and enough throughput. The playback window remains independent.

The confirmation sweep compared the probe policy with the preceding fixed size at the 160 setting. It used six layouts of the same encoded audio, three link profiles and ten new destinations per combination. The first five packet timestamps, lengths and sample hashes matched across all 180 pairs. The table gives arithmetic means across destinations, including time to the next sink write.

| Median page / response / pacing | Time before → after | KiB sent before → after |
| --- | ---: | ---: |
| 4,061 B / 55 / 4 ms | 763 → 759 ms | 462 → 462 |
| 35,528 B / 55 / 4 ms | 1,028 → 878 ms | 720 → 748 |
| 35,528 B / 145 / 5 ms | 2,133 → 1,771 ms | 642 → 685 |
| 51,438 B / 145 / 5 ms | 4,344 → 3,450 ms | 1,176 → 1,178 |
| 35,528 B / 40 / 39 ms | 3,386 → 3,394 ms | 644 → 644 |

## Opening the on-disk cache

[ba3a387](https://github.com/rianjs/librespot/commit/ba3a387) uses directory-entry metadata, checks that each listed file still has a regular file type and moves the path into the eviction index. In a four-way screen, the 10,000-file scan took 30.25 ms originally, 30.19 ms moving paths alone, 25.00 ms reusing directory entries alone and 24.22 ms together. A separate confirmation gave **30.51 → 23.87 ms**. Both used nine alternating runs per variant, each a median of 15 warm scans across 256 directories containing empty files. This measures inventory and eviction index construction. It excludes the quality snapshot and app startup.
