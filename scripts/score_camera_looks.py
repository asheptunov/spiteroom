"""Compare native sRGB camera looks against Lightroom defaults on shared pixels."""
import argparse
from collections import defaultdict
from contextlib import ExitStack
import csv
import json
from pathlib import Path
from statistics import mean
import sys

import numpy as np

from lightroom_corpus import PROFILE, index, read_manifest
from tone_registration import mapped_strip, overlap, selected_dngs, stage, Unsupported


def linear_table():
    x = np.arange(256, dtype=np.float32) / 255
    return np.where(x <= .04045, x / 12.92, ((x + .055) / 1.055) ** 2.4)


LINEAR = linear_table()
METRICS = ("de76", "lightness_mae", "chroma_mae", "hue_component_mae",
           "lightness_bias", "chroma_bias", "a_bias", "b_bias", "extra_clip_pct")
LABELS = ("lighting", "scene")


def lab(rgb):
    """8-bit sRGB to CIELAB relative to D65, plus chroma."""
    r, g, b = (LINEAR[c] for c in np.moveaxis(rgb, -1, 0))

    def f(t):
        return np.where(t > (6 / 29) ** 3, np.cbrt(t), t * (29 / 6) ** 2 / 3 + 4 / 29)

    x = f((.4124564 * r + .3575761 * g + .1804375 * b) / .95047)
    y = f(.2126729 * r + .7151522 * g + .0721750 * b)
    z = f((.0193339 * r + .1191920 * g + .9503041 * b) / 1.08883)
    a, b = 500 * (x - y), 200 * (y - z)
    return 116 * y - 16, a, b, np.hypot(a, b)


