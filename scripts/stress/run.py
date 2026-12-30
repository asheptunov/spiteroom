"""Run the real app against the stress catalog and sample it once a second (#529).

    python scripts/stress/run.py --catalog <dir> --binary <rpe-gui> --mode smoke

<dir> comes from the `stress_catalog` example, and <binary> from a build with
`--features stress-harness`. The app gets its own APPDATA, LOCALAPPDATA and
HOME inside <dir>, so it never sees the real catalog or settings. The first run
keeps a copy of the catalog, and every later run starts from that copy.
"""

import argparse
import contextlib
import csv
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import time

import analyze
import probes

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import brand

APP_DIR = brand.get(brand.load(), "storage.app_dir")

# Seconds without a new row from the app before the run counts as hung.
HANG_SECONDS = 90
SYSTEM_COLUMNS = [
    "private_mib",
    "working_set_mib",
    "cpu_percent",
    "gpu_dedicated_mib",
    "gpu_shared_mib",
    "gpu_percent",
    "gpu_adapters",
    # The whole PC, to explain a freeze.
    "pc_gpu_dedicated_mib",
    "pc_cpu_percent",
    "pc_free_mib",
    "pc_stall_s",
    "sampled_unix_s",
]


def environment(root, args):
    env = dict(os.environ)
    local, roaming, home = root / "local", root / "roaming", root / "home"
    config = roaming / APP_DIR
    for folder in (local, roaming, home, config):
        folder.mkdir(parents=True, exist_ok=True)
    # No update check, so a run never touches the network.
    (config / "settings.json").write_text(
        json.dumps({"auto_check_updates": False}), encoding="utf-8"
    )
    env.update(
        LOCALAPPDATA=str(local),
        APPDATA=str(roaming),
        HOME=str(home),
        XDG_DATA_HOME=str(local),
        XDG_CONFIG_HOME=str(roaming),
        RPE_CONFIG_DIR=str(config),
        RPE_STRESS_ROOT=str(root),
        RPE_STRESS_SCRIPT=args.mode,
    )
    if args.gpu != "default":
        # Read by the wgpu backend, which only New UI uses.
        env["WGPU_POWER_PREF"] = args.gpu
    return env


def restore_start(database):
    """Undo the edits and imports of earlier runs, so runs can be compared."""
    start = database.with_name("stress-start.rpedb")
    if not start.exists():
        partial = start.with_suffix(".partial")
        # The backup API also copies edits still in the write-ahead log.
        with contextlib.closing(sqlite3.connect(database)) as source, contextlib.closing(
            sqlite3.connect(partial)
        ) as copy:
            source.backup(copy)
        partial.rename(start)
        return
    for suffix in ("-wal", "-shm"):
        database.with_name(database.name + suffix).unlink(missing_ok=True)
    shutil.copyfile(start, database)


def last_row(path):
    try:
        lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError:
        return None, False
    done = bool(lines) and lines[-1] == "done"
    rows = lines[:-1] if done else lines
    if len(rows) < 2:
        return None, done
    header, values = rows[0].split(","), rows[-1].split(",")
    if len(values) != len(header):
        return None, done
    return dict(zip(header, values)), done


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--catalog", required=True, type=Path)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--mode", default="smoke", choices=["smoke", "15min", "soak"])
    parser.add_argument("--ui", default="v2", choices=["classic", "v2"])
    parser.add_argument("--gpu", default="default", choices=["default", "low", "high"])
    parser.add_argument("--out", type=Path, help="results folder (default: <catalog>/results)")
    args = parser.parse_args()

    root = args.catalog.resolve()
    database = root / "local" / APP_DIR / "catalog.rpedb"
    if not database.is_file():
        sys.exit(f"no stress catalog at {database}")
    if args.ui == "classic" and args.gpu != "default":
        sys.exit("classic UI uses OpenGL; pick its adapter in the operating system settings")
    out = (args.out or root / "results" / f"{args.mode}-{args.ui}-{int(time.time())}").resolve()
    out.mkdir(parents=True, exist_ok=True)
    if probes.screen_locked():
        (out / "verdict.txt").write_text(analyze.LOCKED + "\n", encoding="utf-8")
        print(analyze.LOCKED)
        return analyze.NOT_MEASURED_EXIT
    restore_start(database)
    app_csv = root / "app.csv"
    app_csv.unlink(missing_ok=True)

    command = [str(args.binary.resolve()), str(database)]
    if args.ui == "v2":
        command.append("--v2")
    seen, last_progress, hung = None, time.monotonic(), False
    locked = False
    with open(out / "app.log", "wb") as log, open(out / "samples.csv", "w", newline="") as samples:
        process = subprocess.Popen(
            command, env=environment(root, args), stdout=log, stderr=log
        )
        print(f"started pid {process.pid}; results in {out}", flush=True)
        writer = None
        probe = probes.Probe(process.pid)
        load, stalls = probes.pc_load(), probes.Stalls().start()
        try:
            while process.poll() is None:
                time.sleep(1)
                locked = locked or probes.screen_locked() is True
                row, _ = last_row(app_csv)
                marker = None if row is None else row["elapsed_s"]
                if marker != seen:
                    seen, last_progress = marker, time.monotonic()
                elif time.monotonic() - last_progress > HANG_SECONDS:
                    hung = True
                    break
                system = probe.sample()
                if row is None or system is None:
                    continue
                if writer is None:
                    writer = csv.DictWriter(samples, list(row) + SYSTEM_COLUMNS)
                    writer.writeheader()
                pc = {**load(), "pc_stall_s": stalls.take(), "sampled_unix_s": round(time.time(), 1)}
                writer.writerow({**row, **system, **pc})
                samples.flush()
        finally:
            # Only the process started above.
            if process.poll() is None:
                process.kill()
            process.wait()
            probe.close()
            stalls.close()
    _, finished = last_row(app_csv)
    if app_csv.exists():
        # Every row the app wrote; `samples.csv` misses some when the PC is busy.
        shutil.copyfile(app_csv, out / "app.csv")
    outcome = {
        "mode": args.mode,
        "ui": args.ui,
        "gpu": args.gpu,
        "exit_code": process.returncode,
        "finished": finished,
        "hung": hung,
        "screen_locked": locked,
    }
    (out / "run.json").write_text(json.dumps(outcome, indent=2), encoding="utf-8")
    return analyze.report(out)


if __name__ == "__main__":
    sys.exit(main())
