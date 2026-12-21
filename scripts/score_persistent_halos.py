"""Find persistent new overshoot at registered native edges (#492), for local inspection."""
import argparse
import csv
import math
from pathlib import Path
import sys

import numpy as np

from lightroom_corpus import read_manifest
from score_scene_tone import TONE, luma, pairs
from tone_registration import Unsupported, mapped_strip, overlap, selected_dngs, stage


RADIUS = 32
SEARCH = 2
MARGIN = RADIUS + SEARCH
FIELDS = ("eligible_flanks", "comparable_flanks", "lr_new", "engine_new", "engine_only")
LOCATION = ("max_growth_px", "x", "y", "flank")
BATCH = 4096


def run_width(over):
    """As in score_scene_tone.halo, but keep the two sides distinct."""
    return np.maximum.reduce([np.cumprod(over[..., start:], axis=-1).sum(axis=-1)
                              for start in range(3)])


def shoulders(image, rows, cols):
    indices = cols[:, None] + np.arange(-RADIUS, RADIUS)
    rays = image[rows[:, None], indices]
    return np.stack((rays[:, :RADIUS][:, ::-1], rays[:, RADIUS:]), axis=1)


def contrast(plateaus, sign):
    return (plateaus[:, 1] - plateaus[:, 0]) * sign


def bands(rays, sign):
    """Return per-flank stability and overshoot against two independent plateaus."""
    near = rays[..., 12:16]
    far = rays[..., 24:32]
    refs = np.stack([np.median(a, axis=-1) for a in (near, far)], axis=-1)
    stable = ((np.abs(refs[..., 0] - refs[..., 1]) <= 3) &
              (rays[..., 12:32].std(axis=-1) <= 3))
    stable &= (contrast(refs, sign[:, None]) >= 32).all(axis=1)[:, None]
    outward = sign[:, None, None, None] * np.array([-1, 1], np.float32)[None, :, None, None]
    excess = (rays[:, :, None, :12] - refs[..., None]) * outward
    noise = np.stack([a.std(axis=-1) for a in (near, far)], axis=-1)
    over = excess > np.maximum(3., 2 * noise[..., None])
    return stable, excess, over


def growth(base, edit, sign):
    """Reject existing overshoot and small changes crossing the width threshold."""
    stable, before, old = bands(base, sign)
    stable_edit, after, new = bands(edit, sign)
    initial = run_width(old).max(axis=-1)
    eligible = stable & (initial <= 2)
    narrow = run_width(new).max(axis=-1) <= 2
    # Require the same contiguous samples to clear both shoulders and grow
    # by >3 encoded luma levels vs the same flank in this renderer's default.
    width = run_width((new & (after - before > 3.)).all(axis=2))
    return eligible, stable_edit, narrow, width >= 6, width - initial


def matched_steps(lr0, out0, start, stop, vertical):
    """Find one strong transition per local peak, from the defaults alone."""
    grad = np.diff(lr0, axis=1)
    mag = np.abs(grad)
    # Select the first maximum within +/-2, including ties on split transitions.
    mid = mag[:, 2:-2]
    peaks = ((mid >= 12) & (mid > mag[:, :-4]) & (mid > mag[:, 1:-3]) &
             (mid >= mag[:, 3:-1]) & (mid >= mag[:, 4:]))
    rows, cols = np.nonzero(peaks)
    cols += 3
    inside = (cols >= MARGIN) & (cols + MARGIN <= lr0.shape[1])
    if vertical:
        inside &= (cols >= start) & (cols < stop)
    else:
        inside &= (rows >= start - 1) & (rows <= stop)
    rows, cols = rows[inside], cols[inside]
    for i in range(0, len(rows), BATCH):
        r, c = rows[i:i+BATCH], cols[i:i+BATCH]
        sign = np.sign(grad[r, c - 1])
        zone = c[:, None] + np.arange(-SEARCH, SEARCH + 1)
        steps = (out0[r[:, None], zone] - out0[r[:, None], zone - 1]) * sign[:, None]
        pos = steps.argmax(axis=1)
        match = steps.max(axis=1) >= 12
        r, c, sign = r[match], c[match], sign[match]
        engine_col = c + pos[match] - SEARCH
        if not len(r):
            continue
        a = shoulders(lr0, r, c)
        b = shoulders(out0, r, engine_col)
        # Apply the near-plateau contrast test before measuring widths.
        keep = np.ones(len(r), bool)
        for pair in (a, b):
            keep &= contrast(np.median(pair[:, :, 12:16], axis=-1), sign) >= 32
        if keep.any():
            yield r[keep], c[keep], engine_col[keep], sign[keep], a[keep], b[keep]


def candidates(images, start, stop, vertical):
    lr0, out0, lr, out = images
    for r, c, engine_col, sign, a, b in matched_steps(lr0, out0, start, stop, vertical):
        lr_ok, lr_stable, narrow_lr, lr_new, _ = growth(a, shoulders(lr, r, c), sign)
        out_ok, out_stable, _, out_new, gain = growth(b, shoulders(out, r, engine_col), sign)
        eligible = lr_ok & out_ok
        paired = eligible & lr_stable & out_stable
        # Keep the same edited support for both renderers, in FIELDS order.
        flags = np.stack((eligible, paired, paired & lr_new, paired & out_new,
                          paired & out_new & narrow_lr), axis=2)
        keep = eligible.any(axis=1)
        if keep.any():
            yield r[keep], c[keep], engine_col[keep], sign[keep], flags[keep], gain[keep]


