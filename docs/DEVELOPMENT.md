# Development

## Prerequisites

- macOS 15+ arm64 (the macOS versions Apple currently supports), Windows 10/11 x64/ARM64 with WebView2 105+, or Ubuntu
  22.04 amd64/arm64 with WebKitGTK 4.1
- Rust stable, Node.js 22, and npm
- Xcode command-line build tools on macOS
- Microsoft C++ Build Tools on Windows with the `Desktop development with C++`
  workload, including the target-architecture tools for ARM64 builds
- Microsoft Edge WebView2 Runtime 105 or newer on Windows; the NSIS installer
  updates older runtimes
- Tauri's Linux build dependencies plus `libasound2-dev` and `libdbus-1-dev` on
  Ubuntu
- A Spotify Premium account and Spotify application client ID for Spotify paths

Configure the Spotify application's redirect URI to the loopback address shown
by Retune. Debug builds and `scripts/build-install.sh` use the app's development
token file; release builds encrypt tokens and use the platform-native credential
store for the encryption key. Last.fm is optional: local builds can read
`RETUNE_LASTFM_API_KEY` and `RETUNE_LASTFM_SHARED_SECRET` from the ignored,
owner-only repo-root `.env.lastfm.local` file. Do not put real credentials in
tracked files or frontend/Vite environment variables.

## Run

```sh
cd apps/desktop
npm ci
npm exec tauri dev
```

Package a local release-mode build with `npm exec tauri build` from
`apps/desktop`. Local bundles are not distributable release artifacts because
they do not carry the release certificate identity. On macOS, for
local release-mode testing without repeated native
credential prompts, run `scripts/build-install.sh` from the repository root.

Run Retune without a window through the same services. The `retune-cli` crate
builds the `retune` command:

```sh
cargo run -p retune-cli -- --data-dir /tmp/retune add-files ~/Music
cargo run -p retune-cli -- --data-dir /tmp/retune play library --artist Björk --sort album
```

Without a command it reads one command per line and answers each with one line
of JSON. An action that has nothing to tell answers `{"ok":true}`, and a question
without an answer, such as `pending-play` when no play waits, `null`. Events go to the error output. Reading them is optional: a program that
does not misses events, and `status` has the current state. `queue` lists what
is playing, and `jump` plays one of its positions. `--help` lists the commands.
Programs should use `retune serve` instead: see [Building a frontend](FRONTENDS.md).
The data folder has no default: two programs cannot use one folder at the same time, and older desktop versions do
not check. Debug builds keep development tokens in that folder in plain text.
A new desktop command needs a counterpart in
`apps/desktop/src-tauri/src/api_coverage.rs`, or the reason it needs a window.

For direct local Tauri development, create `.env.lastfm.local` with those two
`RETUNE_*` assignments, run `chmod 600 .env.lastfm.local`, then source it before
starting Tauri:

```sh
set -a
. ./.env.lastfm.local
set +a
cd apps/desktop
npm exec tauri dev
```

If the file is absent or either value is empty, Retune remains usable and shows
Last.fm as unavailable. Release builds receive the credentials only on the
trusted native bundle step and fail there if either value is missing. Hosted
release builds map the repository variable `LASTFM_API_KEY` and repository
secret `LASTFM_API_SECRET` to those backend-only values; CI receives neither.

### Pull requests

A ready pull request runs one macOS job on open, reopen, promotion from
draft, push or a change of base branch. A new run cancels the previous one.
Title and description edits do not interrupt running checks. Drafts
build nothing. PR builds upload and publish nothing and receive no credentials.

Every ready PR checks the title, workflows, repository contracts, frontend
tests, lint and production build. Both Rust workspaces run formatting,
Clippy and debug tests. CI also compiles the example frontend outside the
repository. The target branch determines what follows.

- `perf/shared-review-controller` is the integration branch. Its
  `integration / build` job stops after those checks. It omits Rust debug
  symbols, keeps debug assertions and retains both workspaces' debug
  dependencies. The `integration-cache.yml` workflow seeds the separate
  `integration-debug-v1` cache on pushes to this branch that change Cargo
  manifests, lockfiles, toolchain, Cargo configuration or cache setup.
  PRs only read this cache and always run the checks. If the cache expires
  or stable Rust changes, the next qualifying push refreshes it. To refresh
  sooner, rerun a matching cache workflow if GitHub still offers a rerun.
  A miss still runs the full checks.
- All other targets, including `main`, run `macos / build`. This adds
  release-mode Rust tests for the native credential store and builds and
  verifies the app bundle, including the Retroamp executable.

