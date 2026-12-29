# Render pipeline

How a RAW sensor mosaic + `DevelopSettings` becomes a viewable sRGB image.
Lives in `rpe-core` (`render.rs`, `color.rs`); has no UI dependency, so it's
driven identically by the GUI preview, the CLI (`rpe render`), and tests.

## Rendering process compatibility

`DevelopSettings.process_version` identifies the Spiteroom algorithms used
to interpret a photo's adjustments. The JSON value is `"v1"` for the
original renderer. Catalogs saved before this field existed always load as
V1, even if the default for new photos changes later. Unknown values fail
to deserialize. The separate `version` field tracks the settings schema.
Adobe's `crs:ProcessVersion` belongs to Camera Raw and remains unmapped.

`DevelopSettings::upgrade_process` changes only the process to `"v2"`.
Persist a working edit through the normal commit path for a single undo
step. `Catalog::upgrade_process` handles already saved edits in a single
transaction. A second upgrade is a no-op. See [catalog compatibility](../docs/CATALOG-COMPAT.md)
for the backup and reader requirements.

V2 edits also save a minor version, which freezes how V2 looked when the edit
was made. [V2 versions](../docs/V2_VERSIONS.md) explains when to add one.

Preview requests compare all settings, including the process, so an
upgrade or undo cancels stale work. V1 and V2 use the same working image
when their selected reconstruction matches. The cache key includes that
choice, the asset, resolution and region. Display conversion remains
shared across preview, export and range-mask calculations.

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
 ④ Noise reduction    Color/Luminance in camera RGB, including V2 previews
 ⑤ Color transform    camera-native RGB → working RGB (V1 uses linear sRGB)
 ⑥ Camera profile     selectable base look (Camera default / Linear): baseline
                      exposure (linear) + a base tone curve (display-referred)
 ⑦ Tone               exposure (linear) + tone curve: contrast / highlights /
                      shadows / whites / blacks — composed onto the base curve
 ⑧ Color              vibrance / saturation (chroma scaled around luma)
 ⑨ Color grading      shadow / midtone / highlight / global tint and luminance
                      wheels, with blending and balance
 ⑩ Output             clip highlights, sRGB gamma, quantize → RGBA8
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
default look — every constant of which lives in **`Calibration`**
(`calibration.rs`) and was **fit against Lightroom reference exports** by
`examples/calibrate.rs` — is:

- **Profile exposure** (`base_exposure_ev`) is the fitted Camera compensation.
  Monochrome adds its own offset. V1 combines the resolved profile exposure
  with the user's slider. The V2 gain helper also adds the signed DNG
  `BaselineExposure` (50730) once, before exponentiating the sum in stops.
  The Linear profile uses only the slider. Missing or malformed tags leave
  the gain unchanged. Rawler 0.7.2 returns unscaled samples, and decode
  stores the tag on `DecodedRaw` without changing any edit. The embedded
  profile's separate `BaselineExposureOffset` (51109) is ignored.
- **Base tone curve** (`base_curve`) — a monotone cubic spline through fixed
  knot positions (`BASE_CURVE_XS`), applied per display-referred channel (so it
  also carries the gentle saturation a camera look has).
- **Look matrix** (`look_matrix`) — a rows-sum-to-1 3×3 refinement composed
  onto the camera→sRGB matrix in linear light; redistributes hue/saturation
  while keeping neutrals neutral (the counterpart of a DCP profile's hue/sat
  table).
- **Chroma trims** (`base_chroma`, `chroma_by_luma`) — a global chroma gain
  plus a luma-dependent one (camera renderers roll saturation off toward
  clipping and mute it in shadows).
- **WB trim** (`wb_trim`) — small R/B multipliers absorbing the cast between
  the camera-reported neutrals + matrix and Lightroom's profile.
- **Highlight shoulder** (`exposure_shoulder`) — a rational soft knee on the
  linear value before the hard clip, matching Lightroom's rolloff under +EV.

