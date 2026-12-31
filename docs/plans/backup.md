# Back up and restore Retune

A clean install should recover the user's library and unfinished work from one
file. A person who has never connected Last.fm should see no Last.fm prompts
and need no provider account to back up or restore.

## First implementation

- Offer Back Up Retune… and Restore Retune… in both players and restore
  during initial setup, before connection or automatic sync. Use a native
  Save dialog for backup and Open for restore. Cancel leaves data untouched.
- Put archive creation, inspection, validation and replacement in retune-app.
  Use a common dialog flow. Retroamp can launch a Tauri dialog host if needed.
  A dialog-only process must bypass player selection and never open a second
  Services instance on the locked data folder. The active player owns the data.
- Write a single ZIP with a versioned manifest, creation time, producer version,
  per-component versions, byte lengths, checksums and counts. Show the backup
  date, contents, account labels and replacement scope before confirmation.
  Explain that listening history and local paths are private and ZIP alone
  provides no confidentiality.
- Keep existing JSON and gzip restores and additive library merge working.
  Reuse the library codec and validation. Merge must never import sync state.

## State to keep together

- Capture a consistent point across owners after draining accepted writes.
  Reuse the library maintenance checkpoint path when available and dirty.
  A busy or skipped maintenance attempt never proves library.json is current.
  Serialize the complete logical library with all journal edits, metadata,
  ratings, plays, removals, aliases and merge history.
- Include playlists and shadow state, Spotify membership scoped to its owner,
  and local file references. Do not copy, move, retag or reorganize audio.
  Keep missing tracks with their identity and history intact.
- Preserve appearance, language, sorting, columns, frontend, Retroamp pane
  choices, sync choices, playback settings including the play threshold,
  and configured Spotify client ID. Exclude repeat, volume, window positions
  and dimensions. Preserve destination values or use fresh-install defaults.
- When present, capture the full Last.fm review checkpoint with layout and
  match edits applied, unfinished downloads with their manifests and pages,
  archived membership, drafts, decisions, count modes, album selections,
  mapping and ignore rules, profile cutoff, incremental cursor, unresolved
  backlog, receipts, pending scrobbles, review applications and deferred saves.
  Handle each valid subset, including disconnected accounts and mappings alone.
  Resolve in-flight transactions before capture. Never silently omit unreadable
  user work. Derived indexes can be rebuilt.
- Keep credentials, authorization tokens, device grants, caches, cooldowns,
  locks, logs and temporary process state out of the archive.

## Restore and reconnect

Validate the entire archive before mutation. Reject unsupported schemas,
duplicate or unexpected paths, invalid references and corrupt components.
Stage and verify the backup before atomic publication. Extend recoverable
replacement to cover the whole snapshot, including removal of obsolete
sidecars. Specify absent state explicitly in the manifest. A full replacement
must warn before clearing destination-only work and offer a safety backup.
Legacy optional omissions retain their existing semantics.

Restore offline. Keep account data dormant until the applicable identities
match. A mismatch must preserve the saved work and offer reconnection.
Prevent startup or reconnect from resetting the cursor, submitting queued
work or applying provider changes before reconciliation. Preserve the previous
scrobbling choice as a suggested setting after matching sign-in. The current
finish_lastfm enables it unconditionally, so handle restored consent before
activating the connection. Sync and review access must work with scrobbling off.

## Verification and later work

Round-trip through an empty data directory with no network or credentials.
Cover no Last.fm, local-only, an incomplete download, archived and pending
review, dirty library slots, account mismatch, disabled scrobbling, stale
destination files, interrupted restore, bad archives, both player entry
points, chooser cancellation and legacy imports. Compare logical state,
including exact source identities and play totals, after restart.

In a subsequent commit, design folder relinking and optional audio packaging.
Prefer existing files, preview ambiguous or missing matches, and never create
a duplicate or overwrite audio without an explicit choice. Decide separately
whether independent preference restore is useful. Keep library history and
the sync cursor, backlog and receipts consistent.

## Follow-up proposal for moved music folders

Offer Locate Music Folder… after restore when files are missing and later
from either player. Skipping it leaves the records available for another
attempt, for example after mounting an external drive.

Remember the selected folder for new folder imports so the backup can store
each file's relative path. For older libraries and individually added files,
offer an editable old folder inferred from the saved paths. A common parent
may be an album folder, especially for a single song. Show an example of
the old and proposed path and let the user select the correct ancestor.
Handle separate music roots independently.

1. Pick the new folder. Check each missing track at the same relative path
   first. Leave playable records alone. Validate containment, canonical
   file identity and audio readability. Flag conflicting metadata for review.
2. Preview matches, conflicts and missing files. Never guess from a filename
   alone or assign one file to two records. A later optional search can
   suggest moved files for manual confirmation.
3. On confirmation, recheck the targets and atomically update the existing
   tracks' file URIs. Preserve IDs, overlays, history, merge and removal
   decisions. Check reserved URIs and references before applying changes.
   Ordinary Add Local Folder can create records or restore removed tracks,
   so share path and audio checks only. Ignore unrelated files.

Test a renamed root, a single song, multiple roots, repeated filenames,
unmounted drives, reserved destinations, cancellation and restart. Verify
that a subsequent ordinary import of the new path sees the existing record.
