#!/usr/bin/env python3
"""Measure V2 slider response on synthetic RGGB DNGs (#487).

Python 3.11+, numpy, Pillow and scipy. From the repository root:
  python scripts/slider_probes.py render ours --rpe target/release/rpe
  python scripts/slider_probes.py score ours > dehaze.csv
  python scripts/slider_probes.py adobe refs
  python scripts/slider_probes.py score ours --reference refs > errors.csv

Default is global Dehaze on every chart. Use --case '.*' on each command
for all paired cases, or --case 'mask-.*' for masks. 'list --case .*' also
lists single-engine cases. Add --include-unpaired to render and score for
masked Vibrance and grading, or to adobe for Adobe-only settings. To score
the latter alone, use score refs --include-unpaired --engine adobe.
Use a fresh directory per render run. Copy the refs folder across machines.
Adobe requires Photoshop with Camera Raw on Windows or macOS. Both engines
write native-size sRGB PNG. Each slider is compared to its own control in
each engine. These DNGs use a synthetic sensor, without a camera
profile from the private corpus. Validate proposed changes on real RAWs too.
"""
import argparse
import csv
import json
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory

import numpy as np
from PIL import Image

from slider_charts import CHARTS, write_dng
from slider_metrics import FIELDS, measure
from slider_settings import CASES, LOCAL_ONLY, baseline, configure, supported


def cases(pattern, mode="paired"):
    selected = [name for name in CASES if name != "default" and re.fullmatch(pattern, name)
                and (mode == "list" or (mode == "adobe" and name not in LOCAL_ONLY)
                     or (supported(name) and (mode == "render" or name not in LOCAL_ONLY)))]
    if not selected:
        raise ValueError("no matching cases (see list --case '.*' for support)")
    return selected


def with_controls(names):
    return list(dict.fromkeys([baseline(name) for name in names] + names))


def render(rpe, source, out, names):
    """One throwaway catalog per chart. Always start from the untouched V2 edit."""
    database = source.parent / "chart.rpedb"

    def run(*args):
        subprocess.run([rpe, "--catalog", database, *args], stdout=subprocess.DEVNULL, check=True)

    run("import", source.parent)
    run("develop", "set", "1", "--upgrade-v2", "--sharpen-amount", "40", "--color-nr", "25", "--luma-nr", "0")
    db = sqlite3.connect(database)
    try:
        (row, original), = [(key, data) for key, data in db.execute(
            "SELECT rowid, current_develop_json FROM develop_versions")
            if json.loads(data)["process_version"] == "v2"]
        for name in names:
            edit = json.loads(original)
            configure(edit, name)
            with db:
                db.execute("UPDATE develop_versions SET current_develop_json=? WHERE rowid=?",
                           (json.dumps(edit, allow_nan=False), row))
            run("render", "1", "--out", out / f"{name}.png")
    finally:
        db.close()


def read(folder, name, size):
    path = folder / f"{name}.png"
    with Image.open(path) as im:
        if im.mode == "RGBA" and im.getextrema()[3] == (255, 255):
            im = im.convert("RGB")
        if im.size != size or im.mode != "RGB":
            raise ValueError(f"{path}: expected RGB {size}, got {im.mode} {im.size}")
        return np.asarray(im)


STRONG_EDITS = {"exposure+2", "exposure-2", "dehaze-100", "dehaze+100"}


def check_response(chart, root, name, before, after):
    """A strong global edit on these charts should never be an exact no-op."""
    if chart in ("sky", "gray", "ramp") and name in STRONG_EDITS:
        if np.array_equal(before, after):
            raise ValueError(f"{root}/{chart}/{name} unchanged from default. Check that settings were applied.")


def score(out, reference, charts, names, stream):
    writer = csv.DictWriter(stream, ["chart", "case", "control", *FIELDS])
    writer.writeheader()
    for chart in charts:
        size = CHARTS[chart]().shape[1::-1]
        for name in names:
            control = baseline(name)
            pair = [control, name]
            images = []
            for root in (out, reference):
                if root:
                    before, after = [read(root / chart, key, size) for key in pair]
                    check_response(chart, root, name, before, after)
                    images.extend((before, after))
            for row in measure(chart, *images):
                writer.writerow(dict(chart=chart, case=name, control=control, **row))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    for command in ("list", "render", "adobe", "score"):
        sub = commands.add_parser(command)
        sub.add_argument("--case", default=".*" if command == "list" else "dehaze[+-][0-9]+",
                         help="regular expression for whole case names")
        if command != "list":
            sub.add_argument("folder", type=Path)
            sub.add_argument("--chart", action="append", choices=CHARTS)
            sub.add_argument("--include-unpaired", action="store_true")
        if command == "render":
            sub.add_argument("--rpe", type=Path, required=True)
        if command == "adobe":
            sub.add_argument("--photoshop", help="application name (macOS) or ProgID (Windows)")
        if command == "score":
            sub.add_argument("--reference", type=Path)
            sub.add_argument("--engine", choices=("render", "adobe"), default="render",
                             help="which unpaired cases to score")
    args = parser.parse_args()
    try:
        mode = "paired"
        if args.command == "list":
            mode = "list"
        elif args.include_unpaired:
            if args.command == "score" and args.reference:
                parser.error("single-engine cases have no paired reference")
            mode = args.engine if args.command == "score" else args.command
        names = cases(args.case, mode)
    except (ValueError, re.error) as exc:
        parser.error(str(exc))
    if args.command == "list":
        for name in names:
            status = "paired" if supported(name) else "Adobe-only"
            print(name, baseline(name), "Spiteroom-only" if name in LOCAL_ONLY else status, sep="\t")
        return
    charts = list(dict.fromkeys(args.chart or CHARTS))
    if args.command == "score":
        score(args.folder, args.reference, charts, names, sys.stdout)
        return
    names = with_controls(names)
    root = args.folder.resolve()
    root.mkdir(parents=True, exist_ok=False)
    for chart in charts:
        print(f"{chart} — {len(names)} renders", flush=True)
        out = root / chart
        out.mkdir()
        with TemporaryDirectory() as temp:
            source = Path(temp) / f"{chart}.dng"
            write_dng(source, CHARTS[chart]())
            if args.command == "render":
                render(args.rpe.resolve(), source, out, names)
            else:
                from slider_adobe import adobe
                adobe(source, out, names, args.photoshop)
                size = CHARTS[chart]().shape[1::-1]
                for name in STRONG_EDITS.intersection(names):
                    check_response(chart, root, name, read(out, "default", size), read(out, name, size))


if __name__ == "__main__":
    main()
