#!/usr/bin/env python3
"""Generate Spiteroom brand assets from the source artwork.

The source PNGs are opaque white with line art drawn on top. The cat's own fur
is the *same* pure white as the background, so a global colour key would punch
holes through the subject. Instead we flood-fill transparency inwards from the
image border: only white connected to the edge is background.

Run after changing anything in `source/`:

    python assets/brand/generate.py

Outputs are committed, so a normal build never needs Python or Pillow.
"""

from __future__ import annotations

import io
import math
import struct
import sys
from collections import deque
from pathlib import Path

try:
    import numpy as np
    from PIL import Image, ImageDraw, ImageFilter, ImageFont
except ImportError:  # pragma: no cover - developer tooling only
    sys.exit("this script needs Pillow and numpy: pip install pillow numpy")

HERE = Path(__file__).parent
SOURCE = HERE / "source"

# A pixel counts as background only if every channel is at least this bright.
# The artwork's anti-aliased edges fall below it, so outlines stay crisp.
WHITE_CUTOFF = 250


def alpha_from_background(path: Path) -> Image.Image:
    """Return the artwork with edge-connected white turned transparent."""
    rgb = np.array(Image.open(path).convert("RGB"))
    height, width, _ = rgb.shape

    whiteish = (rgb >= WHITE_CUTOFF).all(axis=2)

    # Breadth-first flood from every border pixel that is itself whiteish.
    background = np.zeros((height, width), dtype=bool)
    queue: deque[tuple[int, int]] = deque()

    def push(y: int, x: int) -> None:
        if 0 <= y < height and 0 <= x < width and whiteish[y, x] and not background[y, x]:
            background[y, x] = True
            queue.append((y, x))

    for x in range(width):
        push(0, x)
        push(height - 1, x)
    for y in range(height):
        push(y, 0)
        push(y, width - 1)

    while queue:
        y, x = queue.popleft()
        push(y - 1, x)
        push(y + 1, x)
        push(y, x - 1)
        push(y, x + 1)

    rgba = np.dstack([rgb, np.where(background, 0, 255).astype(np.uint8)])
    return Image.fromarray(rgba, "RGBA")


# Scanning artefacts leave a handful of near-invisible specks in the margins.
# They are opaque enough to defeat `getbbox`, which would then "trim" to nearly
# the original canvas and leave the subject stranded in dead space.
#
# Size alone does not separate them from every stroke, and distance alone misses
# faint 30-90 px smudges sitting just off the cheek that push the icon crop
# into the top-left corner. Keeping anything touching the main subject, plus
# substantial pieces (>= 200 px, such as wordmark letters) within cluster reach,
# trims stray smudges without dropping artwork.
SPECK_PIXELS = 8
STRAY_SMUDGE_PIXELS = 200

# As a fraction of the largest component's diagonal.
NEAR_ART_DISTANCE = 0.05
CLUSTER_DISTANCE = 0.35


def _components(mask: np.ndarray) -> list[np.ndarray]:
    """Label 4-connected opaque regions, returning each one's pixel mask."""
    height, width = mask.shape
    seen = np.zeros_like(mask, dtype=bool)
    out: list[np.ndarray] = []

    for start_y in range(height):
        for start_x in range(width):
            if not mask[start_y, start_x] or seen[start_y, start_x]:
                continue
            blob = np.zeros_like(mask, dtype=bool)
            stack = [(start_y, start_x)]
            seen[start_y, start_x] = True
            while stack:
                y, x = stack.pop()
                blob[y, x] = True
                for ny, nx in ((y - 1, x), (y + 1, x), (y, x - 1), (y, x + 1)):
                    if 0 <= ny < height and 0 <= nx < width:
                        if mask[ny, nx] and not seen[ny, nx]:
                            seen[ny, nx] = True
                            stack.append((ny, nx))
            out.append(blob)
    return out


def _bounds(blob: np.ndarray) -> tuple[int, int, int, int]:
    rows = np.flatnonzero(blob.any(axis=1))
    cols = np.flatnonzero(blob.any(axis=0))
    return rows[0], rows[-1], cols[0], cols[-1]


