# Retune native comparison

`a0cc4e6b` → `3e2692a7` · 20 alternating pairs · Tauri · 50,000 tracks · Mac16,7 · macOS 27.3.1

Release builds with real IPC and isolated fixtures. Timings in ms include a frame after the expected UI state. Playback measures the control change.

| Action | Before p50 | After p50 | Saved | Before p95 | After p95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Launch to library | 571.1 | 362.1 | 36.6% | 664.6 | 377.3 |
| Library search | 158.0 | 69.5 | 56.0% | 169.0 | 74.0 |
| Clear library search | 198.5 | 33.0 | 83.4% | 200.0 | 41.0 |
| Sort by plays | 100.5 | 49.0 | 51.2% | 104.0 | 57.0 |
| Reverse plays order | 94.5 | 32.0 | 66.1% | 98.0 | 48.0 |
| Open playlist | 64.5 | 48.0 | 25.6% | 69.0 | 50.0 |
| Return to library | 73.0 | 57.0 | 21.9% | 78.0 | 58.0 |
| Double-click to Pause control | 99.0 | 35.0 | 64.6% | 107.0 | 37.0 |
| Open Last.fm queue | 173.0 | 162.1 | 6.3% | 190.1 | 167.0 |
| Filter review queue | 131.0 | 34.0 | 74.0% | 132.0 | 38.0 |
| Clear review filter | 132.0 | 32.0 | 75.8% | 133.0 | 32.0 |
| Combined wait | 1773.6 | 911.7 | 48.6% | 1888.1 | 945.6 |

Combined wait sums the 11 measured intervals per launch before computing percentiles. It excludes the settling delays between actions.
