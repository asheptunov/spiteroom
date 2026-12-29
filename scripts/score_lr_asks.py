#!/usr/bin/env python3
"""Score open Lightroom review asks on their private 1:1 crops (#487).

Reads lr-tracker.toml from the private reference folder. Each ask names a
measure, a target range and crops. Prints one row per ask and crop and exits
with 1 while any target is missed. Output is safe to post: it has no filenames
or positions. Needs Python 3.11+, numpy, Pillow and scipy, and rawpy for the
`sensor-color` measure.

Renders are read as OURS/<photo>_<case>.png and references as
SET/Exports/<case>/<photo>.jpg. Both must have the same size and alignment.
`sensor-color` compares with the photo itself, SET/RAW*/<photo>.*, instead. It
also needs OURS/<photo>_<case>_plain.png, the render with Color at 0.
"""
import argparse
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
import sys
import tomllib

import numpy as np
from PIL import Image
from scipy import ndimage as nd

import sensor_color

PAD = 16
Image.MAX_IMAGE_PIXELS = None
CORE = (slice(PAD, -PAD), slice(PAD, -PAD))
CHECKER = np.array([[1, -2, 1], [-2, 4, -2], [1, -2, 1]]) / 16
XYZ = np.array([[.4124564, .3575761, .1804375], [.2126729, .7151522, .0721750],
                [.0193339, .1191920, .9503041]]) / np.array([[.95047], [1.], [1.08883]])


def lab(rgb):
    """sRGB bytes to CIELAB (D65)."""
    v = rgb.astype(np.float64) / 255
    v = np.where(v <= .04045, v / 12.92, ((v + .055) / 1.055) ** 2.4) @ XYZ.T
    f = np.where(v > .008856, np.cbrt(v), 7.787 * v + 16 / 116)
    return np.stack([116 * f[..., 1] - 16, 500 * (f[..., 0] - f[..., 1]),
                     200 * (f[..., 1] - f[..., 2])], axis=-1)


def band(plane, fine, coarse):
    return nd.gaussian_filter(plane, fine) - nd.gaussian_filter(plane, coarse)


def ratio(ours, ref):
    return float(ours / max(ref, 1e-6))


def shift(ours, ref, sigma=6):
    """Low-frequency difference, so grain and small misalignment do not count."""
    return np.stack([nd.gaussian_filter(ours[..., i] - ref[..., i], sigma) for i in range(3)], -1)


def checker(ours, ref):
    """Alternating single-pixel energy in the worst 1% of 7 px windows."""
    def worst(plane):
        power = np.maximum(nd.uniform_filter(nd.convolve(plane, CHECKER) ** 2, 7), 0)
        return np.percentile(np.sqrt(power[CORE]), 99)
    return ratio(worst(ours[..., 0]), worst(ref[..., 0]))


def luma_band(fine, coarse):
    return lambda o, r: ratio(band(o[..., 0], fine, coarse)[CORE].std(),
                              band(r[..., 0], fine, coarse)[CORE].std())


def chroma_fine(ours, ref):
    def energy(image):
        return np.sqrt(sum((band(image[..., i], 0, 1.5)[CORE] ** 2).mean() for i in (1, 2)))
    return ratio(energy(ours), energy(ref))


def excess(ours, ref):
    """Distance of a*/b* outside the reference's range within 3 px, less any broad cast."""
    cast, out = shift(ours, ref), 0
    for i in (1, 2):
        plane = ours[..., i] - cast[..., i]
        out = np.maximum(out, np.maximum(plane - nd.maximum_filter(ref[..., i], 7),
                                         nd.minimum_filter(ref[..., i], 7) - plane))
    return out[CORE]


def color_kept(ours, ref):
    """Chroma of the reference's most colorful 5%, so cleanup cannot pass by erasing real color."""
    a, b = (np.hypot(nd.gaussian_filter(v[..., 1], 1), nd.gaussian_filter(v[..., 2], 1))[CORE] for v in (ours, ref))
    top = b >= np.percentile(b, 95)
    return ratio(a[top].mean(), b[top].mean())


def rim_red(ours, ref):
    """Mean a* difference in dark pixels within 10 px of a large bright yellow area."""
    smooth = [nd.gaussian_filter(ref[..., i], 1.5) for i in range(3)]
    iris = nd.binary_opening((smooth[0] > 30) & (smooth[2] > 35), iterations=6)
    rim = nd.binary_dilation(iris, iterations=12) & ~nd.binary_dilation(iris, iterations=2)
    rim = (rim & (smooth[0] < 15))[CORE]
    if not rim.any():
        raise ValueError("rim-red needs a bright yellow area with a dark border")
    return float((ours[..., 1] - ref[..., 1])[CORE][rim].mean())


