#!/usr/bin/env python3
"""Compare the color of a small area in a render with what the sensor recorded (#715).

Lightroom can be wrong too: it lets color run across faint edges. This check
needs no reference image. It averages the red, green and blue samples of the RAW
in cells, which needs no demosaicing. A smooth map from sensor color to render
color then stands in for the camera profile and tone. It is fitted around the
area on PLAIN, the same render with Color noise reduction at 0, so nothing has
bled into it. The result is the distance between a render's color and the mapped
sensor color, in CIELAB a*/b* units. PLAIN itself is listed first. Its distance
tells how exact the map is, so don't trust smaller differences.

    python scripts/sensor_color.py RAW X0,Y0,X1,Y1 PLAIN RENDER...

The box is in pixels of the full-size render. Needs numpy, Pillow, scipy and
rawpy.
"""
import argparse
from pathlib import Path
import sys

import numpy as np
from PIL import Image
from scipy import ndimage as nd

CELL = 12  # a multiple of the Bayer and X-Trans patterns
AROUND = 50  # cells to fit the map on, in each direction
SHIFT = 48  # largest border in px that a RAW has and a render lacks
WINDOW = 480
XYZ = np.array([[.4124564, .3575761, .1804375], [.2126729, .7151522, .0721750],
                [.0193339, .1191920, .9503041]]) / np.array([[.95047], [1.], [1.08883]])


def load_raw(path):
    """Samples above black, scaled by the white balance, and the color of each: 0 red, 1 green, 2 blue."""
    import rawpy  # only this check needs it
    with rawpy.imread(str(path)) as raw:
        colors = raw.raw_colors_visible.copy()
        if colors.max() > 3 or not {0, 1, 2} <= set(np.unique(colors[:6, :6])):
            raise ValueError("rawpy does not know the color filter of this camera")
        samples = raw.raw_image_visible.astype(np.float32)
        samples -= np.array(raw.black_level_per_channel, np.float32)[colors]
        gains = np.array(raw.camera_whitebalance[:3], np.float32)
    colors[colors == 3] = 1
    return samples * (gains / gains[1])[colors], colors


def cell_means(plane, shape):
    rows, columns = shape
    return plane[:rows * CELL, :columns * CELL].reshape(rows, CELL, columns, CELL, -1).mean((1, 3))


def sensor_cells(samples, colors, shape):
    masks = np.stack([colors == k for k in range(3)], -1).astype(np.float32)
    return cell_means(samples[..., None] * masks, shape) / cell_means(masks, shape)


def render_cells(rgb, shape):
    """Mean a*/b* of cells, averaged in linear light."""
    v = rgb.astype(np.float64) / 255
    v = cell_means(np.where(v <= .04045, v / 12.92, ((v + .055) / 1.055) ** 2.4), shape) @ XYZ.T
    f = np.where(v > .008856, np.cbrt(v), 7.787 * v + 16 / 116)
    return np.stack([500 * (f[..., 0] - f[..., 1]), 200 * (f[..., 1] - f[..., 2])], -1)


def align(samples, gray):
    """Position in `samples`, a window larger by SHIFT, that matches the brightness of `gray`."""

    def norm(plane):
        return (plane - plane.mean()) / max(plane.std(), 1e-6)
    # Every second pixel is enough after a blur, and borders are even.
    ours = norm(np.log(nd.gaussian_filter(gray.astype(np.float32), 2) + 4)[::2, ::2])
    sensor = np.log(np.maximum(nd.uniform_filter(samples, 6), 1))[::2, ::2]
    h, w = ours.shape
    _, y, x = max(((norm(sensor[y:y + h, x:x + w]) * ours).mean(), y, x)
                  for y in range(sensor.shape[0] - h + 1) for x in range(sensor.shape[1] - w + 1))
    return 2 * y, 2 * x


def fit(sensor, target):
    """What an unfiltered render shows for each sensor color."""
    logs = np.log(np.maximum(sensor, 1))
    x = np.concatenate([logs[..., [0, 2]] - logs[..., [1]], logs[..., [1]]], -1).reshape(-1, 3)
    x = (x - x.mean(0)) / np.maximum(x.std(0), 1e-6)
    terms = np.stack([x[:, 0] ** i * x[:, 1] ** j * x[:, 2] ** k
                      for i in range(4) for j in range(4 - i) for k in range(4 - i - j)], 1)
    goal, weight = target.reshape(-1, 2), np.ones(len(x))
    for _ in range(12):  # give less weight to cells that don't follow the map
        parts = np.linalg.lstsq(terms * weight[:, None], goal * weight[:, None], rcond=None)[0]
        mapped = terms @ parts
        weight = 1 / np.maximum(np.hypot(*(goal - mapped).T), 1)
    return mapped.reshape(target.shape)


def color_shifts(raw, box, plain, images):
    """Average a* and b* of each image inside the box, minus those of the mapped sensor color."""
    samples, colors = raw
    x0, y0, x1, y1 = box
    rows, columns = (y1 - y0) // CELL, (x1 - x0) // CELL
    if min(rows, columns) < 1 or rows * columns < 4:
        raise ValueError(f"the box needs at least 4 cells of {CELL} px")
    if any(image.size != plain.size for image in images):
        raise ValueError("render sizes differ")
    # Start on a cell, so that none crosses the border of the box.
    left, top = (min(AROUND, v // CELL) for v in (x0, y0))
    x, y = x0 - left * CELL, y0 - top * CELL
    shape = tuple(min(2 * AROUND + n, (size - start) // CELL) for n, size, start in
                  ((rows, plain.height, y), (columns, plain.width, x)))
    wx, wy = (min(max((a + b - WINDOW) // 2, 0), size - WINDOW) for a, b, size in
              ((x0, x1, plain.width), (y0, y1, plain.height)))
    gray = np.asarray(plain.convert("L").crop((wx, wy, wx + WINDOW, wy + WINDOW)))
    dy, dx = align(samples[wy:wy + WINDOW + SHIFT, wx:wx + WINDOW + SHIFT], gray)
    area = np.s_[y + dy:y + dy + shape[0] * CELL, x + dx:x + dx + shape[1] * CELL]

    def cells(image):
        return render_cells(np.asarray(image.crop(
            (x, y, x + shape[1] * CELL, y + shape[0] * CELL)).convert("RGB")), shape)
    mapped = fit(sensor_cells(samples[area], colors[area], shape), cells(plain))
    inside = np.s_[top:top + rows, left:left + columns]
    return [(cells(image) - mapped)[inside].mean((0, 1)) for image in images]


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("raw", type=Path)
    parser.add_argument("box", type=lambda text: [int(v) for v in text.split(",")])
    parser.add_argument("plain", type=Path)
    parser.add_argument("renders", type=Path, nargs="*")
    args = parser.parse_args(argv)
    paths = [args.plain, *args.renders]
    images = [Image.open(path) for path in paths]
    for path, (a, b) in zip(paths, color_shifts(load_raw(args.raw), args.box, images[0], images)):
        print(f"{np.hypot(a, b):6.2f}  a* {a:+6.2f}  b* {b:+6.2f}  {path.name}")


if __name__ == "__main__":
    sys.exit(main())
