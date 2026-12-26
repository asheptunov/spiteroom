#!/usr/bin/env python3
"""Find where a screenshot sits in a full-size photo, and turn drawn circles into tracker checks.

Draw a closed shape around each problem in one saturated color, by default magenta
(ff00ff) or cyan (00ffff). Pass --ink fd5500 for another color. Then run:

    python scripts/locate_screenshot.py PRIVATE_SET shot.png --photo PHOTO --case CASE

Each shape is printed as a crop in full-size pixels. To save them to lr-tracker.toml, add
--ask LR-05 --measure speck-max --name wing-mark. The target is copied from an
existing check with the same measure unless --target LOW HIGH is given.
Capture just the photo, without the window around it. A screenshot may be scaled,
but not rotated. Needs Python 3.11+, numpy, Pillow and scipy.
"""

import argparse
import re
import sys
import tomllib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
from PIL import Image
from scipy import ndimage as nd
from scipy import signal

ZOOMS = (.25, .33, .5, .67, .75, .8, .9, 1, 1.1, 1.25, 1.5, 1.75, 2, 2.5, 3, 3.5, 4, 5, 6, 7, 8, 10, 12)
INKS = ((255, 0, 255), (0, 255, 255))
COARSE = 4
MIN_MATCH = .6
# Windows with less texture than this (8-bit variance) can't produce a false perfect match.
FLOOR = 40.


def color(text):
    value = text.lstrip("#")
    if not re.fullmatch(r"[0-9a-fA-F]{6}", value):
        raise argparse.ArgumentTypeError("use six hex digits, for example fd5500")
    return tuple(bytes.fromhex(value))


def marks(rgb, inks=INKS):
    """Boxes (x0, y0, x1, y1) of the drawn shapes, and a mask of the ink."""
    v = rgb.astype(np.int16)
    boxes, ink = [], np.zeros(v.shape[:2], bool)
    for wanted in inks:
        drawn = np.abs(v - np.array(wanted)).max(axis=-1) < 60
        labels, _ = nd.label(nd.binary_dilation(drawn, iterations=2))
        for index, (ys, xs) in enumerate(nd.find_objects(labels), 1):
            part = labels[ys, xs] == index
            hole = nd.binary_fill_holes(part) & ~part
            # A closed line around something, not a colorful patch of the photo.
            if min(part.shape) >= 12 and hole.sum() > .3 * part.size:
                inner_y, inner_x = np.nonzero(hole)
                boxes.append((xs.start + int(inner_x.min()), ys.start + int(inner_y.min()),
                              xs.start + int(inner_x.max()) + 1, ys.start + int(inner_y.max()) + 1))
                ink[ys, xs] |= part
    return sorted(boxes), nd.binary_dilation(ink, iterations=2)


def gray(rgb, ink=None):
    """Luminance, with any ink replaced by the nearest clean pixel."""
    y = rgb.astype(np.float32) @ np.array([.2126, .7152, .0722], np.float32)
    if ink is not None and ink.any():
        y = y[tuple(nd.distance_transform_edt(ink, return_distances=False, return_indices=True))]
    return y


def scaled(plane, width, height):
    kind = Image.Resampling.BOX if width < plane.shape[1] else Image.Resampling.BICUBIC
    return np.asarray(Image.fromarray(plane).resize((width, height), kind))


def detail(plane):
    return plane - nd.gaussian_filter(plane, 12)


def correlate(image, template):
    """Best normalized correlation of template inside image: (score, x, y)."""
    t = template - template.mean()
    ones = np.ones(t.shape, np.float32)
    dot = signal.fftconvolve(image, t[::-1, ::-1], "valid")
    total = signal.fftconvolve(image, ones, "valid")
    power = signal.fftconvolve(image * image, ones, "valid") - total ** 2 / t.size
    score = dot / np.sqrt(np.maximum(power, FLOOR * t.size) * max((t * t).sum(), FLOOR * t.size))
    y, x = np.unravel_index(score.argmax(), score.shape)
    return float(score[y, x]), int(x), int(y)


def at_zoom(image, shot, zoom, step):
    width, height = round(shot.shape[1] / zoom / step), round(shot.shape[0] / zoom / step)
    if min(width, height) < 12 or height > image.shape[0] or width > image.shape[1]:
        return (-1., zoom, 0, 0)
    score, x, y = correlate(image, detail(scaled(shot, width, height)))
    return score, zoom, x * step, y * step