def edges(ref):
    """Strong straight edges of the reference, with the edge direction at each pixel."""
    smooth = nd.gaussian_filter(ref[..., 0], 1)
    gy, gx = nd.sobel(smooth, 0) / 8, nd.sobel(smooth, 1) / 8
    xx, yy, xy = (nd.gaussian_filter(v, 2) for v in (gx * gx, gy * gy, gx * gy))
    angle = .5 * np.arctan2(2 * xy, xx - yy) + np.pi / 2
    straight = np.hypot(xx - yy, 2 * xy) / (xx + yy + 1e-9) > .8
    return nd.binary_dilation((np.hypot(gx, gy) > 5) & straight), np.sin(angle), np.cos(angle)


def edge_rough(ours, ref):
    """Pixel-to-pixel change along strong edges: stair-steps and dotted lines, not blur across them."""
    mask, dy, dx = edges(ref)
    if mask[CORE].sum() < 50:
        raise ValueError("edge-rough needs a strong straight edge")
    rows, cols = np.indices(mask.shape)

    def rough(plane):
        a, b = (nd.map_coordinates(plane, [rows + k * dy, cols + k * dx], order=1, mode="nearest") for k in (1, -1))
        return np.sqrt(((plane - (a + b) / 2)[CORE][mask[CORE]] ** 2).mean())
    return ratio(rough(ours[..., 0]), rough(ref[..., 0]))


def lines(ours, ref):
    """Worst clusters of parallel 1 px lines that run vertically or horizontally for 5 px."""
    def worst(plane):
        found = []
        for axis in (0, 1):
            stripe = nd.uniform_filter1d(nd.convolve1d(plane, [-.25, .5, -.25], axis), 5, axis=1 - axis)
            found.append(np.maximum(nd.uniform_filter(stripe ** 2, 9), 0)[CORE])
        return np.sqrt(np.percentile(np.maximum(*found), 99.5))
    return ratio(worst(ours[..., 0]), worst(ref[..., 0]))