def supported(shape, rows, cols, engine_col, sign, flags):
    """Neighboring unaveraged scanlines must support the same flank and classification."""
    index = np.full(shape, -1, np.int32)
    index[rows, cols] = np.arange(len(rows))
    result = flags.copy()
    for dr in (-1, 1):
        adjacent = np.zeros_like(flags)
        row = rows + dr
        inside = (row >= 0) & (row < shape[0])
        for dc in (-1, 0, 1):
            other = index[row.clip(0, shape[0]-1), cols + dc]
            linked = (inside & (other >= 0) & (sign == sign[other]) &
                      (np.abs(engine_col - engine_col[other]) <= 1))
            adjacent |= linked[:, None, None] & flags[other]
        result &= adjacent
    return result


def score_strip(images, offset, count, totals, origin=(0, 0)):
    """Count supported central scanline flanks. Never connect across image borders."""
    for vertical in (False, True):
        views = tuple(a.T if vertical else a for a in images)
        parts = list(candidates(views, offset, offset + count, vertical))
        if not parts:
            continue
        rows, cols, eng, sign, flags, gain = (np.concatenate(p) for p in zip(*parts))
        hits = supported(views[0].shape, rows, cols, eng, sign, flags)
        x, y = (rows, cols) if vertical else (cols, rows)
        hits &= ((y >= offset) & (y < offset + count))[:, None, None]
        for name, value in zip(FIELDS, hits.sum(axis=(0, 1))):
            totals[name] += int(value)
        indices, sides = np.nonzero(hits[..., -1])
        if len(indices):
            best = gain[indices, sides].argmax()
            j, side = indices[best], sides[best]
            amount = int(gain[j, side])
            if amount > totals.get("max_growth_px", 0):
                names = ("up", "down") if vertical else ("left", "right")
                totals.update(max_growth_px=amount, x=int(x[j]) + origin[0],
                              y=int(y[j]) + origin[1], flank=names[side])


def compare(lr0, out0, lr, out, *, strip_height=192):
    x, y, w, h = overlap(lr0.size, out0)
    coverage = w * h / max(math.prod(lr0.size), math.prod(out0.size))
    if coverage < .9:
        raise Unsupported("less than 90% native overlap")
    totals = dict.fromkeys(FIELDS, 0)
    strip_height = min(strip_height, max(1, 1_000_000 // w))
    for top in range(0, h, strip_height):
        count = min(strip_height, h - top)
        pad = min(MARGIN, top)
        rect = x, y + top - pad, w, pad + min(count + MARGIN, h - top)
        b0, b = mapped_strip(lr0.size, out0.alignment, rect, out0, out)
        images = luma(lr0.strip(*rect)), luma(b0), luma(lr.strip(*rect)), luma(b)
        score_strip(images, pad, count, totals, rect[:2])
    if not totals["comparable_flanks"]:
        totals.update(lr_new=None, engine_new=None, engine_only=None)
    return dict(overlap_pct=100 * coverage, **totals)


def measure(root, engine, case="shadows+100", *, split="train", ids=None, dng_geometry=False):
    records = read_manifest(root / "manifest.csv")
    available = {key for key, row in records.items() if row["split"] == split}
    selected = set(ids or available)
    if not selected or not selected <= available:
        raise ValueError("select IDs from the requested split")
    if engine.resolve() == (root / "Exports").resolve():
        raise ValueError("engine and Lightroom directories must differ")
    originals = selected_dngs(root, selected) if dng_geometry else {}
    for key, paths in pairs(root, engine, selected, (case,), set(records), partial=True):
        row = dict(engine=engine.name, id=key, camera=records[key]["camera"],
                   split=split, case=case)
        try:
            if any(p is None for pair in paths.values() for p in pair):
                raise Unsupported("missing default or edit")
            with stage(paths["default"][0]) as lr0, \
                    stage(paths["default"][1], lr0, dng=originals.get(key)) as out0, \
                    stage(paths[case][0], lr0, same_source=True) as lr, \
                    stage(paths[case][1], out0, same_source=True) as out:
                row.update(status="ok", **out0.alignment, **compare(lr0, out0, lr, out))
        except Unsupported as exc:
            row.update(status="rejected", reason=str(exc))
        yield row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--engine", type=Path, required=True)
    parser.add_argument("--case", choices=TONE[1:], default="shadows+100")
    parser.add_argument("--split", choices=("train", "holdout"), default="train")
    parser.add_argument("--id", action="append", help="repeat to select IDs within the split")
    parser.add_argument("--dng-geometry", action="store_true",
                        help="try a validated original DNG lens map if registration fails")
    parser.add_argument("--csv", type=Path, help="write a new private per-photo report")
    args = parser.parse_args()
    try:
        rows = list(measure(args.root, args.engine, args.case, split=args.split, ids=args.id,
                            dng_geometry=args.dng_geometry))
        print("id status", *FIELDS, *LOCATION)
        for row in rows:
            if row["status"] == "rejected":
                print(row["id"], row["status"], row["reason"], file=sys.stderr)
            else:
                values = (row.get(f) for f in (*FIELDS, *LOCATION))
                print(row["id"], row["status"], *("-" if v is None else v for v in values))
        if args.csv:
            with args.csv.open("x", encoding="utf-8", newline="") as stream:
                columns = dict.fromkeys(k for row in rows for k in row)
                columns.update(dict.fromkeys((*FIELDS, *LOCATION)))
                writer = csv.DictWriter(stream, fieldnames=list(columns))
                writer.writeheader()
                writer.writerows(rows)
    except (OSError, ValueError, csv.Error, SyntaxError) as exc:
        parser.error(str(exc))
    return int(any(row["status"] == "rejected" for row in rows))


if __name__ == "__main__":
    sys.exit(main())
