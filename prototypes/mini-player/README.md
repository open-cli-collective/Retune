# Mini player prototype

A small player in the style of the 1990s, drawn with [GPUI](https://gpui.rs).
It has no Tauri, web view or React. It calls the same `retune_app::Services` as
the desktop app and the CLI, to test whether another native frontend can be
built on them. It is not shipped, and CI does not build it.

```bash
cargo run --release -- <data folder>
```

The folder must be named. It holds a library, settings and accounts, and one
program can use it at a time, so quit Retune before opening its folder. Spotify
is connected in Retune or the CLI, not here.

| Control | Key |
| --- | --- |
| Previous, play, pause, stop, next | `z` `x` `c` `v` `b` |
| Pause or resume | space |
| Add files and play them (or drop them on the window) | `l` |
| Shuffle, repeat | `s` `r` |
| Seek 5 seconds | left, right |
| Volume | `+` `-`, or up and down while the playlist is closed |
| Playlist | `p` |
| Last.fm | `f` |
| Select a track, play it | up, down, page up, page down, home, end; enter |

Play starts the whole music library when nothing is loaded. Click the stars to
rate the track, and the clock to show the time left.

The playlist shows what is playing, in the order it will play. The button under
it switches to all music or one of the playlists. Double-click a track to play
from there.

FM opens and closes the Last.fm strip: connect, turn scrobbling on or off, or
disconnect. Its light shows the account while the strip is closed: green when
scrobbling, a fainter green when connected but not scrobbling, gold when a
sign-in needs attention, and dark without an account. After allowing Retune in
the browser, return to the window to finish. This needs a build with
`RETUNE_LASTFM_API_KEY` and `RETUNE_LASTFM_SHARED_SECRET` set.

`cargo test` clicks the controls of a window nobody sees, plays silent files
through the real services, and needs an audio output. With
`RETUNE_MINI_PICTURES=<folder>` it also saves pictures of the window.

## What it showed

A native frontend needs little code of its own: it draws, and calls `Services`.
Reading the playing queue, stopping, playing imported files, and showing any
list the same way were missing or awkward at first. They are now part of the
services, and the CLI has them too.

## Dependencies

This is a workspace of its own, so GPUI stays out of Retune's lockfile and
builds. `Cargo.lock` started as a copy of Retune's: a fresh one picks versions
that the librespot fork does not build with. Repeat changes to
`[patch.crates-io]` here.

GPUI's Metal shaders are compiled when the window first opens
(`runtime_shaders`), because compiling them during the build needs Apple's
separate Metal toolchain. That took 0.2 to 0.4 seconds on the development Mac,
and macOS caches the result. A shipped app should compile them in the build.
