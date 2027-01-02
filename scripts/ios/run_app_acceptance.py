#!/usr/bin/env python3
"""Exercise the running iPad app with a fresh simulator and generated originals."""
from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import sqlite3
import subprocess
import uuid

from check_parity import ROOT
from run_parity import capture

BUNDLE = "dev.spiteroom.ios.acceptance.synthetic"
MODEL = "com.apple.CoreSimulator.SimDeviceType.iPad-A16"
COAST = "Synthetic Coast.dng"
HILLS = "Synthetic Hills.dng"


def editor_change(name):
    return (f"editor-before-{name}", f"editor-after-{name}", name)


def metadata_change(name):
    return (*editor_change(name), f"filter-{name}", f"unfiltered-{name}")


PHASES = {
    "META-01": {
        "testRatings": (
            ("initial-grid", *(item for star in range(1, 6) for item in editor_change(f"grid-{star}"))),
            (5, 0, "none"),
        ),
        "testReopenAndClear": (
            ("reopened-grid", *editor_change("cleared-grid"), "reopened-cleared-grid", "reopened-cleared-editor"),
            (0, 0, "none"),
        ),
    },
    "META-02": {
        "testFlags": (
            ("initial-flag-grid", *metadata_change("picked-grid"), *metadata_change("rejected-grid")),
            (0, -1, "none"),
        ),
        "testReopenFlags": (
            ("reopened-rejected-grid", *metadata_change("cleared-flag-grid"),
             "reopened-cleared-flag-grid", "reopened-cleared-flag-editor"),
            (0, 0, "none"),
        ),
    },
    "META-03": {
        "testLabels": (
            (*editor_change("label-rating-grid"),
             *(item for label in ("red", "yellow", "green", "blue", "purple")
               for item in metadata_change(f"grid-{label}"))),
            (4, 0, "purple"),
        ),
        "testReopenLabels": (
            ("reopened-purple-grid", *metadata_change("cleared-label-grid"),
             "reopened-cleared-label-grid", "reopened-cleared-label-editor"),
            (4, 0, "none"),
        ),
    },
}


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()


def checkpoints(log, expected):
    records = [json.loads(line.split("ACCEPTANCE ", 1)[1]) for line in log.splitlines()
               if "ACCEPTANCE {" in line]
    names = [record["checkpoint"] for record in records]
    if not expected or tuple(names) != expected or any(not record.get("text") for record in records):
        raise ValueError(f"Missing, repeated, or unexpected checkpoints: expected {expected}, got {names}")
    return records


def catalog_snapshot(path, expected):
    # Keep the live app the sole writer; SQLite reads also see committed WAL rows.
    with sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True) as connection:
        rows = connection.execute(
            "SELECT id, filename, content_hash, rating, flag, label FROM assets ORDER BY filename"
        ).fetchall()
    if [(row[1], row[3], row[4], row[5]) for row in rows] != [
        (COAST, *expected), (HILLS, 3, 0, "none")
    ]:
        raise ValueError(f"Unexpected stored catalog state: {rows}")
    return [{"id": row[0], "filename": row[1], "sha256": row[2], "rating": row[3],
             "flag": row[4], "label": row[5]} for row in rows]


