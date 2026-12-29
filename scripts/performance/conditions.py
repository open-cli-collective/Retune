"""Fail closed for controlled runs on a macOS Mac Relay host."""
import json
import platform
import subprocess
import sys
import time
from pathlib import Path

STATUS = Path.home() / "Library/Application Support/Mac Relay/status"
BUILDERS = {"cargo", "rustc", "swift-frontend", "xcodebuild", "clang", "clang++",
            "ninja", "Runner.Worker", "Runner.Listener"}


class UnsafeRun(RuntimeError):
    pass


def output(*args):
    try:
        return subprocess.check_output(args, timeout=10, text=True, stderr=subprocess.PIPE)
    except (OSError, subprocess.SubprocessError) as exc:
        raise UnsafeRun(f"Cannot check {args[0]}") from exc


def local():
    if platform.system() != "Darwin":
        raise UnsafeRun("Only the macOS power and runner checks are implemented")
    if "Now drawing from 'AC Power'" not in output("pmset", "-g", "batt"):
        raise UnsafeRun("AC power unconfirmed")
    try:
        status = STATUS.read_text().strip()
        age = time.time() - STATUS.stat().st_mtime
    except OSError as exc:
        raise UnsafeRun("Mac Relay status unavailable") from exc
    paused = status == "Paused"
    if not paused and (not status.startswith("Ready ·") or not 0 <= age <= 30):
        raise UnsafeRun("Mac Relay busy, offline or stale")
    active = set()
    background = 0.0
    for line in output("ps", "-axo", "pcpu=,comm=").splitlines():
        try:
            cpu, command = line.split(maxsplit=1)
            percent = float(cpu)
        except ValueError as error:
            raise UnsafeRun("Cannot read process usage") from error
        name = Path(command).name
        if name in BUILDERS:
            active.add(name)
        if name in ("com.apple.Virtualization.VirtualMachine", "mds", "mds_stores", "mdworker_shared"):
            background += percent
    if background >= 75:
        raise UnsafeRun(f"VM and Spotlight CPU busy ({background:.1f}% of one core)")
    if active:
        raise UnsafeRun("Background work detected: " + ", ".join(sorted(active)))
    if paused:
        return {"power": "AC", "relay": "paused"}
    return {"power": "AC", "relay": "ready", "heartbeatAgeSeconds": round(age, 2)}


def check():
    state = local()
    try:
        inventory = json.loads(output("tart", "list", "--format", "json"))
        if not isinstance(inventory, list) or not inventory:
            raise UnsafeRun("Cannot confirm VM inventory")
        names = []
        for vm in inventory:
            if vm["Source"] != "local" or not vm["Name"].startswith("mac-relay-"):
                continue
            if not isinstance(vm["Running"], bool):
                raise UnsafeRun("Unknown relay VM state")
            if vm["Running"]:
                names.append(vm["Name"])
    except (ValueError, TypeError, KeyError, AttributeError) as exc:
        raise UnsafeRun("Invalid Tart inventory") from exc
    if state["relay"] == "paused":
        if names or local()["relay"] != "paused":
            raise UnsafeRun("Mac Relay has not fully stopped")
        return dict(state, runner=None, checkedAt=time.time())
    if len(names) != 1:
        raise UnsafeRun("Expected one running local Mac Relay VM")
    try:
        data = json.loads(output("gh", "api", "orgs/open-cli-collective/actions/runners?per_page=100"))
        runners = [r for r in data["runners"] if r["name"] == names[0]]
        if len(runners) != 1 or runners[0]["status"] != "online" or runners[0]["busy"] is not False:
            raise UnsafeRun("GitHub cannot confirm that the local runner is idle")
    except (ValueError, TypeError, KeyError) as exc:
        raise UnsafeRun("Malformed GitHub runner status") from exc
    state = local()
    if state["relay"] != "ready":
        raise UnsafeRun("Mac Relay changed state")
    return dict(state, runner=names[0], checkedAt=time.time())


class Guard:
    """Check at both boundaries, periodically during work and after long sleeps."""

    def __init__(self):
        self.first = check()
        self.previous = time.time()
        self.remote = self.previous
        self.checks = 1

    def verify(self, *, boundary=False):
        now = time.time()
        if not 0 <= now - self.previous <= 20:
            raise UnsafeRun("Monitoring gap or clock adjustment")
        if boundary or now - self.remote >= 30:
            state = check()
            if state["runner"] != self.first["runner"]:
                raise UnsafeRun("Runner VM changed during the run")
            self.remote = now
        else:
            state = local()
            if state["relay"] != self.first["relay"]:
                raise UnsafeRun("Mac Relay changed state")
        self.previous = now
        self.checks += 1
        return state


if __name__ == "__main__":
    try:
        print(json.dumps(check()))
    except UnsafeRun as error:
        sys.exit(str(error))