def locate(photo, shot):
    """Best (score, zoom, x, y) of a gray screenshot in a gray full-size photo."""
    # Skip the outer 3%, which may show a window frame or scroll bar.
    margin = round(.03 * max(shot.shape))
    shot = shot[margin:-margin, margin:-margin]
    small = detail(scaled(photo, photo.shape[1] // COARSE, photo.shape[0] // COARSE))
    with ThreadPoolExecutor(4) as pool:
        rough = [hit for hit in pool.map(lambda z: at_zoom(small, shot, z, COARSE), ZOOMS) if hit[0] > 0]
    # A tiny template matches well by chance, so also rank by score times template size.
    ranked = sorted(rough, reverse=True)[:4] + sorted(rough, key=lambda hit: hit[0] / hit[1], reverse=True)[:4]
    best = (-1., 1., 0, 0)
    for _, zoom, x, y in dict.fromkeys(ranked):
        # Search around the rough position at full size, for zooms between the listed ones.
        for factor in (.92, .94, .96, .98, 1, 1.02, 1.04, 1.06, 1.08):
            z, pad = zoom * factor, 24 + round(.1 * max(shot.shape) / zoom)
            y0, x0 = max(y - pad, 0), max(x - pad, 0)
            area = photo[y0:y + round(shot.shape[0] / z) + pad, x0:x + round(shot.shape[1] / z) + pad]
            # A large area needs no single-pixel search, which would take minutes.
            step = max(1, round(min(shot.shape) / z / 400))
            if step > 1:
                area = scaled(area, area.shape[1] // step, area.shape[0] // step)
            found = at_zoom(detail(area), shot, z, step)
            best = max(best, (found[0], z, x0 + found[2], y0 + found[3]))
    score, zoom, x, y = best
    return score, zoom, round(x - margin / zoom), round(y - margin / zoom)


def to_photo(box, zoom, x, y, size, pad=16):
    """Screenshot box to a full-size crop, grown to 32 px and kept `pad` px inside the photo."""
    out = []
    for low, high, start, limit in ((box[0], box[2], x, size[0]), (box[1], box[3], y, size[1])):
        a, b = start + low / zoom, start + high / zoom
        extra = max(32 - (b - a), 0) / 2
        out.append((max(round(a - extra), pad), min(round(b + extra), limit - pad)))
    return [out[0][0], out[1][0], out[0][1], out[1][1]]


def add_checks(text, ask, lines):
    """Insert check lines at the end of one ask's list, leaving the rest of the file alone."""
    section = re.search(rf"^\[{re.escape(ask)}\]$", text, re.M)
    if not section:
        raise ValueError(f"{ask} is not in the tracker")
    following = re.search(r"^\[", text[section.end():], re.M)
    end = section.end() + following.start() if following else len(text)
    body = text[section.end():end]
    match = re.search(r"^checks = \[\n(?:.*\n)*?(?=\]$)", body, re.M)
    if match:
        at = section.end() + match.end()
        changed = text[:at] + "".join(f"  {line},\n" for line in lines) + text[at:]
    else:
        block = "checks = [\n" + "".join(f"  {line},\n" for line in lines) + "]\n"
        kept = text[:end].rstrip("\n") + "\n" + block
        changed = kept + ("\n" + text[end:] if following else "")
    tomllib.loads(changed)
    return changed


def target_for(tracker, measure):
    for entry in tracker.values():
        for check in entry.get("checks", []) if isinstance(entry, dict) else []:
            if check["measure"] == measure:
                return check["target"]
    raise ValueError(f"no existing check uses {measure}; pass --target LOW HIGH")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("set", type=Path, help="private reference folder with lr-tracker.toml")
    parser.add_argument("shot", type=Path)
    parser.add_argument("--photo", required=True)
    parser.add_argument("--case", required=True, help="folder under Exports with the same slider settings")
    parser.add_argument("--ink", type=color, help="hex color of the drawn shapes")
    parser.add_argument("--in", dest="image", type=Path,
                        help="full-size render the screenshot shows; needed for plain noise, which differs from the reference")
    parser.add_argument("--ask", help="save the circled spots under this ID, for example LR-05")
    parser.add_argument("--measure")
    parser.add_argument("--name", help="short label for the spots")
    parser.add_argument("--target", type=float, nargs=2, metavar=("LOW", "HIGH"))
    args = parser.parse_args(argv)
    if args.ask and not (args.measure and args.name):
        parser.error("--ask needs --measure and --name")

    shot = np.asarray(Image.open(args.shot).convert("RGB"))
    boxes, ink = marks(shot, (args.ink,) if args.ink else INKS)
    with Image.open(args.image or args.set / "Exports" / args.case / f"{args.photo}.jpg") as image:
        photo, size = np.asarray(image.convert("RGB")), image.size
    score, zoom, x, y = locate(gray(photo), gray(shot, ink))
    if score < MIN_MATCH:
        print(f"No reliable match in {args.photo} (best {score:.2f}). Check the photo name.", file=sys.stderr)
        return 1
    area = [x, y, x + round(shot.shape[1] / zoom), y + round(shot.shape[0] / zoom)]
    print(f"{args.photo}: match {score:.2f}, zoom {zoom:.2f}, screenshot covers {area}")
    crops = [to_photo(box, zoom, x, y, size) for box in boxes]
    for number, crop in enumerate(crops, 1):
        print(f"  circle {number}: {crop}")
    if not crops:
        print("  no closed shape in the ink color found")
    if not args.ask:
        return 0
    if not crops:
        return 1
    path = args.set / "lr-tracker.toml"
    text = path.read_text(encoding="utf-8")
    target = args.target or target_for(tomllib.loads(text), args.measure)
    lines = []
    for number, crop in enumerate(crops, 1):
        name = args.name if len(crops) == 1 else f"{args.name}-{number}"
        lines.append(f'{{photo="{args.photo}", case="{args.case}", name="{name}", crop={crop}, '
                     f'measure="{args.measure}", target=[{target[0]:g}, {target[1]:g}]}}')
    path.write_text(add_checks(text, args.ask, lines), encoding="utf-8")
    print(f"Added {len(lines)} to {args.ask}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
