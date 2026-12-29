# Retune WebKit comparison

`a0cc4e6b` → `3e2692a7` · 20 alternating pairs · WebKit 26.0 · Mac16,7 · macOS 27.3.1

Synthetic input to the animation frame after the expected rows appeared, in ms. The browser uses simulated IPC. Negative savings indicate slower responses.

| Action | Before p50 | After p50 | Saved | Before p95 | After p95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Library search | 116.0 | 34.0 | 70.7% | 117.0 | 50.0 |
| Clear library search | 124.5 | 36.0 | 71.1% | 130.0 | 67.0 |
| Filter review queue | 132.0 | 32.0 | 75.8% | 135.0 | 38.0 |
| Clear review filter | 133.0 | 33.0 | 75.2% | 134.0 | 34.0 |
