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

One macOS CI job runs the repository, frontend and Rust checks, then the release
tests and app bundle. It uses the pinned Mac Relay workflow. A new push to a PR
cancels that PR's earlier CI run; runs on `main` are never cancelled.
Same-repository PRs and pushes prefer a fresh disposable macOS VM when
the supervisor heartbeat is current. Forks and offline builds use hosted
macOS. The job steps live under `.github/actions/mac-relay`. The VM's disk is
small, so the job deletes Retroamp's debug build once its tests have run.

That Mac job is the only pull request build. It starts when a PR is marked ready
for review and again on each later push; draft PRs build nothing. It first checks
that the PR title is a conventional commit, because a squash merge uses it to
decide whether to release. PR builds upload and publish nothing.

Windows and Linux, each on x64 and arm64, build on every `main` commit and for
releases. A failure specific to them shows up after merging, not on the PR.
Main CI populates the `native-bundles` Rust dependency cache.
Releases restore it by host OS and architecture. A cache miss builds from
source. Release tags do not write caches that later tags cannot reuse.

Release builds run the locked release workspace suite once per native host,
including credential storage, local import and playback tests. Both Windows
builders use x64 hosts. The x64 job tests and bundles in the native Cargo
directory. The ARM64 job cross-compiles in a separate target directory and
does not repeat x64 tests. Both installers must pass native install checks
before publication.

## Release automation

Merging a pull request to `main` releases automatically only when the squash
commit's title passes the pinned conventional-commit check, uses `feat`, `fix`,
or `perf` (including scoped forms such as `perf(playback):`), and
changes a release-worthy path (`apps/**`, `crates/**`, `prototypes/retroamp/**`, root Cargo files,
`packaging/**`, `scripts/**`, or a release workflow). Other conventional types
and unrelated paths skip the release gate. The automatic
workflow derives `MAJOR.MINOR` from `apps/desktop/src-tauri/tauri.conf.json`
and creates `v<major>.<minor>.<run-number>`. The automatic-release action owns
the numeric suffix; do not predict or reuse it manually.

Before tagging, building, and publishing, Retune skips a candidate when a
higher stable version on `main` already contains its commit. A newer tag
counts even while its build is running. Retry that newer run if it fails.
Manual dry runs still build. A build already in progress can finish its tests,
but a superseded version skips GitHub publication and all package channels.

The release entrypoint pins the reusable `release-jobs.yml` implementation.
When changing it, update the caller pin and the Mac Relay runner-group
allowlist together. The macOS leg can use a fresh Mac Relay VM after the
main-ancestry check. The release environment still gates signing.

Pushing a strict tag such as `v0.3.1` runs the native release workflow. The tag
must match the configured release line and point to a commit reachable from
`main`. It builds and publishes exactly these assets: `Retune-<version>-aarch64.zip`,
`Retune-<version>-windows-x64-setup.exe`,
`Retune-<version>-windows-arm64-setup.exe`,
`retune_<version>_amd64.deb`, `retune_<version>_arm64.deb`,
`retune_<version>_linux_amd64.pkg.tar.zst`,
`retune_<version>_linux_arm64.pkg.tar.zst`, and
`checksums.txt`. The tag version is passed to Tauri through its `--config`
override so package metadata matches the release tag. The automatic
workflow's `workflow_dispatch` only evaluates the release gate and reports the
computed tag; it never builds or pushes. The Release workflow's
`workflow_dispatch` builds, verifies, and aggregates the same artifacts
against the selected ref without creating a release or dispatching package
channels. Every tag and manual release candidate must already be reachable from
`main`; the prepare job rejects any other ref before a build job can access
signing credentials. Merge the candidate to `main`, then dispatch the Release
workflow against that main-ancestry commit. The automatic workflow's manual
dispatch can separately validate its gate and computed tag.

To start a new release line, update the checked-in Tauri version, desktop Cargo
version, and matching `Cargo.lock` package entry together (for example,
`0.4.0`); do not add a `version.txt` file. The automatic workflow then uses
that line for subsequent tags.

Run the local release contract check with:

```sh
node scripts/check-release.mjs
```

Tag and manual dry-run releases require the repository variable
`LASTFM_API_KEY` and the following secrets in a protected GitHub Actions
environment named `release`:

- Native packaging: `LASTFM_API_SECRET`.
- macOS: `MACOS_CERT_P12`, `MACOS_CERT_PASSWORD`, `MACOS_CERT_CN`, and
  `MACOS_CERT_LEAF_SHA` (exactly
  `42e1afd02aae8666c09c15f171e1639550f301c2`).
- Publication: `TAP_GITHUB_TOKEN` and `WINGET_GITHUB_TOKEN`.

`LINUX_PACKAGES_DISPATCH_TOKEN` is optional; when present it dispatches the APT
repository update and also belongs in the `release` environment. Configure that
environment to allow deployments only from `main` and `v*` tags, require
maintainer review, and prevent self-review or administrator bypass where the
repository plan supports those controls. Remove repository-scoped copies after
the environment secrets have been validated. The five-target build, two-target
Windows install-smoke, release aggregate, automatic tag, Homebrew, Linux
dispatch, and Winget jobs all declare the environment, so an edited branch
workflow cannot read credentials or publish a GitHub release without satisfying
its deployment rules.

The macOS build is stable-signed after bundling with the pinned Open CLI
Collective self-signed certificate. It is not timestamped, hardened, or
Apple-notarized. Windows application payloads and installers are unsigned.

After each Windows installer is uploaded as an immutable workflow artifact, a
downstream matrix downloads it onto native x64 and ARM64 Windows runners. The
job silently installs into a fresh temporary directory, reads the installed
payload's PE header to require the matching x64 or ARM64 machine type, and
silently uninstalls it. Aggregation and GitHub release publication wait for both checks, and the
write-capable aggregate job is protected by the `release` environment. The
smoke does not launch Retune because a headless hosted runner cannot reliably
validate its window/tray lifecycle, OAuth browser handoff, media controls, or
audio-device behavior; those journeys remain in the manual native pass.
`TAP_GITHUB_TOKEN` needs write access to
`open-cli-collective/homebrew-tap`; `WINGET_GITHUB_TOKEN` needs release-asset
read access and Winget submission access; `LINUX_PACKAGES_DISPATCH_TOKEN` needs
repository-dispatch access to `open-cli-collective/linux-packages`.

Release credentials are available only to jobs that declare the protected
`release` environment and are never written into the repository or frontend.
The release contract requires the pinned macOS certificate identity; Windows
packaging has no signing credential requirement.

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
dependencies. Release checksums cover both Arch packages; the Linux package
repository signs them and updates its pacman index. No second application build
or credentials are introduced. Test the resulting package in a clean Arch
container before shipping changes to this packaging path.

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
