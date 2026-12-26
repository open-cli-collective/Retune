import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const required = [
  "AGENTS.md",
  "ARCHITECTURE.md",
  "README.md",
  "docs/DEVELOPMENT.md",
  "docs/FRONTENDS.md",
  "docs/INSTALL.md",
  "docs/hardware-acceleration.md",
  "docs/architecture/library.md",
  "docs/architecture/lastfm-import-matching.md",
  "docs/architecture/spotify.md",
  "docs/architecture/playback.md",
  "docs/architecture/persistence.md",
];
const retired = ["docs/PLAN.md", "docs/LOCAL_FILES_PLAN.md", "docs/VIEWS_PLAN.md"];
const errors = [];

for (const file of required) {
  if (!fs.existsSync(path.join(root, file))) errors.push(`missing ${file}`);
}
for (const file of retired) {
  if (fs.existsSync(path.join(root, file))) errors.push(`retired file remains: ${file}`);
}

const walkMarkdown = (directory) => fs.readdirSync(directory, { withFileTypes: true })
  .flatMap((entry) => entry.isDirectory()
    ? walkMarkdown(path.join(directory, entry.name))
    : entry.name.endsWith(".md") ? [path.join(directory, entry.name)] : []);
const markdown = ["AGENTS.md", "ARCHITECTURE.md", "README.md", "apps/desktop/README.md",
  "prototypes/retroamp/README.md", "screenshots/README.md", ".codereview/agents/README.md",
  ...walkMarkdown(path.join(root, "docs")).map((file) => path.relative(root, file))];

for (const file of markdown) {
  const absolute = path.join(root, file);
  const contents = fs.readFileSync(absolute, "utf8");
  for (const match of contents.matchAll(/\[[^\]]*\]\(([^)]+)\)/g)) {
    const link = match[1].split("#", 1)[0];
    if (!link || /^(?:https?:|mailto:)/.test(link)) continue;
    const target = path.resolve(path.dirname(absolute), decodeURIComponent(link));
    if (!fs.existsSync(target)) errors.push(`${file}: broken link ${match[1]}`);
  }
}

const install = fs.readFileSync(path.join(root, "docs/INSTALL.md"), "utf8");
for (const value of [
  "https://github.com/open-cli-collective/Retune/releases/latest",
  "Retune-<version>-aarch64.zip",
  "/usr/bin/ditto -x -k",
  "Retune-<version>-windows-x64-setup.exe",
  "Retune-<version>-windows-arm64-setup.exe",
  "retune_<version>_amd64.deb",
  "retune_<version>_arm64.deb",
  "brew install --cask open-cli-collective/tap/retune",
  "winget install --exact --id OpenCLICollective.Retune",
  "sudo apt install retune",
  "http://127.0.0.1:8898/callback",
  "Do **not** register",
  "/login",
  "self-signed certificate",
  "not Apple-notarized",
  "application payloads are unsigned",
  "Open Anyway",
  "https://support.apple.com/guide/mac-help/mh40616/mac",
  "Unknown Publisher",
  "Linux Secret Service",
  "checksums.txt",
]) {
  if (!install.includes(value)) errors.push(`docs/INSTALL.md: missing contract ${value}`);
}
if (/Retune v\d+\.\d+\.\d+|Retune-\d+\.\d+\.\d+|retune_\d+\.\d+\.\d+/.test(install)) {
  errors.push("docs/INSTALL.md: release instructions must use latest-release and artifact patterns");
}

// cr withholds its approval when a changed file matches no reviewer. These are
// its rules: `*` stays within a folder, and only a leading `**/` can match none.
const reviewers = path.join(root, ".codereview/agents");
const patterns = fs.globSync("*/*/index.yaml", { cwd: reviewers }).flatMap((file) => {
  const block = fs.readFileSync(path.join(reviewers, file), "utf8").match(/^file_globs:\r?\n((?:  - .*\r?\n)+)/m);
  return [...(block?.[1] ?? "").matchAll(/- "(.+)"/g)].map((match) => match[1]);
}).map((glob) => new RegExp(`^${glob
  .replace(/[.+^${}()|[\]\\]/g, "\\$&")
  .replace(/^\*\*\/|\*\*|\*/g, (star) => ({ "**/": "(?:.*/)?", "**": ".*", "*": "[^/]*" })[star])}$`));
const tracked = execFileSync("git", ["ls-files", "-z"], { cwd: root, encoding: "utf8" }).split("\0").filter(Boolean);
for (const file of tracked) {
  if (!patterns.some((pattern) => pattern.test(file))) {
    errors.push(`${file}: no reviewer in .codereview/agents covers it, so cr cannot approve a change to it`);
  }
}

if (errors.length) {
  console.error(errors.join("\n"));
  process.exit(1);
}
console.log(`Documentation checks passed (${markdown.length} files).`);
