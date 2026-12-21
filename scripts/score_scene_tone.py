"""Compare upright native tone exports against local Lightroom references (#489)."""
import argparse
from collections import defaultdict
from contextlib import ExitStack
import csv
import math
from pathlib import Path
from statistics import mean, median
import sys
from time import perf_counter

import numpy as np

from compare_scene_tone import TONE
from lightroom_corpus import SLIDERS, index, read_manifest
from tone_registration import mapped_strip, overlap, selected_dngs, stage, Unsupported


RADIUS = 16
MIN_EDGES = 40
DEFAULT_CASES = ("default", "highlights-100", "shadows+100", "recovery")
DEHAZE = ("dehaze-50", "dehaze+50")


def luma(rgb):
    return .2126 * rgb[:, :, 0].astype(np.float32) + .7152 * rgb[:, :, 1].astype(
        np.float32) + .0722 * rgb[:, :, 2].astype(np.float32)


def halo(profiles):
    """Widest near-edge outward overshoot on either shoulder in native pixels."""
    sides = np.stack((profiles[:, :RADIUS][:, ::-1], profiles[:, RADIUS:]), axis=1)
    plateau = np.median(sides[:, :, -4:], axis=2, keepdims=True)
    direction = np.sign(plateau - plateau[:, ::-1])
    threshold = np.maximum(3., 2 * sides[:, :, -4:].std(axis=2, keepdims=True))
    over = (sides[:, :, :-4] - plateau) * direction > threshold
    # Ignore up to two transition samples. Count the first contiguous run.
    widths = [np.cumprod(over[:, :, start:], axis=2).sum(axis=2) for start in range(3)]
    return np.max(widths, axis=(0, 2))


def edges(base, ref, engine, offset, count, *, sky=None):
    """Select isolated steps once on the Lightroom default for both renderers."""
    widths = []
    r = RADIUS
    for vertical in (False, True):
        gray, a, b = (x.T if vertical else x for x in (base, ref, engine))
        row, col = np.nonzero(np.abs(np.diff(gray, axis=1)) >= 12)
        col += 1
        main = col if vertical else row
        keep = ((col >= r) & (col + r <= gray.shape[1]) &
                (main >= offset) & (main < offset + count))
        row, col = row[keep], col[keep]
        if not len(row):
            continue
        stride = max(1, math.ceil(len(row) / 4096))
        iy = row[::stride, None]
        ix = col[::stride, None] + np.arange(-r, r)

        def profiles(image, rows, cols):
            # Average along the edge, preserving native spacing across it.
            return sum(image[np.clip(rows + i, 0, len(image) - 1), cols]
                       for i in range(-2, 3)) / 5

        steps = profiles(gray, iy, ix)
        left, right = steps[:, :r - 5], steps[:, r + 5:]
        contrast = right.mean(axis=1) - left.mean(axis=1)
        noise = np.maximum(left.std(axis=1), right.std(axis=1))
        transition = (steps[:, r + 1] - steps[:, r - 2]) * np.sign(contrast)
        good = ((np.abs(contrast) >= 32) & (transition >= .25 * np.abs(contrast)) &
                (noise <= np.minimum(10., .12 * np.abs(contrast))))
        if good.any():
            lr = halo(profiles(a, iy[good], ix[good]))
            out = halo(profiles(b, iy[good], ix[good]))
            widths.extend(zip(lr, out))
            if sky is not None:
                # Bright, smooth plateau on either side is a sky proxy only.
                engine0, samples = sky
                bright = np.maximum(left.mean(axis=1), right.mean(axis=1)) >= 190
                take = good & bright
                if take.any():
                    initial = engine0.T if vertical else engine0
                    samples.extend(zip(halo(steps[take]), lr[bright[good]],
                                       halo(profiles(initial, iy[take], ix[take])),
                                       out[bright[good]]))
    return widths