# One code per reference pixel. Four overlapping color flags and three
# disjoint exposure bins let us sum each metric just once per native strip.
CODES = np.arange(48)
GROUPS = {"all": CODES >= 0, "neutral": CODES & 1 != 0, "saturated": CODES & 2 != 0,
          "skin_like": CODES & 4 != 0, "foliage_like": CODES & 8 != 0,
          "shadows": CODES < 16, "midtones": CODES // 16 == 1, "highlights": CODES >= 32}


def categories(reference):
    light, a, b, chroma = reference
    hue = np.degrees(np.arctan2(b, a))
    colorful = (chroma >= 12) & (light >= 20) & (light < 90)
    skin = colorful & (chroma < 55) & (hue >= 30) & (hue < 75)
    foliage = colorful & (hue >= 95) & (hue < 155)
    return ((chroma <= 8) + 2 * (chroma >= 45) + 4 * skin + 8 * foliage
            + 16 * (light >= 25) + 16 * (light >= 75)).ravel()


def clipped(rgb):
    return np.any((rgb == 0) | (rgb == 255), axis=2)


def errors(reference, ref_clip, candidate):
    dl, da, db, dc = (out - ref for out, ref in zip(lab(candidate), reference))
    color2 = da * da + db * db
    yield np.sqrt(dl * dl + color2)
    yield np.abs(dl)
    yield np.abs(dc)
    yield np.sqrt(np.maximum(0, color2 - dc * dc))
    yield from (dl, dc, da, db)
    yield 100 * (clipped(candidate) & ~ref_clip)


def compare(reference, frames, *, control=None):
    """Intersect the native footprints before scoring any variant."""
    boxes = [overlap(reference.size, f) for f in frames.values()]
    x, y = max(b[0] for b in boxes), max(b[1] for b in boxes)
    w = min(b[0] + b[2] for b in boxes) - x
    h = min(b[1] + b[3] for b in boxes) - y
    largest = max(a * b for a, b in [reference.size, *(f.size for f in frames.values())])
    if min(w, h) <= 0 or w * h < .9 * largest:
        raise Unsupported("less than 90% common native overlap")

    # Retain the original intersection and overlap gate even when sampling
    # every accepted look at the first engine's native coordinates.
    mappings = {name: (control or frame).alignment for name, frame in frames.items()}
    counts = np.zeros(len(CODES), dtype=np.int64)
    totals = {name: np.zeros((len(METRICS), len(CODES))) for name in frames}
    step = max(1, min(256, 512_000 // w))
    for top in range(y, y + h, step):
        rect = x, top, w, min(step, y + h - top)
        rgb = reference.strip(*rect)
        base, ref_clip = lab(rgb), clipped(rgb)
        codes = categories(base)
        counts += np.bincount(codes, minlength=len(CODES))
        for name, frame in frames.items():
            out, = mapped_strip(reference.size, mappings[name], rect, frame)
            for acc, values in zip(totals[name], errors(base, ref_clip, out)):
                acc += np.bincount(codes, weights=values.ravel(), minlength=len(CODES))

    for name, frame in frames.items():
        diagnostics = dict(mappings[name])
        if control is not None:
            diagnostics.update((f"independent_{k}", v) for k, v in frame.alignment.items())
        for group, mask in GROUPS.items():
            n = int(counts[mask].sum())
            scores = dict(zip(METRICS, totals[name][:, mask].sum(axis=1) / n)) if n else {}
            yield dict(engine=name, group=group, status="ok" if n else "empty",
                       pixels=n, overlap_pct=100 * w * h / largest, **scores, **diagnostics)


def evaluate(files, reference="default", *, dng=None, shared_geometry=False):
    with ExitStack() as stack:
        ref = control = None
        frames = {}
        for name, path in files.items():
            if path is None:
                case = reference if name is None else "default"
                raise Unsupported(f"{name or 'Lightroom'} missing {case}")
            try:
                frame = stack.enter_context(stage(path, ref, dng=dng if ref is not None else None,
                                                  geometry_control=control))
            except Unsupported as exc:
                raise Unsupported(f"{name or 'Lightroom'}: {exc}") from exc
            if name is None:
                ref = frame
            else:
                frames[name] = frame
                if shared_geometry and control is None:
                    control = frame
        yield from compare(ref, frames, control=control)


def measure(root, engines, ids=None, reference="default", *, split="train", group_by=(),
            dng_geometry=False, shared_geometry=False):
    if reference not in ("default", PROFILE):
        raise ValueError("unknown reference batch")
    if set(group_by) - set(LABELS):
        raise ValueError("unknown grouping label")
    records = read_manifest(root / "manifest.csv")
    available = {key for key, row in records.items() if row["split"] == split}
    selected = available if ids is None else set(ids)
    if selected - records.keys():
        raise ValueError("unknown manifest ID")
    if not selected or not selected <= available:
        raise ValueError(f"select at least one ID, all from the {split} split")
    if len(engines) < 2 or len({p.name for p in engines}) != len(engines):
        raise ValueError("supply at least two distinctly named engine directories")
    folders = {None: root / "Exports", **{p.name: p for p in engines}}
    if len({p.resolve() for p in folders.values()}) != len(folders):
        raise ValueError("engine and Lightroom directories must differ")
    paths = {}
    for name, folder in folders.items():
        default = folder / (reference if name is None else "default")
        extensions = {".png", ".jpg", ".jpeg"}
        present = {p.stem.upper() for p in default.glob("*") if p.suffix.lower() in extensions}
        errors_found = []
        # Validate selected files only. Keep unknown IDs as errors and report
        # a missing selected file as a rejection shared by every engine.
        paths[name] = index(default, extensions, present & selected, errors_found,
                            skip_ids=records.keys() - selected)
        if errors_found:
            raise ValueError("\n".join(errors_found))
    originals = selected_dngs(root, selected) if dng_geometry else {}
    for key in sorted(selected):
        photo = dict(id=key, camera=records[key]["camera"], split=records[key]["split"],
                     reference=reference)
        if shared_geometry:
            photo["geometry_control"] = engines[0].name
        for label in group_by:
            photo[label] = (records[key].get(label) or "").strip() or "unlabeled"
        try:
            files = {name: entries.get(key) for name, entries in paths.items()}
            for row in evaluate(files, reference, dng=originals.get(key),
                                shared_geometry=shared_geometry):
                yield dict(**photo, **row)
        except Unsupported as exc:
            for engine in engines:
                yield dict(**photo, engine=engine.name, status="rejected", reason=str(exc))


def report(rows, group_by=()):
    groups = defaultdict(list)
    rejected = set()
    for row in rows:
        if row["status"] == "rejected" and row["id"] not in rejected:
            rejected.add(row["id"])
            print(row["id"], row["reason"], file=sys.stderr)
        labels = tuple(json.dumps(row[label]) for label in group_by)
        for camera in {row["camera"], "all"}:
            groups[(row["split"], camera, row["engine"]) + labels].append(row)
    print("split camera engine", *group_by, "group contributing/accepted/total", *METRICS)
    for key, subset in sorted(groups.items()):
        total = len({r["id"] for r in subset})
        accepted = sum(r.get("group") == "all" for r in subset)
        for group in GROUPS:
            valid = [r for r in subset if r.get("group") == group and r["status"] == "ok"]
            values = [f"{mean(r[m] for r in valid):.3f}" if valid else "n/a" for m in METRICS]
            print(*key, group, f"{len(valid)}/{accepted}/{total}", *values)
    return int(bool(rejected))


def check_de76(rows, engines):
    """Require each candidate to match or improve on the first engine per photo."""
    scores = defaultdict(dict)
    for row in rows:
        photo = scores[row["id"]]
        if row.get("group") == "all" and row["status"] == "ok":
            photo[row["engine"]] = row["de76"]
    failed = False
    baseline = engines[0].name
    for key, photo in sorted(scores.items()):
        for candidate in engines[1:]:
            name = candidate.name
            if baseline not in photo or name not in photo:
                failed = True  # The normal report explains rejected inputs.
            elif not photo[name] <= photo[baseline]:
                print(f"{key} {name} de76 {photo[name]:.6f} exceeds "
                      f"{baseline} {photo[baseline]:.6f}", file=sys.stderr)
                failed = True
    return int(failed or not scores)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--engine", type=Path, action="append", required=True)
    parser.add_argument("--split", choices=("train", "holdout"), default="train",
                        help="score train by default, reserve holdout for frozen candidates")
    parser.add_argument("--id", action="append", help="repeat to select a subset of this split")
    parser.add_argument("--group-by", choices=LABELS, action="append",
                        help="include this manifest label in the summary and CSV, repeat to combine")
    parser.add_argument("--reference", choices=("default", PROFILE), default="default",
                        help="Lightroom batch to compare with each engine's default renders")
    parser.add_argument("--csv", type=Path, help="create a new local per-photo report")
    parser.add_argument("--dng-geometry", action="store_true",
                        help="try a validated lens map from RAW/*.DNG if normal registration fails")
    parser.add_argument("--shared-geometry", action="store_true",
                        help="verify identical engine framing and sample with the first engine's mapping")
    parser.add_argument("--check-de76", action="store_true",
                        help="use shared geometry and fail if any photo has higher mean "
                             "Delta E 76 than the first engine")
    args = parser.parse_args()
    try:
        shared = args.shared_geometry or args.check_de76
        group_by = tuple(dict.fromkeys(args.group_by or ()))
        rows = list(measure(args.root, args.engine, args.id, args.reference,
                            split=args.split, group_by=group_by, dng_geometry=args.dng_geometry,
                            shared_geometry=shared))
        print("Lightroom reference", args.reference)
        if shared:
            print("Geometry control", args.engine[0].name)
        if args.csv:
            with args.csv.open("x", encoding="utf-8", newline="") as stream:
                fields = list(dict.fromkeys(k for row in rows for k in row))
                writer = csv.DictWriter(stream, fieldnames=fields)
                writer.writeheader()
                writer.writerows(rows)
        status = report(rows, group_by)
        if args.check_de76:
            return check_de76(rows, args.engine) or status
        return status
    except (OSError, ValueError, csv.Error, SyntaxError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    sys.exit(main())
