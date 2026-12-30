"""Measure slider changes inside chart patches and across isolated vertical edges.

All d columns are edited minus control. ref_ columns apply the same measurements
to the reference renderer's own pair. Blank cells mean unavailable, including
hue on near-neutral patches. Use response_error for the mean pixelwise distance
between the two Lab change vectors, in CIE76 units. It assumes aligned images,
so independent grain can raise this distance even at matching noise levels.
"""

import numpy as np

from score_lr_asks import lab
from slider_charts import EDGES, HEIGHT, REGIONS, WIDTH

DELTAS = ("dL", "da", "db", "dC", "dh_deg", "d_clip_pct", "d_detail_luma", "d_detail_chroma",
          "d_contrast", "d_halo", "d_halo_px", "d_fringe")
FIELDS = ("region", *DELTAS, *("ref_" + key for key in DELTAS), "response_error")
RADIUS = 96


def patch(rgb, pixels):
    """Mean Lab and its chroma/hue. Clip counts pixels with any 0 or 255 channel.

    Detail is RMS adjacent-pixel difference divided by sqrt(2), pooled over
    horizontal and vertical neighbors. For uncorrelated noise this estimates
    its standard deviation in L* and the combined RMS noise in a* and b*.
    """
    light, a, b = pixels.mean(axis=(0, 1))
    chroma = np.hypot(a, b)
    power = sum((np.diff(pixels, axis=axis) ** 2).mean(axis=(0, 1)) for axis in (0, 1)) / 4
    return dict(dL=light, da=a, db=b, dC=chroma,
                dh_deg=np.degrees(np.arctan2(b, a)) if chroma >= 2 else None,
                d_clip_pct=100 * np.any((rgb == 0) | (rgb == 255), axis=2).mean(),
                d_detail_luma=np.sqrt(power[0]), d_detail_chroma=np.sqrt(power[1:].sum()))


def edge(pixels):
    """Average along the edge and estimate its two plateaus from the outer 16 px.

    Contrast is the absolute L* step. Halo is peak L* beyond either plateau,
    halo_px counts columns exceeding either by >1 L*. Fringe is peak distance
    in a*b* from the segment joining the two plateau colors, including a
    single-pixel fringe at the transition.
    """
    profile = pixels.mean(axis=0)
    left, right = profile[:16].mean(axis=0), profile[-16:].mean(axis=0)
    low, high = sorted((left[0], right[0]))
    light = profile[16:-16, 0]
    excess = abs(light - light.clip(low, high))
    chroma = profile[16:-16, 1:] - left[1:]
    step = right[1:] - left[1:]
    mix = (chroma @ step / max(step @ step, 1e-12)).clip(0, 1)
    distance = np.linalg.norm(chroma - mix[:, None] * step, axis=1)
    return dict(d_contrast=high - low, d_halo=excess.max(), d_halo_px=np.count_nonzero(excess > 1),
                d_fringe=distance.max())


def response(before, after, is_edge):
    start, end = lab(before), lab(after)
    a, b = (edge(start), edge(end)) if is_edge else (patch(before, start), patch(after, end))
    deltas = {}
    for name in a:
        if a[name] is None or b[name] is None:
            continue
        change = b[name] - a[name]
        if name == "dh_deg":
            change = (change + 180) % 360 - 180
        deltas[name] = float(change)
    return deltas, end - start


def windows(chart):
    for name, (x0, y0, x1, y1) in REGIONS[chart].items():
        yield name, np.s_[y0:y1, x0:x1], False
    for name, (x, y0, y1) in EDGES[chart].items():
        yield "edge-" + name, np.s_[y0:y1, x-RADIUS:x+RADIUS], True


def measure(chart, baseline, edited, ref_base=None, ref_edit=None):
    """Return one CSV row per chart window from registered full-size sRGB byte images."""
    if (ref_base is None) != (ref_edit is None):
        raise ValueError("provide both reference renders or neither")
    images = (baseline, edited) if ref_base is None else (baseline, edited, ref_base, ref_edit)
    for image in images:
        if not isinstance(image, np.ndarray) or image.shape != (HEIGHT, WIDTH, 3) or image.dtype != np.uint8:
            raise ValueError(f"expected {WIDTH}x{HEIGHT} RGB bytes")
    rows = []
    for name, crop, is_edge in windows(chart):
        row = dict.fromkeys(FIELDS)
        row["region"] = name
        ours, change = response(baseline[crop], edited[crop], is_edge)
        row.update(ours)
        if ref_base is not None:
            reference, target = response(ref_base[crop], ref_edit[crop], is_edge)
            row.update({"ref_" + key: value for key, value in reference.items()})
            row["response_error"] = float(np.linalg.norm(change - target, axis=2).mean())
        rows.append(row)
    return rows
