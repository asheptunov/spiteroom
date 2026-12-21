"""Read a restricted DNG WarpRectilinear as an independent registration model.

Only unscaled, upright exports from default crops with a single radial opcode
are eligible. This module never changes a photo or learns lens coefficients.
"""
import math
import struct

import numpy as np


def _require(ok):
    if not ok:
        raise ValueError("unsupported DNG lens metadata")


def _directories(stream):
    order = {b"II": "<", b"MM": ">"}[stream.read(2)]

    def read(offset, pattern):
        stream.seek(offset)
        fmt = struct.Struct(order + pattern)
        return fmt.unpack(stream.read(fmt.size))

    magic, first = read(2, "HI")
    _require(magic == 42)

    def directory(offset):
        count, = read(offset, "H")
        _require(0 < count <= 2048)
        entries = {}
        for i in range(count):
            pos = offset + 2 + 12 * i
            tag, kind, n, value = read(pos, "HHII")
            if tag not in (256, 257, 274, 330, 50706, 50718, 50719, 50720, 50829, 51022):
                continue
            _require(tag not in entries)
            if tag == 51022:
                _require(kind == 7 and n in (88, 184))
                stream.seek(value)
                entries[tag] = stream.read(n)
                _require(len(entries[tag]) == n)
                continue
            _require(1 <= n <= 16)
            pattern = {1: "B", 3: "H", 4: "I", 5: "II", 13: "I"}[kind] * n
            data = read(pos + 8 if struct.calcsize(order + pattern) <= 4 else value, pattern)
            if kind == 5:
                _require(all(data[1::2]))
                data = tuple(a / b for a, b in zip(data[::2], data[1::2]))
            entries[tag] = data
        return entries

    root = directory(first)
    _require(len(root[50706]) == 4)
    frames = [root] + [directory(pos) for pos in root.get(330, ())]
    frame, = [d for d in frames if 51022 in d and 50720 in d]
    return root.get(274, (1,)), frame


