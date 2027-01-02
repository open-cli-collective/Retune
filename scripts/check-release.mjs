import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { readFileSync, readdirSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { dirname, resolve } from 'node:path'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const read = (path) => readFileSync(resolve(root, path), 'utf8')
const required = (text, value, message = value) => assert.ok(text.includes(value), `missing ${message}`)

const tauri = JSON.parse(read('apps/desktop/src-tauri/tauri.conf.json'))
const macTauri = JSON.parse(read('apps/desktop/src-tauri/tauri.macos.conf.json'))
const windowsTauri = JSON.parse(read('apps/desktop/src-tauri/tauri.windows.conf.json'))
const linuxTauri = JSON.parse(read('apps/desktop/src-tauri/tauri.linux.conf.json'))
const vite = read('apps/desktop/vite.config.ts')
const desktopCargo = read('apps/desktop/src-tauri/Cargo.toml')
const lock = read('Cargo.lock')
const gitignore = read('.gitignore')
const cask = read('packaging/homebrew/retune.rb.template')
const buildInstall = read('scripts/build-install.sh')
const development = read('docs/DEVELOPMENT.md')
const installation = read('docs/INSTALL.md')
const tauriArchitecture = read('docs/tauri.md')
const nativeComposition = read('apps/desktop/src-tauri/src/lib.rs')
const frontendState = [
  read('apps/desktop/src/App.tsx'),
  read('apps/desktop/src/dialogViews.tsx'),
  read('apps/desktop/src/types.ts'),
].join('\n')

const cargoVersion = desktopCargo.match(/name = "retune-desktop"\s+version = "([^"]+)"/s)?.[1]
const lockVersion = lock.match(/\[\[package\]\]\s+name = "retune-desktop"\s+version = "([^"]+)"/s)?.[1]
assert.match(tauri.version, /^\d+\.\d+\.\d+$/)
assert.match(tauri.version, /^\d+\.\d+\.0$/)
assert.equal(cargoVersion, tauri.version)
assert.equal(lockVersion, tauri.version)
assert.equal(tauri.identifier, 'com.rianjs.retune')
assert.equal(tauri.build.devUrl, 'http://127.0.0.1:5173')
assert.equal(tauri.bundle.linux.deb.section, 'sound')
assert.equal(tauri.bundle.targets, undefined)
assert.equal(tauri.bundle.macOS, undefined, 'base config must not force ad-hoc macOS signing')
assert.deepEqual(macTauri.bundle.targets, ['app'])
assert.equal(macTauri.bundle.macOS.minimumSystemVersion, '15.0')
assert.equal(macTauri.build.beforeBundleCommand, '../../scripts/build-retroamp.sh')
assert.ok(macTauri.bundle.macOS.files['MacOS/retroamp'], 'the macOS app contains Retroamp')
assert.deepEqual(windowsTauri.bundle.targets, ['nsis'])
assert.equal(windowsTauri.bundle.windows.allowDowngrades, false)
assert.equal(windowsTauri.bundle.windows.minimumWebview2Version, '105.0.0.0')
assert.deepEqual(linuxTauri.bundle.targets, ['deb'])
required(vite, "host: '127.0.0.1'")
required(vite, 'port: 5173')
required(vite, 'strictPort: true')
required(vite, "process.env.TAURI_ENV_PLATFORM === 'windows'", 'Windows Vite target selector')
required(vite, "'chrome105'", 'Windows Vite target')
required(vite, "process.env.TAURI_ENV_PLATFORM === 'macos'", 'macOS Vite target selector')
required(vite, "'safari18'", 'macOS Vite target')
required(vite, "'safari13'", 'Linux Vite target')

