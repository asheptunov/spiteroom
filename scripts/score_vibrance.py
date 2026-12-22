"""Measure signed Vibrance or Saturation changes from each renderer's own default."""
import argparse
from collections import defaultdict
import csv
import math
from pathlib import Path
from statistics import mean

import numpy as np

from lightroom_corpus import read_manifest
from score_camera_looks import categories, CODES, GROUPS, lab
from score_scene_tone import pairs
from tone_registration import mapped_strip, overlap, selected_dngs, stage, Unsupported

CASES = ("vibrance-50", "vibrance+50")
SLIDER_CASES = {"vibrance": CASES, "saturation": ("saturation-50", "saturation+50")}


def response(rgb, base, before):
    light, a, b, c = lab(rgb)
    l0, a0, b0, c0 = before
    # Ignore hue angles near neutral. Signed shortest rotation, in degrees.
    angle = np.arctan2(a0 * b - b0 * a, a0 * a + b0 * b)
    # Detect a new clipped channel even if another channel was clipped before.
    hit = ((rgb == 0) | (rgb == 255)) & (base > 0) & (base < 255)
    return light - l0, c - c0, angle, (c >= 8) & (c0 >= 8), hit.any(axis=2)


def compare(lr0, out0, lr, out):
    """Group on reference defaults only so slider motion cannot change group membership."""
    x, y, w, h = overlap(lr0.size, out0)
    coverage = w * h / max(math.prod(lr0.size), math.prod(out0.size))
    if coverage < .9:
        raise Unsupported("less than 90% native overlap")
    sums = defaultdict(lambda: np.zeros(len(CODES)))
    rows = max(1, min(256, 256_000 // w))
    for top in range(y, y + h, rows):
        box = x, top, w, min(y + h - top, rows)
        base = lr0.strip(*box)
        baseline = lab(base)
        groups = categories(baseline)

        def add(name, values=None):
            weights = values.ravel() if values is not None else None
            sums[name] += np.bincount(groups, weights=weights, minlength=len(CODES))

        add("pixels")
        a = response(lr.strip(*box), base, baseline)
        original, edit = mapped_strip(lr0.size, out0.alignment, box, out0, out)
        b = response(edit, original, lab(original))
        for name, (dl, dc, _, _, clipped) in (("lr", a), ("engine", b)):
            add(name + "_dL", dl)
            add(name + "_dC", dc)
            add(name + "_new_clip_pct", 100 * clipped)
        add("lightness_rms", (b[0] - a[0]) ** 2)
        add("chroma_rms", (b[1] - a[1]) ** 2)
        # Wrap the difference too, including crossings at +/-180 degrees.
        diff = b[2] - a[2]
        error = np.abs(np.degrees(np.arctan2(np.sin(diff), np.cos(diff))))
        valid = a[3] & b[3]
        add("hue_pixels", valid)
        add("hue_mae_deg", error * valid)

    for name, mask in GROUPS.items():
        stats = {k: v[mask].sum() for k, v in sums.items()}
        n = int(stats.pop("pixels"))
        hue = int(stats.pop("hue_pixels"))
        angle = stats.pop("hue_mae_deg")
        row = dict(group=name, pixels=n, hue_pixels=hue, overlap_pct=100 * coverage,
                   hue_mae_deg=angle / hue if hue else None)
        for key, total in stats.items():
            if not n:
                row[key] = None
            elif key.endswith("_rms"):
                row[key] = math.sqrt(total / n)
            else:
                row[key] = total / n
        yield row


def measure(root, engine, split, ids=None, *, slider="vibrance", amount=50, dng_geometry=False):
    if slider not in SLIDER_CASES:
        raise ValueError("choose vibrance or saturation")
    if slider == "saturation" and amount != 50:
        raise ValueError("use --amount 50 for saturation")
    if amount not in (50, 100):
        raise ValueError("use --amount 50 or 100 for vibrance")
    cases = SLIDER_CASES[slider] if amount == 50 else ("vibrance-100", "vibrance+100")
    records = read_manifest(root / "manifest.csv")
    available = {key for key, data in records.items() if data["split"] == split}
    selected = set(ids or available)
    if not selected or not selected <= available:
        raise ValueError("select at least one ID, all from the requested split")
    if engine.resolve() == (root / "Exports").resolve():
        raise ValueError("engine and Lightroom directories must differ")
    originals = selected_dngs(root, selected) if dng_geometry else {}
    for key, paths in pairs(root, engine, selected, cases, set(records)):
        with stage(paths["default"][0]) as lr0, \
                stage(paths["default"][1], lr0, dng=originals.get(key)) as out0:
            for case in cases:
                with stage(paths[case][0], lr0, same_source=True) as lr, \
                        stage(paths[case][1], out0, same_source=True) as out:
                    for row in compare(lr0, out0, lr, out):
                        if "landmark_retry" in out0.alignment:
                            row["landmark_retry"] = out0.alignment["landmark_retry"]
                        yield dict(id=key, camera=records[key]["camera"], split=split,
                                   case=case, **row)


def report(rows):
    groups = defaultdict(list)
    for row in rows:
        groups[row["split"], row["camera"], row["case"], row["group"]].append(row)
    fields = ("lr_dL", "engine_dL", "lightness_rms", "lr_dC", "engine_dC", "chroma_rms",
              "lr_new_clip_pct", "engine_new_clip_pct", "hue_mae_deg")
    print("split camera case group photos/total hue_photos", *fields)
    for key, photos in sorted(groups.items()):
        cells = []
        for field in fields:
            values = [p[field] for p in photos if p[field] is not None]
            cells.append(f"{mean(values):.3f}" if values else "n/a")
        count = sum(bool(p["pixels"]) for p in photos)
        hue_count = sum(bool(p["hue_pixels"]) for p in photos)
        print(*key, f"{count}/{len(photos)}", hue_count, *cells)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--engine", type=Path, required=True)
    parser.add_argument("--slider", choices=tuple(SLIDER_CASES), default="vibrance",
                        help="score both signs of one slider (default: vibrance)")
    parser.add_argument("--amount", type=int, choices=(50, 100), default=50,
                        help="score both signs at 50 (default) or 100 (Vibrance only)")
    parser.add_argument("--dng-geometry", action="store_true",
                        help="try a validated DNG lens map if default registration fails")
    parser.add_argument("--split", choices=("train", "holdout"), default="train")
    parser.add_argument("--id", action="append", help="repeat to select a subset of this split")
    parser.add_argument("--csv", type=Path)
    args = parser.parse_args()
    try:
        rows = list(measure(args.root, args.engine, args.split, args.id,
                            slider=args.slider, amount=args.amount, dng_geometry=args.dng_geometry))
        if args.csv:
            with args.csv.open("x", encoding="utf-8", newline="") as stream:
                fields = list(dict.fromkeys(key for row in rows for key in row))
                writer = csv.DictWriter(stream, fieldnames=fields)
                writer.writeheader()
                writer.writerows(rows)
        report(rows)
    except (OSError, ValueError, csv.Error, SyntaxError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
