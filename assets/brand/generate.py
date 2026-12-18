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
import struct
import sys
from collections import deque
from pathlib import Path

try:
    import numpy as np
    from PIL import Image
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
# Size alone does not separate them: the wordmark's letters are small blobs we
# must keep, while one corner artefact is larger than the smallest letter. What
# does separate them is position -- the real artwork forms one tight cluster,
# and the specks sit far out in the margins. So we keep the largest component
# (always the cat), then keep any other component close to it.
SPECK_PIXELS = 8

# As a fraction of the largest component's diagonal.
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
        if _gap(_bounds(blob), main_box) <= reach * CLUSTER_DISTANCE:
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
    chunks = bytearray()
    for type_code, size in ICNS_TYPES:
        buffer = io.BytesIO()
        square_icon(art, size).save(buffer, format="PNG")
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

    for out in sorted(HERE.glob("*.png")) + [
        HERE / "spiteroom.ico",
        HERE / "Spiteroom.icns",
    ]:
        print(f"wrote {out.relative_to(HERE.parent.parent)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
