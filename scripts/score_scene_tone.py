"""Compare upright native tone exports against local Lightroom references (#489)."""
import argparse
from collections import defaultdict
import csv
import math
from pathlib import Path
from statistics import mean, median
import sys
from time import perf_counter

import numpy as np

from compare_scene_tone import TONE
from lightroom_corpus import SLIDERS, index, read_manifest
from tone_registration import mapped_strip, overlap, stage, Unsupported


RADIUS = 16
MIN_EDGES = 40
DEFAULT_CASES = ("default", "highlights-100", "shadows+100", "recovery")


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


def edges(base, ref, engine, offset, count):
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
            widths.extend(zip(halo(profiles(a, iy[good], ix[good])),
                              halo(profiles(b, iy[good], ix[good]))))
    return widths


def texture_statistics(lr0, lr, engine0, engine, offset, count):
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
    n = np.count_nonzero(keep)
    if not n:
        return np.zeros(5)
    a, b = a[keep], b[keep]
    return np.array([n, np.sum(a * detail(lr)[keep]), np.sum(a * a),
                     np.sum(b * detail(engine)[keep]), np.sum(b * b)])


def compare(ref0, engine0, ref, engine):
    """Accumulate errors on the full native overlap in bounded strips."""
    x, y, w, h = overlap(ref.size, engine0)
    n = w * h
    coverage = n / max(math.prod(ref.size), math.prod(engine.size))
    if coverage < .9:
        raise Unsupported("less than 90% native overlap")
    sums = defaultdict(float)
    texture = np.zeros(5)
    widths = []
    baseline = ref is ref0
    step = max(1, min(256, 1_000_000 // w))
    for top in range(0, h, step):
        count = min(step, h - top)
        pad = min(RADIUS, top)
        rows = min(h - top, count + RADIUS) + pad
        rr = x, y + top - pad, w, rows
        a = ref.strip(*rr)
        targets = (engine,) if baseline else (engine, engine0)
        mapped = mapped_strip(ref.size, engine0.alignment, rr, *targets)
        b = mapped[0]
        a0, b0 = (a, b) if baseline else (ref0.strip(*rr), mapped[1])
        ya, yb = luma(a), luma(b)
        ya0, yb0 = (ya, yb) if baseline else (luma(a0), luma(b0))
        widths.extend(edges(ya0, ya, yb, pad, count))
        if not baseline:
            texture += texture_statistics(ya0, ya, yb0, yb, pad, count)
        mid = slice(pad, pad + count)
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
        elif name.endswith("_mae"):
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
    if len(widths) >= MIN_EDGES:
        lr, out = np.asarray(widths).T
        for key, values in (("lr", lr), ("engine", out), ("extra", np.maximum(0, out - lr))):
            metrics[key + "_halo_p95_px"] = float(np.percentile(values, 95))
    return metrics


def read_timings(folder):
    path = folder / "timings.csv"
    if not path.exists():
        return {}
    result = {}
    with path.open(encoding="utf-8-sig", newline="") as stream:
        rows = csv.DictReader(stream, strict=True)
        if not {"id", "case", "render_ms"}.issubset(rows.fieldnames or []):
            raise ValueError("timings.csv requires id,case,render_ms")
        for row in rows:
            key = row["id"], row["case"]
            value = float(row["render_ms"] or "nan")
            if key in result or not math.isfinite(value) or value < 0:
                raise ValueError(f"duplicate or invalid timing for {key}")
            result[key] = value
    return result


def pairs(root, engine, ids, cases, known):
    files = {}
    errors = []
    for base in (root / "Exports", engine):
        for case in dict.fromkeys(("default", *cases)):
            folder = base / case
            ext = {".png", ".jpg", ".jpeg"}
            # --id can select a subset of a complete or partial export.
            present = {p.stem.upper() for p in folder.glob("*") if p.suffix.lower() in ext}
            files[base, case] = index(folder, ext, ids | (present & known), errors)
    if errors:
        raise ValueError("\n".join(errors))
    for key in sorted(ids):
        yield key, {case: (files[root / "Exports", case][key], files[engine, case][key])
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


def measure(root, engines, cases=DEFAULT_CASES, ids=None, *, dng_geometry=False):
    records = read_manifest(root / "manifest.csv")
    selected = set(ids or records)
    cases = tuple(dict.fromkeys(cases))
    if selected - records.keys():
        raise ValueError("unknown manifest ID")
    if len({p.name for p in engines}) != len(engines):
        raise ValueError("engine directories need distinct names")
    originals = {}
    if dng_geometry:
        for path in (root / "RAW").glob("*"):
            key = path.stem.upper()
            if key in selected and path.suffix.lower() == ".dng" and path.is_file():
                if key in originals:
                    raise ValueError(f"multiple originals for {key}")
                originals[key] = path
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
            print(row["engine"], row["id"], row["case"], row["reason"], file=sys.stderr)
        for camera in {row["camera"], "all"}:
            groups[row["engine"], row["split"], camera, row["case"]].append(row)
    fields = ("correlation", "overlap_pct", "luma_mae", "response_mae", "chroma_rms",
              "response_chroma_rms", "black_pct", "white_pct", "lr_black_pct", "lr_white_pct",
              "extra_black_pct", "extra_white_pct", "all_black_pct", "all_white_pct",
              "lr_all_black_pct", "lr_all_white_pct", "extra_all_black_pct", "extra_all_white_pct",
              "edge_samples", "lr_halo_p95_px", "engine_halo_p95_px",
              "extra_halo_p95_px", "texture_samples", "lr_texture_gain",
              "engine_texture_gain", "texture_gain_error", "render_ms", "evaluation_ms")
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
    parser.add_argument("--case", choices=(*TONE, *SLIDERS), action="append")
    parser.add_argument("--id", action="append", help="repeat for a subset of manifest IDs")
    parser.add_argument("--csv", type=Path, help="write a new local per-photo report")
    parser.add_argument("--dng-geometry", action="store_true",
                        help="try a validated lens map from RAW/*.DNG if normal registration fails")
    args = parser.parse_args()
    try:
        rows = list(measure(args.root, args.engine, args.case or DEFAULT_CASES, args.id,
                            dng_geometry=args.dng_geometry))
        report(rows)
        if args.csv:
            with args.csv.open("x", encoding="utf-8", newline="") as stream:
                writer = csv.DictWriter(stream, fieldnames=list(dict.fromkeys(k for r in rows for k in r)))
                writer.writeheader()
                writer.writerows(rows)
    except (OSError, ValueError, csv.Error, SyntaxError) as exc:
        parser.error(str(exc))
    return int(any(row["status"] != "ok" for row in rows))


if __name__ == "__main__":
    sys.exit(main())
