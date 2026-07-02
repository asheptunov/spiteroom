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
 ⑤ Camera profile     selectable base look (Camera default / Linear): baseline
                      exposure (linear) + a base tone curve (display-referred)
 ⑥ Tone               exposure (linear) + tone curve: contrast / highlights /
                      shadows / whites / blacks — composed onto the base curve
 ⑦ Color              vibrance / saturation (chroma scaled around luma)
 ⑧ Output             clip highlights, sRGB gamma, quantize → RGBA8
        │
        ▼
 RenderedImage { width, height, rgba }
```

All stages but crop/rotate geometry are real today. `build_plan()` reports each
stage's status at runtime (`rpe render` prints it) so the pipeline stays
introspectable.

### The base camera profile (why defaults aren't flat)

A bare scene-linear→sRGB conversion reads markedly duller and darker than a
camera-matched render (Lightroom, the camera JPEG): those apply a **camera
profile** — a baseline brightness and a medium-contrast base tone curve — even
at "zero" settings. Stage ⑤ supplies a pragmatic version of that look.

The profile is a develop setting (`Profile`, a dropdown at the top of the
develop pane — Lightroom's Profile picker): **Camera default** applies the base
look and is the default; **Linear** bypasses the stage for the bare
scene-linear→sRGB render (a flat starting point, and an honest view of the
sensor data). Real per-camera profiles (#18) become further entries. The Camera
default look is:

- **Baseline exposure** (`BASE_EXPOSURE_EV`) — a linear gain folded in with the
  user's exposure slider, analogous to a DNG profile's `BaselineExposure`.
- **Base tone curve** (`base_tone`, strength `BASE_CONTRAST`) — a medium-
  contrast S-curve in display space with fixed endpoints. It's per-channel, so
  it also carries the gentle saturation a camera look has.

The user's tonal sliders are **deltas on top of this base** — the base curve and
the slider `ToneCurve` are composed into one LUT (base first), so a default
render shows the profile look and sliders move relative to it. Both constants
were fit by minimizing the perceptual difference against a Lightroom reference
(see *Parity* below); a real per-camera profile (DCP / look table) is the deeper
follow-up (issue #18).

### Parity (measuring "close to Lightroom")

`rpe-core::parity` scores a render against a reference image (e.g. a Lightroom
export of the same RAW) as a **CIELAB** difference, split into a **tone**
component (ΔL\* RMS) and a **color** component (Δa\*b\* RMS) so each pipeline
stage can be tuned against the error it owns. Both images are linearized,
resized to a common size (absorbing demosaic/resampling/crop differences), and
compared per pixel. Drive it with `rpe parity <raw> <reference> [--set f=v…]
[--diff out.png]`; `crates/rpe-core/tests/parity_samples.rs` runs it over the
`samples/` fixture pair (fetched from the private `test-fixtures` release by
`scripts/fetch-sample.sh`) and **ratchets** against the committed
`parity_baseline.json` — CI's `parity` job fails any PR that regresses a
metric beyond tolerance.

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

3-color RGB mosaics (Bayer, X-Trans) develop fully; 4-color sensors (RGBE/CYGM),
linear (already-demosaiced) files, and subsampled **sRAW/mRAW** variants (which
decode to 3 components per pixel — `ImageMetadata::cpp != 1` — even though the
camera reports its CFA) are importable and preview via their embedded JPEG, but
aren't yet developed by this pipeline — see `ImageMetadata::is_renderable`.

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
analytic inverse for negative contrast). This is **composed onto the base
profile curve** (base first) and **baked once into a 1024-entry LUT** per render,
so the hot loop is a single table lookup per channel — 4× finer than 8-bit
output, so no banding. The LUT carries the profile's base curve (when the
profile has one) with the slider `ToneCurve` composed on top (when any tonal
slider is non-zero), and is skipped entirely when neither contributes — so a
Linear-profile render at default sliders is a true passthrough. Vibrance/saturation (`ColorAdjust`) then scale chroma around luma, with
vibrance weighted by `1 − current_sat` to spare already-saturated pixels, and
short-circuit when both are zero. Output is quantized to 8-bit RGBA.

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
