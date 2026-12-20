# Native CPU demosaic experiment

Issue #497 compares an opt-in reconstruction with the current full-resolution
CPU head. The default stays Malvar–He–Cutler for Bayer and a centered
6×6 color average for X-Trans. No process version selects the experiment.
Existing previews and exports retain their current paths.

## Reproduce

From the repository root, run the synthetic charts and the optional local
probe. A warm optimized build with a fixed Rayon thread count is useful for
comparing timings. Keep private photos and output folders outside the checkout.

```sh
cargo test -p rpe-core --test demosaic -- --nocapture
cargo run --release -p rpe-core --example demosaic_probe -- INPUT.RAW 1200 800 NEW_DIR 512
```

The probe takes a decoded camera mosaic, X, Y, a **new** output directory
and an optional square side in pixels (default 512, minimum 32). Coordinates
start at the top left of the usual camera crop before orientation. Choose
a patch entirely within that area. Compare `default.png` and `edge.png` at
100% zoom. Both use the same default develop settings with sharpening and
manual noise reduction off. Try fine hair or feathers, repetitive textiles,
diagonal lines, thin saturated borders and noisy shadows on each sensor.

The probe warms up both paths, then reports each head build in milliseconds,
including shared full-area denoise preparation. RAW decoding, downstream
development and PNG writing are outside the timer. Repeat the measurement
before drawing speed conclusions. For tiny crops the shared cost can dominate.
The existing `micro::measure` scores cover flat-area chroma noise, textured
high-frequency color and luma acutance. Higher acutance can include noise.
An increase in textured color can represent actual detail or false color.
These scores have no external ground truth.

## Method

`rpe_core::render::demosaic::working_image` returns the normal linear
camera-RGB head for `CpuRenderer::render_working`. Only full-resolution
Bayer and X-Trans mosaics are accepted. Cancellation yields `Ok(None)`.
Keep experimental heads separate from normal caches. Compare camera RGB
before spatial edits when testing crop equivalence.

1. Preserve each measured plane exactly after black and white normalization.
   Estimate missing green from opposing measured green sites weighted by
   distance and directional gradient. Bayer uses same-plane curvature at
   distance two. X-Trans additionally checks parallel green differences
   to avoid mistaking equal samples on either side of a line for a flat area.
2. Where X-Trans directions disagree, estimate green using the measured
   channel and a local color difference. Two independently normalized 9×9
   tent averages reduce phase bias. Near the physical render boundary use
   the valid directional estimates or nearby measured green samples.
3. Interpolate red minus green and blue minus green over a 5×5 window,
   weighting spatial distance and green agreement. The sensor's as-shot
   gains put differences on comparable scales. Undo these gains before the
   edit-dependent white balance. Reconstructed channels have a zero floor.
4. Process 32-row bands with six extra pixels on each side, four for the
   green estimate and two for color interpolation. Each active band needs
   two float planes, at most `8 × (width + 12) × 44` bytes plus small phase
   tables. CFA and black-level lookup use absolute sensor coordinates.
   A region boundary never prevents reading real samples from the rest
   of the render area.

## Reading the charts

The tests build 192×144 linear targets inside a larger synthetic mosaic,
with per-site black levels and an odd camera crop origin. They cover all
four Bayer orders and two X-Trans phases reported by the RAW decoder.
The trial accepts translations and transposes of the 6×6 X-Trans layout.
An invalid permutation with the same channel counts is rejected. The tests
compare requested crops bit for bit
with matching pixels from a whole trial head, including band joins, narrow
regions and clipped corners. They also check the measured channel at every
site, constant colors, cancellation and unsupported inputs.

The printed scores are root mean square errors in normalized camera units.
Lower values are better. The luma proxy is (R + 2G + B) / 4. Chroma combines
the two errors in R−G and B−G. Zipper measures vertical differences of the
luma error along the edge. The three vertical step charts score a ten-pixel
band centered on the transition. Other charts use the interior, omitting
six pixels around the outside. The synthetic timings are single observations
on tiny images and should only be used to diagnose large changes.

The line, feather, swept-frequency moiré, neutral step and saturated step
charts test reconstruction against known samples. The equal-green step
and repeated diagonal stripes deliberately challenge the assumption that
green describes the local structure. Bayer curvature can overshoot and
X-Trans smoothing can spread a chromatic edge. The experiment does not
address sensor noise, bad pixels, camera-specific sampling response or
optical filtering. Evaluate private RAWs and noisy scenes before considering
an interactive path.

## Synthetic observations

Each pair below gives default → trial RMS on the generated charts, rounded
to five decimals. RGGB represents Bayer here. The X-Trans column uses the
phase starting with rows `GGRGGB`, `GGBGGR`, `BRGRBG`. The test prints
all four Bayer orders and both X-Trans phases.

| Chart and measure | RGGB | X-Trans |
| --- | --- | --- |
| Thin vertical lines, luma | 0.04314 → 0.00002 | 0.26363 → 0.00165 |
| Feather, luma | 0.02153 → 0.01555 | 0.20010 → 0.00645 |
| Feather, chroma | 0.04094 → 0.02641 | 0.03472 → 0.01005 |
| Moiré sweep, chroma | 0.10987 → 0.06921 | 0.08311 → 0.05408 |
| Diagonal stripes, luma | 0.03749 → 0.00002 | 0.30054 → 0.00550 |
| Neutral edge, zipper | 0.05943 → 0.00001 | 0.00000 → 0.00222 |
| Saturated edge, chroma | 0.18243 → 0.01032 | 0.26798 → 0.02980 |
| Saturated edge, zipper | 0.10251 → 0.00088 | 0.00000 → 0.02005 |
| Equal-green edge, luma | 0.07267 → 0.03992 | 0.00000 → 0.03485 |

The X-Trans default blurs a vertical step equally along its length, which
keeps the zipper score near zero. The trial restores detail but can introduce
visible variation along the edge. On the equal-green step, even the direction
of the luma result changes between sensor layouts.

A local Windows timing check used generated 1152×896 DNGs with a grayscale
frequency sweep, a 768×768 region at (11, 13), two Rayon workers and test
profile optimization level 2. Median warm head times across five probe runs
were 42.82 → 33.68 ms for Bayer, 133.12 → 58.87 ms for the first X-Trans
phase and 128.38 → 56.68 ms for the second. CPU load
varied and the probe always timed the default first. Measure again on typical
camera files and hardware before assuming a speed advantage.