class Runner:
    def __init__(self, output, timeout, capabilities=None):
        self.output = output
        self.timeout = timeout
        self.env = dict(os.environ, CARGO_TERM_COLOR="never")
        self.name = f"Spiteroom Acceptance Synthetic {uuid.uuid4()}"
        self.udid = None
        self.capabilities = tuple(capabilities or PHASES)
        self.report = {"revision": git("rev-parse", "HEAD"), "dirty": False,
                       "host": platform.platform(), "started_at": datetime.now(timezone.utc).isoformat(),
                       "capabilities": self.capabilities, "commands": [], "phases": {}, "status": "failed"}

    def run(self, args, name):
        print(f"Running {name}", flush=True)
        path = self.output / f"{name}.log"
        code = capture(args, path, self.timeout, self.env)
        self.report["commands"].append({"command": args, "log": path.name, "returncode": code})
        if code:
            raise RuntimeError(f"{name} failed; see {path.name}")
        return path.read_text(errors="replace").strip()

    def sim(self, action, *args):
        if self.udid is None:
            raise RuntimeError("No owned simulator")
        return ["xcrun", "simctl", action, self.udid, *map(str, args)]

    def confirm_owner(self, stage):
        devices = json.loads(self.run(["xcrun", "simctl", "list", "devices", "-j"], stage))
        entries = [(runtime, device) for runtime, group in devices["devices"].items() for device in group
                   if device["udid"] == self.udid]
        if len(entries) != 1 or entries[0][1]["name"] != self.name:
            raise ValueError("Simulator ownership check failed")
        runtime, device = entries[0]
        if device["deviceTypeIdentifier"] != MODEL:
            raise ValueError("Unexpected simulator model")
        return runtime, device

    def create_device(self):
        runtimes = json.loads(self.run(["xcrun", "simctl", "list", "runtimes", "-j"], "runtimes"))
        available = [runtime for runtime in runtimes["runtimes"]
                     if runtime["isAvailable"] and runtime["identifier"].startswith("com.apple.CoreSimulator.SimRuntime.iOS-")]
        runtime = max(available, key=lambda item: tuple(map(int, item["version"].split("."))))
        self.udid = str(uuid.UUID(self.run(["xcrun", "simctl", "create", self.name, MODEL,
                                          runtime["identifier"]], "create-simulator"))).upper()
        actual_runtime, device = self.confirm_owner("verify-created-simulator")
        if actual_runtime != runtime["identifier"] or device["state"] != "Shutdown":
            raise ValueError("New simulator did not have the expected runtime and fresh shutdown state")
        self.report["simulator"] = {"udid": self.udid, "name": self.name, "model": MODEL,
                                    "os": runtime["version"], "runtime": actual_runtime}
        self.run(self.sim("boot"), "boot")
        self.run(self.sim("bootstatus", "-b"), "bootstatus")

    def build_app(self):
        derived = self.output / "app-build"
        self.run(["xcodebuild", "-project", "ios/app/Spiteroom.xcodeproj", "-scheme", "Spiteroom",
                  "-configuration", "Debug", "-destination", "generic/platform=iOS Simulator",
                  "-derivedDataPath", str(derived), f"PRODUCT_BUNDLE_IDENTIFIER={BUNDLE}",
                  "CODE_SIGNING_ALLOWED=NO", "SPITEROOM_DEBUG_FIXTURE=NO", "build"], "build-app")
        app = derived / "Build/Products/Debug-iphonesimulator/Spiteroom.app"
        with (app / "Info.plist").open("rb") as stream:
            info = plistlib.load(stream)
        if info["CFBundleIdentifier"] != BUNDLE or info["CFBundleSupportedPlatforms"] != ["iPhoneSimulator"]:
            raise ValueError("Unexpected build identity or platform")
        if (app / "DSC00121.ARW").exists():
            raise ValueError("Synthetic app must have no bundled sample")
        return app

    def seed(self, app):
        self.run(self.sim("install", app), "install-app")
        container = Path(self.run(self.sim("get_app_container", BUNDLE, "data"), "container")).resolve()
        # Validate the container before creating any files; never accept a user-provided path.
        expected = Path.home() / "Library/Developer/CoreSimulator/Devices" / self.udid / "data/Containers/Data/Application"
        if container.parent != expected.resolve():
            raise ValueError("App data container is outside the owned simulator")
        parent = container / "Library/Application Support"
        parent.mkdir(parents=True, exist_ok=True)
        fixture = parent / "DebugCatalog"
        self.run(["cargo", "run", "--locked", "--release", "--manifest-path", "ios/rust/Cargo.toml",
                  "--example", "acceptance_fixture", "--", str(fixture)], "seed-synthetic-fixture")
        self.report["fixture"] = {str(path.relative_to(fixture)): hashlib.sha256(path.read_bytes()).hexdigest()
                                  for path in sorted((fixture / "Originals").rglob("*.dng"))}
        if len(self.report["fixture"]) != 2:
            raise ValueError("Expected exactly two generated DNGs")
        return fixture / "Library.rpedb"

    def phase(self, name, database, expected, state):
        result = self.output / f"{name}.xcresult"
        log = self.run(["xcodebuild", "-project", "ios/acceptance/Acceptance.xcodeproj", "-scheme", "Acceptance",
                        "-destination", f"id={self.udid}", "-derivedDataPath", str(self.output / "test-build"),
                        "-parallel-testing-enabled", "NO", "-resultBundlePath", str(result),
                        "CODE_SIGNING_ALLOWED=NO", "ONLY_ACTIVE_ARCH=YES", f"-only-testing:Acceptance/Acceptance/{name}",
                        "test"], name)
        records = checkpoints(log, expected)
        attachments = self.output / f"{name}-attachments"
        self.run(["xcrun", "xcresulttool", "export", "attachments", "--path", str(result),
                  "--output-path", str(attachments)], f"{name}-attachments")
        manifest = json.loads((attachments / "manifest.json").read_text())
        images = [item for test in manifest for item in test["attachments"] if item["exportedFileName"].endswith(".png")]
        if not all(any(item["suggestedHumanReadableName"].startswith(record["checkpoint"] + "_")
                       and item["deviceId"] == self.udid and not item["isAssociatedWithFailure"]
                       and (attachments / item["exportedFileName"]).is_file() for item in images) for record in records):
            raise ValueError(f"Missing screenshot attachments for {name}")
        self.report["phases"][name] = {"checkpoints": records, "attachments": attachments.name,
                                      "catalog": catalog_snapshot(database, state)}

    def execute(self):
        try:
            app = self.build_app()
            self.create_device()
            database = self.seed(app)
            self.report["initial_catalog"] = catalog_snapshot(database, (0, 0, "none"))
            if sorted(self.report["fixture"].values()) != sorted(row["sha256"] for row in self.report["initial_catalog"]):
                raise ValueError("Generated original hashes do not match catalog identities")
            for capability in self.capabilities:
                for name, (expected, state) in PHASES[capability].items():
                    self.phase(name, database, expected, state)
            identity = lambda rows: [(row["id"], row["sha256"]) for row in rows]
            if any(identity(phase["catalog"]) != identity(self.report["initial_catalog"])
                   for phase in self.report["phases"].values()):
                raise ValueError("Catalog photo identities changed")
            originals = database.parent / "Originals"
            if {str(path.relative_to(database.parent)): hashlib.sha256(path.read_bytes()).hexdigest()
                    for path in originals.rglob("*.dng")} != self.report["fixture"]:
                raise ValueError("Synthetic originals changed during acceptance")
        finally:
            if self.udid is not None:
                _, device = self.confirm_owner("verify-cleanup-simulator")
                if device["state"] == "Booted":
                    self.run(self.sim("shutdown"), "shutdown-simulator")
                self.run(self.sim("delete"), "delete-simulator")
        self.report["status"] = "passed"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="New evidence directory outside the checkout")
    parser.add_argument("--capability", choices=PHASES, help="Run one metadata workflow (default: all in order)")
    parser.add_argument("--timeout", type=int, default=1800, help="Per-command timeout in seconds")
    args = parser.parse_args()
    if platform.system() != "Darwin" or platform.machine() != "arm64":
        parser.error("Running-app acceptance requires Apple silicon with full Xcode")
    if args.timeout < 1 or git("status", "--porcelain"):
        parser.error("Choose a positive timeout and commit source changes before collecting evidence")
    output = args.output.resolve()
    if output.is_relative_to(ROOT):
        parser.error("Choose an output directory outside the source checkout")
    output.mkdir(parents=True, exist_ok=False)
    runner = Runner(output, args.timeout, [args.capability] if args.capability else None)
    try:
        runner.execute()
    except (OSError, RuntimeError, ValueError, KeyError, IndexError, sqlite3.Error, KeyboardInterrupt) as error:
        runner.report.update(status="failed", reason=str(error))
    finally:
        changed = bool(git("status", "--porcelain")) or git("rev-parse", "HEAD") != runner.report["revision"]
        runner.report["source_changed_during_run"] = changed
        if changed:
            runner.report.update(status="failed", reason="Source changed during evidence collection")
        (output / "report.json").write_text(json.dumps(runner.report, indent=2) + "\n")
        print(output / "report.json")
    return int(runner.report["status"] != "passed")


if __name__ == "__main__":
    raise SystemExit(main())