// The workflows verify their own output. These are the mistakes that they cannot
// catch, or would catch only after a release had started.
const workflowDirectory = '.github/workflows'
const actionDirectory = '.github/actions'
const actionFiles = readdirSync(resolve(root, actionDirectory), { recursive: true }).filter(name => name.endsWith('action.yml'))
for (const path of [
  ...readdirSync(resolve(root, workflowDirectory)).map(name => `${workflowDirectory}/${name}`),
  ...actionFiles.map(name => `${actionDirectory}/${name}`),
]) {
  for (const [, action] of read(path).matchAll(/^\s*(?:-\s*)?uses:\s*([^\s#]+)/gm)) {
    if (action.startsWith('./')) continue
    assert.match(action, /^[^@]+@[0-9a-f]{40}$/, `${path}: action is not pinned to a full commit: ${action}`)
  }
}
const ci = read(`${workflowDirectory}/ci.yml`)
assert.doesNotMatch(ci, /secrets|LASTFM/, 'pull request builds must not receive credentials')

// The required status on main is "macos / build". Keep the displayed
// name and the relay task bound to one selector, including after retargeting.
required(ci, "name: &task ${{ github.base_ref == 'perf/shared-review-controller' && 'integration' || 'macos' }}")
required(ci, 'task: *task')
assert.match(ci, /types: \[.*\bedited\b.*\]/, 'retargeting must run the new base branch checks')
required(ci, "github.event.action != 'edited' || github.event.changes.base != null")

const relay = `${actionDirectory}/mac-relay`
required(read(`${relay}/action.yml`), "checks-only: ${{ inputs.task == 'integration' }}")
const macJob = read(`${relay}/macos/action.yml`)
required(macJob, "checks-only: ${{ inputs.version == '' && inputs.checks-only == 'true' }}")
required(macJob, "Build native bundle\n      if: inputs.version == '' && inputs.checks-only != 'true'")
required(macJob, "Verify native bundle output\n      if: inputs.version != '' || inputs.checks-only != 'true'")
required(read(`${relay}/checks/action.yml`), "if: inputs.checks-only != 'true'\n      run: cargo test --workspace --release --locked")

// PRs only read the base branch cache. A hit must never skip PR checks.
const warm = read(`${workflowDirectory}/integration-cache.yml`)
required(warm, 'branches: [perf/shared-review-controller]')
required(warm, 'task: integration')
required(macJob, "inputs.version == '' && inputs.checks-only == 'true' && 'integration-debug-v1' || 'native-bundles'")
assert.equal(macJob.match(/^\s*save-if: (.+)$/m)?.[1],
  "${{ github.ref == 'refs/heads/main' || (github.event_name == 'push' && github.ref == 'refs/heads/perf/shared-review-controller') }}",
  'cache post-job writes must depend only on the event and ref')
required(macJob, "github.event_name == 'pull_request' || steps.cache.outputs.cache-hit != 'true'")
required(read(`${relay}/checks/action.yml`), "Free disk space before packaging\n      if: inputs.checks-only != 'true'")

// GitHub only finds release-jobs.yml at a commit that a branch or tag contains.
// A squash merge leaves the pull request's own commits on neither, and then no
// release can start. So the pin must already be on main.
const macRelease = `${workflowDirectory}/release-jobs.yml`
const pin = read(`${workflowDirectory}/auto-release.yml`).match(/\/release-jobs\.yml@([0-9a-f]{40})$/m)?.[1]
assert.ok(pin, 'auto-release.yml must pin release-jobs.yml')
const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] })
try {
  git('merge-base', '--is-ancestor', pin, 'origin/main')
} catch {
  assert.fail(`auto-release.yml pins release-jobs.yml at ${pin}, which is not on origin/main`)
}
if (git('show', `${pin}:${macRelease}`) !== read(macRelease)) {
  console.log(`::warning::${macRelease} differs from its pin. Releases keep the old steps until auto-release.yml pins the merged commit.`)
}

