"""Validated native crop and radial registration for local tone comparisons."""
from contextlib import contextmanager
from dataclasses import dataclass
import math
import tempfile

import numpy as np
from PIL import Image


class Unsupported(ValueError):
    """An image pair cannot support a native, pixel-wise comparison."""


HALF = 48
SEARCH = 48


def gradients(image, x, y, half):
    patch = image.crop((x - half, y - half, x + half, y + half))
    a = np.asarray(patch.convert("L"), dtype=np.float32)
    return np.stack((a[2:-2, 4:] - a[2:-2, :-4], a[4:, 2:-2] - a[:-4, 2:-2]))


def landmarks(image):
    """Choose one high-gradient template per cell. Ignore featureless skies."""
    if min(image.size) < 320:
        raise Unsupported("too small for distributed native registration")
    small = np.asarray(image.reduce(8).convert("L"), dtype=np.float32)
    dy, dx = np.gradient(small)
    strength = np.hypot(dx, dy)
    margin = HALF + SEARCH + 4
    axes = [np.linspace(margin // 8, (d - margin) // 8, 6, dtype=int)
            for d in image.size]
    result = []
    for top, bottom in zip(axes[1], axes[1][1:]):
        for left, right in zip(axes[0], axes[0][1:]):
            cell = strength[top:bottom, left:right]
            i, j = np.unravel_index(cell.argmax(), cell.shape)
            x, y = 8 * (left + int(j)) + 4, 8 * (top + int(i)) + 4
            template = gradients(image, x, y, HALF)
            if np.mean(template ** 2) >= 9:
                result.append((x, y, template))
    return result


def match(template, search):
    """Normalized gradient correlation, restricted to complete template windows."""
    n = template.shape[-1]
    side = search.shape[-1]
    valid = side - n + 1
    product = np.fft.rfft2(search) * np.fft.rfft2(
        template, s=(side, side), axes=(-2, -1)).conj()
    dot = np.fft.irfft2(product.sum(axis=0))[:valid, :valid]
    acc = np.pad((search ** 2).sum(axis=0), ((1, 0), (1, 0)))
    acc = acc.cumsum(0, dtype=np.float64).cumsum(1)
    energy = acc[n:, n:] - acc[:-n, n:] - acc[n:, :-n] + acc[:-n, :-n]
    norm = np.sqrt(np.maximum(1., energy * np.sum(template ** 2)))
    score = dot / norm
    y, x = np.unravel_index(score.argmax(), score.shape)
    best = float(score[y, x])
    if best < .60 or x in (0, valid - 1) or y in (0, valid - 1):
        return None
    # A repeating texture or a single straight edge gives ambiguous matches.
    score[max(0, y - 3):y + 4, max(0, x - 3):x + 4] = -1
    if best - score.max() < .035:
        return None
    return int(x) - valid // 2, int(y) - valid // 2, best


def radial(size, hits):
    """Fit a common radial scale and cubic term, plus a translation.

    Reject models that fail to predict the location of any held-out landmark.
    A low training residual alone is unsafe near the corners of a sparse grid.
    """
    xy = hits[:, :2] - np.asarray(size) / 2
    radius2 = np.sum((xy / (max(size) / 2)) ** 2, axis=1)
    if (len(hits) < 10 or np.any(np.ptp(xy, axis=0) < .45 * np.asarray(size))
            or radius2.min() > .4 or radius2.max() < .6):
        raise Unsupported("inconsistent shift without enough radial coverage")
    design = np.column_stack((xy.ravel(), (xy * radius2[:, None]).ravel(),
                              np.tile(np.eye(2), (len(xy), 1))))
    target = hits[:, 2:4].ravel()
    fit = np.linalg.lstsq(design, target, rcond=None)[0]
    scale, curve, dx, dy = map(float, fit)
    if abs(scale) > .05 or not .002 <= abs(curve) <= .04:
        raise Unsupported("unsupported scaling or lens geometry")
    worst = 0.
    for i in range(len(hits)):
        mask = np.arange(len(target)) // 2 != i
        pred = np.linalg.lstsq(design[mask], target[mask], rcond=None)[0]
        worst = max(worst, float(np.abs(design[~mask] @ pred - target[~mask]).max()))
    if worst > 2:
        raise Unsupported(f"unreliable radial registration (held-out error {worst:.2f} px)")
    return dict(model="radial", dx=dx, dy=dy, scale=scale, curve=curve,
                matches=len(hits), inliers=len(hits), held_out_max_px=worst,
                correlation=float(np.median(hits[:, 4])))


def register(reference, image, same_source=False):
    """Map a reference coordinate to (x + dx, y + dy) in the new export."""
    w, h = reference.size
    if same_source and image.size != (w, h):
        raise Unsupported("dimensions changed within an edit series")
    if any(abs(a - b) > .05 * a for a, b in zip((w, h), image.size)):
        raise Unsupported("check orientation, resize or crop")
    cx, cy = ((a - b) // 2 for a, b in zip(image.size, reference.size))
    radius = 8 if same_source else SEARCH
    hits = []
    for x, y, template in reference.anchors:
        i, j = x + cx, y + cy
        if min(i, j, image.width - i, image.height - j) < HALF + radius:
            continue
        found = match(template, gradients(image, i, j, HALF + radius))
        if found:
            dx, dy, score = found
            hits.append((x, y, dx + cx, dy + cy, score))
    if len(hits) < 5:
        raise Unsupported(f"only {len(hits)} unambiguous matches")
    hits = np.asarray(hits)
    offsets = hits[:, 2:4]
    shift = np.rint(np.median(offsets, axis=0)).astype(int)
    residual = np.max(np.abs(offsets - shift), axis=1)
    good = hits[residual <= 1]
    if len(good) < max(5, .85 * len(hits)):
        if not same_source:
            return radial(reference.size, hits)
        raise Unsupported(f"inconsistent shift ({len(good)}/{len(hits)} agree)")
    if np.any(np.ptp(good[:, :2], axis=0) < .30 * np.array([w, h])):
        raise Unsupported("matches too concentrated to check geometry")
    dx, dy = map(int, shift)
    if same_source and (dx or dy):
        raise Unsupported("framing changed within an edit series")
    return dict(model="shift", dx=dx, dy=dy, matches=len(hits), inliers=len(good),
                correlation=float(np.median(good[:, 4])))


def overlap(size, engine):
    """Conservative inner rectangle, excluding any outward lens displacement."""
    align = engine.alignment
    radius2 = sum((d / max(size)) ** 2 for d in size)
    expansion = max(0., align.get("scale", 0.) + max(0., align.get("curve", 0.) * radius2))
    start, extent = [], []
    for length, target, delta in zip(size, engine.size, (align["dx"], align["dy"])):
        extra = expansion * length / 2
        left = max(0, math.ceil(extra - delta))
        end = min(length, math.floor(target - delta - extra))
        start.append(left)
        extent.append(max(0, end - left))
    return (*start, *extent)


def mapped_strip(size, align, rect, *frames):
    """Nearest native samples avoid smoothing the clipping and edge measurements."""
    x, y, w, h = rect
    if align["model"] == "shift":
        return [f.strip(x + align["dx"], y + align["dy"], w, h) for f in frames]
    px = np.arange(x, x + w, dtype=np.float32) - size[0] / 2
    py = np.arange(y, y + h, dtype=np.float32)[:, None] - size[1] / 2
    scale = align["scale"] + align["curve"] * (px ** 2 + py ** 2) / (max(size) / 2) ** 2
    ix = np.rint(px * (1 + scale) + size[0] / 2 + align["dx"]).astype(np.int32)
    iy = np.rint(py * (1 + scale) + size[1] / 2 + align["dy"]).astype(np.int32)
    first, last = int(iy.min()), int(iy.max())
    width, height = frames[0].size
    if first < 0 or last >= height or ix.min() < 0 or ix.max() >= width:
        raise Unsupported("radial map extends beyond native bounds")
    return [f.strip(0, first, width, last - first + 1)[iy - first, ix] for f in frames]


@dataclass
class Frame:
    size: tuple
    stream: object
    anchors: list
    alignment: dict

    def strip(self, x, y, width, height):
        pitch = self.size[0] * 3
        self.stream.seek(y * pitch)
        data = self.stream.read(height * pitch)
        return np.frombuffer(data, np.uint8).reshape(height, -1, 3)[:, x:x + width]


@contextmanager
def stage(path, reference=None, *, same_source=False):
    """Decode once. Retain packed RGB on temporary storage, never four decoded frames."""
    with tempfile.TemporaryFile() as stream:
        with Image.open(path) as image:
            if image.mode not in ("RGB", "RGBA") or image.getexif().get(274, 1) != 1:
                raise Unsupported("expected upright RGB or opaque RGBA pixels")
            align = register(reference, image, same_source) if reference else {}
            anchors = [] if same_source else landmarks(image)
            size = image.size
            for y in range(0, image.height, 128):
                tile = image.crop((0, y, image.width, min(y + 128, image.height)))
                if tile.mode == "RGBA":
                    if tile.getextrema()[3] != (255, 255):
                        raise Unsupported("transparent pixels")
                    tile = tile.convert("RGB")
                stream.write(tile.tobytes())
        del image, tile
        yield Frame(size, stream, anchors, align)