def texture_statistics(lr0, lr, engine0, engine, offset, count, *, others=()):
    """Accumulate two within-renderer detail slopes over common textured pixels."""
    start = max(3, offset)
    stop = min(len(lr0) - 3, offset + count)
    if start >= stop or lr0.shape[1] < 7:
        return np.zeros(5)

    def box(image):
        # Valid 7x7 centers only. The existing halo padding supplies adjacent
        # rows across strip boundaries. Double precision keeps flat patches flat.
        part = image[start - 3:stop + 3]
        sums = np.pad(part, ((1, 0), (1, 0))).cumsum(0, dtype=np.float64)
        sums = (sums[7:] - sums[:-7]).cumsum(1)
        return (sums[:, 7:] - sums[:, :-7]) / 49

    def detail(image):
        return image[start:stop, 3:-3] - box(image)

    def baseline(image):
        mean = box(image)
        variance = box(image ** 2) - mean ** 2
        center = image[start:stop, 3:-3]
        residual = center - mean
        use = ((center > 10) & (center < 245) &
               (variance > 1.5 ** 2) & (variance < 18 ** 2) &
               (np.abs(residual) > 1) & (np.abs(residual) < 18))
        return residual, use

    a, left = baseline(lr0)
    b, right = baseline(engine0)
    keep = left & right
    for image in others:
        keep &= baseline(image)[1]
    n = np.count_nonzero(keep)
    if not n:
        return np.zeros(5)
    a, b = a[keep], b[keep]
    return np.array([n, np.sum(a * detail(lr)[keep]), np.sum(a * a),
                     np.sum(b * detail(engine)[keep]), np.sum(b * b)])


