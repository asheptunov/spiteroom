#!/usr/bin/env python3
"""Measure how closely each V2 slider follows Lightroom (#704).

    python scripts/score_lightroom_cases.py render SET RENDERS --rpe target/release/rpe --case "shadows.*"
    python scripts/score_lightroom_cases.py score SET RENDERS

`render` develops the photos with the command line app and writes RENDERS/<photo>_<case>.png. `score`
prints `slider-error` for each case: the average difference between how much the slider changes the photo
in our render and in Lightroom's, in CIELAB units (CIE76). Both are compared as averages over a grid of
40 x 40 pixel blocks of the full-size photo, so noise and small shifts don't count. 0 is a match. The table has
no filenames unless --per-photo is set, so it can be posted. Needs Python 3.11+, numpy, Pillow and scipy.
"""
import argparse
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys

import numpy as np
from PIL import Image

from lightroom_cases import CASES, MASKS, PhotoSet, select
from score_lr_asks import lab

BLOCK = 40
OPTIONS = {
    "Exposure2012": "exposure", "Contrast2012": "contrast", "Highlights2012": "highlights",
    "Shadows2012": "shadows", "Whites2012": "whites", "Blacks2012": "blacks", "Dehaze": "dehaze",
    "Vibrance": "vibrance", "Saturation": "saturation", "Sharpness": "sharpen-amount",
    "SharpenRadius": "sharpen-radius", "SharpenDetail": "sharpen-detail", "SharpenEdgeMasking": "sharpen-masking",
    "LuminanceSmoothing": "luma-nr", "LuminanceNoiseReductionDetail": "luma-detail",
    "LuminanceNoiseReductionContrast": "luma-contrast", "ColorNoiseReduction": "color-nr",
    "ColorNoiseReductionDetail": "color-detail", "ColorNoiseReductionSmoothness": "color-smoothness",
}
LOCAL = {"LocalDehaze": "dehaze", "LocalHighlights2012": "highlights", "LocalShadows2012": "shadows"}
BASE = ["--color-nr", "25", "--luma-nr", "0", "--camera-tone", "true", "--preserve-profile-hue", "true",
        "--dng-lens-correction", "true"]
LINEAR = np.arange(256) / 255
LINEAR = np.where(LINEAR <= .04045, LINEAR / 12.92, ((LINEAR + .055) / 1.055) ** 2.4).astype(np.float32)


def options(case):
    """Command line options for a case, or None for settings this script doesn't compare.

    White balance and color grading are left out: nobody has checked yet that their numbers mean the
    same in both apps.
    """
    if case.curve or set(case.settings) - set(OPTIONS) or set(case.local) - set(LOCAL):
        return None
    return [f"--{OPTIONS[key]}={value}" for key, value in case.settings.items()]


def profile_folders():
    """Where Adobe apps install camera profiles and the Adobe Color look."""
    root = Path(os.environ.get("PROGRAMDATA", "C:/ProgramData")) if sys.platform == "win32" else Path(
        "/Library/Application Support")
    raw = root / "Adobe/CameraRaw"
    return raw / "CameraProfiles/Adobe Standard", raw / "Settings/Adobe/Profiles/Adobe Raw"


def add_mask(database, case):
    """The command line has no mask options. Write the mask into this throwaway catalog instead."""
    _, geometry, invert = MASKS[case.mask]
    mask = {"components": [{"geometry": geometry, "mode": "add"}], "opacity": 1., "invert": invert,
            "adjustments": {LOCAL[k]: 100. * v for k, v in case.local.items()}}
    connection = sqlite3.connect(database)
    changed = 0
    for row, text in connection.execute("select rowid, current_develop_json from develop_versions").fetchall():
        edit = json.loads(text)
        if edit.get("process_version") == "v2":
            edit["masks"] = [mask]
            connection.execute("update develop_versions set current_develop_json=? where rowid=?",
                               (json.dumps(edit), row))
            changed += 1
    connection.commit()
    connection.close()
    if not changed:
        raise RuntimeError("found no V2 edit to add the mask to")


def render_one(photo_set, args, name, photo):
    """'' when done, 'skipped' when the case can't be set, else the error."""
    out = args.renders.resolve() / f"{photo}_{name}.png"
    if out.exists():
        return ""
    case = CASES[name]
    found = options(case)
    if found is None:
        return "skipped"
    profiles, looks = profile_folders()
    profiles, looks = args.profiles or profiles, args.profiles or looks
    work = out.with_suffix("")
    shutil.rmtree(work, ignore_errors=True)
    (work / "raw").mkdir(parents=True)

    def rpe(*command):
        flags = {"creationflags": subprocess.CREATE_NO_WINDOW} if sys.platform == "win32" else {}
        done = subprocess.run([str(args.rpe.resolve()), "--catalog", str(work / "test.rpedb"), *map(str, command)],
                              capture_output=True, text=True, encoding="utf8", **flags)
        if done.returncode:
            raise RuntimeError(done.stderr.strip()[-400:])

    try:
        shutil.copy2(photo_set.raw(photo), work / "raw")
        rpe("import", work / "raw")
        rpe("develop", "set", 1, "--upgrade-v2", "--dcp", profiles / photo_set.photos[photo]["profile"],
            "--look", looks / "Adobe Color.xmp", *BASE, *found)
        if case.mask:
            add_mask(work / "test.rpedb", case)
        rpe("render", 1, "--out", out, *(["--max-dim", args.size] if args.size else []))
        return ""
    except (RuntimeError, OSError) as error:
        return str(error)
    finally:
        shutil.rmtree(work, ignore_errors=True)


