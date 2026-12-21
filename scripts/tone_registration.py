"""Validated native crop and radial registration for local tone comparisons."""
from contextlib import contextmanager
from dataclasses import dataclass, field
import math
import tempfile

import numpy as np
from PIL import Image

import tone_dng


def selected_dngs(root, selected):
    """Index only requested originals. Leave lens metadata unopened until a retry."""
    originals = {}
    for path in (root / "RAW").glob("*"):
        key = path.stem.upper()
        if key in selected and path.suffix.lower() == ".dng" and path.is_file():
            if key in originals:
                raise ValueError(f"multiple originals for {key}")
            originals[key] = path
    return originals


class Unsupported(ValueError):
    """An image pair cannot support a native, pixel-wise comparison."""


class Sparse(Unsupported):
    """The geometry needs more spatial evidence, not a larger tolerance."""


class SparseRadial(Sparse):
    """An inconsistent translation must remain ineligible on retry."""


HALF = 48
SEARCH = 48


def gradients(image, x, y, half):
    patch = image.crop((x - half, y - half, x + half, y + half))
    return _gradients(np.asarray(patch.convert("L"), dtype=np.float32))


def _gradients(a):
    return np.stack((a[2:-2, 4:] - a[2:-2, :-4], a[4:, 2:-2] - a[:-4, 2:-2]))


def landmarks(image, reserve=None):
    """Choose one high-gradient template per cell. Ignore featureless skies."""
    if min(image.size) < 320:
        raise Unsupported("too small for distributed native registration")
    small = np.asarray(image.reduce(8).convert("L"), dtype=np.float32)
    dy, dx = np.gradient(small)
    strength = np.hypot(dx, dy)
    primary = _grid(image, strength, 5)
    if reserve is not None:
        # Save only small templates while the reference is decoded. Never
        # count an overlapping patch as independent evidence on retry.
        for x, y, _ in primary:
            _suppress(strength, x, y)
        reserve.extend(_grid(image, strength, 12, distinct=True))
    return primary


def _suppress(strength, x, y):
    x, y = x // 8, y // 8
    span = (2 * HALF - 1) // 8
    strength[max(0, y - span):y + span + 1, max(0, x - span):x + span + 1] = -1