The steps live in `.github/actions/mac-relay`. Same-repository PRs prefer
a fresh Mac Relay VM while the supervisor heartbeat is current. Forks and
offline builds use hosted macOS. The VM's disk is small, so the job deletes
build output it no longer needs.

`main` requires the full `macos / build` check before a squash merge.
A branch need not be up to date with `main`, so two PRs that pass separately
can still break a Mac test together.

Windows and Linux build only for releases. A failure specific to them stops the
release after merging, before anything is tagged.

### Texts and translations

Write texts in English in the code, inside Lingui's macros: `t` and `<Trans>`, and
`plural` or `<Plural>` for amounts. Write whole sentences with placeholders, and do
not put them together from parts. Then run `npm run texts` in `apps/desktop`, which
updates the catalogs in `src/locales`, and commit them. `npm run lint` fails when they
are out of date. A text without a translation appears in English. To see what is not in a
macro yet, choose `Pseudo (en-XA)` in the preferences of a development build.

Texts of the menus, native dialogs and window titles are in
`src-tauri/i18n/<language>/retune_desktop.ftl`. A test fails if a language lacks one.

A new language needs these two files, one line in `languages` in `src/language.ts`, and
its tag in `LANGUAGES` in `src-tauri/src/language.rs` and in `src-tauri/Info.plist`, for
the dialogs of macOS. Tests fail for a listed language that lacks its texts. They do not
notice one that only the windows have, or a text that is not translated yet.

Retroamp's texts are in `prototypes/retroamp/i18n/<language>/retroamp.ftl`.

Before translating, read the glossary of the language in [`docs/translation`](translation).
It has the form of address, the word for each thing, and at its end what a native speaker
should still check. A new language gets one of its own.

## Release automation

`auto-release.yml` runs on every merge to `main` in three stages:

1. **Plan** decides whether to release, chooses the version and picks the Mac.
   A merge that releases nothing stops here.
2. **Build** runs once per platform. Each job builds its packages, verifies them
   and uploads them. Windows and Linux run the release tests first, and Windows
   also installs and uninstalls its package. The Mac job skips the tests, because
   the pull request ran them. It still builds the app again: the version and
   Last.fm credentials are compiled into it, and PR builds have neither. Both
   ARM64 platforms build on ARM64 machines.
3. **Publish** waits for every build. It checks the packages, tags the commit,
   creates the GitHub release, updates Homebrew and notifies the Linux package
   repository. A separate job submits to Winget, because it installs Python
   packages and must not hold the release credentials.

A merge releases when the squash commit's title passes the pinned
conventional-commit check, uses `feat`, `fix`, or `perf` (including scoped forms
such as `perf(playback):`), and changes a release-worthy path (`apps/**`,
`crates/**`, `prototypes/retroamp/**`, root Cargo files, `packaging/**`,
`scripts/**`, `auto-release.yml` or `release-jobs.yml`).

The version is `<major>.<minor>` from `apps/desktop/src-tauri/tauri.conf.json`
and the workflow's run number. Do not predict or reuse it. GitHub counts runs per
workflow file, so renaming `auto-release.yml` would release lower versions.

If a newer release already contains the commit, publish skips the version. When a
build fails, nothing is tagged: rerun its failed jobs, or merge a fix.

To build and verify every package without publishing, run the Release workflow by
hand on `main`. It does nothing on other branches.

Releases also fill the `native-bundles` Rust caches that pull requests read. When
the Mac cache has no exact match, such as after a dependency or Rust update, the
Mac job runs the checks too, so that the new cache includes their dependencies.

`release-jobs.yml` holds the Mac build and signing. The Mac Relay runner group
allows it only at approved commits, so `auto-release.yml` calls it by commit. That
commit must be on `main`: a squash merge leaves a pull request's own commits on no
branch, and GitHub then cannot start the workflow. To change the file:

1. Merge the edit. Releases keep using the old steps.
2. Add the squash commit to the runner group.
3. Pin that commit in `auto-release.yml` in a second pull request.

`check-release.mjs` fails when the pin is not on `main`, and warns while the file
differs from its pin. Keep the file name, which the Mac Relay supervisor also
checks.

Each release publishes exactly `Retune-<version>-aarch64.zip`,
`Retune-<version>-windows-x64-setup.exe`,
`Retune-<version>-windows-arm64-setup.exe`,
`retune_<version>_amd64.deb`, `retune_<version>_arm64.deb`,
`retune_<version>_linux_amd64.pkg.tar.zst`,
`retune_<version>_linux_arm64.pkg.tar.zst`, and `checksums.txt`.