def render(photo_set, args):
    jobs = select(photo_set, args.case, args.photo)
    jobs = list(dict.fromkeys([("default", photo) for _, photo in jobs] + jobs))
    args.renders.mkdir(parents=True, exist_ok=True)
    with ThreadPoolExecutor(args.jobs) as pool:
        results = list(pool.map(lambda job: render_one(photo_set, args, *job), jobs))
    skipped = sorted({name for (name, _), r in zip(jobs, results) if r == "skipped"})
    if skipped:
        print(len(skipped), "cases skipped, because this script doesn't compare them:", ", ".join(skipped))
    failures = [f"{photo} {name}: {r}" for (name, photo), r in zip(jobs, results) if r not in ("", "skipped")]
    print(*failures, sep="\n", end="\n" if failures else "", file=sys.stderr)
    return bool(failures)


def blocks(path, shape):
    """Average linear light in a grid of blocks, as CIELAB."""
    with Image.open(path) as image:
        pixels = np.asarray(image.convert("RGB"))
    rows, cols = (np.linspace(0, n, k + 1).astype(int) for n, k in zip(pixels.shape, shape))
    out = np.zeros((*shape, 3), np.float32)
    for i in range(shape[0]):
        band = LINEAR[pixels[rows[i]:rows[i + 1]]].sum(0)
        out[i] = np.add.reduceat(band, cols[:-1], 0) / ((rows[i + 1] - rows[i]) * np.diff(cols))[:, None]
    encoded = np.where(out <= .0031308, out * 12.92, 1.055 * np.maximum(out, 1e-9) ** (1 / 2.4) - .055)
    return lab(255 * encoded).reshape(-1, 3)


def slider_error(ours, ours_default, reference, reference_default):
    """Average difference of the slider's effect, the effect in Lightroom, and the lightness difference."""
    sizes = []
    for path in (ours, ours_default, reference, reference_default):
        with Image.open(path) as image:
            sizes.append(image.size)
    width, height = sizes[3]
    if any(abs(w / h - width / height) > .01 for w, h in sizes):
        raise ValueError(f"{ours}: check crop and orientation")
    # The default is always a full-size export. The other references may be smaller copies.
    shape = max(1, height // BLOCK), max(1, width // BLOCK)
    a, a0, b, b0 = (blocks(p, shape) for p in (ours, ours_default, reference, reference_default))
    off = (a - a0) - (b - b0)
    return np.linalg.norm(off, axis=1).mean(), np.linalg.norm(b - b0, axis=1).mean(), off[:, 0].mean()


def score_one(paths):
    return slider_error(*paths)


def score(photo_set, args):
    jobs, missing = [], 0
    for name, photo in select(photo_set, args.case, args.photo):
        ours = [args.renders / f"{photo}_{c}.png" for c in (name, "default")]
        if name == "default" or not ours[0].exists():
            continue
        paths = [*ours, photo_set.reference(photo, name), photo_set.reference(photo, "default")]
        if None in paths or not ours[1].exists():
            missing += 1
            continue
        jobs.append((name, photo, paths))
    if not jobs:
        raise SystemExit("no render has a matching reference")
    with ProcessPoolExecutor(args.jobs) as pool:
        results = list(pool.map(score_one, [paths for _, _, paths in jobs]))
    print("| Case | Photos | slider-error | Worst photo | Change in Lightroom | Lightness |\n|---|---|---|---|---|---|")
    for name in dict.fromkeys(job[0] for job in jobs):
        rows = np.array([r for job, r in zip(jobs, results) if job[0] == name])
        print(f"| {name} | {len(rows)} | {rows[:, 0].mean():.2f} | {rows[:, 0].max():.1f} | "
              f"{rows[:, 1].mean():.1f} | {rows[:, 2].mean():+.1f} |")
    if args.per_photo:
        print("\nPrivate, by photo:")
        for (name, photo, _), result in zip(jobs, results):
            print(f"{name:32} {photo:10} {result[0]:6.2f} {result[2]:+6.1f}")
    if missing:
        print(missing, "renders have no matching reference or default", file=sys.stderr)
    return missing > 0


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("render", "score"):
        command = commands.add_parser(name)
        command.add_argument("root", type=Path, metavar="SET")
        command.add_argument("renders", type=Path, metavar="RENDERS")
        command.add_argument("--case", default=".*", help="regular expression for whole case names")
        command.add_argument("--photo", action="append", default=[])
        command.add_argument("--jobs", type=int, default=4)
    command.add_argument("--per-photo", action="store_true", help="also list each photo; keep that private")
    command = commands.choices["render"]
    command.add_argument("--rpe", type=Path, required=True, help="the command line app to test")
    command.add_argument("--size", type=int, default=1600, help="longer side in pixels, 0 for full size")
    command.add_argument("--profiles", type=Path,
                         help="folder with the camera profiles and Adobe Color.xmp, if no Adobe app is installed")
    args = parser.parse_args()
    return (render if args.command == "render" else score)(PhotoSet(args.root), args)


if __name__ == "__main__":
    raise SystemExit(main())