The user's tonal sliders are **deltas on top of this base** — the base curve and
the slider `ToneCurve` are composed into one LUT (base first), so a default
render shows the profile look and sliders move relative to it. The slider
**responses** (per-sign strengths, region windows, response exponents — see
`Calibration`'s slider fields) were fit family-by-family against Lightroom
exports of single-slider sweeps, so "contrast +50" here means what it means in
Lightroom, within the parity tolerances the CI gate ratchets. A real per-camera
profile (DCP / look table) is the deeper follow-up (issue #18).

### Calibration workflow (refitting the constants)

`cargo run --release -p rpe-core --example calibrate -- <modes>` decodes
`samples/DSC00121.ARW` once, renders candidate calibrations at preview
resolution, scores each against the matching Lightroom export with the parity
metric, and minimizes mean ΔE with Nelder–Mead. Modes fit parameter subsets
(`base`, `chroma`, `exposure`, `contrast`, `highlights`, `shadows`, `whites`,
`blacks`, `saturation`, `vibrance`, `wb`); `report` scores everything without
fitting. Paste the printed struct into `Calibration::default`, regenerate
`tests/parity_baseline.json` (`RPE_UPDATE_BASELINE=1`, see `docs/TESTING.md`),
and commit both.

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
the default uses the reported pattern. Its reconstruction depends on
`RenderParams::downsample`.

- **Full resolution (`downsample == 1`).** For a 2×2 Bayer sensor this is
  **gradient-corrected linear** interpolation (Malvar–He–Cutler): bilinear
  estimates plus a Laplacian correction from the pixel's own channel via fixed
  5×5 kernels, which substantially cuts the zipper / false-color artifacts
  plain bilinear leaves on fine detail (#89). The kernels are applied by
  mosaic geometry (`plane_at`), so all four Bayer orders share the code path;
  the ≤2px mosaic edge band falls back to plain bilinear (each output pixel
  keeps its own CFA color and averages same-colored 3×3 neighbors). For
  larger repeats (e.g. X-Trans) a small window can miss a color, so it
  averages a pattern-sized centered block instead — softer, but guaranteed to
  see all three colors.
- **Downsampled (`downsample == n ≥ 2`) — block average.** Each output pixel
  averages all photosites of each color within an `n×n` block (the window grows
  to a full pattern period for non-Bayer sensors so every color is covered).
  This is also the fast proxy shown while a larger render is pending.

V2 uses [Recover fine detail](../docs/demosaic.md) for Bayer and X-Trans.
It reconstructs green along edges and interpolates color differences from
nearby samples. A settled fit preview averages these same linear RGB values
in bounded strips. AI denoise temporarily uses the standard reconstruction
for the model input, preview and export.

### Standard sharpening

A V1 upgrade sets `bounded_sharpen` for global and local sharpening.
On quantized RGB, rounding the signed luma change once keeps tiny negative
corrections from darkening a pixel by a whole level. The darkest channel
limits negative corrections and the brightest limits positive ones.
An interior input stays within 1–254. An existing endpoint can move
inward. This keeps the differences between channels unchanged and can
reduce edge contrast near clipping. The rule applies at each sharpening
pass, before any local opacity blend.

Older V1 and V2 edits keep truncating to bytes. Reset preserves the
destination's choice and copying sharpening never replaces it.
New V2 upgrades also set `sharpen_before_output` so the same corrections
apply before [display, proof and output profile conversion](icc.md#renderer-boundary).
Unmanaged rendering is unchanged. Older edits still sharpen device RGB.
Precision sharpening operates on floating-point samples and bypasses
this step. The sharpening mask still comes from the blurred luma gradient.

Precision follows the response measured in Lightroom at its default Amount 40,
Radius 1 and Detail 25 (#715, `float_sharpen_response.rs`):

- It lifts the difference from a Gaussian blur of 0.6 px times the Radius.
- Midtones get the most and deep shadows very little.
- Two limits level off strong detail. A fixed one keeps halos small. The other
  is 1.5 times the typical detail nearby, so noise that stands out doesn't turn
  into bright and dark dots at any ISO.
- X-Trans photos get 1.65 times as much, because their reconstruction is softer.
- 60% of a brightness change scales red, green and blue together, and 40% adds
  the same amount to each. Lightroom's color follows its sharpening this much.

Other Amount, Radius and Detail values extend this response and haven't been
compared with Lightroom. The response changes with app updates: edits store that
Precision is on, not a version of it.

### Adaptive tone

V2 also uses [Adaptive tone](../docs/scene-tone.md). After noise reduction
the renderer can reconstruct saturated sensor channels and apply a
frame-relative linear gain. This applies to local adjustments and global
edits, including pixel-derived mask coverage. Adaptive tone revisions V4
through V8 ease compression when Highlights are lowered and Shadows raised
together. The same sensor grid and weighted color donors serve V3 through
V8. Starting in V6, each mask’s opacity scales its Highlights and Shadows settings.
The renderer adds the controls within each region of overlap before
evaluating the curve. Feathered edges blend the resulting colors in
proportion to the area each region covers. Range gates still sample the
global render. V5 and earlier revisions blend each mask’s color difference separately.
Missing or disabled `adaptive_tone` retains the display-domain
Highlights and Shadows curve.

Since V2.2, `render/scene_balance.rs` computes the gain instead. See
[how V2.2 differs](../docs/scene-tone.md#how-v22-differs). The reconstruction
of saturated channels and the summing of masks stay the same.

When both controls brighten or both darken, V7 evaluates the expanding
ramp at the measured brightness. Only the compressing ramp uses the
local guide, at the same strength as the isolated adjustment. This
prevents the other control from moving that ramp when the two sliders
have the same sign. V7 retains the V6 response for opposing adjustments.

V8 interpolates gains in stops between the single controls and their
full combination. It uses available headroom to bring that combination
between the two single gains. At an edge where the full lift would
otherwise be lost, the nearer single gain moves just enough to meet it.
This orders the gain at a fixed sensor sample and guide. Reconstruction
and later display operations can still change individual color channels.

Reduce highlight casts uses `fixed_recovery` for V7 and `fixed_recovery_v8`
for V8. Toggling it preserves the tone revision. It applies continuous neutral
recovery on Bayer and X-Trans at every Highlights setting, including zero.
It measures near-white channels on
the original head, then uses as-shot gains to lift clipped channels on
the denoised pixel. The weakest surviving balanced channel limits the
lift. A nearby patch can have the same ratio in the surviving channels
and a different hue, so this option skips the donor plan. Colored
lights can lose saturation. Masked adjustments use the same correction.
Other revisions retain their original mix and avoid preparing the plan
while Highlights is nonnegative.

V2 Camera smooths the transition through white when the process flag
`smooth_camera_highlights` is set or Adaptive tone is active with
revision V5 or later. A V1 upgrade sets the process flag. Reset keeps it
and copying adjustments leaves the destination flag alone. Older V2
recipes default to false. Enabling Adaptive tone selects V8 only on an
off-to-on transition. The Camera mapping also runs when no scene gain
is needed, including during a slider step through zero.

After the Camera shoulder and scene protection, linear peaks at or below
one keep the original sRGB encoding. For excess peak `d > 0`, clip each
channel to the display range, encode, then mix in `(d / (d + 0.08))²`
white before the look LUT. The stock shoulder approaches 1.076, so the
mix starts at zero slope and stays below one quarter. The brightest
channel remains white. Run `cargo test -p rpe-core --test camera_white`
for the synthetic Bayer and X-Trans ramps, mask parity and saved revisions.

### Color and Luminance noise reduction

Develop's Detail panel exposes **Color** (0–100, default 25) and **Luminance**
(0–100, default 0) noise reduction. Both operate in linear camera RGB
before white balance and exposure. V1 skips NR on block-average previews.
V2 approximates the full filter at each preview scale. Judge fine detail
at 100% zoom.

The native head retains five quarter-resolution scalar planes across the
active sensor area. These hold raw `Y/Cr/Cb` and the exact guided Cr/Cb
targets used at Color 25. Plane sample (0,0) stays anchored to the active
area even for region heads.

Above Color 25, both processes reuse one additional guided Cr/Cb pair
on the same guide if the effective radius, epsilon bits and spread gain
match. A native pan moves the pair with the guide. Local Noise can read a matching pair
without replacing it. Color Smoothness blends into separate scratch space.
A 50 MP frame uses about 60 MiB for the five planes and an additional
24 MiB with the pair. Pairs above 32 MiB are processed without retention.
Concurrent renders may still hold a previous pair until they finish.

#### Color in current V2 edits

V2.1 edits that have all Color revision flags (every new V2 upgrade) use `denoise/color_levels.rs` instead of the guided
filter (#715). Its tolerances were fitted to Lightroom exports of 22 photos at
ISO 100 to 20,000.

- It works on square roots of the channels, where sensor noise is equally strong
  at every brightness, and on the same quarter-resolution blocks.
- Four levels average the color of 5×5 blocks, 1, 2, 4 and 8 blocks apart. A block
  counts only if its brightness and color are similar. All color detail finer
  than a block is dropped at Color 25 and above.
- The average color of the area around both blocks must be similar too
  (`denoise/color_levels/areas.rs`). Noise and false color change from block to
  block, so this check can be much stricter (#773). Without it, a colored beak or
  branch fades into a background that is equally bright. The limit loosens above
  about ISO 10,000, or soft transitions between strong colors would break
  into patches.
- The tolerances grow with the square root of the measured noise, so small
  colored details survive in clean photos.
- A block partway across a brightness edge has an unreliable color: a mix of both
  sides, or a lens fringe. It takes its color from the nearer side and hardly
  counts for others. The same goes for a block on a thin line, which is brighter
  or darker than the blocks on both sides.
- Each pixel then combines the 3×3 blocks around it, preferring those of its own
  brightness. A pixel darker than those blocks gets less of their color.
- If fewer than half of those blocks match, the pixel also uses the average color
  of similarly bright pixels up to 6 pixels away
  (`denoise/color_levels/surroundings.rs`). This gives lines narrower than two
  blocks their own color, and it cancels the opposite lens fringes on their two
  sides. Zoomed-out previews skip this step.
- A pixel on or next to an edge takes a mix of the colors of the clean blocks on
  both sides, by its brightness between them (`denoise/color_levels/sides.rs`).
  This removes false colors that demosaicing leaves along an edge. The step
  leaves out lines, never makes a color stronger, and skips edges of nearly
  clipped areas. Zoomed-out previews skip it too.
- Averages of square roots are too low by a share of the noise variance. The
  filter adds that back. Without it, dark shadows turn green at high ISO.

Below 25, Color blends the result of 25 in. Above, it widens the tolerances.
Color Detail narrows them, and Color Smoothness changes the reach by up to one
level. The filtered colors are cached with the guide, in three planes (about
36 MiB at 50 MP). Previews run the same filter on their own pixels, starting at
the level that matches their size, so they show the same colors as the export.

[V2.0 edits](../docs/V2_VERSIONS.md) never use this filter. They keep the one
from 0.6.0 in `denoise/v2_0/`. The rest of this section describes edits without
all Color revision flags, which keep the guided filter and its corrections.

#### Color in older edits, and Luminance

Fresh upgrades set `limit_color_spread`. Missing means false, including
for older V2 recipes. The cache for stronger targets distinguishes the two
behaviors. Reset and settings transfer retain the destination revision.
For strong Color and Local Noise, the new path compares a small local
brightness estimate with the surrounding guide. When the surroundings
are brighter, it can blend the wider color estimate toward a narrower
one on the dark side. Only corrections that reduce chroma magnitude are
eligible. The ordinary Color 25 estimate remains unchanged.
The protection operates on the native guide. Block-average previews
continue to approximate manual noise reduction without this correction.

A separate `smooth_color_steps` flag is set on new upgrades. Missing or
false preserves whole-radius steps, even on edits with spread protection.
Above Color 25 the native filter weights the outer samples of each box
by the fractional part of its radius and interpolates the corresponding
neighborhood checks.

Fresh V2 upgrades also set `smooth_edge_support`. At native resolution
the filter blends the ordinary local estimate with a correction from
nearby pixels on the same side of a brightness edge. The blend depends
on the available samples, brightness difference and color drift, even
at Color 25. The separate `limit_edge_tint` check for broad casts still
fades in between Color 25 and 33.

Earlier continuous edits keep the Color 25 decision and fade into the
continuous correction by 33. With non-default Smoothness only these
edits need an extra temporary Cr/Cb pair between 25 and 33 (about 12 MB
at 24 MP). The retained guide size does not change. Local Noise follows
the same revision. Fit uses the
unrounded radius to set the last pyramid level's strength. No new
processing applies to AI Denoise or V1.

For new V2 Bayer and X-Trans edits, the full-resolution head averages signed
samples after per-site black subtraction when it builds the Color guide.
This lets read noise cancel near black. Blocks crossing the right or bottom
boundary shift inward to stay within the RAW image area. Native cache
identity includes the saved guide revision. A change of Color strength
within that revision reuses the same head. Reduced previews filter their
own reconstructed pixels and have no native guide.

In V1 the settings-dependent tail prepares one application object per render. Color
0 bypasses recombination; 0–25 blends toward the retained target, with 25
using the legacy target, sampling, and arithmetic byte-for-byte. Above 25,
a cache miss filters raw Cr/Cb with proportionally larger radius and
epsilon before blending without overshoot. Luminance above 0 guided-filters
retained Y against itself once, moves each full-resolution pixel's luminance
toward that target, and adds the same neutralized-space delta to R/G/B so
chroma and visible edges remain stable. Color runs first, then Luminance.

In V2, Color checks for groups of neighboring samples on both sides of
a strong chroma boundary at similar brightness. Isolated specks keep the
guided estimate. Luminance uses overlapping 8×8 cosine transforms anchored
to the full frame. Only standard X-Trans reconstruction compensates for the
correlation introduced by sliding 6×6 averages. Recover fine detail uses
the regular frequency weights. One scalar correction per pixel is retained per active
luminance filter. Regional renders request seven additional pixels of support
before sharpening and trim them before geometry.

For new V2 edits with native Luminance filtering, Color retains negative camera
samples until the Luminance correction has been subtracted. Clipping earlier
reintroduces noise on dark pixels because the correction uses signed luma.
At full Color strength, negative samples blend from black toward the filtered
endpoint using the existing Luminance weight. As Color approaches zero, this
transitions continuously back to the signed Luminance-only correction.
The `signed_luminance` flag is set on a V2 upgrade, a Luminance edit (including
Detail or Contrast), or a Local Noise edit. Older recipes keep the original
clipping order until one of those actions. Color edits alone preserve the
saved Luminance revision. Color zero and Luminance zero keep their prior paths.

**Luminance Detail** and **Luminance Contrast** are available in V2 when
Luminance is above zero. Their defaults (50 and 0) preserve the original
V2 filter. Both range from 0 to 100. Detail controls how much fine
texture survives, including some grain. Contrast preserves broader
tonal differences, which can leave uneven patches. The native filter
splits the cosine coefficients at an eight-pixel wavelength. Each slider
adjusts the threshold for its own band and leaves the block mean alone.
Fit previews approximate those bands using the first filter pass and the
remaining correction, with progressively less fine detail at lower zoom.

The slider matches the share of one- to four-pixel grain that Lightroom keeps at
25 and 50 (#715). At 100 it still leaves more coarse grain than Lightroom does.
Local Noise retains its own strength and the neutral tuning defaults.

At coarser scales V2 uses a short edge-aware filter pyramid for Luminance, and
for Color in older edits. The radius depends on sensor scale and Color amount. Local Noise selects its own
absolute strengths, including in previews. AI denoise bypasses all manual
passes in both versions. Reverting a V2 edit to V1 replaces an edge-aware
working image with a standard one.

Both range-mask derivation and final output call the same denoised-camera-pixel
helper. Extra tail filtering is cancellable between passes and during row
loops, so superseded slider renders stop promptly. Calibration supplies the
Color-25 blend and base guided-filter radius/epsilon; the user amounts are
clamped only at the render boundary. The pass applies regardless of Profile.

3-color RGB mosaics (Bayer, X-Trans) develop fully. 4-color sensors (RGBE/CYGM)
and monochrome files develop with approximate color; see
`ImageMetadata::is_renderable`.

Linear DNG files and subsampled **sRAW/mRAW** variants decode to 3 components per
pixel (`ImageMetadata::cpp != 1`), even when the camera reports a CFA. They can be
imported but not developed. `raw::decode_editable` refuses them with
`CoreError::PreviewOnly`, and every path that develops a photo goes through it.
Develop shows the embedded JPEG with a message instead.

### Color: camera-native RGB → working RGB → display sRGB

Stage ⑤ uses `color::WorkingSpace`. Process V1 pins `LinearSrgb` and its
D65 white. The columns of the working RGB → XYZ matrix specify the scaled
primaries and sum to the white point. In V1, white balance and exposure
precede the camera transform. The optional look matrix and monochrome mix use
working RGB. Negative and over-range channels survive matrix conversion.
After the highlight shoulder, `WorkingSpace::encode_srgb` handles clipping
and the transfer curve. The V1 tone LUT and chroma adjustments continue
to operate in display sRGB.

`crates/rpe-core/tests/working_space.rs` checks the transform against
24 D65-adapted ColorChecker patches before display clipping and the
rendered output of a synthetic Bayer chart. This isolates color math
from the accuracy of any particular camera profile.

**V2 Linear in sRGB (#510).** New upgrades set
`smooth_linear_highlights`. The in-range transfer is unchanged.
Above white, divide linear RGB by its largest channel and mix toward
white by the fourth power of the fraction of the peak above white.
For example, a peak of 2 mixes in 1/16 white. This keeps the strongest
channel at white and preserves the relative channel differences for
nonnegative inputs. Negative channels are floored before the mix.
Older edits keep their previous response. The flag belongs to the
photo and survives reset and paste independently of Adaptive tone.

**V2 Linear working space (#294).** Select `Profile::Linear` in V2, then call
`settings.set_working_space(WorkingSpace::LinearProPhoto)`. This selects
linear ProPhoto (RIMM) primaries with a D50 white in the ordinary renderer.
Older settings retain linear sRGB. Changing profiles resets the selection.
The Camera and Monochrome looks keep their calibrated coordinates. DCP
profiles retain their own transforms and table domains.
The native XYZ matrix follows the [ProPhoto primaries in CSS Color 4](https://www.w3.org/TR/css-color-4/#predefined-prophoto-rgb).
The output matrix composes that transform, linear Bradford adaptation from
D50 to the engine's existing D65, and the inverse sRGB matrix.

- `camera_matrix` expects the decoder's XYZ D65 → camera matrix. It adapts
  working primaries to D65 before the existing row normalization and inversion.
- `forward_matrix` takes a DCP ForwardMatrix for balanced reference camera
  values. Its destination is already XYZ D50, so the ProPhoto path only
  changes primaries. The caller must first handle illuminant interpolation,
  analog balance, camera calibration and reference-camera white balance per
  [DNG specification chapter 6](https://www.adobe.com/support/downloads/dng/dng_sdk.html).
  Hue/saturation tables can then operate in linear ProPhoto.
- `to_linear_srgb` preserves signed and over-range channels. At output,
  `encode_srgb` moves an out-of-gamut color toward the neutral with the
  same luminance until all channels fit. This preserves linear RGB hue
  (ratios of channel differences), without a perceptual hue guarantee.
  Luminances outside the display range go to black or white. This step
  follows any highlight rolloff. The final transfer function is sRGB.

**[V2 Linear with ProPhoto selected](../docs/working-space.md).** The split occurs after camera-space
denoising and adaptive scene gain. White balance precedes the camera
matrix. Spatial Dehaze measures and removes the veil in unexposed working
RGB so local and global exposure use the same field. Multiply the global
gain by each mask’s coverage-weighted linear gain, then apply highlight
protection. A mask can pull an over-white channel back into range.

Only D65 luminance indexes the interpolated tone LUT. Continue the curve
at unit slope above diffuse white and add lifted blacks as neutral light.
Saturation scales chroma about an equal-Y neutral. Reductions use a
square-root estimate of the darkest channel’s distance to gray to slow
its passage through the toe. Vibrance estimates saturation from ProPhoto
channel spread. Local temperature, tint, hue, tone and color also act in
these primaries. Masks blend signed float triples before gamut mapping.
Noise masks blend the chosen camera samples in mask order before local
color adjustments. The last fully covering Noise mask sets the denoise
amount and leaves earlier color edits intact. A local Adaptive tone
adjustment uses those same samples.

At the SDR boundary the shared mapper rolls luminance above 0.825 and
starts compressing chroma at 0.85 of the available range. It combines
relative distances to the black and white faces using a fourth-power
norm. This smooths the transition between limiting faces on bright,
saturated colors. Global and masked grading and the
display part of spatial Dehaze follow in sRGB. Range gates and Auto Mask
sample the same mapped pre-local display values. The existing sharpening,
ICC conversion, quantization, geometry and viewport paths remain shared.
The working-space choice does not extend the sRGB input gamut of the
output transform. No extra full-frame buffer holds ProPhoto pixels.

Use `cargo test -p rpe-core --lib render::linear::` for signed colors,
over-white mask recovery, coverage, grading, spatial Dehaze and native
windows with a test output transform.

**Headless ProPhoto trial (#294).** Call
`render::wide::render_working(cpu, head, raw, settings, space, cancel)`
twice on the same cached working image. `WorkingSpace::LinearSrgb` delegates
to the regular CPU renderer, including the selected process version.
`WorkingSpace::LinearProPhoto` selects the experiment for this call only.
Both return `Result<Option<Trial>>` with an sRGB image on success and
`None` on cancellation. The trial rejects masks, active color grading,
imported DCP profiles, Precision sharpening and Adaptive Dehaze. Positive
AI denoise requires a matching full-resolution plate. Supply the head from
`working_image_for_settings` for the selected demosaic method.
The headless trial itself remains per-call. Saved V2 Linear edits use the
ordinary renderer described above.

The trial reuses camera-space noise reduction, white balance, scene
adjustments and exposure. For the matrix `T` from ProPhoto to linear sRGB,
it precomposes the existing camera transform `C` and fitted look `M` as
`T⁻¹ M C`. This is equivalent to applying `T⁻¹ M T` to the wide camera
transform `T⁻¹ C`. The result stays signed in linear ProPhoto.
The profile shoulder and tone curve operate on D65 luminance. Only
the scalar curve lookup uses the sRGB transfer function, with a unit-slope
extension above diffuse white. The profile, saturation and vibrance scale
linear chroma around the resulting neutral. Use `wide::Pipeline::prepare`
and `working_pixel` with a denoised camera sample to inspect this stage.

At output, `wide::compress_output` converts to linear sRGB and uses a
smooth shoulder above Y = 0.9. The second shoulder starts at 85% of the
distance from the resulting neutral to the first sRGB cube face. Both
shoulders use `k + d / (1 + d / (1 − k))` for excess `d` above knee `k`.
The chroma step scales all channel differences together, preserving linear
RGB hue and the shoulder's target luminance. It keeps distinct colors
beyond a face distinguishable in float, subject to rounding and final
8-bit quantization. A nonblack sample with nonpositive luminance maps to
black. Nonfinite colors return an error. The trial counts these black
mappings, luminance rolloffs and chroma compressions before sharpening and
geometry, so counts can overlap and include pixels outside the final crop.

**Calibrated V2 Camera comparison (#294).** Call
`render::wide::render_camera_working(cpu, head, raw, settings, cancel)`
to compare a second ProPhoto path with the same head. It requires V2
Camera and rejects DCP settings. The same mask, grading, sharpening,
Dehaze and AI restrictions apply. The ordinary renderer and the scalar
trial above remain separate. No catalog preference selects this comparison.

The Camera shoulder, recovery protection, interpolated per-channel curve
and base chroma use their fitted sRGB coordinates. Continue past white at
slope 1/2.275 and bound the signed toe to 0.035 below the black knot.
Decode without clipping. Scale chroma in linear ProPhoto around the
equal-D65-Y neutral for Saturation and Vibrance. Continue the Vibrance
power linearly over the last 0.008 of the unsaturated fraction.

At output both shoulders start at 0.98. Combine relative excursions
toward black and white with the 16th-power norm. This eases the change
of limiting face on saturated highlights while preserving linear hue.
The trial can change saturated colors even at default controls. Recheck
color and tone against references before considering a saved setting.

From the repository root, run `cargo test -p rpe-core --lib render::wide::`
for the synthetic Bayer comparison, signed patches, neutral ramp and gamut
sweep. Run `cargo test -p rpe-core --test working_space` for the reference
transforms. Calibration remains experimental. These checks do not establish
perceptual hue constancy or Lightroom parity.

**Trying the trial without reference data.** Render a new sRGB PNG with the
shipping coefficients and the experimental ProPhoto pipeline. Pass `-` for
the unmodified calibration, or use a local fit from the next step.

```sh
cargo run -p rpe-core --release --example calibrate_wide -- render - 1024 input.dng trial.png
```

**Refitting the trial.** Use explicit RAW and matching sRGB reference pairs.
Choose a training subset ahead of time and reserve separate pairs to check
the result. Keep the references, offsets and reports outside source control.
These examples use a new local file for each fit.

```sh
cargo run -p rpe-core --release --example calibrate_wide -- fit local.json 160 train.dng train.jpg
cargo run -p rpe-core --release --example calibrate_wide -- score local.json 1024 check.dng check.jpg
cargo run -p rpe-core --release --example calibrate_wide -- score local.json 0 --set shadows=100 check.dng shadows.jpg
```

Append more RAW and reference pairs in the same order for repeat runs.
Each pair has equal weight. The fitter starts from the current calibration
and minimizes mean ΔE76 in the wide renderer at a maximum dimension of
64–512 pixels. It varies exposure, tone knots, chroma by lightness, white
balance trim, the look matrix and the exposure shoulder. Search steps
halve over four passes and tone knots must remain strictly increasing.
The JSON stores offsets relative to that revision's calibration.

Scoring uses V2 Camera with default controls unless `--set` supplies edits
matching the reference exports. A size of zero renders at full resolution.
The comparison uses the existing linear-light parity metric at up to 512
pixels and reports one row per pair and variant. Compare `standard`
(production sRGB), `wide` (ProPhoto with the shipping coefficients) and
`refit` (ProPhoto with the local offsets). Pass `-` to score the first two
without a fit. Check tone and chroma error as well as slider responses
and the 95th percentile. None of these commands change
catalog settings, production calibration or parity baselines.

**V1 matrix derivation.**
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
takes a temperature (Kelvin) + tint and is **anchored at the as-shot
estimate**: `color::estimate_temp_tint` inverts the CCT model
(`color::cct_to_xyz`, Kim et al.'s Planckian approximation, through
`color_matrix`) to find what temp/tint the as-shot multipliers read as, and
the user's setting is applied as a *relative* move from there (in mired for
temperature) — so dialing in the as-shot numbers reproduces the as-shot
render, the Lightroom semantic. The `Calibration`'s `wb_temp_gain` /
`wb_tint_gain` map Lightroom's slider units onto the model's, and
`wb_temp_bias_mired` / `wb_tint_bias` correct our estimator's systematic
disagreement with Lightroom's labeling for this sensor. Higher Kelvin →
warmer image (the Lightroom convention).

### Tone & color
Done in **display-referred** space (after gamma), where the sliders behave
predictably. The five tonal sliders compose one curve (`ToneCurve`): blacks/
whites remap the endpoints (levels), highlights/shadows lift or recover each end
via localized smoothstep weights, and contrast blends toward an S-curve (or its
analytic inverse for negative contrast; past a full blend the curve composes
onto itself). Each slider's reach — per-sign strength/range, region window,
response exponent — comes from the fitted `Calibration`, so the numbers track
Lightroom's. The curve is **composed onto the base profile curve** (base
first) and **baked once into a 1024-entry LUT** per render, so the hot loop is
a single table lookup per channel — 4× finer than 8-bit output, so no banding.
The LUT carries the profile's base curve (when the profile has one) with the
slider `ToneCurve` composed on top (when any tonal slider is non-zero), and is
skipped entirely when neither contributes — so a Linear-profile render at
default sliders is a true passthrough.

**Dehaze** also lives in the LUT, between the base curve and the slider curve:
positive values subtract a fitted (white) airlight veil `(v − d)/(1 − d)`,
negative ones blend it back in, and a fitted S-contrast term rebalances the
slope either way. A chroma coupling rides on the profile's chroma gain so
cutting haze saturates the image like Lightroom's dehaze does. **Monochrome**
is the camera base look plus a fitted channel-mixer gray conversion (composed
into the color matrix as three identical weight rows) and a small extra
baseline EV — B&W profiles render a touch brighter.

Vibrance/saturation (`ColorAdjust`)
then scale chroma around luma — responses `1 + sign·scale·|v|^gamma` with
fitted per-sign scales, vibrance weighted by `(1 − current_sat)^w` to spare
already-saturated pixels — and short-circuit at defaults.

With the Camera profile in V2, **Smooth Vibrance** applies two thirds of
the positive slider strength through +50 and gradually restores full
strength at +100. Near full saturation, a polynomial matches the weight
and slope at the transition and reaches zero with finite slope. The
transition widens as the gain rises to limit jumps near black.
Photos edited in 0.6.0 store a choice for the photo and for each mask, off by
default. In newer V2 edits it is on, and masks follow the photo.
Use `develop set ID --smooth-vibrance true` for the photo in the CLI.

Since V2.2, `render/vibrance_table.rs` applies Vibrance instead, for the photo and
in masks, except in Linear edits that work in ProPhoto. It converts to linear ProPhoto RGB, keeps
the hue, and scales HSV saturation and value by factors that depend on hue,
saturation and value. Blues gain most, reds and dark tones least, and strong blues
get darker or lighter with their color. Colors that leave sRGB are clipped per
channel. The factors were fitted to Lightroom exports at -100, -50, 50 and 100.
Other slider values lie on a parabola through 0 and the two fitted values.
Saturation comes first and still scales linear color around luminance.

**Color Grading** runs next, still in display-referred space. Smoothstep
weights divide each pixel's luma among shadows, midtones, and highlights;
Balance shifts the two crossovers and Blending controls their width. Each
wheel contributes a zero-luma chroma vector in its hue direction and a
chroma-preserving luminance shift. A luma guard tapers both effects to zero at
pure black and white, keeping endpoints neutral. The Global wheel uses the
same math at full weight. One shared pass serves global settings and local
masks, so a full-coverage grading mask is exactly equivalent to the global
wheels. Identity grades allocate no pass and leave output bytes unchanged.

Output is then quantized to 8-bit RGBA.

### Preview resolution

`RenderParams::for_max_dim` chooses a downsampling factor for the requested
long edge. Recover fine detail still processes the sensor at full resolution
the first time. The worker keeps that reconstruction for later slider edits.
For large Fit images and native windows up to 4,194,304 pixels, it can also
reuse filtered camera RGB until a noise setting changes. Each eligible
reconstruction retains at most 48 MiB for this result.

During ordinary V2 slider drags with AI denoise off, the worker finishes one
small preview at a time and picks up the latest edit on the next repaint.
These temporary previews use standard reconstruction at up to 480 pixels on
the long edge. Releasing the pointer or pausing for 100 ms requests the exact
picture. A cached Fit reconstruction can skip the intermediate preview.

## Where it's exercised
- `rpe render <id> [--out preview.png] [--max-dim N]` — develop an asset, print
  the stage plan + histogram, optionally write a PNG. This is also how the
  pipeline is validated against the real sample RAW.
- The GUI Develop pane live-renders through the same `Renderer` on a background
  thread (`develop_preview.rs`): edits to the working `DevelopSettings` are
  rendered at `for_max_dim` resolution off the UI thread, the decoded RAW is
  cached per asset, rapid slider drags are coalesced (intermediate edits can be
  skipped), and the camera JPEG is shown until the first render lands. The worker
  also computes a per-channel + luma histogram (`RenderedImage::histogram`) over
  that output, which the pane draws above the sliders — note this is the
  **display-referred** histogram (reflects every edit), distinct from the
  raw-mosaic `Histogram` that `rpe render` prints.
- `render.rs` / `color.rs` unit tests cover the math on synthetic mosaics
  (neutral-gray invariant, exposure response, WB channel shift, demosaic-path
  agreement, downsample dims, color-matrix inversion, gamma curve, the tone
  sliders' direction, saturation/vibrance, and the CCT→chromaticity model).
