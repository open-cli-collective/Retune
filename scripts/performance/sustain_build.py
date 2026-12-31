"""Build one offline release with a host-controlled idle/play/pause sequence."""
import argparse
import json
from pathlib import Path
import subprocess

from native_build import HERE, compile_app, git, instrument, require_noindex, seed, sha, digest

PROBE = HERE / "sustain.mjs"
COMMAND = (HERE / "sustain_command.rs").read_text()


def create_source(directory):
    require_noindex(directory)
    directory.mkdir(mode=0o700)
    source = directory / "src"
    source.mkdir(mode=0o700)
    return source


def finish(directory, commit, count):
    source = directory / "src"
    app = source / "apps/desktop"
    fixture = directory / "com.rianjs.retune.performance"
    seed(fixture, count)
    instrument(app, count, probe=PROBE, command=COMMAND)
    binary = directory / "study"
    compile_app(source, directory / "target", binary)
    metadata = dict(commit=commit, tracks=count, binary=sha(binary), fixture=digest(fixture),
                    audio=sha(directory / "media/silence.wav"), probe=sha(PROBE))
    (directory / "sustain.json").write_text(json.dumps(metadata, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--revision", default="HEAD")
    parser.add_argument("--tracks", type=int, choices=(4000, 50000), default=50000)
    args = parser.parse_args()
    directory = args.directory.absolute()
    commit = git("rev-parse", "--verify", "--end-of-options", args.revision + "^{commit}").decode().strip()
    source = create_source(directory)
    subprocess.run(["tar", "-xf", "-"], input=git("archive", commit), cwd=source, check=True)
    subprocess.run(["npm", "ci", "--no-audit", "--no-fund", "--ignore-scripts"],
                   cwd=source / "apps/desktop", check=True)
    finish(directory, commit, args.tracks)