def _lens(size, orientation, tags):
    # DNG 1.6, WarpRectilinear (opcode 1). List payloads use network order.
    data = tags[51022]
    count, op, version, flags, length, planes = struct.unpack(">6I", data[:24])
    _require(count == op == 1 and planes in (1, 3) and length == len(data) - 20)
    _require(version <= 0x01060000 and flags in (0, 1))
    values = struct.unpack(">" + "6d" * planes + "2d", data[24:])
    _require(all(map(math.isfinite, values)))
    rows = np.asarray(values[:-2]).reshape(planes, 6)
    _require(np.all(rows[:, 4:] == 0))
    # Register brightness with the green plane. Refuse unrelated per-plane
    # distortions and folds, even if a central crop would happen to match.
    k = rows[planes // 2, :4]
    _require(np.max(np.abs(rows[:, :4] - k)) < .01)
    _require(abs(k[0] - 1) <= .05 and .002 <= np.max(np.abs(k[1:])) <= .25)
    _require(k[0] + sum(min(0., k[i]) * (2*i + 1) for i in range(1, 4)) > .1)
    width, = tags[256]
    height, = tags[257]
    _require(tags.get(50829, (0, 0, height, width)) == (0, 0, height, width))
    _require(tags.get(50718, (1, 1)) == (1, 1))
    origin = np.array(tags[50719])
    crop = np.array(tags[50720])
    _require(origin.shape == crop.shape == (2,) and np.all(origin >= 0))
    _require(np.all(crop + origin <= [width, height]) and np.all(origin == np.floor(origin)))
    center = np.array(values[-2:])
    _require(np.max(abs(center - .5)) < .05)
    extent = np.array([width - 1, height - 1])
    pivot = center * extent
    radius2 = np.sum(np.maximum(pivot, extent - pivot)**2)
    _require(radius2 > 0)
    x, y = pivot - origin
    w, h = crop
    _require(0 <= x < w and 0 <= y < h)
    direction, = orientation
    _require(tuple(crop[::-1] if direction in (6, 8) else crop) == size)
    cx, cy = {1: (x, y), 3: (w-1-x, h-1-y), 6: (h-1-y, x), 8: (y, w-1-x)}[direction]
    return dict(model="dng", cx=float(cx), cy=float(cy), radius2=float(radius2),
                scale=float(k[0] - 1), curve=float(k[1]), quartic=float(k[2]), sextic=float(k[3]))


def lens(path, size):
    try:
        with path.open("rb") as stream:
            return _lens(size, *_directories(stream))
    except (KeyError, ValueError, OSError, struct.error):
        return None


def displacement(model, x, y):
    x, y = x - model["cx"], y - model["cy"]
    r = (x*x + y*y) / model["radius2"]
    d = model["scale"] + r * (model["curve"] + r * (model["quartic"] + r * model["sextic"]))
    return x*d, y*d


def search_patch(model, image, x, y, half):
    """Sample a complete search window on the reference grid, for registration only."""
    u = x + np.arange(-half, half)
    v = y + np.arange(-half, half)[:, None]
    dx, dy = displacement(model, u, v)
    u, v = u + dx, v + dy
    # Never size a crop directly from untrusted metadata. Limit each input
    # dimension to twice the search window and require all four neighbors.
    box = []
    for pos, extent in zip((u, v), image.size):
        if not np.isfinite(pos).all() or pos.min() < 0 or pos.max() >= extent - 1:
            return None
        start, end = int(pos.min()), int(pos.max()) + 2
        if end - start > 4 * half:
            return None
        box.append((start, end))
    (left, right), (top, bottom) = box
    a = np.asarray(image.crop((left, top, right, bottom)).convert("L"), dtype=np.float32)
    u, v = u - left, v - top
    i, j = u.astype(np.int32), v.astype(np.int32)
    fx, fy = (u - i).astype(np.float32), (v - j).astype(np.float32)
    return ((1 - fy) * ((1 - fx) * a[j, i] + fx * a[j, i+1])
            + fy * ((1 - fx) * a[j+1, i] + fx * a[j+1, i+1]))


def explains_shifts(model, hits, half):
    """An original translation can describe a feature away from its template center."""
    offset = np.arange(-half, half)
    for x, y, dx, dy, _ in hits:
        u, v = displacement(model, x + offset, y + offset[:, None])
        # Both components must agree at the same pixel of the original patch.
        if not np.any((abs(u + model["dx"] - dx) <= 2) & (abs(v + model["dy"] - dy) <= 2)):
            return False
    return True


def validate(model, hits, size):
    """Require broad coverage and predict every point from all remaining points."""
    if model is None or len(hits) < 10:
        return None
    hits = np.asarray(hits)
    xy = hits[:, :2] - np.asarray(size) / 2
    r = np.sum((xy / (max(size)/2))**2, axis=1)
    if np.any(np.ptp(xy, axis=0) < .45*np.asarray(size)) or r.min() > .4 or r.max() < .6:
        return None
    expected = np.column_stack(displacement(model, hits[:, 0], hits[:, 1]))
    error = hits[:, 2:4] - expected
    # Only allow a tiny isotropic crop adjustment and translation. Keep
    # distortion fixed by the file, including in every leave-one-out fit.
    local = hits[:, :2] - [model["cx"], model["cy"]]
    design = np.column_stack((local.ravel(), np.tile(np.eye(2), (len(hits), 1))))
    target = error.ravel()
    worst = 0.
    for i in range(len(hits)):
        train = np.arange(len(target)) // 2 != i
        coef = np.linalg.lstsq(design[train], target[train], rcond=None)[0]
        worst = max(worst, np.max(np.abs(design[~train] @ coef - target[~train])))
    delta, dx, dy = np.linalg.lstsq(design, target, rcond=None)[0]
    if worst > 2 or max(abs(dx), abs(dy), abs(delta)*math.sqrt(model["radius2"])) > 2:
        return None
    return dict(model, scale=model["scale"] + delta, crop_delta=delta,
                dx=float(dx), dy=float(dy), matches=len(hits),
                inliers=len(hits), held_out_max_px=float(worst),
                correlation=float(np.median(hits[:, 4])))


def inset(model, size):
    # Upper bound on radial expansion across the active rectangle. A radial
    # contraction always stays inside the rectangle because the pivot does.
    k = np.array([model[name] for name in ("scale", "curve", "quartic", "sextic")])
    roots = np.polynomial.polynomial.polyroots(k[1:] * [1, 2, 3])
    extrema = [0., 1.] + [t.real for t in roots if np.isreal(t) and 0 < t.real < 1]
    expansion = max(0., max(np.polynomial.polynomial.polyval(extrema, k)))
    result = []
    for length, center, offset in zip(size, (model["cx"], model["cy"]), (model["dx"], model["dy"])):
        worst = max(center, length - 1 - center) * expansion + abs(offset)
        result.append(math.ceil(worst))
    return result