To start a new release line, update the checked-in Tauri version, desktop Cargo
version, and matching `Cargo.lock` package entry together (for example,
`0.5.0`); do not add a `version.txt` file. The automatic workflow then uses
that line for subsequent tags.

Run the local release contract check with:

```sh
node scripts/check-release.mjs
```

Releases and dry runs require the repository variable `LASTFM_API_KEY` and these
secrets:

- Native packaging: `LASTFM_API_SECRET`.
- macOS: `MACOS_CERT_P12`, `MACOS_CERT_PASSWORD`, `MACOS_CERT_CN`, and
  `MACOS_CERT_LEAF_SHA` (exactly
  `42e1afd02aae8666c09c15f171e1639550f301c2`).
- Publication: `TAP_GITHUB_TOKEN`, with write access to
  `open-cli-collective/homebrew-tap` and permission to push tags here, and
  `WINGET_GITHUB_TOKEN`, with Winget submission access.
- Optional: `LINUX_PACKAGES_DISPATCH_TOKEN`, with repository-dispatch access to
  `open-cli-collective/linux-packages`.

Every job that uses a secret declares the `release` environment. Store the secrets
in that environment and allow it to deploy only from `main`. An environment without
those rules protects nothing: a workflow on any branch could read the secrets.

The macOS build is stable-signed after bundling with the pinned Open CLI
Collective self-signed certificate. It is not timestamped, hardened, or
Apple-notarized. Windows application payloads and installers are unsigned.

The Windows install check reads the installed payload's PE header to require the
matching machine type. It does not launch Retune because a headless hosted runner
cannot reliably validate its window/tray lifecycle, OAuth browser handoff, media
controls, or audio-device behavior; those journeys remain in the manual native pass.

## Checks

Run the same checks used by CI:

```sh
node scripts/check-docs.mjs
node scripts/check-release.mjs
node scripts/check-tauri-acl.mjs
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd apps/desktop
npm ci
npx tauri permission list
npm run test
npm run lint
npm run build
```

OAuth loopback tests need permission to bind a local socket in restricted test
environments. Tests requiring a real audio device are intentionally ignored by
default.

## Manual UI validation

Automated tests cover domain behavior and extracted UI logic, but native window,
drag, menu, scrolling, and audio behavior still need an app-level pass. For a
change in those areas:

1. Launch with `npm exec tauri dev`.
2. Exercise the smallest affected journey with both narrow and wide windows.
3. Check light and dark appearances when styling is involved.
4. Inspect the terminal and in-app error notices.
5. For Spotify changes, verify both signed-in success and disconnected/error UI.

Do not make CI depend on live Spotify credentials or an audio device.

## Documentation rule

`AGENTS.md` is the index, `ARCHITECTURE.md` is the system map, and
`docs/architecture/` contains current domain truth. If code changes an
architectural boundary, invariant, persistence format, or external contract,
update that document in the same commit. Delete completed plans after durable
decisions have been incorporated.

### Arch Linux packaging

`scripts/package-arch.py` packages the validated Tauri Debian payload with
nFPM 2.47.0, preserving its executable, desktop launcher, icons, and file modes.
It checks payload version and architecture before assigning Arch runtime
dependencies. The release build installs the amd64 package in a clean Arch
container. Release checksums cover both Arch packages; the Linux package
repository signs them and updates its pacman index.

### Live shadow playlist check

The ignored `shadow_playlists::tests::live_shadow_round_trip` native test reads
Spotify using an explicitly supplied development token file. Set
`RETUNE_SHADOW_PROBE_TOKENS` to that file and `RETUNE_SHADOW_PROBE_IDS` to
comma-separated IDs of saved playlists from other creators, then run
`cargo test -p retune-app --lib live_shadow_round_trip -- --ignored --nocapture`.
It verifies discovery, full metadata, repeated refresh/order, and a temporary
cache save/reload. It does not mutate Spotify or the application's real cache.

### Live interrupted-playback check

Set `RETUNE_PLAYBACK_PROBE_TOKENS` to an existing development token file and run
`cargo test -p retune-app --lib live_interrupted_load_recovers_same_track -- --ignored --nocapture`.
This opt-in probe installs a disconnected AP session before loading Follow You,
requires an unavailable event, and verifies that a fresh session decodes the same
track past one second without advancing the queue. It uses muted native output,
a temporary audio cache, and an in-memory token store; no library or listening
history callbacks are installed. Network and an audio device are required.

## Performance studies

See [controlled comparisons and resource traces](performance/methodology.md) for the guarded WebKit harness and macOS process sampler.