required(buildInstall, '.env.lastfm.local')
required(buildInstall, 'chmod 600')
required(buildInstall, 'unset RETUNE_LASTFM_API_KEY RETUNE_LASTFM_SHARED_SECRET')
required(buildInstall, 'codesign --force --deep --sign - "$bundle"', 'explicit local macOS bundle signing')
assert.ok(buildInstall.indexOf('codesign --force --deep --sign - "$bundle"') < buildInstall.indexOf('codesign --verify --deep --strict "$bundle"'), 'local macOS bundle must be signed before verification')
required(gitignore, '.env.lastfm.local')
required(nativeComposition, 'option_env!("RETUNE_LASTFM_API_KEY")', 'backend-only Last.fm API key compile option')
required(nativeComposition, 'option_env!("RETUNE_LASTFM_SHARED_SECRET")', 'backend-only Last.fm shared-secret compile option')
assert.doesNotMatch(frontendState, /RETUNE_LASTFM_API_KEY|RETUNE_LASTFM_SHARED_SECRET|LASTFM_API_SECRET|LASTFM_API_KEY/)
required(cask, 'Retune-#{version}-aarch64.zip', 'Homebrew macOS ZIP URL')
required(development, 'Retune-<version>-aarch64.zip', 'development release asset contract')
required(installation, 'Retune-<version>-aarch64.zip', 'installation release asset contract')
required(installation, '/usr/bin/ditto -x -k "Retune-${VERSION}-aarch64.zip" .', 'metadata-preserving macOS installation extraction')
required(tauriArchitecture, '`ditto`-created ZIP', 'Tauri macOS archive contract')
required(tauriArchitecture, '`ditto -c -k --keepParent`', 'Tauri macOS packaging command')
for (const [label, contents] of [
  ['Homebrew template', cask],
  ['development docs', development],
  ['installation docs', installation],
  ['Tauri architecture', tauriArchitecture],
]) assert.doesNotMatch(contents, /aarch64\.tar\.gz|release tarball/, `${label}: stale macOS tar archive contract`)

required(cask, 'cask "retune"')
required(cask, 'version "__VERSION__"')
required(cask, 'sha256 "__SHA256__"')
required(cask, 'https://github.com/open-cli-collective/Retune/releases/download')
required(cask, 'homepage "https://github.com/open-cli-collective/Retune"')
required(cask, 'depends_on macos: :sequoia')
required(cask, 'postflight_steps do')
required(cask, 'run "/usr/bin/xattr", args: ["-dr", "com.apple.quarantine", "{{appdir}}/Retune.app"]', 'remove only quarantine from the installed app')
assert.doesNotMatch(cask, /postflight do/, 'use the current Homebrew install-step DSL')
required(cask, 'self-signed certificate')
required(cask, 'not Apple-notarized')

assert.doesNotMatch(development, /feature branch for packaging validation/i, 'retired feature-branch signing guidance remains')
for (const [label, text] of [['development', development], ['installation', installation], ['Tauri architecture', tauriArchitecture], ['Homebrew cask', cask]]) {
  assert.doesNotMatch(text, /Developer ID|notarized and|Authenticode|Artifact Signing|RFC 3161|stapled ticket|Gatekeeper therefore/i, `${label}: unprovisioned trust claim remains`)
}

const winget = [
  read('packaging/winget/OpenCLICollective.Retune.yaml'),
  read('packaging/winget/OpenCLICollective.Retune.locale.en-US.yaml'),
  read('packaging/winget/OpenCLICollective.Retune.installer.yaml'),
].join('\n')
required(winget, 'PackageIdentifier: OpenCLICollective.Retune')
required(winget, 'ManifestType: version')
required(winget, 'ManifestType: defaultLocale')
required(winget, 'ManifestType: installer')
assert.equal((winget.match(/InstallerType: nullsoft/g) ?? []).length, 1)
required(winget, 'Architecture: x64')
required(winget, 'Architecture: arm64')
required(winget, 'Retune-0.0.0-windows-x64-setup.exe')
required(winget, 'Retune-0.0.0-windows-arm64-setup.exe')

console.log(`release contract OK (${tauri.version})`)
