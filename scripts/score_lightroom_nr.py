"""Measure full-size Lightroom manual noise reduction against nr-0. See docs/lightroom-nr.md."""
import argparse
import csv
from collections import defaultdict
from pathlib import Path
from statistics import median

import numpy as np
from PIL import Image

from lightroom_corpus import index, read_manifest

SIZE = 192
COUNT = 3
CASES = ("nr-0", "nr-25", "nr-50", "nr-100", "nr-color-0")
METRICS = ("luma", "detail", "chroma", "edge")
SUMMARY = (("flat", "luma"), ("texture", "detail"), ("flat", "chroma"), ("edge", "edge"))


def select(image):
    """Rank nonoverlapping patches on a 4x reduced copy, away from clipped areas."""
    w, h = image.size
    step = SIZE // 4
    nx, ny = w // SIZE, h // SIZE
    if nx * ny < 3 * COUNT:
        raise ValueError("too small for nine distinct patches")
    # Reduce before converting to numpy to bound memory on large RAW exports.
    gray = np.asarray(image.reduce(4).convert("L"), dtype=np.float32)
    tiles = gray[:ny * step, :nx * step].reshape(ny, step, nx, step)
    tiles = tiles.transpose(0, 2, 1, 3).reshape(-1, step, step)
    gradients = np.hypot(np.diff(tiles, axis=1)[:, :, :-1],
                         np.diff(tiles, axis=2)[:, :-1, :]).reshape(len(tiles), -1)
    # Strong sparse gradients suggest an edge. Widespread gradients suggest texture.
    typical, strong = np.percentile(gradients, [70, 99], axis=1)
    clipped = ((tiles < 5) | (tiles > 250)).mean(axis=(1, 2))
    valid = clipped <= 0.05
    if valid.sum() < 3 * COUNT:
        raise ValueError("too few non-clipped patches")
    ranks = {"flat": -(typical + 0.1 * strong), "edge": strong - typical,
             "texture": typical}
    selected = []
    for kind, rank in ranks.items():
        order = np.argsort(-rank, kind="stable")
        for i in order[valid[order]][:COUNT]:
            valid[i] = False
            selected.append((kind, int(i % nx) * SIZE, int(i // nx) * SIZE))
    return selected


def score(patch):
    """RMS high-pass and contrast proxies on display-encoded 8-bit channels."""
    r, g, b = np.asarray(patch, dtype=np.float32).transpose(2, 0, 1)
    y = 0.2126 * r + 0.7152 * g + 0.0722 * b

    def high_power(a):
        residual = a[1:-1, 1:-1] - 0.25 * (
            a[:-2, 1:-1] + a[2:, 1:-1] + a[1:-1, :-2] + a[1:-1, 2:])
        return np.mean(residual ** 2)

    # Compare neighboring 2x2 averages, suppressing some single-pixel noise.
    blocks = y.reshape(SIZE // 2, 2, SIZE // 2, 2).mean(axis=(1, 3))
    gradients = np.hypot(np.diff(blocks, axis=0)[:, :-1], np.diff(blocks, axis=1)[:-1])
    return dict(luma=float(np.sqrt(high_power(y))),
                detail=float(np.sqrt(np.mean(gradients ** 2))),
                chroma=float(np.sqrt((high_power(r - y) + high_power(b - y)) / 2)),
                edge=float(np.percentile(gradients, 99)))


def measure(root, engine=None, cases=CASES):
    records = read_manifest(root / "manifest.csv")
    ids = {key for key, row in records.items() if row["nr"] == "yes"}
    if not ids:
        raise ValueError("no NR subset")
    sources = {"lightroom": root / "Exports"}
    if engine:
        sources["engine"] = engine
    errors = []
    files = {}
    for source, folder in sources.items():
        ext = {".jpg", ".jpeg"} if source == "lightroom" else {".jpg", ".jpeg", ".png"}
        for case in dict.fromkeys(("nr-0", *cases)):
            files[source, case] = index(folder / case, ext, ids, errors)
    if errors:
        raise ValueError("\n".join(errors))

    output = []
    for key in sorted(ids):
        record = records[key]
        baseline = {}
        for (source, case), paths in files.items():
            with Image.open(paths[key]) as image:
                if image.mode != "RGB" or image.getexif().get(274, 1) != 1:
                    raise ValueError(f"{source}/{case}/{key}: expected upright RGB pixels")
                if source == "lightroom" and case == "nr-0":
                    size, patches = image.size, select(image)
                if image.size != size:
                    raise ValueError(f"{source}/{case}/{key}: expected dimensions {size}")
                for kind, x, y in patches:
                    values = score(image.crop((x, y, x + SIZE, y + SIZE)))
                    ref = baseline.setdefault((source, x, y), values)
                    row = dict(source=source, id=key, camera=record["camera"],
                               split=record["split"], iso=record["iso"], case=case,
                               kind=kind, x=x, y=y, size=SIZE, **values)
                    for name, value in values.items():
                        row[name + "_ratio"] = value / ref[name] if ref[name] else None
                    output.append(row)
    return output


def report(rows):
    print("Median retained signal vs own nr-0 (%)")
    print("source split camera case flat-luma texture-detail flat-chroma edge")
    groups = defaultdict(list)
    for row in rows:
        for camera in {row["camera"], "all"}:
            groups[row["source"], row["split"], camera, row["case"]].append(row)
    for group, subset in sorted(groups.items()):
        columns = []
        for kind, name in SUMMARY:
            values = [r[name + "_ratio"] for r in subset
                      if r["kind"] == kind and r[name + "_ratio"] is not None]
            columns.append(f"{median(values) * 100:.1f}" if values else "n/a")
        print(*group, *columns)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--engine", type=Path, help="optional parallel tree of aligned renders")
    parser.add_argument("--csv", type=Path, help="write per-patch scores to a new file")
    parser.add_argument("--case", choices=CASES, action="append", help="repeat for subset")
    args = parser.parse_args()
    try:
        rows = measure(args.root, args.engine, args.case or CASES)
        report(rows)
        if args.csv:
            with args.csv.open("x", encoding="utf-8", newline="") as stream:
                writer = csv.DictWriter(stream, fieldnames=list(rows[0]))
                writer.writeheader()
                writer.writerows(rows)
    except (csv.Error, OSError, ValueError, SyntaxError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