def spots(ours, ref):
    """How far the most isolated 0.1% of pixels stand out beyond all eight neighbors."""
    ring = np.ones((3, 3), bool)
    ring[1, 1] = False

    def worst(plane):
        above = plane - nd.maximum_filter(plane, footprint=ring)
        below = nd.minimum_filter(plane, footprint=ring) - plane
        out = np.sort(np.maximum(np.maximum(above, below), 0)[CORE], axis=None)
        return out[-max(out.size // 1000, 5):].mean()
    return ratio(worst(ours[..., 0]), worst(ref[..., 0]))


def cross_lines(ours, ref):
    """Fine lines that run at right angles to the reference's, where those clearly run one way."""
    def strength(plane):
        return [nd.uniform_filter(nd.uniform_filter1d(nd.convolve1d(plane, [-.25, .5, -.25], axis), 5,
                                                      axis=1 - axis) ** 2, 7)[CORE] for axis in (0, 1)]
    a, b = strength(ours[..., 0]), strength(ref[..., 0])
    clear = np.maximum(*b) > 3 * np.minimum(*b)
    if clear.sum() < 50:
        raise ValueError("cross-lines needs an area of clear fine lines")

    def across(planes):
        return np.sqrt(max(np.where(b[0] > b[1], planes[1], planes[0])[clear].mean(), 0))
    return ratio(across(a), across(b))


def bright_color(ours, ref):
    """Average a*/b* difference in areas the reference shows brighter than L* 78."""
    bright = (ref[..., 0] > 78)[CORE]
    if bright.sum() < 50:
        raise ValueError("bright-color needs a bright area")
    return float(np.hypot(*(ours - ref)[CORE][bright][:, 1:].mean(0)))


def edge_noise(ours, ref):
    """Noise on the dark side of a strong edge, 3 to 6 px away from the bright side."""
    smooth = nd.gaussian_filter(ref[..., 0], 1.5)
    low, high = np.percentile(smooth, (5, 95))
    if high - low < 15:
        raise ValueError("edge-noise needs a dark and a bright side")
    away = nd.distance_transform_edt(smooth < (low + high) / 2)
    # Leave out other dark areas, such as the feathers behind a bright rim.
    regions, _ = nd.label(away > 0)
    largest = np.argmax(np.bincount(regions.ravel())[1:]) + 1
    near = ((away > 3) & (away <= 6) & (regions == largest))[CORE]
    # Blur within the dark side only. Otherwise the edge itself counts as noise.
    side = (away > 2).astype(float)

    def blur(plane, sigma):
        return nd.gaussian_filter(plane * side, sigma) / np.maximum(nd.gaussian_filter(side, sigma), 1e-6)
    return ratio(*((blur(v[..., 0], .8) - blur(v[..., 0], 2))[CORE][near].std() for v in (ours, ref)))


def color_blotch(ours, ref):
    """Strength of color patches about 5 to 20 px wide."""
    def energy(image):
        return np.sqrt(sum((band(image[..., i], 2, 6)[CORE] ** 2).mean() for i in (1, 2)))
    return ratio(energy(ours), energy(ref))


def local_color(image):
    """How a*/b* differ from their surroundings, for areas about 6 to 60 px wide."""
    return np.stack([band(image[..., i], 3, 32)[CORE] for i in (1, 2)], -1)


def color_lost(ours, ref):
    """Percentage of clearly colored pixels that keep less than 40% of that color."""
    a, b = local_color(ours), local_color(ref)
    strength = np.hypot(b[..., 0], b[..., 1])
    clear = strength > 8
    if clear.sum() < 50:
        raise ValueError("color-lost needs an area that stands out by its color")
    kept = (a * b).sum(-1) / np.maximum(strength, 1e-6) ** 2
    return float(100 * nd.binary_opening(clear & (kept < .4), iterations=2).sum() / clear.sum())


def color_edge(ours, ref):
    """Steepness of the sharpest changes in color. Below 1, color runs across edges more than in the reference."""
    def steepest(image):
        smooth = [nd.gaussian_filter(image[..., i], 1.5) for i in (1, 2)]
        slope = np.sqrt(sum(nd.sobel(plane, axis) ** 2 for plane in smooth for axis in (0, 1))) / 8
        return np.percentile(slope[CORE], 98)
    return ratio(steepest(ours), steepest(ref))


def patch_color(ours, ref):
    """Strength of the average color of the largest patch that stands out by its color."""
    regions, count = nd.label(np.hypot(*np.moveaxis(local_color(ref), -1, 0)) > 4)
    if not count:
        raise ValueError("patch-color needs an area that stands out by its color")
    patch = regions == np.argmax(np.bincount(regions.ravel())[1:]) + 1
    return ratio(*(np.hypot(*v[CORE][patch][:, 1:].mean(0)) for v in (ours, ref)))


MEASURES = {
    "color-lost": color_lost,
    "color-edge": color_edge,
    "patch-color": patch_color,
    "edge-rough": edge_rough,
    "lines": lines,
    "spots": spots,
    "color-blotch": color_blotch,
    "cross-lines": cross_lines,
    "bright-color": bright_color,
    "edge-noise": edge_noise,
    "checker": checker,
    "detail-2px": luma_band(.8, 1.6),
    "blotch-8px": luma_band(3.5, 8),
    "chroma-1px": chroma_fine,
    "color-kept": color_kept,
    "color-error": lambda o, r: float(np.hypot(*np.moveaxis(shift(o, r)[..., 1:], -1, 0))[CORE].mean()),
    "lightness": lambda o, r: float(shift(o, r)[..., 0][CORE].mean()),
    "red-green": lambda o, r: float(shift(o, r)[..., 1][CORE].mean()),
    "speck-max": lambda o, r: float(excess(o, r).max()),
    "speck-share": lambda o, r: float(100 * (excess(o, r) > 6).mean()),
    "rim-red": rim_red,
}


def crop(path, box):
    x0, y0, x1, y1 = box
    with Image.open(path) as image:
        if x0 < PAD or y0 < PAD or x1 + PAD > image.width or y1 + PAD > image.height:
            raise ValueError("crop needs a 16 px margin inside the image")
        return lab(np.asarray(image.convert("RGB").crop((x0 - PAD, y0 - PAD, x1 + PAD, y1 + PAD)))), image.size


def score_photo(job):
    ours, ref, raw, checks = job
    rows = []
    samples = None
    for ask, name, box, measure, target in checks:
        if measure == "sensor-color":
            samples = samples or sensor_color.load_raw(raw)
            with Image.open(ours) as image, Image.open(ours.with_stem(f"{ours.stem}_plain")) as plain:
                value = float(np.hypot(*sensor_color.color_shifts(samples, box, plain, [image])[0]))
        else:
            (a, size), (b, expected) = crop(ours, box), crop(ref, box)
            if size != expected:
                raise ValueError(f"{ask}: render and reference sizes differ")
            value = MEASURES[measure](a, b)
        rows.append((ask, name, measure, value, target, target[0] <= value <= target[1]))
    return rows


def jobs(tracker, root, ours):
    grouped = {}
    for ask, entry in tracker.items():
        if not ask.startswith("LR-"):
            continue
        for check in entry.get("checks", []):
            key = (check["photo"], check["case"])
            grouped.setdefault(key, []).append(
                (ask, check["name"], check["crop"], check["measure"], check["target"]))
    return [(ours / f"{p}_{c}.png", root / "Exports" / c / f"{p}.jpg",
             next(root.glob(f"RAW*/{p}.*"), None), checks)
            for (p, c), checks in grouped.items()]


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("set", type=Path, help="private reference folder with lr-tracker.toml")
    parser.add_argument("ours", type=Path, help="folder of full-size PNG renders")
    args = parser.parse_args(argv)
    tracker = tomllib.loads((args.set / "lr-tracker.toml").read_text(encoding="utf-8"))
    with ProcessPoolExecutor(4) as pool:
        rows = sorted(r for part in pool.map(score_photo, jobs(tracker, args.set, args.ours)) for r in part)
    print("| ID | Area | Measure | Now | Target | Met |\n| --- | --- | --- | --- | --- | --- |")
    for ask, name, measure, value, (low, high), met in rows:
        print(f"| {ask} | {name} | {measure} | {value:.2f} | {low:g} to {high:g} | {'yes' if met else 'NO'} |")
    return 0 if rows and all(r[-1] for r in rows) else 1


if __name__ == "__main__":
    sys.exit(main())