def _gap(a: tuple[int, int, int, int], b: tuple[int, int, int, int]) -> float:
    """Edge-to-edge distance between two bounding boxes (0 if they overlap)."""
    dy = max(0, max(a[0] - b[1], b[0] - a[1]))
    dx = max(0, max(a[2] - b[3], b[2] - a[3]))
    return float(np.hypot(dy, dx))


def trimmed(image: Image.Image) -> Image.Image:
    """Crop to the artwork cluster, discarding stray specks in the margins."""
    alpha = np.array(image.getchannel("A")) > 0
    blobs = [b for b in _components(alpha) if b.sum() >= SPECK_PIXELS]
    if not blobs:
        return image

    main = max(blobs, key=lambda b: b.sum())
    main_box = _bounds(main)
    reach = np.hypot(main_box[1] - main_box[0], main_box[3] - main_box[2])

    kept = main.copy()
    for blob in blobs:
        gap = _gap(_bounds(blob), main_box)
        if gap <= reach * NEAR_ART_DISTANCE or (
            int(blob.sum()) >= STRAY_SMUDGE_PIXELS and gap <= reach * CLUSTER_DISTANCE
        ):
            kept |= blob

    top, bottom, left, right = _bounds(kept)
    return image.crop((left, top, right + 1, bottom + 1))


# The top bar is a thin horizontal strip: a whole square head there forces the
# bar taller than the menus need. A slice through the eyes reads at that aspect
# instead -- the cat looking out over the workspace rather than sitting in it.
#
# The eyes are found rather than hard-coded, so a re-exported source (which
# would shift every pixel coordinate) still crops correctly: they are the only
# strongly saturated gold in otherwise white-and-sepia line art.
EYE_SATURATION = 0.55
EYE_MIN_RED = 150
EYE_MAX_BLUE = 120

# Band height as a multiple of the eyes' own vertical extent. The crop is
# vertical only -- the full width is kept -- so a shorter band is a *wider*
# one, and this is the knob for how prominent the mark is in the top bar. Just
# over 1.0 keeps both eyes whole while cutting the brow and muzzle that would
# otherwise set a minimum height.
EYE_BAND_HEIGHT = 1.3


def _eye_rows(image: Image.Image) -> tuple[int, int]:
    """Top and bottom row of the cat's eyes."""
    rgba = np.array(image).astype(int)
    rgb = rgba[:, :, :3]
    brightest = rgb.max(axis=2)
    saturation = np.where(brightest > 0, (brightest - rgb.min(axis=2)) / np.maximum(brightest, 1), 0)
    gold = (
        (saturation > EYE_SATURATION)
        & (rgba[:, :, 0] > EYE_MIN_RED)
        & (rgba[:, :, 2] < EYE_MAX_BLUE)
        & (rgba[:, :, 3] > 0)
    )
    rows = np.flatnonzero(gold.any(axis=1))
    if rows.size == 0:  # pragma: no cover - would mean the art lost its eyes
        raise SystemExit("could not find the eyes in the source artwork")
    return int(rows[0]), int(rows[-1])


def eye_band(image: Image.Image) -> Image.Image:
    """Crop a wide horizontal slice centred on the eyes."""
    top_eye, bottom_eye = _eye_rows(image)
    centre = (top_eye + bottom_eye) // 2
    half = int((bottom_eye - top_eye) * EYE_BAND_HEIGHT / 2)
    band = image.crop((0, max(0, centre - half), image.width, min(image.height, centre + half)))

    opaque = np.array(band.getchannel("A")) > 0
    cols = np.flatnonzero(opaque.any(axis=0))
    rows = np.flatnonzero(opaque.any(axis=1))
    return band.crop((int(cols[0]), int(rows[0]), int(cols[-1]) + 1, int(rows[-1]) + 1))