def compare(ref0, engine0, ref, engine, *, shared=None):
    """Accumulate errors on the full native overlap in bounded strips.

    In Dehaze mode shared contains the other engines' aligned default frames.
    An empty sequence requests the same diagnostics for a single engine.
    """
    x, y, w, h = overlap(ref.size, engine0)
    n = w * h
    coverage = n / max(math.prod(ref.size), math.prod(engine.size))
    if coverage < .9:
        raise Unsupported("less than 90% native overlap")
    sums = defaultdict(float)
    texture = np.zeros(5)
    widths = []
    sky_widths = []
    baseline = ref is ref0
    step = max(1, min(256, 1_000_000 // w))
    for top in range(0, h, step):
        count = min(step, h - top)
        pad = min(RADIUS, top)
        rows = min(h - top, count + RADIUS) + pad
        rr = x, y + top - pad, w, rows
        a = ref.strip(*rr)
        targets = (engine,) if baseline else (engine, engine0)
        mapped = mapped_strip(ref.size, engine0.alignment, rr, *targets, *(shared or ()))
        b = mapped[0]
        a0, b0 = (a, b) if baseline else (ref0.strip(*rr), mapped[1])
        ya, yb = luma(a), luma(b)
        ya0, yb0 = (ya, yb) if baseline else (luma(a0), luma(b0))
        sky = (yb0, sky_widths) if shared is not None else None
        widths.extend(edges(ya0, ya, yb, pad, count, sky=sky))
        if not baseline:
            texture += texture_statistics(ya0, ya, yb0, yb, pad, count,
                                          others=map(luma, mapped[2:]))
        mid = slice(pad, pad + count)
        if shared is not None:
            sums["lr_luma_change"] += (ya[mid] - ya0[mid]).sum(dtype=np.float64)
            sums["engine_luma_change"] += (yb[mid] - yb0[mid]).sum(dtype=np.float64)
        diff = (yb - ya)[mid]
        response = diff - (yb0 - ya0)[mid]
        sums["luma_mae"] += np.abs(diff).sum(dtype=np.float64)
        sums["response_mae"] += np.abs(response).sum(dtype=np.float64)
        for c in (0, 2):
            delta = b[mid, :, c].astype(np.float32) - a[mid, :, c]
            old = b0[mid, :, c].astype(np.float32) - a0[mid, :, c]
            sums["chroma"] += np.sum((delta - diff) ** 2, dtype=np.float64) / 2
            sums["response_chroma"] += np.sum((delta - old - response) ** 2, dtype=np.float64) / 2
        for name, endpoint in (("black", 0), ("white", 255)):
            ref_hit, engine_hit = a[mid] == endpoint, b[mid] == endpoint
            for key, reduce in ((name, np.any), ("all_" + name, np.all)):
                lr = reduce(ref_hit, axis=2)
                out = reduce(engine_hit, axis=2)
                sums["lr_" + key] += np.count_nonzero(lr)
                sums[key] += np.count_nonzero(out)
                sums["extra_" + key] += np.count_nonzero(out & ~lr)
    metrics = dict(overlap_pct=100 * coverage, pixels=n, edge_samples=len(widths))
    for name, total in sums.items():
        if "chroma" in name:
            metrics[name + "_rms"] = math.sqrt(total / n)
        elif name.endswith(("_mae", "_change")):
            metrics[name] = total / n
        else:
            metrics[name + "_pct"] = 100 * total / n
    if baseline:
        metrics.update(response_mae=None, response_chroma_rms=None)
    else:
        n_samples, lr_cross, lr_energy, engine_cross, engine_energy = texture
        metrics["texture_samples"] = int(n_samples)
        if n_samples >= 100:
            target = float(lr_cross / lr_energy)
            actual = float(engine_cross / engine_energy)
            metrics.update(lr_texture_gain=target, engine_texture_gain=actual,
                           texture_gain_error=abs(actual - target))
            if shared is not None:
                metrics["texture_shortfall"] = max(0., target - actual)
    if shared is not None:
        metrics["sky_edge_samples"] = len(sky_widths)
        if len(sky_widths) >= MIN_EDGES:
            lr0, lr, out0, out = np.asarray(sky_widths).T
            a, b = np.maximum(0, lr - lr0), np.maximum(0, out - out0)
            for key, values in (("lr", a), ("engine", b), ("extra", np.maximum(0, b - a))):
                metrics[key + "_sky_halo_growth_p95_px"] = float(np.percentile(values, 95))
    if len(widths) >= MIN_EDGES:
        lr, out = np.asarray(widths).T
        for key, values in (("lr", lr), ("engine", out), ("extra", np.maximum(0, out - lr))):
            metrics[key + "_halo_p95_px"] = float(np.percentile(values, 95))
    return metrics


def read_timings(folder, ids=None):
    path = folder / "timings.csv"
    if not path.exists():
        return {}
    result = {}
    with path.open(encoding="utf-8-sig", newline="") as stream:
        rows = csv.DictReader(stream, strict=True)
        if not {"id", "case", "render_ms"}.issubset(rows.fieldnames or []):
            raise ValueError("timings.csv requires id,case,render_ms")
        for row in rows:
            if ids is not None and row["id"] not in ids:
                continue
            key = row["id"], row["case"]
            value = float(row["render_ms"] or "nan")
            if key in result or not math.isfinite(value) or value < 0:
                raise ValueError(f"duplicate or invalid timing for {key}")
            result[key] = value
    return result


def pairs(root, engine, ids, cases, known, *, partial=False):
    files = {}
    errors = []
    for base in (root / "Exports", engine):
        for case in dict.fromkeys(("default", *cases)):
            folder = base / case
            ext = {".png", ".jpg", ".jpeg"}
            # --id can select a subset of a complete or partial export.
            present = {p.stem.upper() for p in folder.glob("*") if p.suffix.lower() in ext}
            if partial:
                files[base, case] = (index(folder, ext, ids & present, errors, skip_ids=known - ids)
                                     if folder.is_dir() else {})
            else:
                files[base, case] = index(folder, ext, ids | (present & known), errors)
    if errors:
        raise ValueError("\n".join(errors))
    for key in sorted(ids):
        yield key, {case: (files[root / "Exports", case].get(key), files[engine, case].get(key))
                    for case in dict.fromkeys(("default", *cases))}


def evaluate(paths, cases, *, dng=None):
    start = perf_counter()
    try:
        with stage(paths["default"][0]) as lr0, stage(paths["default"][1], lr0, dng=dng) as out0:
            for case in cases:
                row = dict(case=case, **out0.alignment)
                try:
                    if case == "default":
                        metrics = compare(lr0, out0, lr0, out0)
                    else:
                        with stage(paths[case][0], lr0, same_source=True) as lr, \
                                stage(paths[case][1], out0, same_source=True) as out:
                            metrics = compare(lr0, out0, lr, out)
                    row.update(status="ok", **metrics)
                except Unsupported as exc:
                    row.update(status="rejected", reason=str(exc))
                row["evaluation_ms"] = (perf_counter() - start) * 1000
                yield row
                start = perf_counter()
    except Unsupported as exc:
        for case in cases:
            yield dict(case=case, status="rejected", reason=f"default: {exc}")


def paired_dehaze(batches, dng=None):
    """Use the first engine as geometry control and accept only common observations."""
    reference = batches[0]
    cases = []
    for case in DEHAZE:
        if reference["default"][0] is None or reference[case][0] is None:
            yield case, [dict(status="skipped", reason="no matched Lightroom pair")] * len(batches)
        else:
            cases.append(case)
    if not cases:
        return
    try:
        with ExitStack() as sources:
            if any(b["default"][1] is None for b in batches):
                raise Unsupported("missing engine default")
            lr0 = sources.enter_context(stage(reference["default"][0]))
            control = sources.enter_context(stage(reference["default"][1], lr0, dng=dng))
            bases = [control]
            for batch in batches[1:]:
                frame = sources.enter_context(stage(batch["default"][1], control, same_source=True))
                frame.alignment = control.alignment
                bases.append(frame)
            for case in cases:
                try:
                    if any(b[case][1] is None for b in batches):
                        raise Unsupported("missing engine variant")
                    with stage(reference[case][0], lr0, same_source=True) as lr:
                        rows = []
                        for batch, base in zip(batches, bases):
                            start = perf_counter()
                            with stage(batch[case][1], control, same_source=True) as out:
                                others = [f for f in bases if f is not base]
                                metrics = compare(lr0, base, lr, out, shared=others)
                            rows.append(dict(status="ok", **control.alignment, **metrics,
                                             evaluation_ms=(perf_counter() - start) * 1000))
                except Unsupported as exc:
                    rows = [dict(status="rejected", reason=str(exc))] * len(batches)
                yield case, rows
    except Unsupported as exc:
        for case in cases:
            yield case, [dict(status="rejected", reason=f"default: {exc}")] * len(batches)


def measure(root, engines, cases=DEFAULT_CASES, ids=None, *, dng_geometry=False, dehaze_split=None):
    records = read_manifest(root / "manifest.csv")
    selected = set(ids or records)
    if dehaze_split is not None:
        available = {k for k, r in records.items() if r["split"] == dehaze_split}
        selected = set(ids or available)
        if not selected or not selected <= available:
            raise ValueError("select IDs from the requested split")
        if (root / "Exports").resolve() in {p.resolve() for p in engines}:
            raise ValueError("engine and Lightroom directories must differ")
    cases = tuple(dict.fromkeys(cases))
    if selected - records.keys():
        raise ValueError("unknown manifest ID")
    if not engines or len({p.name for p in engines}) != len(engines):
        raise ValueError("engine directories need distinct names")
    originals = selected_dngs(root, selected) if dng_geometry else {}
    if dehaze_split is not None:
        series = [dict(pairs(root, path, selected, DEHAZE, set(records), partial=True))
                  for path in engines]
        times = [read_timings(path, selected) for path in engines]
        for key in sorted(selected):
            batches = [s[key] for s in series]
            for case, rows in paired_dehaze(batches, originals.get(key)):
                for path, timing, row in zip(engines, times, rows):
                    yield dict(engine=path.name, id=key, camera=records[key]["camera"],
                               split=dehaze_split, case=case, render_ms=timing.get((key, case)), **row)
        return
    for engine in engines:
        times = read_timings(engine)
        for key, paths in pairs(root, engine, selected, cases, set(records)):
            for metrics in evaluate(paths, cases, dng=originals.get(key)):
                yield dict(engine=engine.name, id=key, camera=records[key]["camera"],
                           split=records[key]["split"], render_ms=times.get((key, metrics["case"])),
                           **metrics)


def report(rows):
    groups = defaultdict(list)
    for row in rows:
        if row["status"] != "ok":
            print(row["engine"], row["id"], row["case"], row["status"], row["reason"], file=sys.stderr)
        for camera in {row["camera"], "all"}:
            groups[row["engine"], row["split"], camera, row["case"]].append(row)
    fields = ("correlation", "overlap_pct", "luma_mae", "response_mae", "chroma_rms",
              "response_chroma_rms", "black_pct", "white_pct", "lr_black_pct", "lr_white_pct",
              "extra_black_pct", "extra_white_pct", "all_black_pct", "all_white_pct",
              "lr_all_black_pct", "lr_all_white_pct", "extra_all_black_pct", "extra_all_white_pct",
              "edge_samples", "lr_halo_p95_px", "engine_halo_p95_px",
              "extra_halo_p95_px", "texture_samples", "lr_texture_gain",
              "engine_texture_gain", "texture_gain_error", "render_ms", "evaluation_ms")
    if any("sky_edge_samples" in row for row in rows):
        fields += ("lr_luma_change", "engine_luma_change", "texture_shortfall", "sky_edge_samples",
                   "lr_sky_halo_growth_p95_px", "engine_sky_halo_growth_p95_px",
                   "extra_sky_halo_growth_p95_px")
    print("engine split camera case accepted/total", *fields)
    for group, subset in sorted(groups.items()):
        ok = [r for r in subset if r["status"] == "ok"]
        result = []
        for name in fields:
            values = [r[name] for r in ok if r.get(name) is not None]
            summarize = median if name.endswith("_ms") else mean
            cell = f"{summarize(values):.3f}" if values else "n/a"
            if values and len(values) < len(ok):
                cell += f"(n={len(values)})"
            result.append(cell)
        print(*group, f"{len(ok)}/{len(subset)}", *result)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--engine", type=Path, action="append", required=True)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--case", choices=(*TONE, *SLIDERS), action="append")
    mode.add_argument("--dehaze", action="store_true",
                      help="pair both signs across engines using shared native geometry")
    parser.add_argument("--split", choices=("train", "holdout"),
                        help="Dehaze only, defaults to train")
    parser.add_argument("--id", action="append", help="repeat for a subset of manifest IDs")
    parser.add_argument("--csv", type=Path, help="write a new local per-photo report")
    parser.add_argument("--dng-geometry", action="store_true",
                        help="try a validated lens map from RAW/*.DNG if normal registration fails")
    args = parser.parse_args()
    if args.split and not args.dehaze:
        parser.error("--split requires --dehaze")
    try:
        rows = list(measure(args.root, args.engine, args.case or DEFAULT_CASES, args.id,
                            dng_geometry=args.dng_geometry,
                            dehaze_split=(args.split or "train") if args.dehaze else None))
        report(rows)
        if args.csv:
            with args.csv.open("x", encoding="utf-8", newline="") as stream:
                writer = csv.DictWriter(stream, fieldnames=list(dict.fromkeys(k for r in rows for k in r)))
                writer.writeheader()
                writer.writerows(rows)
    except (OSError, ValueError, csv.Error, SyntaxError) as exc:
        parser.error(str(exc))
    return int(any(row["status"] == "rejected" for row in rows))


if __name__ == "__main__":
    sys.exit(main())
