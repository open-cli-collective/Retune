# Retune native comparison

`a0cc4e6b` → `3e2692a7` · 20 alternating pairs · Tauri · Mac16,7 · macOS 27.3.1

Release builds with real IPC and isolated fixtures. Timings in ms include a frame after the expected UI state. Playback measures the control change.

| Action | Before p50 | After p50 | Saved | Before p95 | After p95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Launch to library | 433.3 | 343.7 | 20.7% | 461.6 | 392.2 |
| Library search | 120.5 | 52.0 | 56.8% | 126.0 | 59.0 |
| Clear library search | 131.0 | 33.0 | 74.8% | 132.0 | 40.0 |
| Sort by plays | 57.0 | 40.0 | 29.8% | 65.0 | 40.0 |
| Reverse plays order | 48.0 | 32.0 | 33.3% | 49.0 | 33.0 |
| Open playlist | 48.5 | 49.0 | -1.0% | 50.0 | 50.0 |
| Return to library | 65.0 | 57.0 | 12.3% | 66.0 | 59.0 |
| Double-click to Pause control | 41.0 | 32.0 | 22.0% | 48.0 | 35.0 |
| Open Last.fm queue | 189.6 | 159.0 | 16.2% | 197.7 | 164.4 |
| Filter review queue | 131.0 | 34.0 | 74.0% | 132.0 | 38.0 |
| Clear review filter | 132.0 | 32.0 | 75.8% | 133.0 | 33.0 |
| Combined wait | 1395.9 | 857.8 | 38.5% | 1426.3 | 888.1 |

Combined wait sums the 11 measured intervals per launch before computing percentiles. It excludes the settling delays between actions.
