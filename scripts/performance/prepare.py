"""Build two isolated, locked production WebKit fixtures from trusted Git refs."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
BASE = "a0cc4e6bf636235fc38f40bee50588c1837f4205"


def require_noindex(directory):
    if not any(part.endswith(".noindex") for part in directory.resolve().parts):
        raise ValueError("Use a study directory in a .noindex folder to avoid Spotlight indexing")


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT)


def digest(directory):
    result = hashlib.sha256()
    for file in sorted(directory.rglob("*")):
        if file.is_file():
            result.update(file.relative_to(directory).as_posix().encode() + b"\0")
            result.update(hashlib.sha256(file.read_bytes()).digest())
    return result.hexdigest()


def build(ref, destination):
    sha = git("rev-parse", "--verify", "--end-of-options", ref + "^{commit}").decode().strip()
    with tempfile.TemporaryDirectory(dir=destination.parent) as tmp:
        archive = git("archive", sha, "apps/desktop/src", "apps/desktop/performance",
                      "apps/desktop/package.json", "apps/desktop/package-lock.json")
        subprocess.run(["tar", "-xf", "-"], cwd=tmp, input=archive, check=True)
        app = Path(tmp) / "apps/desktop"
        for config in ("lingui.config.ts", "tsconfig.json", "tsconfig.app.json", "tsconfig.node.json"):
            name = "apps/desktop/" + config
            if git("ls-tree", sha, name):
                (app / config).write_bytes(git("show", sha + ":" + name))
        subprocess.run(["npm", "ci", "--no-audit", "--no-fund", "--ignore-scripts"], cwd=app, check=True)
        (app / "study.mjs").write_text("""
import config from './performance/vite.config.mjs'
import {build} from 'vite'
await build({...config, configFile: false, build: {outDir: process.argv[2],
  rollupOptions: {input: ['performance/index.html', 'performance/importer.html']}}})
""")
        subprocess.run(["node", "study.mjs", destination], cwd=app, check=True)
        # Check that both revisions generate the same data even if IPC shapes differ.
        native = (app / "performance/native.ts").read_bytes()
        fixtures = native[native.index(b"export const tracks:"):native.index(b"export const calls:")]
        return {"commit": sha, "bundle": digest(destination),
                "fixture": hashlib.sha256(fixtures).hexdigest(),
                "lock": hashlib.sha256((app / "package-lock.json").read_bytes()).hexdigest()}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--before", default=BASE)
    parser.add_argument("--after", default="HEAD")
    args = parser.parse_args()
    directory = args.directory.resolve()
    require_noindex(directory)
    directory.mkdir(mode=0o700)
    builds = {key: build(ref, directory / key) for key, ref in
              (("before", args.before), ("after", args.after))}
    (directory / "builds.json").write_text(json.dumps(builds, indent=2) + "\n")
