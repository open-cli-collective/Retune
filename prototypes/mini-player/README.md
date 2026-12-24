# Mini player prototype

A small player in the style of the 1990s, drawn with [GPUI](https://gpui.rs).
It has no Tauri, web view or React. It calls the same `retune_app::Services` as
the desktop app and the CLI, to test whether another native frontend can be
built on them. It is not shipped, and CI does not build it.

```bash
cargo run --release -- <data folder>
```

The folder must be named. It holds a library, settings and accounts, and one
program can use it at a time, so quit Retune before opening its folder. Accounts
are connected in Retune or the CLI, not here.

| Control | Key |
| --- | --- |
| Previous, play, pause, stop, next | `z` `x` `c` `v` `b` |
| Pause or resume | space |
| Add files (or drop them on the window) | `l` |
| Shuffle, repeat | `s` `r` |
| Seek 5 seconds | left, right |
| Volume | up, down |

Play starts the whole music library when nothing is loaded. Click the stars to
rate the track, and the clock to show the time left.

`cargo test` clicks the controls of a window nobody sees, plays silent files
through the real services, and needs an audio output. With
`RETUNE_MINI_PICTURES=<folder>` it also saves pictures of the window.

## What it showed

Nothing in the shared crates had to change. Playback, queueing, seeking,
volume, repeat, shuffle, ratings and importing all work through `Services`.

Things a fuller player would want from the backend:

- **Audio samples.** Nothing reports them, so there is no spectrum display.
- **Balance and an equalizer.** The output has neither.
- **Stop.** `Services` has none. This player pauses and seeks to the start.
- **The tracks an import added.** The summary only counts them, so dropped
  files cannot start playing.
- **Sample rate and channels.** Only the bitrate is stored for a track.

## Dependencies

This is a workspace of its own, so GPUI stays out of Retune's lockfile and
builds. `Cargo.lock` started as a copy of Retune's: a fresh one picks versions
that the librespot fork does not build with. Repeat changes to
`[patch.crates-io]` here.

GPUI's Metal shaders are compiled when the window first opens
(`runtime_shaders`), because compiling them during the build needs Apple's
separate Metal toolchain. That took 0.2 to 0.4 seconds on the development Mac,
and macOS caches the result. A shipped app should compile them in the build.
