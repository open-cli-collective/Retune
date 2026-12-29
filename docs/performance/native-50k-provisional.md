# Retune native comparison

**Provisional.** Spotlight exceeded the standard combined CPU cutoff. This run used separate VM and Spotlight limits of 75 and 200 percent of one core respectively. AC, idle GitHub runner, compiler and unlocked desktop checks remained active.

`a0cc4e6b` → `3e2692a7` · 20 alternating pairs · Tauri · 50,000 tracks · Mac16,7 · macOS 27.3.1

Release builds with real IPC and isolated fixtures. Timings in ms include a frame after the expected UI state. Playback measures the control change.

| Action | Before p50 | After p50 | Saved | Before p95 | After p95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Launch to library | 496.0 | 358.1 | 27.8% | 637.1 | 377.0 |
| Library search | 157.5 | 66.0 | 58.1% | 168.0 | 72.0 |
| Clear library search | 199.0 | 32.0 | 83.9% | 200.0 | 40.0 |
| Sort by plays | 98.5 | 56.0 | 43.1% | 101.0 | 57.0 |
| Reverse plays order | 92.0 | 32.0 | 65.2% | 94.0 | 48.0 |
| Open playlist | 63.0 | 48.0 | 23.8% | 69.0 | 50.0 |
| Return to library | 66.0 | 57.0 | 13.6% | 74.0 | 58.0 |
| Double-click to Pause control | 98.0 | 35.0 | 64.3% | 107.0 | 37.0 |
| Open Last.fm queue | 179.5 | 162.6 | 9.4% | 189.9 | 165.0 |
| Filter review queue | 131.0 | 32.0 | 75.6% | 132.0 | 39.0 |
| Clear review filter | 132.0 | 32.0 | 75.8% | 133.0 | 33.0 |
| Combined wait | 1723.9 | 901.4 | 47.7% | 1834.1 | 944.7 |

Combined wait sums the 11 measured intervals per launch before computing percentiles. It excludes the settling delays between actions.
