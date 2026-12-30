"""Measure the app's memory around one AI Denoise preview, with a person at the
controls (#529). Needs a quiet, unlocked machine; takes about 15 minutes.

    python scripts/stress/denoise_memory.py --catalog <dir> --binary <rpe-gui> \
        --models <folder with the two model files>

It starts the app in isolated directories inside <dir> (from the
`stress_catalog` example), samples commit ("private") and GPU memory once a
second, and asks you to do each step. Results go to <dir>/results/denoise-*.
"""

import argparse
import csv
from pathlib import Path
import shutil
import subprocess
import sys
import threading
import time
from types import SimpleNamespace

import probes
import run

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import brand

APP_DIR = brand.get(brand.load(), "storage.app_dir")

SETTLE_SECONDS = 300
COLUMNS = ["private_mib", "working_set_mib", "gpu_dedicated_mib", "gpu_shared_mib"]
# (phase, instruction). A step without an instruction runs for SETTLE_SECONDS.
STEPS = [
    ("before", "Open DSC00121.ARW in Develop, wait for the preview, then press Enter."),
    ("preview", "Turn on AI Denoise. When the denoised preview shows, press Enter."),
    ("after preview", None),
    (
        "preview and export",
        "Open another RAW and turn on AI Denoise, then export DSC00121.ARW at once. "
        "When both have finished, press Enter.",
    ),
    ("after export", None),
]


def peaks(rows):
    """Per phase: the peak of each column, and its value at the phase's end."""
    result = {}
    for row in rows:
        phase = result.setdefault(row["phase"], {})
        for column in COLUMNS:
            if isinstance(row.get(column), (int, float)):
                peak = phase.get(column, (0, 0))[0]
                phase[column] = (max(peak, row[column]), row[column])
    return result


def wait_for_step(instruction):
    done = threading.Event()
    if instruction is None:
        print(f"Leave the app alone for {SETTLE_SECONDS // 60} minutes.", flush=True)
        threading.Timer(SETTLE_SECONDS, done.set).start()
    else:
        print(instruction, flush=True)
        threading.Thread(target=lambda: (input(), done.set()), daemon=True).start()
    return done


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--catalog", required=True, type=Path)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--models", required=True, type=Path)
    args = parser.parse_args()
    if probes.screen_locked():
        sys.exit("not measured: screen locked")

    root = args.catalog.resolve()
    database = root / "local" / APP_DIR / "catalog.rpedb"
    if not database.is_file():
        sys.exit(f"no stress catalog at {database}")
    env = run.environment(root, SimpleNamespace(mode="", gpu="default"))
    for name in ("RPE_STRESS_SCRIPT", "RPE_STRESS_ROOT"):
        del env[name]
    models = root / "local" / APP_DIR / "models"
    shutil.copytree(args.models, models, dirs_exist_ok=True)
    out = root / "results" / f"denoise-{int(time.time())}"
    out.mkdir(parents=True)

    rows = []
    with open(out / "app.log", "wb") as log:
        process = subprocess.Popen(
            [str(args.binary.resolve()), str(database), "--v2"],
            env=env,
            stdout=log,
            stderr=log,
        )
        probe = probes.Probe(process.pid)
        try:
            for phase, instruction in STEPS:
                done = wait_for_step(instruction)
                while not done.wait(1) and process.poll() is None:
                    system = probe.sample()
                    if system:
                        locked = probes.screen_locked() is True
                        rows.append(
                            {"time": time.time(), "phase": phase, "locked": locked, **system}
                        )
                if process.poll() is not None:
                    print(f"the app exited during '{phase}' with code {process.returncode}")
                    break
        finally:
            # Only the process started above.
            if process.poll() is None:
                process.kill()
            process.wait()
            probe.close()

    if rows:
        with open(out / "samples.csv", "w", newline="") as samples:
            writer = csv.DictWriter(samples, list(rows[0]))
            writer.writeheader()
            writer.writerows(rows)
    for phase, columns in peaks(rows).items():
        for column, (peak, last) in columns.items():
            print(f"{phase}: {column} peak {peak:.0f}, at end {last:.0f}")
    if any(row["locked"] for row in rows):
        print("the screen locked during the run; repeat it")
    print(f"results in {out}")


if __name__ == "__main__":
    main()