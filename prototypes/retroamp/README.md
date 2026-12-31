# Retroamp

A small Retune player in the style of the 1990s, drawn with [GPUI](https://gpui.rs).
It has no Tauri, web view or React. It uses the same API as the desktop
app and the CLI, and nothing else of Retune.

The Mac app and the Linux packages contain it: choose View > Player > Retroamp in Retune, and View >
Player > Retune to go back. The music goes on where it was after a short gap,
and the player that is not in use is not running. Retune opens the one that was
used last. If Retroamp cannot open, Retune opens instead. Nobody has tried it on
Windows yet, so that installer does not contain it.

To run it by itself:

```bash
cargo run --release -- <data folder>
```

The folder must be named. It holds a library, settings and accounts, and one
program can use it at a time, so quit Retune before opening its folder.

| Control | Key |
| --- | --- |
| Previous, play, pause, stop, next | `z` `x` `c` `v` `b` |
| Pause or resume | space |
| Library and Spotify | `m` |
| Add local files and play them | `l` |
| Shuffle, repeat | `s` `r` |
| Seek 5 seconds | left, right |
| Volume | `+` `-`, or up and down while the playlist is closed |
| Playlist | `p` |
| Last.fm | `f` |
| Select a track, play it | up, down, page up, page down, home, end; enter |

The media keys work from any app while Retroamp has something to play, and the
Mac shows the track in Control Center.

Play starts the whole music library when nothing is loaded, and opens the
Spotify tab when there is no music yet. Click the stars to
rate the track, and the clock to show the time left.

The playlist shows what is playing, in the order it will play. The button under
it switches to all music or one of the playlists. Double-click a track to play
from there.

ML opens and closes a window with two tabs. On a Mac it sticks to the player and
moves with it: drag it away by its own title bar, and near an edge of the player
to attach it again. If a taller player would hide more than half of it, it moves
to a side that shows more, and back when there is room again.

Drag the grip in the corner to resize either window, or any edge that has a
resize pointer. The playlist gets higher by whole rows, and stays as wide as the
player. The library also gets wider: the names of its columns share the room, and
more of the columns that are on fit. An edge that touches the player stays
there. On a Mac, when one opens where it has too little room, the player moves
over to make some.

What is open when Retroamp quits, of the playlist, the library and the Last.fm
strip, is open the next time it starts. Each is as large as it was, or as large
as fits on the screen, and the library shows the same tab, lists and
columns.

On a Mac both windows also open where they were. Every set of connected monitors
has its own place, so they move when one is plugged in or unplugged, and back
again. With monitors that are new they stay where they are, unless the one that
showed them is gone. Only what the user moves is remembered, not what macOS moves
for a monitor that comes or goes. If a monitor has another resolution than
before, they keep their distance to its nearest corner, and all of them is shown.

This is in `retroamp.json` in the data folder. The list of followed artists costs a Spotify
request, so it is read when the Spotify tab is seen, not when the library opens.

The menus have what is not on the player. Only a Mac has a menu bar for them, so
elsewhere the button on the left of the title bar opens the same ones over the player.
There, files and folders are two items, because the system asks for one or the other:

- **Preferences…** (Command-comma), which macOS calls Settings…: sound quality, where Spotify plays, the same
  volume for all tracks, gaps, what counts as played, the audio cache, how names
  are sorted, Spotify, and the language. Every click is saved right away.
- **File > Get Info** (Command-I): everything known about the selected track, or
  else the one that plays. It changes with the library while it is open.
- **File > Sync from Spotify** starts one now. Retroamp also syncs by itself, as
  Retune does.
- **File > Last.fm Importer…** opens Retune's importer in a window of its own. The
  music goes on, and its memory is free again once it is closed. It is there when
  Retune is, as in the Mac app.
- **File** also adds local files, and exports, restores or merges the library.
  Restoring asks first, because it replaces the library, and the settings,
  playlists and Last.fm choices that the backup has.
- **Account** connects or disconnects Spotify, and shows which it is.

Each tab searches its own side only:

- **LIBRARY**, in green, is the user's own music and playlists. It filters while
  you type. Click the name of a column to sort by it, and again to turn the order
  around. **COLUMNS** chooses the lists at the top, of genres, artists and
  albums, and the columns of the tracks. Genres are off at first. While a list or
  column shows them, typing finds them too. Columns that are on but have no room
  have a gold light: click one to see it instead of another, or make the window
  wider.
- **SPOTIFY**, in amber, is all of Spotify: search, artists with everything they
  released, albums, and the artists the user follows. What is in the library
  already is green. The list of searches lasts until the window closes.

The buttons at the bottom name everything that can be done with the selected
line. Double-click does what the first of them says.
**+ ADD** puts music after what is already playing.

SPOTIFY starts with connecting: it needs a Client ID from
[an app of your own](../../docs/INSTALL.md), and says how to get one. Spotify
asks once more before Retune may play. Lists only offer to save. Taking
something out of the library again is on the page of the album, because before
the first sync only that page knows what is saved.

FM opens and closes the Last.fm strip: connect, turn scrobbling on or off, or
disconnect. Its light shows the account while the strip is closed: green when
scrobbling, a fainter green when connected but not scrobbling, gold when a
sign-in needs attention, and dark without an account. After allowing Retune in
the browser, return to the window to finish. This needs a build with
`RETUNE_LASTFM_API_KEY` and `RETUNE_LASTFM_SHARED_SECRET` set.

`cargo test` clicks the controls of a window nobody sees, plays silent files
through the real services, and needs an audio output. With
`RETROAMP_PICTURES=<folder>` it also saves pictures of the window.

On a Mac the Dock shows Retroamp's own icon while it runs. Both players are in one
app, so Finder, and a Dock icon that is kept while neither runs, show Retune's.
`python3 assets/icon.py` draws it again.

## Languages

Retroamp speaks English, German, French, Spanish, Italian, Japanese and Korean: the
one from the preferences, or else the first of the system's languages that it has,
or else English. A change shows at once.

The texts are in `i18n/<language>/retroamp.ftl`, in the format of
[Fluent](https://projectfluent.org), and are part of the program. In the code,
`t!("id")` is a text, and does not compile without one in English. The comment
above each English text tells translators where it is, and `Max 9` how many letters
its place has room for.

- Word texts when they are drawn, on the thread of the windows. Work on other threads
  answers with what happened.
- Rows of a list take their words from `language::often()`, which looks them up once.
- `src/words.rs` words what Retune says, by its code. Without a text for a code it
  shows Retune's own, in English.
- Give a button the width of its text with `label::width_of`.

Development builds also have `EN-XA`: English with accents, brackets and more
letters. What has no brackets there is not translated, and what ends with an ellipsis
has little room.

To look at a language, make pictures of all windows, with made-up music:

```bash
RETROAMP_LANGUAGE=de RETROAMP_PICTURES=<folder> cargo test pictures_to_look_at -- --ignored
```

For another language, add its file, and a line in each part of `Language` in
`src/language.rs`. The tests then look for missing texts and values, texts over their
limit, and texts that are cut off in any window.

## What it showed

A native frontend needs little code of its own: it draws, and calls `Services`.
What was missing or awkward at first is now part of the API, and so in the CLI
too. See [Building a frontend](../../docs/FRONTENDS.md).

## Dependencies

This is a workspace of its own, so GPUI stays out of Retune's lockfile and
builds. `Cargo.lock` started as a copy of Retune's: a fresh one picks versions
that the librespot fork does not build with. Repeat changes to
`[patch.crates-io]` here.

GPUI's Metal shaders are compiled when the window first opens
(`runtime_shaders`), because compiling them during the build needs Apple's
separate Metal toolchain. That took 0.2 to 0.4 seconds on the development Mac,
and macOS caches the result.