def fit(image: Image.Image, size: tuple[int, int], pad: int = 0) -> Image.Image:
    """Contain `image` inside `size` on a transparent canvas, centred."""
    box_w, box_h = size[0] - 2 * pad, size[1] - 2 * pad
    art = image.copy()
    art.thumbnail((box_w, box_h), Image.LANCZOS)
    canvas = Image.new("RGBA", size, (0, 0, 0, 0))
    canvas.paste(art, ((size[0] - art.width) // 2, (size[1] - art.height) // 2), art)
    return canvas


def square_icon(image: Image.Image, size: int) -> Image.Image:
    """Centre the art on a square opaque canvas with a small margin."""
    art = fit(image, (size, size), pad=max(1, size // 32))
    return Image.alpha_composite(Image.new("RGBA", art.size, "white"), art)


def _rounded_squircle_sdf(size: int, box_size: float, corner_radius: float) -> np.ndarray:
    """Signed distance to a macOS HIG squircle with straight sides and smooth corners."""
    coords = (np.arange(size, dtype=np.float32) + 0.5) - size / 2.0
    yy, xx = np.meshgrid(coords, coords, indexing="ij")
    half = box_size / 2.0
    # Blend a rounded rectangle (straight sides) with a slight superellipse lift at
    # the corners so the silhouette matches Apple's continuous-corner macOS icon grid.
    inner = half - corner_radius
    qx = np.maximum(np.abs(xx) - inner, 0.0)
    qy = np.maximum(np.abs(yy) - inner, 0.0)
    # p=2.35 softens the circle-to-line tangent jump without bowing the straight edges.
    corner_p = 2.35
    outside_dist = (qx**corner_p + qy**corner_p) ** (1.0 / corner_p)
    inside_dist = np.minimum(np.maximum(np.abs(xx) - inner, np.abs(yy) - inner), 0.0)
    return outside_dist + inside_dist - corner_radius


def macos_icon(image: Image.Image, size: int) -> Image.Image:
    """Render a macOS HIG app icon (824/1024 squircle, shadow, rim, centered art)."""
    work = max(size, 1024)
    scale = work / 1024.0
    box = 824.0 * scale
    radius = 185.4 * scale

    sdf = _rounded_squircle_sdf(work, box, radius)
    mask_f = np.clip(0.5 - sdf, 0.0, 1.0)
    mask_u8 = (mask_f * 255.0).round().astype(np.uint8)

    canvas = Image.new("RGBA", (work, work), (0, 0, 0, 0))

    # Soft macOS drop shadow contained cleanly within the 100 px outer icon margin.
    shadow_alpha = Image.fromarray((mask_f * 72.0).round().astype(np.uint8), "L")
    shadow_shifted = Image.new("L", (work, work), 0)
    shadow_shifted.paste(shadow_alpha, (0, round(12 * scale)))
    shadow_blurred = shadow_shifted.filter(ImageFilter.GaussianBlur(radius=14 * scale))
    shadow_layer = Image.new("RGBA", (work, work), (18, 20, 16, 0))
    shadow_layer.putalpha(shadow_blurred)
    canvas = Image.alpha_composite(canvas, shadow_layer)

    # Subtle paper-white gradient card (#FFFFFD top -> #F2F0EA bottom).
    yy = np.linspace(0.0, 1.0, work, dtype=np.float32)[:, None]
    t = np.clip((yy - 0.10) / 0.80, 0.0, 1.0)
    top_rgb = np.array([255.0, 255.0, 253.0], dtype=np.float32)
    bot_rgb = np.array([242.0, 240.0, 234.0], dtype=np.float32)
    card_rgb = top_rgb * (1.0 - t) + bot_rgb * t
    card_rgba = np.zeros((work, work, 4), dtype=np.uint8)
    card_rgba[:, :, :3] = np.broadcast_to(card_rgb[:, None, :], (work, work, 3)).round().astype(np.uint8)
    card_rgba[:, :, 3] = mask_u8
    card_img = Image.fromarray(card_rgba, "RGBA")

    # Center the cat optically inside the squircle (ears taper upward, so nudge +8 px).
    art_box = round(704 * scale)
    art = image.copy()
    art.thumbnail((art_box, art_box), Image.LANCZOS)
    ax = (work - art.width) // 2
    ay = (work - art.height) // 2 + round(8 * scale)
    art_layer = Image.new("RGBA", (work, work), (0, 0, 0, 0))
    art_layer.paste(art, (ax, ay), art)
    art_arr = np.array(art_layer)
    art_arr[:, :, 3] = (art_arr[:, :, 3].astype(np.float32) * mask_f).round().astype(np.uint8)
    card_img = Image.alpha_composite(card_img, Image.fromarray(art_arr, "RGBA"))

    # Subtle top specular inner rim + outer hairline outline for crisp dark/light edges.
    inner_ring = np.clip(1.0 - np.abs(sdf + 1.6 * scale) / (1.8 * scale), 0.0, 1.0) * mask_f
    top_weight = np.clip(1.0 - yy * 1.4, 0.0, 1.0)
    bot_weight = np.clip((yy - 0.55) / 0.45, 0.0, 1.0)
    bevel_rgba = np.zeros((work, work, 4), dtype=np.float32)
    bevel_rgba[:, :, :3] = 255.0
    bevel_rgba[:, :, 3] = inner_ring * (top_weight * 215.0 + 45.0)
    card_img = Image.alpha_composite(
        card_img, Image.fromarray(np.clip(bevel_rgba, 0, 255).astype(np.uint8), "RGBA")
    )

    outer_ring = np.exp(-(((sdf + 0.2 * scale) / (1.15 * scale)) ** 2))
    outline_rgba = np.zeros((work, work, 4), dtype=np.uint8)
    outline_rgba[:, :, :3] = (37, 37, 31)
    outline_rgba[:, :, 3] = np.clip(outer_ring * (34.0 + bot_weight * 28.0), 0, 255).round().astype(np.uint8)
    card_img = Image.alpha_composite(card_img, Image.fromarray(outline_rgba, "RGBA"))

    canvas = Image.alpha_composite(canvas, card_img)
    if size != work:
        canvas = canvas.resize((size, size), Image.LANCZOS)
    return canvas


# macOS DMG installer window dimensions in points. Must stay in sync with
# `scripts/style_macos_dmg.py` (660x420 content area; icons at x=192 and x=468, y=232).
DMG_PT_SIZE = (660, 420)


def _load_dmg_font(size_px: int, semibold: bool) -> ImageFont.FreeTypeFont:
    """Load macOS SF Pro when available, falling back to standard sans-serif fonts."""
    sf = Path("/System/Library/Fonts/SFNS.ttf")
    if sf.is_file():
        font = ImageFont.truetype(str(sf), size_px)
        font.set_variation_by_name("Semibold" if semibold else "Regular")
        return font
    fallbacks = (
        [
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
        ]
        if semibold
        else [
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        ]
    )
    for candidate in fallbacks:
        if Path(candidate).is_file():
            return ImageFont.truetype(candidate, size_px)
    return ImageFont.load_default()


def _peeking_cat_art(source_path: Path) -> Image.Image:
    """Extract the upper ears-and-eyes slice of the cat with solid opaque white fur."""
    src_rgb = Image.open(source_path).convert("RGB")
    untrimmed = alpha_from_background(source_path)
    alpha = np.array(untrimmed.getchannel("A")) > 0
    blobs = [b for b in _components(alpha) if b.sum() >= SPECK_PIXELS]
    main_blob = max(blobs, key=lambda b: b.sum())
    main_box = _bounds(main_blob)
    reach = np.hypot(main_box[1] - main_box[0], main_box[3] - main_box[2])
    kept = main_blob.copy()
    for blob in blobs:
        gap = _gap(_bounds(blob), main_box)
        if gap <= reach * NEAR_ART_DISTANCE or (
            int(blob.sum()) >= STRAY_SMUDGE_PIXELS and gap <= reach * CLUSTER_DISTANCE
        ):
            kept |= blob
    top, bottom, left, right = _bounds(kept)
    crop_h = round((bottom - top + 1) * 0.70)
    rgb_crop = np.array(src_rgb.crop((left, top, right + 1, top + crop_h)))

    whiteish = (rgb_crop >= 248).all(axis=2)
    ink = ~whiteish
    h_c, w_c = whiteish.shape
    barrier = np.array(Image.fromarray((ink.astype(np.uint8) * 255)).filter(ImageFilter.MaxFilter(5))) > 0

    outside = np.zeros((h_c, w_c), dtype=bool)
    queue: deque[tuple[int, int]] = deque()
    for x in range(w_c):
        if not barrier[0, x]:
            outside[0, x] = True
            queue.append((0, x))
    for y in range(h_c):
        for x in (0, w_c - 1):
            if not barrier[y, x] and not outside[y, x]:
                outside[y, x] = True
                queue.append((y, x))

    # Below the brow bridge, interpolate outer cheek bounds so intentional line
    # breaks in the hand-drawn fur never let background tint bleed into the face.
    brow_y = round(h_c * 0.56)
    left_bound = np.full(h_c, w_c, dtype=int)
    right_bound = np.full(h_c, -1, dtype=int)
    l_ys: list[int] = []
    l_xs: list[int] = []
    r_ys: list[int] = []
    r_xs: list[int] = []
    for y in range(brow_y, h_c):
        cols = np.flatnonzero(ink[y])
        if cols.size:
            if cols[0] < w_c * 0.20:
                l_ys.append(y)
                l_xs.append(int(cols[0]))
            if cols[-1] > w_c * 0.72:
                r_ys.append(y)
                r_xs.append(int(cols[-1]))
    ys = np.arange(brow_y, h_c)
    if l_ys:
        left_bound[brow_y:] = np.round(np.interp(ys, l_ys, l_xs)).astype(int)
    if r_ys:
        right_bound[brow_y:] = np.round(np.interp(ys, r_ys, r_xs)).astype(int)

    while queue:
        cy, cx = queue.popleft()
        for ny, nx in ((cy - 1, cx), (cy + 1, cx), (cy, cx - 1), (cy, cx + 1)):
            if 0 <= ny < h_c and 0 <= nx < w_c and not outside[ny, nx] and not barrier[ny, nx]:
                if ny >= brow_y and left_bound[ny] <= nx <= right_bound[ny]:
                    continue
                outside[ny, nx] = True
                queue.append((ny, nx))

    outside_expanded = (
        np.array(Image.fromarray((outside.astype(np.uint8) * 255)).filter(ImageFilter.MaxFilter(5))) > 0
    )
    bg_mask = outside_expanded & whiteish
    rgba = np.dstack([rgb_crop, np.where(bg_mask, 0, 255).astype(np.uint8)])
    return Image.fromarray(rgba, "RGBA")


def dmg_backgrounds(source_path: Path) -> tuple[Image.Image, Image.Image]:
    """Render the macOS DMG installer background at 1x (660x420) and 2x (1320x840)."""
    pt_w, pt_h = DMG_PT_SIZE
    ss = 4
    w, h = pt_w * ss, pt_h * ss

    yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
    yn = yy / (h - 1)
    xn = xx / (w - 1)

    # Warm ivory paper fading gently into pale Spiteroom sage at the bottom.
    t = np.clip((yn - 0.30) / 0.70, 0.0, 1.0) ** 1.35
    top_rgb = np.array([247.0, 246.0, 241.0], dtype=np.float32)
    bot_rgb = np.array([229.0, 237.0, 206.0], dtype=np.float32)
    rgb = top_rgb[None, None, :] * (1.0 - t[:, :, None]) + bot_rgb[None, None, :] * t[:, :, None]

    # Soft center spotlight behind the icon row.
    dist = np.sqrt(((xn - 0.5) * 1.0) ** 2 + ((yn - 0.55) * 1.1) ** 2)
    glow = np.exp(-((dist / 0.52) ** 2)) * 0.25
    rgb = rgb * (1.0 - glow[:, :, None]) + np.array([252.0, 252.0, 249.0], dtype=np.float32) * glow[:, :, None]

    # Deterministic triangular dither prevents 8-bit gradient banding.
    rng = np.random.default_rng(19)
    noise = (rng.random(rgb.shape) - rng.random(rgb.shape)) * 0.5
    base = Image.fromarray(np.clip(np.round(rgb + noise), 0, 255).astype(np.uint8), "RGB").convert("RGBA")

    # Peeking cat ears + golden eyes looking up between the two icons.
    cat_src = _peeking_cat_art(source_path)
    target_w = round(190 * ss)
    target_h = round(cat_src.height * (target_w / cat_src.width))
    cat_resized = cat_src.resize((target_w, target_h), Image.LANCZOS)
    cat_x = round(w / 2 - target_w / 2 + 6 * ss)
    cat_y = h - target_h

    shadow_alpha = cat_resized.getchannel("A").filter(ImageFilter.GaussianBlur(radius=3.5 * ss))
    shadow_arr = np.zeros((target_h, target_w, 4), dtype=np.uint8)
    shadow_arr[:, :, :3] = (68, 78, 52)
    shadow_arr[:, :, 3] = (np.array(shadow_alpha).astype(np.float32) * 0.13).astype(np.uint8)
    cat_layer = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    cat_layer.paste(Image.fromarray(shadow_arr, "RGBA"), (cat_x, cat_y), shadow_alpha)
    cat_layer.paste(cat_resized, (cat_x, cat_y), cat_resized)
    base = Image.alpha_composite(base, cat_layer)

    overlay = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    draw = ImageDraw.Draw(overlay)

    def draw_centered(cy_pt: float, text: str, font: ImageFont.FreeTypeFont, fill: tuple[int, int, int, int], track_pt: float = 0.0) -> None:
        bbox = draw.textbbox((0, 0), text, font=font)
        th = bbox[3] - bbox[1]
        y_px = cy_pt * ss - th / 2 - bbox[1]
        if abs(track_pt) < 1e-6:
            tw = bbox[2] - bbox[0]
            draw.text((w / 2 - tw / 2 - bbox[0], y_px), text, font=font, fill=fill)
            return
        advances = [font.getlength(ch) for ch in text]
        track = track_pt * ss
        total_w = sum(advances) + track * max(0, len(text) - 1)
        x_px = w / 2 - total_w / 2
        for ch, adv in zip(text, advances):
            draw.text((x_px, y_px), ch, font=font, fill=fill)
            x_px += adv + track

    draw_centered(78, "Install Spiteroom", _load_dmg_font(round(30 * ss), True), (37, 37, 31, 255), track_pt=-0.5)
    draw_centered(112, "Drag Spiteroom to Applications", _load_dmg_font(round(14 * ss), False), (95, 99, 84, 255))

    # Gently arched olive arrow connecting Spiteroom.app (x=192) to Applications (x=468).
    x0_pt, y0_pt, x1_pt, y1_pt, arch_pt = 284.0, 228.0, 376.0, 228.0, 14.0
    cx_pt, cy_pt = (x0_pt + x1_pt) / 2.0, (y0_pt + y1_pt) / 2.0 - arch_pt
    pts = [
        (
            ((1 - t_i) ** 2 * x0_pt + 2 * (1 - t_i) * t_i * cx_pt + t_i**2 * x1_pt) * ss,
            ((1 - t_i) ** 2 * y0_pt + 2 * (1 - t_i) * t_i * cy_pt + t_i**2 * y1_pt) * ss,
        )
        for t_i in (i / 80.0 for i in range(81))
    ]
    arrow_color = (68, 83, 52, 230)
    stroke = max(1, round(2.1 * ss))
    r = stroke / 2.0
    draw.line(pts, fill=arrow_color, width=stroke, joint="curve")
    for px, py in (pts[0], pts[-1]):
        draw.ellipse((px - r, py - r, px + r, py + r), fill=arrow_color)

    angle = math.atan2(y1_pt - cy_pt, x1_pt - cx_pt)
    ex, ey = pts[-1]
    spread = math.radians(29.0)
    head_len = 9.5 * ss
    for sign in (-1, 1):
        a = angle + math.pi + sign * spread
        hx, hy = ex + math.cos(a) * head_len, ey + math.sin(a) * head_len
        draw.line([(ex, ey), (hx, hy)], fill=arrow_color, width=stroke)
        draw.ellipse((hx - r, hy - r, hx + r, hy + r), fill=arrow_color)

    composed = Image.alpha_composite(base, overlay).convert("RGB")
    return (
        composed.resize((pt_w, pt_h), Image.LANCZOS),
        composed.resize((pt_w * 2, pt_h * 2), Image.LANCZOS),
    )


# macOS icon sizes, mapped to the `.icns` chunk type Finder looks for. The
# retina ("@2x") variants are the same pixels at a bigger nominal size.
ICNS_TYPES = [
    (b"icp4", 16),
    (b"icp5", 32),
    (b"ic11", 32),
    (b"icp6", 64),
    (b"ic12", 64),
    (b"ic07", 128),
    (b"ic08", 256),
    (b"ic13", 256),
    (b"ic09", 512),
    (b"ic14", 512),
    (b"ic10", 1024),
]


def write_icns(art: Image.Image, path: Path) -> None:
    """Write a macOS `.icns` directly.

    `iconutil` only exists on macOS, and the release job builds the bundle on a
    Mac -- but the icon itself is a committed asset, generated wherever this
    script runs. `.icns` is just a typed-chunk container, and modern macOS
    reads PNG-encoded chunks, so writing it by hand keeps the whole brand set
    reproducible from one command on any platform.
    """
    master = macos_icon(art, 1024)
    chunks = bytearray()
    for type_code, size in ICNS_TYPES:
        buffer = io.BytesIO()
        frame = master if size == 1024 else master.resize((size, size), Image.LANCZOS)
        frame.save(buffer, format="PNG")
        payload = buffer.getvalue()
        chunks += type_code + struct.pack(">I", len(payload) + 8) + payload

    path.write_bytes(b"icns" + struct.pack(">I", len(chunks) + 8) + bytes(chunks))


def main() -> int:
    head_logo = trimmed(alpha_from_background(SOURCE / "spiteroom-headonly-withlogo.png"))
    head_plain = trimmed(alpha_from_background(SOURCE / "spiteroom-headonly-nologo.png"))
    body = trimmed(alpha_from_background(SOURCE / "spiteroom-withbody.png"))

    # Splash / About: the wordmark variant, so it reads as branding on its own.
    # The canvas tracks the artwork's own near-square aspect -- a wide 16:9 box
    # would letterbox it into a strip of dead space.
    fit(head_logo, (880, 700), pad=24).save(HERE / "splash.png")

    # Top bar: the eye slice, so the bar stays as short as its menus.
    eye_band(head_plain).save(HERE / "eyes.png")

    # In-app marks used by the GUI at small sizes.
    square_icon(head_plain, 512).save(HERE / "icon-512.png")
    square_icon(head_plain, 256).save(HERE / "icon-256.png")

    # iPad app icon: opaque square; the system supplies the corner mask.
    ios_icon = HERE.parent.parent / "ios/app/Assets.xcassets/AppIcon.appiconset/AppIcon.png"
    square_icon(head_plain, 1024).convert("RGB").save(ios_icon)

    # About dialog gets the fuller pose, which carries the artist's credit mark.
    fit(body, (560, 720), pad=16).save(HERE / "about.png")

    # Windows .ico with the sizes Explorer and the shell actually ask for.
    icon_sizes = [16, 24, 32, 48, 64, 128, 256]
    square_icon(head_plain, 256).save(
        HERE / "spiteroom.ico",
        format="ICO",
        sizes=[(s, s) for s in icon_sizes],
    )

    write_icns(head_plain, HERE / "Spiteroom.icns")

    # macOS DMG installer background (1x + Retina 2x).
    dmg_1x, dmg_2x = dmg_backgrounds(SOURCE / "spiteroom-headonly-nologo.png")
    dmg_1x.save(HERE / "dmg-background.png", optimize=True)
    dmg_2x.save(HERE / "dmg-background@2x.png", optimize=True)

    for out in sorted(HERE.glob("*.png")) + [
        HERE / "spiteroom.ico",
        HERE / "Spiteroom.icns",
        ios_icon,
    ]:
        print(f"wrote {out.relative_to(HERE.parent.parent)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
