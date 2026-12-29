"""Prepare instrumented desktop binaries in disposable Git archives."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

from prepare import BASE, ROOT, git, digest, require_noindex

HERE = Path(__file__).resolve().parent
PROBE = HERE / "native.mjs"
COMMAND = """
#[tauri::command]
fn study_record(value: serde_json::Value) -> bool {
    println!("RETUNE_STUDY {}", value);
    std::env::var_os("RETUNE_STUDY_TIMED").is_some()
}
"""


def replace(path, old, new):
    text = path.read_text()
    if text.count(old) != 1:
        raise ValueError(f"Unsupported source in {path}: {old}")
    path.write_text(text.replace(old, new))


def offline(app):
    # A matching local identity is required to read a persisted review session.
    api = app / "src-tauri/src/lastfm/api.rs"
    if not api.exists():
        api = app.parents[1] / "crates/retune-app/src/lastfm/connection/api.rs"
    replace(api, "https://ws.audioscrobbler.com/2.0/", "fixture://offline")


def probe_source(count, probe=PROBE):
    template = probe.read_text()
    marker = "const librarySize = 4000"
    if template.count(marker) != 1 or count not in (4000, 50000):
        raise ValueError("Unsupported native workload")
    return template.replace(marker, f"const librarySize = {count}").encode()


def instrument(app, count, *, probe=PROBE, command=COMMAND):
    offline(app)
    tauri = app / "src-tauri"
    config = tauri / "tauri.conf.json"
    options = json.loads(config.read_text())
    options.update(identifier="com.rianjs.retune.performance.study", productName="Retune Study")
    config.write_text(json.dumps(options))
    for label in ("default", "lastfm-importer"):
        file = tauri / "capabilities" / (label + ".json")
        capability = json.loads(file.read_text())
        capability["permissions"].append("allow-study-record")
        file.write_text(json.dumps(capability))
    replace(tauri / "build.rs", "const APP_COMMANDS: &[&str] = &[",
            'const APP_COMMANDS: &[&str] = &["study_record",')
    lib = tauri / "src/lib.rs"
    replace(lib, "tauri::generate_handler![", "tauri::generate_handler![study_record,")
    with lib.open("a") as stream:
        stream.write(command)
    # The original build predates RETUNE_DATA_DIR. Both must use the same isolated path.
    if "app.path().app_data_dir()?" in lib.read_text():
        replace(lib, "app.path().app_data_dir()?",
                'std::path::PathBuf::from(std::env::var_os("RETUNE_DATA_DIR").unwrap())')
    elif "data_folder(&context.config().identifier)" not in lib.read_text():
        raise ValueError("Unrecognized data directory selection")
    (app / "performance/native-probe.js").write_bytes(probe_source(count, probe))


def compile_app(source, target, binary):
    app = source / "apps/desktop"
    env = dict(os.environ, TAURI_ENV_PLATFORM="macos", CARGO_TARGET_DIR=str(target))
    for key in list(env):
        if key.startswith("RETUNE_") or key == "TAURI_CONFIG":
            del env[key]
    env.update(RETUNE_LASTFM_API_KEY="study", RETUNE_LASTFM_SHARED_SECRET="offline")
    subprocess.run(["node_modules/.bin/vite", "build", "--config", "performance/native.vite.config.mjs"],
                   cwd=app, env=env, check=True)
    subprocess.run(["cargo", "build", "--locked", "--release", "-p", "retune-desktop",
                    "--features", "tauri/custom-protocol,dev-token-store"], cwd=source, env=env, check=True)
    shutil.copy2(target / "release/retune-desktop", binary)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def prepare(directory, refs, count):
    require_noindex(directory)
    directory.mkdir(mode=0o700)
    seed(directory / "com.rianjs.retune.performance", count)
    commits = {}
    for arm, ref in refs.items():
        commit = git("rev-parse", "--verify", "--end-of-options", ref + "^{commit}").decode().strip()
        source = directory / arm
        source.mkdir()
        subprocess.run(["tar", "-xf", "-"], input=git("archive", commit), cwd=source, check=True)
        app = source / "apps/desktop"
        instrument(app, count)
        subprocess.run(["npm", "ci", "--no-audit", "--no-fund", "--ignore-scripts"], cwd=app, check=True)
        binary = directory / (arm + ".bin")
        compile_app(source, directory / "target", binary)
        commits[arm] = commit
    manifest(directory, commits, count)


def manifest(directory, commits, count):
    builds = {}
    for arm, commit in commits.items():
        source = directory / arm
        app = source / "apps/desktop"
        binary = directory / (arm + ".bin")
        if (app / "performance/native-probe.js").read_bytes() != probe_source(count):
            raise ValueError("Probe mismatch")
        builds[arm] = dict(commit=commit, binary=sha(binary), lock=sha(source / "Cargo.lock"),
                           npm=sha(app / "package-lock.json"))
    metadata = dict(builds=builds, fixture=digest(directory / "com.rianjs.retune.performance"),
                    audio=sha(directory / "media/silence.wav"), tracks=count,
                    probe=hashlib.sha256(probe_source(count)).hexdigest(),
                    rust=subprocess.check_output(["rustc", "-V"], text=True).strip())
    (directory / "native.json").write_text(json.dumps(metadata, indent=2) + "\n")


def review_queue(count):
    batches, rows = [], []
    for page in range(1, count + 1):
        key = f"source-{page}"
        source = dict(artist=f"Artist {page % 200}", album=f"Batch {page}", track=f"Title {page}",
                      playCount=20, earliest=1700000000, latest=1700000000 + page)
        rows.append(dict(stableId=key, variants=[source], **source))
        batches.append(dict(page=page, sourceIds=[key], collectionShaped=False,
                            representativeArtist=source["artist"], representativeAlbum=source["album"],
                            albumLabels=[source["album"]]))
    return dict(version=2, lastfmUsername="study", historyTo=1700010000,
                cacheId=b"study".hex() + "-1700010000", nextPage=2, totalPages=1,
                downloadedPages=1, totalScrobbles=count*20, includedScrobbles=count*20,
                skippedNowPlaying=0, skippedUndated=0, phase="review", batches=batches, rows=rows,
                defaults=dict(importContent=True, includeHistoricalPlayCounts=True, wholeAlbum=False),
                matches={row["stableId"]: dict(sourceId=row["stableId"], searchTerm=row["track"],
                                               candidates=[], trackMatches={}) for row in rows},
                decisions={}, pageOptions={}, countModes={}, searchTerms=False)


def seed(fixture, count):
    require_noindex(fixture)
    subprocess.run([sys.executable, ROOT / "apps/desktop/performance/native_fixture.py",
                    "--count", str(count), "--data-dir", fixture, "--media-dir", fixture.parent / "media"], check=True)
    file = fixture / "library.json"
    library = json.loads(file.read_text())
    for index, track in enumerate(library["library"]["tracks"]):
        track["play_count"] = count - index
    file.write_text(json.dumps(library))
    playlists = fixture / "playlists.json"
    data = json.loads(playlists.read_text())
    playlist = data["playlists"][0]
    playlist["tracks"] = playlist["tracks"][:4000] + playlist["tracks"][:100]
    playlist["track_count"] = len(playlist["tracks"])
    playlists.write_text(json.dumps(data))
    (fixture / "dev-lastfm-session.json").write_text(json.dumps(dict(username="study", key="fixture-only")))
    (fixture / "lastfm-import.json").write_text(json.dumps(review_queue(8000)))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--before", default=BASE)
    parser.add_argument("--after", default="3e2692a7")
    parser.add_argument("--tracks", type=int, choices=(4000, 50000), default=4000)
    args = parser.parse_args()
    prepare(args.directory.resolve(), dict(before=args.before, after=args.after), args.tracks)
