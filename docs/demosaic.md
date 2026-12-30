# Recover fine detail

**Upgrade to V2** turns on edge-aware reconstruction for Bayer and X-Trans RAW
photos (#497), and new V2 edits have no switch for it. To compare without it,
run `rpe develop set ID --recover-fine-detail false`. Compare fine edges at
100% zoom. Look for false color in repeating fabric and softened textures
in dark areas.

Photos edited in 0.6.0 keep their choice and the switch under **Develop →
Detail → Recover fine detail**. Resetting Detail turns it off for them.

When you enable AI Denoise on a Bayer or X-Trans RAW, Spiteroom recovers
fine detail automatically in both V1 and V2. The process version stays the
same. While the model loads, you may see a softer preview. Turning off
Denoise restores your manual choice. Existing AI edits keep their original
reconstruction until you turn Denoise off and on again. Unsupported sensor
layouts use standard reconstruction.

With both options off, reconstruction uses Malvar–He–Cutler for Bayer and a
centered 6×6 color average for X-Trans at full resolution. V1 edits and V2
edits from 0.6.0 keep their existing previews and exports. The first preview
with either option on takes longer because it reconstructs individual sensor
samples.

With **Recover fine detail** on, samples below the camera's per-site black
level stay signed during reconstruction and preview reduction. This lets
positive and negative read noise cancel in dark areas before denoising.
Only missing neighbors are excluded at the edges of the active area.
Interpolation limits dark undershoot to the darkest contributing sample
or zero, whichever is lower. The standard reconstruction is unchanged.

For Bayer and X-Trans, both reconstruction modes use signed samples for the
full-resolution Color noise reduction guide on new V2 edits. The guide
uses only samples within the image area to keep sensor margins from tinting
the edges. Earlier V2 edits keep their original guide until you change
Color, Color Detail, Color Smoothness, local Noise or Recover fine detail.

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
100% zoom. Both use the same default V2 develop settings with sharpening and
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

To measure peak memory, build the example once. Append `default` or `edge`
after the crop size to run just that method. Use a fresh process and
output directory for each method, keeping the crop and worker count
fixed. Measure the executable directly so the compiler stays out of the
result. On Windows record the process peak working set. On macOS use
`/usr/bin/time -l` and record the maximum resident set size. Both include
RAW decoding, one warmup, one timed reconstruction, scoring and PNG
encoding. Compare the two methods on the same machine and OS.

## Method

`CpuRenderer::working_image_for_settings` selects the reconstruction for
the current edit. Match cached heads by asset, resolution, region and
`WorkingImage::matches_demosaic`. The Develop worker drops stale pixels
before allocating the replacement. The first transient proxy keeps the
cheaper block average. Settled fit previews average reconstructed linear
camera RGB before applying preview edits. Each worker needs one RGB tile or
strip. Bayer Fit previews from V2.1 use tiles of up to 512 × 512 sensor
pixels, with boundaries aligned to complete downsampling blocks. This reduces
the work repeated around the edges of each tile. For scales larger than a
tile or blocks larger than the available sensor area, the worker accumulates
in strips of up to 96 sensor rows. Exposure and tone drags reuse the finished
head.

The settled pass takes seconds on a large RAW. For sensors of at least four
million samples, `develop_preview_quick.rs` therefore shows a fit picture with
standard reconstruction first. A photo opened at 1:1 uses standard
reconstruction for the reduced picture around the 1:1 window, which feeds the
histogram and appears while panning. The window itself is always edge-aware.

All strips share the sample offsets for one sensor pattern and row stride.
On X-Trans, two opposite corners inside the rectangular render area guarantee
that all 9×9 samples are available. Those neighborhoods use precomputed
weight sums. Others skip missing samples and sum the remaining weights.
Both paths accumulate samples in the same order, including in zoom windows.

The diagnostic `rpe_core::render::demosaic::working_image` explicitly
requests the edge-aware head regardless of the edit. It requires a
full-resolution Bayer or X-Trans mosaic. Cancellation yields `Ok(None)`.

The steps below describe V2.1. V2.0 edits use the code of 0.6.0 in
`render/demosaic/v2_0.rs`. See `docs/V2_VERSIONS.md`.

1. Start with each measured plane after black and white normalization.
   Estimate missing green from opposing measured green sites weighted by
   distance and directional gradient. Bayer uses same-plane curvature at
   distance two. X-Trans additionally checks parallel green differences
   to avoid mistaking equal samples on either side of a line for a flat area.
2. On X-Trans, use directional green by default so quiet noisy patches do not
   inherit WB-amplified R/B noise. Only blend toward the measured channel minus
   the local 9×9 color-difference guide on high-contrast Nyquist texture where
   all green directions disagree. Skip samples outside the full render area.
3. Interpolate red minus green and blue minus green over a 5×5 window,
   weighting spatial distance and green agreement. The sensor's as-shot
   gains put differences on comparable scales. Undo these gains before the
   edit-dependent white balance. Reconstructed channels have a zero floor.
   On Bayer, start from the edge-directed green estimate at red and blue
   sites. A site's own sample suggests a second, sharper value, but it also
   turns that sample's noise and fine color changes into light and dark dots
   and jagged edges (#715). Move towards it only where neighboring red and blue
   sites agree almost fully along either diagonal, since only brightness detail
   shows up in both, and where the difference exceeds sensor noise
   (`bayer_sample.rs`). Requiring agreement costs some accuracy on test charts
   whose channels all share one shape.
   Bayer green also needs a direction, across or down. Lines about two pixels
   apart look alike both ways in brightness, and a wrong choice draws a grid
   over feather barbs. `bayer_direction.rs` keeps both estimates and prefers the
   one whose color stays closest to its surroundings. It decides twice, taking
   the surrounding color from the first answer the second time. Lines closer
   than about 2.1 pixels can still come out at right angles, because the samples
   barely differ between the two directions.
   Then remove what the mosaic leaves in brightness. It sits half a cycle per
   pixel across, down and along both, and shows as one-pixel lines. The filter
   in `bayer_carrier.rs` subtracts these bands only as far as sensor noise
   explains them, so clear one-pixel detail such as feather barbs stays.
   Its limit is a trade: a higher one removes more of the grid and dots, and
   softens faint one-pixel detail.
   Luminance noise reduction uses the resulting noise shape, a table in
   `luma_candidate/spectrum.rs`. Measure that table again if this filter changes.
4. On X-Trans, reduce interpolation across strong green transitions. For a
   pronounced red or blue edge with little change in green, check both
   colors along the central row and column. Prefer the quieter line if
   the other crosses an edge. Both colors occur on every X-Trans row and
   column. This addresses zippering at horizontal and vertical steps.
5. On X-Trans, filter brightness with one fixed 7×7 kernel
   (`demosaic/xtrans.rs`, #715). It softens one- to three-pixel detail by the
   same amount everywhere, to match Lightroom before sharpening. Precision
   sharpening then lifts X-Trans detail more than Bayer detail. Together they
   leave fewer bright and dark dots. The kernel never depends on whether an area
   looks flat, because an earlier 9×9 average for flat areas erased dark, faint
   textures (#665). Any further noise reduction belongs to manual or AI NR.
6. Process X-Trans in 96-row bands with six extra pixels on each side, four for the
   green estimate and two for color interpolation. Each active band needs
   two float planes, at most `8 × (width + 12) × 108` bytes, plus small phase
   tables and one extra float per output pixel in an active X-Trans band.
   CFA and black-level lookup use absolute sensor coordinates.
   Bayer tiles and bands read `PAD + LEAD` extra pixels on each side, computed
   from what each step needs. A region boundary never prevents reading real
   samples from the rest of the render area.

## Reading the charts

The tests build 192×144 linear targets inside a larger synthetic mosaic,
with per-site black levels and an odd camera crop origin. They cover all
four Bayer orders and two X-Trans phases reported by the RAW decoder.
The trial accepts translations and transposes of the 6×6 X-Trans layout.
An invalid permutation with the same channel counts is rejected. The tests
compare requested crops bit for bit with matching pixels from a whole
trial head, including band joins, narrow regions, clipped corners and a
noisy transition from flat to textured. They also limit how far measured
samples move on the feather chart, and check constant colors, cancellation and unsupported
inputs.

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
X-Trans smoothing can spread a chromatic edge or soften faint texture,
especially on noisy diagonals. These synthetic inputs cannot establish
behavior with correlated sensor noise, bad pixels, camera-specific sampling
response or optical filtering.

## Synthetic observations

Each pair below gives default → trial RMS on the generated charts, rounded
to five decimals. RGGB represents Bayer here. The X-Trans column uses the
phase starting with rows `GGRGGB`, `GGBGGR`, `BRGRBG`. The test prints
all four Bayer orders and both X-Trans phases.

| Chart and measure | RGGB | X-Trans |
| --- | --- | --- |
| Thin vertical lines, luma | 0.04314 → 0.00003 | 0.26363 → 0.04447 |
| Feather, luma | 0.02153 → 0.01245 | 0.20010 → 0.04960 |
| Feather, chroma | 0.04094 → 0.01569 | 0.03472 → 0.01163 |
| Moiré sweep, chroma | 0.10987 → 0.00608 | 0.08311 → 0.05615 |
| Diagonal stripes, luma | 0.03749 → 0.00396 | 0.30054 → 0.10370 |
| Neutral edge, zipper | 0.05943 → 0.00000 | 0.00000 → 0.00002 |
| Saturated edge, chroma | 0.18243 → 0.01016 | 0.26798 → 0.00044 |
| Saturated edge, zipper | 0.10251 → 0.00002 | 0.00000 → 0.00009 |
| Equal-green edge, luma | 0.07267 → 0.04466 | 0.00000 → 0.00001 |

The X-Trans default blurs a vertical step equally along its length, which
keeps the zipper score near zero. The trial restores detail while leaving a
small nonzero zipper residual on these ideal vertical edges. Its luma errors
come from the fixed kernel in step 5, since the charts are scored before
sharpening.

### Noise and detail

The X-Trans tests also generate a neutral patch and a slanted grating.
They add independent triangular noise with standard deviation σ before
as-shot gains of 2, 1 and 1.5. The Lab column measures rendered high-pass
chroma with sharpening and manual NR disabled. The other errors are in
linear camera units. Results below use the first X-Trans phase.

| σ | Flat Lab noise | Flat luma RMS | Flat chroma RMS | Grating luma RMS |
| --- | --- | --- | --- | --- |
| 0.004 | 0.154 → 0.304 | 0.00067 → 0.00179 | 0.00168 → 0.00319 | 0.04697 → 0.00548 |
| 0.018 | 0.415 → 0.806 | 0.00303 → 0.00812 | 0.00758 → 0.01404 | 0.04707 → 0.01173 |

An additional weak grating has 0.02 amplitude around 0.42 and σ of
0.002. Projecting reconstructed green onto the known signal gives −0.048
for the default and 0.774 for the trial. A score of one means the original
contrast survived in phase. This check distinguishes retained detail
from sharp-looking random noise.

### Timing

A local Windows timing check used generated 1152×896 DNGs with a grayscale
frequency sweep, a 768×768 region at (11, 13), two Rayon workers and test
profile optimization level 2. Median warm head times across five probe runs
were 55.92 → 55.28 ms for Bayer, 182.50 → 164.82 ms for the first X-Trans
phase and 157.06 → 168.34 ms for the second. CPU load varied, other builds
ran concurrently and the probe always timed the default first. These results
show no consistent speed advantage. Measure again on typical camera files
and hardware.
