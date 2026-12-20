"""Measure preview slider response relative to each renderer's own default."""
import argparse
from collections import defaultdict
import io
from pathlib import Path
import subprocess

import numpy as np
from PIL import Image

from lightroom_corpus import RAW, index, read_manifest

TONE = ("default", "highlights-50", "highlights-100", "shadows+50", "shadows+100", "recovery")


def luma(image, size):
    reduced = image.resize(size, Image.Resampling.BOX)
    return np.asarray(reduced, dtype=np.float32) @ np.array([.2126, .7152, .0722], np.float32)


def measure(stream, refs):
    base = None
    errors = {}
    for _ in TONE:
        case, w, h = stream.readline().decode("ascii").split()
        if case not in refs or (base is None) != (case == "default") or case in errors:
            raise ValueError("unexpected preview sequence")
        w, h = int(w), int(h)
        size = tuple(max(1, round(240 * x / max(w, h))) for x in (w, h))
        images = []
        for _ in range(2):
            frame = Image.frombytes("RGBA", (w, h), stream.read(4 * w * h))
            images.append(luma(frame.convert("RGB"), size))
        with Image.open(refs[case]) as ref:
            if abs(ref.width / ref.height - w / h) > .01:
                raise ValueError(f"{case}: check crop and orientation")
            ref.draft("RGB", size)
            images.append(luma(ref, size))
        if base is None:
            base = np.stack(images)
            continue
        v1, trial, lr = np.stack(images) - base
        errors[case] = [np.abs(response - lr).mean() for response in (v1, trial)]
    if stream.read(1):
        raise ValueError("unexpected trailing pixels")
    return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("sweep", help="path to the compiled scene_tone_sweep example")
    args = parser.parse_args()
    rows = read_manifest(args.root / "manifest.csv")
    errors = []
    raws = index(args.root / "RAW", RAW, set(rows), errors)
    cases = {c: index(args.root / "Exports" / c, {".jpg", ".jpeg"}, set(rows), errors)
             for c in TONE}
    if errors:
        parser.error("\n".join(errors))
    groups = defaultdict(list)
    for key, row in rows.items():
        data = subprocess.check_output([args.sweep, str(raws[key])])
        scores = measure(io.BytesIO(data), {c: paths[key] for c, paths in cases.items()})
        for case, pair in scores.items():
            for camera in (row["camera"], "all"):
                groups[row["split"], camera, case].append(pair)
    print("Split / camera / case / count / V1 MAE / candidate MAE / worse frames")
    for group, pairs in sorted(groups.items()):
        old, new = np.mean(pairs, axis=0)
        worse = sum(b > a for a, b in pairs)
        print(*group, len(pairs), f"{old:.2f}", f"{new:.2f}", worse)


if __name__ == "__main__":
    main()