def _grid(image, strength, cells, distinct=False):
    margin = HALF + SEARCH + 4
    axes = [np.linspace(margin // 8, (d - margin) // 8, cells + 1, dtype=int)
            for d in image.size]
    result = []
    for top, bottom in zip(axes[1], axes[1][1:]):
        for left, right in zip(axes[0], axes[0][1:]):
            cell = strength[top:bottom, left:right]
            i, j = np.unravel_index(cell.argmax(), cell.shape)
            if distinct and cell[i, j] <= 0:
                continue
            x, y = 8 * (left + int(j)) + 4, 8 * (top + int(i)) + 4
            template = gradients(image, x, y, HALF)
            if np.mean(template ** 2) >= 9:
                result.append((x, y, template))
                if distinct:
                    _suppress(strength, x, y)
    return result


def match(template, search, *, refine=False):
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
    if refine:
        # Vertex of the parabola through the peak and its immediate neighbors.
        # A shared quantization error can hide a fractional crop shift.
        def fraction(i, j):
            left = best - score[y-j, x-i]
            right = best - score[y+j, x+i]
            return .5 * (left - right) / (left + right) if left + right > 0 else 0.

        subpixel = fraction(1, 0), fraction(0, 1)
    # A repeating texture or a single straight edge gives ambiguous matches.
    score[max(0, y - 3):y + 4, max(0, x - 3):x + 4] = -1
    if best - score.max() < .035:
        return None
    result = int(x) - valid // 2, int(y) - valid // 2, best
    return (*result, *subpixel) if refine else result


def radial(size, hits, dense=False):
    """Fit a radial displacement plus translation, preferring a cubic.

    Reject models that fail to predict the location of any held-out landmark.
    A low training residual alone is unsafe near the corners of a sparse grid.
    """
    xy = hits[:, :2] - np.asarray(size) / 2
    radius2 = np.sum((xy / (max(size) / 2)) ** 2, axis=1)
    if (len(hits) < 10 or np.any(np.ptp(xy, axis=0) < .45 * np.asarray(size))
            or radius2.min() > .4 or radius2.max() < .6):
        raise SparseRadial("inconsistent shift without enough radial coverage")
    design = np.column_stack((xy.ravel(), (xy * radius2[:, None]).ravel(),
                              np.tile(np.eye(2), (len(xy), 1))))
    target = hits[:, 2:4].ravel()
    fit = np.linalg.lstsq(design, target, rcond=None)[0]
    scale, curve, dx, dy = map(float, fit)
    if abs(scale) > .05 or not .002 <= abs(curve) <= .04:
        raise Unsupported("unsupported scaling or lens geometry")
    worst = _held_out_error(design, target)
    extra = {}
    # A cubic displacement can underfit the corners. Only add another
    # term with ample evidence near the center and at the extremes.
    if (worst > 2 and dense and len(hits) >= 30
            and np.all(np.ptp(xy, axis=0) >= .6 * np.asarray(size))
            and radius2.min() <= .2 and radius2.max() >= .9
            and np.count_nonzero(radius2 >= .8) >= 2):
        extended = np.column_stack((design, (xy * radius2[:, None] ** 2).ravel()))
        params = np.linalg.lstsq(extended, target, rcond=None)[0]
        scale, curve, dx, dy, quartic = map(float, params)
        corner2 = sum((d / max(size)) ** 2 for d in size)
        if (abs(scale) > .05 or not .002 <= abs(curve) <= .04
                or abs(quartic) > .01 or abs(curve + quartic * corner2) > .04):
            raise Unsupported("unsupported higher-order lens geometry")
        worst = _held_out_error(extended, target)
        extra["quartic"] = quartic
    if worst > 2:
        raise Unsupported(f"unreliable radial registration (held-out error {worst:.2f} px)")
    return dict(model="radial", dx=dx, dy=dy, scale=scale, curve=curve,
                matches=len(hits), inliers=len(hits), held_out_max_px=worst,
                correlation=float(np.median(hits[:, 4])), **extra)


def _held_out_error(design, target):
    worst = 0.
    for i in range(len(target) // 2):
        mask = np.arange(len(target)) // 2 != i
        pred = np.linalg.lstsq(design[mask], target[mask], rcond=None)[0]
        worst = max(worst, float(np.abs(design[~mask] @ pred - target[~mask]).max()))
    return worst


def register(reference, image, same_source=False, *, dng=None):
    """Map a reference coordinate to (x + dx, y + dy) in the new export."""
    w, h = reference.size
    if same_source and image.size != (w, h):
        raise Unsupported("dimensions changed within an edit series")
    if any(abs(a - b) > .05 * a for a, b in zip((w, h), image.size)):
        raise Unsupported("check orientation, resize or crop")
    cx, cy = ((a - b) // 2 for a, b in zip(image.size, reference.size))
    radius = 8 if same_source else SEARCH
    hits = _matches(reference.anchors, image, cx, cy, radius)
    try:
        return _register(reference, image, same_source, hits, cx, cy, radius)
    except Unsupported:
        # Only an explicit original and native, equal-sized defaults can
        # supply a geometry prior. Never excuse changes within an edit series.
        if dng is not None and not same_source and image.size == reference.size:
            lens = tone_dng.lens(dng, reference.size)
            validated = tone_dng.validate(lens, hits, reference.size)
            if validated is not None:
                return validated
            if lens is not None:
                retry = _dng_retry(reference, image, lens, hits)
                if retry is not None:
                    return retry
        raise


def _dng_retry(reference, image, lens, original):
    """Resolve local scale bias without losing evidence from the translation search."""
    old = {(x, y) for x, y, *_ in original}
    whole, refined = [], []
    for anchors in (reference.anchors, reference.reserve):
        for x, y, template in anchors:
            patch = tone_dng.search_patch(lens, image, x, y, HALF + SEARCH)
            if patch is None:
                continue
            found = match(template, _gradients(patch), refine=True)
            if found is None:
                continue
            u, v, score, fx, fy = found
            # Match offsets are in the warped grid. Evaluate the full map
            # at the displaced point to recover native engine coordinates.
            for hits, i, j in ((whole, u, v), (refined, u + fx, v + fy)):
                dx, dy = tone_dng.displacement(lens, x + i, y + j)
                hits.append((x, y, i + dx, j + dy, score))

        # Keep every previously matched center, including reserve matches.
        # Never count two measurements of one center as independent evidence.
        if not old.issubset({hit[:2] for hit in whole}):
            continue
        coarse = tone_dng.validate(lens, whole, reference.size)
        if coarse is None:
            continue
        precise = tone_dng.validate(lens, refined, reference.size)
        if precise is not None and all(tone_dng.explains_shifts(fit, original, HALF)
                                       for fit in (coarse, precise)):
            return dict(precise, landmark_retry="warped")
        return None
    return None


def _register(reference, image, same_source, hits, cx, cy, radius):
    try:
        return _alignment(reference.size, hits, same_source)
    except Sparse as exc:
        # Retain every original observation and all thresholds. In
        # particular, never dilute a failed radial fit into a translation.
        more = _matches(reference.reserve, image, cx, cy, radius)
        if not more:
            raise
        hits.extend(more)
        if isinstance(exc, SparseRadial):
            return radial(reference.size, np.asarray(hits), dense=True)
        return _alignment(reference.size, hits, same_source, dense=True)


def _matches(anchors, image, cx, cy, radius):
    hits = []
    for x, y, template in anchors:
        i, j = x + cx, y + cy
        if min(i, j, image.width - i, image.height - j) < HALF + radius:
            continue
        found = match(template, gradients(image, i, j, HALF + radius))
        if found:
            dx, dy, score = found
            hits.append((x, y, dx + cx, dy + cy, score))
    return hits


def _alignment(size, hits, same_source, dense=False):
    if len(hits) < 5:
        raise Sparse(f"only {len(hits)} unambiguous matches")
    hits = np.asarray(hits)
    offsets = hits[:, 2:4]
    shift = np.rint(np.median(offsets, axis=0)).astype(int)
    residual = np.max(np.abs(offsets - shift), axis=1)
    good = hits[residual <= 1]
    if len(good) < max(5, .85 * len(hits)):
        if not same_source:
            return radial(size, hits, dense=dense)
        raise Unsupported(f"inconsistent shift ({len(good)}/{len(hits)} agree)")
    dx, dy = map(int, shift)
    if same_source and (dx or dy):
        raise Unsupported("framing changed within an edit series")
    if np.any(np.ptp(good[:, :2], axis=0) < .30 * np.asarray(size)):
        raise Sparse("matches too concentrated to check geometry")
    return dict(model="shift", dx=dx, dy=dy, matches=len(hits), inliers=len(good),
                correlation=float(np.median(good[:, 4])))


def overlap(size, engine):
    """Conservative inner rectangle, excluding any outward lens displacement."""
    align = engine.alignment
    if align["model"] == "dng":
        x, y = tone_dng.inset(align, size)
        return x, y, max(0, size[0] - 2*x), max(0, size[1] - 2*y)
    radius2 = sum((d / max(size)) ** 2 for d in size)
    expansion = max(0., align.get("scale", 0.)
                    + max(0., align.get("curve", 0.) * radius2)
                    + max(0., align.get("quartic", 0.) * radius2 ** 2))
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
    if align["model"] == "dng":
        px = np.arange(x, x + w)
        py = np.arange(y, y + h)[:, None]
        dx, dy = tone_dng.displacement(align, px, py)
        ix = np.rint(px + dx + align["dx"]).astype(np.int32)
        iy = np.rint(py + dy + align["dy"]).astype(np.int32)
        return _gather(frames, ix, iy)
    px = np.arange(x, x + w, dtype=np.float32) - size[0] / 2
    py = np.arange(y, y + h, dtype=np.float32)[:, None] - size[1] / 2
    scale = align["scale"] + align["curve"] * (px ** 2 + py ** 2) / (max(size) / 2) ** 2
    if "quartic" in align:
        radius2 = (px ** 2 + py ** 2) / (max(size) / 2) ** 2
        scale += align["quartic"] * radius2 ** 2
    ix = np.rint(px * (1 + scale) + size[0] / 2 + align["dx"]).astype(np.int32)
    iy = np.rint(py * (1 + scale) + size[1] / 2 + align["dy"]).astype(np.int32)
    return _gather(frames, ix, iy)


def _gather(frames, ix, iy):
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
    reserve: list = field(default_factory=list)

    def strip(self, x, y, width, height):
        pitch = self.size[0] * 3
        self.stream.seek(y * pitch)
        data = self.stream.read(height * pitch)
        return np.frombuffer(data, np.uint8).reshape(height, -1, 3)[:, x:x + width]


@contextmanager
def stage(path, reference=None, *, same_source=False, dng=None, geometry_control=None):
    """Decode once. Retain packed RGB on temporary storage, never four decoded frames."""
    with tempfile.TemporaryFile() as stream:
        with Image.open(path) as image:
            if image.mode not in ("RGB", "RGBA") or image.getexif().get(274, 1) != 1:
                raise Unsupported("expected upright RGB or opaque RGBA pixels")
            align = register(reference, image, same_source, dng=dng) if reference else {}
            # Same-head variants must pass both the independent reference
            # registration and a zero-shift check against the control.
            if geometry_control is not None:
                try:
                    register(geometry_control, image, same_source=True)
                except Unsupported as exc:
                    raise Unsupported(f"geometry control: {exc}") from exc
            reserve = []
            anchors = [] if same_source else landmarks(image, reserve)
            size = image.size
            for y in range(0, image.height, 128):
                tile = image.crop((0, y, image.width, min(y + 128, image.height)))
                if tile.mode == "RGBA":
                    if tile.getextrema()[3] != (255, 255):
                        raise Unsupported("transparent pixels")
                    tile = tile.convert("RGB")
                stream.write(tile.tobytes())
        del image, tile
        yield Frame(size, stream, anchors, align, reserve)
