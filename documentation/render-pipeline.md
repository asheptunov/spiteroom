# Render pipeline

How a RAW sensor mosaic + `DevelopSettings` becomes a viewable sRGB image.
Lives in `rpe-core` (`render.rs`, `color.rs`); has no UI dependency, so it's
driven identically by the GUI preview, the CLI (`rpe render`), and tests.

## The big picture

A camera sensor doesn't record color per pixel. Each photosite sees light
through one colored filter (red, green, or blue) arranged in a repeating 2×2
**Bayer mosaic** (this sensor is `RGGB`). "Developing" a RAW means reconstructing
a full-color, display-ready image from that single-channel mosaic, plus applying
the user's adjustments. We do it in this order:

```
 decoded mosaic (u16 per photosite)
        │
        ▼
 ① Levels normalize   subtract black level, divide by white level  → [0,1]
 ② White balance      multiply R,G,B by camera (or custom temp/tint) coeffs
 ③ Demosaic           interpolate full R,G,B at every pixel
 ④ Color transform    camera-native RGB → linear sRGB (color matrix)
 ⑤ Tone               exposure (linear) + tone curve: contrast / highlights /
                      shadows / whites / blacks (display-referred, via LUT)
 ⑥ Color              vibrance / saturation (chroma scaled around luma)
 ⑦ Output             clip highlights, sRGB gamma, quantize → RGBA8
        │
        ▼
 RenderedImage { width, height, rgba }
```

All stages but crop/rotate geometry are real today. Tone ⑤ and color ⑥ operate
on the gamma-encoded value and are skipped entirely at default settings, so an
unedited photo renders byte-for-byte identically. `build_plan()` reports each
stage's status at runtime (`rpe render` prints it) so the pipeline stays
introspectable.

## Key data structures

- **`DecodedRaw`** (`raw.rs`) — the decoder's output in our own types: the `u16`
  mosaic `samples` plus `ImageMetadata`. The decoder dependency (`rawler`) is
  sealed here.
- **`ImageMetadata`** (`metadata.rs`) — everything the renderer needs about the
  sensor: `cfa_pattern` (+ `cfa_color_at(row,col)`), `white_level`,
  `black_levels`, as-shot `wb_coeffs`, the XYZ→camera `color_matrix`, and the
  `active_area` (valid region, excluding optically-masked borders).
- **`DevelopSettings`** (`develop.rs`) — the user's adjustments (pure data).
- **`RenderParams`** — render resolution control (see *Resolution* below).
- **`RenderedImage`** — the product: tightly-packed RGBA8, sRGB-encoded.
- **`Renderer`** trait — the backend seam. `CpuRenderer` is the reference
  implementation; a GPU backend could implement the same trait later.

## Algorithms

### Demosaic
The CFA is handled generically: the per-render `Frame` builds its color/black/
range tables from the pattern's repeat dimensions (`cfa_dims`), so a 2×2 Bayer
mosaic (4 cells) and a 6×6 Fuji X-Trans mosaic (36 cells) share one code path —
no pattern is hard-coded. Two reconstruction paths, chosen by
`RenderParams::downsample`:

- **Full resolution (`downsample == 1`).** For a 2×2 Bayer sensor this is
  classic **bilinear** interpolation: each output pixel keeps its own CFA color
  and averages same-colored neighbors in the 3×3 window (edges clamp). For
  larger repeats (e.g. X-Trans) a 3×3 window can miss a color, so it averages a
  pattern-sized centered block instead — softer, but guaranteed to see all
  three colors.
- **Downsampled (`downsample == n ≥ 2`) — block average.** Each output pixel
  averages all photosites of each color within an `n×n` block (the window grows
  to a full pattern period for non-Bayer sensors so every color is covered).
  Fast, parallel-friendly, and artifact-free — ideal for an interactive preview.

3-color RGB mosaics (Bayer, X-Trans) develop fully; 4-color sensors (RGBE/CYGM)
and linear (already-demosaiced) files are importable and preview via their
embedded JPEG, but aren't yet developed by this pipeline — see
`ImageMetadata::is_renderable`.

### Color: camera-native RGB → sRGB
The decoder gives an **XYZ→camera** matrix. To display we need the inverse, in
sRGB primaries (`color::cam_to_srgb`):

1. `rgb→cam = normalize(xyz→cam · sRGB→XYZ)` — compose, then scale each row to
   sum to 1.0 so a neutral signal stays neutral (this bakes in the white point).
2. `cam→rgb = inverse(rgb→cam)` — applied per pixel, in **linear light**.

White-balance multipliers and the exposure gain are applied (also in linear)
*before* this matrix. Highlights that land out of gamut / over 1.0 are pulled
back hue-preservingly (`clip_highlights`) so blown areas go neutral white rather
than shifting color. Finally the sRGB transfer function (`srgb_gamma`, the
standard piecewise 2.4 curve) encodes linear light to display values.

**White balance.** *As-shot* uses the camera's recorded multipliers. *Custom*
takes a temperature (Kelvin) + tint: `color::cct_to_xyz` finds the Planckian
white point (Kim et al.'s CCT→chromaticity approximation), and the neutralizing
camera multipliers are the reciprocal of that white's camera response
(`color_matrix · XYZ_white`), normalized to green. Higher Kelvin → warmer image
(matching the Lightroom convention).

### Tone & color
Done in **display-referred** space (after gamma), where the sliders behave
predictably. The five tonal sliders compose one curve (`ToneCurve`): blacks/
whites remap the endpoints (levels), highlights/shadows lift or recover each end
via localized smoothstep weights, and contrast blends toward an S-curve (or its
analytic inverse for negative contrast). The curve is **baked once into a 1024-
entry LUT** per render, so the hot loop is a single table lookup per channel —
4× finer than 8-bit output, so no banding. Vibrance/saturation (`ColorAdjust`)
then scale chroma around luma, with vibrance weighted by `1 − current_sat` to
spare already-saturated pixels. Both stages short-circuit when their sliders are
at zero. Output is quantized to 8-bit RGBA.

### Resolution (why previews are fast)
A 50MP full-res develop takes ~1–2s. An interactive preview doesn't need full
res, so the GUI requests `RenderParams::for_max_dim(raw, max_dim)`, which picks a
`downsample` factor so the longer side fits `max_dim`. Combined with the cheap
block-average demosaic, a fit-to-screen preview renders in well under a second.
The renderer is parallelized across scanlines with `rayon`.

## Where it's exercised
- `rpe render <id> [--out preview.png] [--max-dim N]` — develop an asset, print
  the stage plan + histogram, optionally write a PNG. This is also how the
  pipeline is validated against the real sample RAW.
- The GUI Develop pane live-renders through the same `Renderer` on a background
  thread (`develop_preview.rs`): edits to the working `DevelopSettings` are
  rendered at `for_max_dim` resolution off the UI thread, the decoded RAW is
  cached per asset, rapid slider drags are coalesced (only the newest settings
  render), and the camera JPEG is shown until the first render lands. The worker
  also computes a per-channel + luma histogram (`RenderedImage::histogram`) over
  that output, which the pane draws above the sliders — note this is the
  **display-referred** histogram (reflects every edit), distinct from the
  raw-mosaic `Histogram` that `rpe render` prints.
- `render.rs` / `color.rs` unit tests cover the math on synthetic mosaics
  (neutral-gray invariant, exposure response, WB channel shift, demosaic-path
  agreement, downsample dims, color-matrix inversion, gamma curve, the tone
  sliders' direction, saturation/vibrance, and the CCT→chromaticity model).
