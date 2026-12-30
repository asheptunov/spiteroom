# Compare scene-relative tone response (#492)

**Upgrade to V2** turns on Adaptive tone and Reduce highlight casts, and new V2
edits have no switch for either. The switches described below appear on photos
edited in 0.6.0. For newer edits, use the `rpe develop set` options.

Newly enabled edits keep more local contrast when lifting
shadows and recovering highlights. Older edits with Adaptive tone already
enabled keep their original response. To try the new response on one of
those edits, turn Adaptive tone off and back on. Undo both changes to
restore the earlier response. Copying Adaptive tone between V2 photos
carries its saved revision. Each photo keeps its own process settings.

### Checking both sliders

Enable **Adaptive tone** on a V2 photo with bright, textured detail and
a dark foreground. Set **Highlights** to +100, then raise **Shadows**
from 0 to +100. The foreground should get brighter without darkening
fine detail in bright areas. Try the same adjustment with Shadows in
a mask. Check at 1:1 with sharpening off to isolate the tone response.

Next, set **Highlights** to −100 and raise **Shadows**. Try lowering
Highlights with Shadows at +100. On newly enabled edits, a slider can
have little effect at a bright or dark edge, but the local gain should
no longer move in the opposite direction. Near white, moving one slider
alone can also change edge brightness slightly or soften some detail.
Highlight reconstruction, clipping, sharpening and masking can still
affect individual channels.

### Reduce highlight casts

If white clouds or reflections turn pink or green, enable **Adaptive tone**
on a V2 photo and turn on **Reduce highlight casts**. If the option is
missing, turn Adaptive tone off and back on. This updates the tone
response and clears the cast setting, so compare the result with the
previous edit in History.

By default, lowering Highlights gradually restores clipped colors using
nearby samples. Reduce highlight casts uses the camera's original white
balance to correct clipped whites at every Highlights setting, including
zero. The slider still controls brightness. Check bright colors at 1:1.
If a colored light loses saturation, turn off Reduce highlight casts to
restore the usual recovery.

This setting applies to the whole photo, including masked areas. Copying
Adaptive tone includes the setting. Turning Adaptive tone off clears it.
Use Undo to restore it.

To try it from the CLI on an upgraded photo, replace 1 with its asset ID.

```sh
rpe develop set 1 --adaptive-tone true --reduce-highlight-casts true
rpe develop set 1 --highlights=-50
rpe develop set 1 --reduce-highlight-casts false
```

### Camera highlights

When a bright color crosses white, the **Camera** profile can now keep
its brightest channel at white and fade the others toward white gradually.
This avoids sudden color changes from small Exposure or Highlights steps.
It can also leave bright colors more saturated than in earlier edits.

Choosing **Upgrade to V2** on a V1 photo selects this behavior for that version,
including after a reset. On earlier V2 photos, turning **Adaptive tone** on
selects the new transition while the switch is on. Turning it off restores
the previous Camera handling on those photos. This applies even when
Highlights and Shadows are both zero. Photos already using an older
Adaptive tone revision keep that revision until you switch it off and on
again. Linear, Monochrome and local profiles retain their own handling.

### Linear highlights

Choose **Upgrade to V2** on a V1 photo, then select **Linear** with the sRGB
working space. Inspect a bright colored light at 1:1. With **Adaptive
tone** enabled, move Highlights slowly above zero. The brightest channel
stays at white as the other channels approach it gradually. The same
transition applies to Exposure, even with Adaptive tone off. Bright
reds and yellows can stay more saturated and very bright yellow
surfaces may show less texture. In noisy images the extra saturation
can also make color noise more visible.

On older V2 photos, selecting Linear or switching Adaptive tone back
on keeps the previous behavior. Reset and paste preserve the destination
photo’s transition. ProPhoto has its own handling of bright colors.

### Checking dark edges

After **Upgrade to V2**, standard sharpening protects detail near black and white.
Both global sharpening and local Sharpness limit the change to what all
three color channels can accept. A dark edge can look a little softer,
especially if one channel is already black. A channel that was clipped
before sharpening can still be clipped afterward.

On 10-bit and 12-bit RAW photos, a new V2 upgrade also smooths changes
in color along bright edges. Color noise reduction accounts for the size
of a sensor step, and standard sharpening rounds only at output.

At 1:1, raise Shadows and compare sharpening Amount at 0, 1 and 40.
Check a dark edge against a bright background, then try a mask with
Sharpness on just one side. Very small adjustments can round to zero.
**Precision sharpening** keeps its separate response. Older V2 edits
keep their previous sharpening after reset, paste or reopening.

### How V2.2 differs

New V2 edits use a new model, in `render/scene_balance.rs`. The sections below
describe the tone response of 0.6.0 and 0.6.1, which saved edits keep.

Each photo has a pivot brightness. Shadows changes what is darker, Highlights
what is brighter. If small bright areas pull the pivot far above most of the
scene, lowering Highlights reaches below the pivot too. Raising Shadows
gradually reduces this extra reach to keep dark tones below light ones.
All brightness is in stops.

1. Average the RAW samples of up to 256 × 256 cells that cover the whole photo.
   Clipping has not happened yet, so bright areas count in full.
2. Find the pivot: the square of the average square root of brightness. It moves
   up a little for photos with a few very bright areas, and down for photos with
   a few very dark ones.
3. Smooth the brightness of the cells with an edge-keeping filter that spans
   about an eighth of the photo.
4. Give each pixel a smoothed brightness. Pixels close to the brightness of
   their cell take that brightness, so texture moves as one and keeps its
   contrast. Pixels more than about two stops away follow the filter instead,
   and so do pixels next to strong edges, where a cell mixes both sides.
5. Measure how far the smoothed brightness is from the pivot. The change is that
   distance times a strength for this photo.
6. Add a small change that depends on the pixel's own brightness. It is largest
   at the pivot and zero at the darkest and brightest tones. Both sliders share
   it.
7. Apply the total to all channels alike. At high ISO the sensor reads slightly
   above its stated black, which adds a color. The change skips that color.
   Lifting it would tint black areas purple.

The strengths depend on how much light lies above the pivot, how many tones lie
near it, and how wide the range is. The change in stops is proportional to the
slider. Positive Shadows eases off towards black, which keeps noise down. The
filter is limited so that a dark tone never ends up brighter than a light one
beside it.

A mask is 1.2 times as strong as the global slider. The total of the slider and
all masks stops at 100, so a mask at 100 matches the slider at 100.

All constants were fitted to Lightroom exports of the private photo set. Because
Lightroom's output defines the target, compare any change to them on photos that
were left out of the fit. The math uses basic arithmetic only (`stops.rs`), so
Windows and Linux give identical pixels.

Run `cargo test -p rpe-core --lib scene_balance` for order of brightness,
texture, color, black, crop and mask checks.

### Comparing tone response

The comparison measures what moving a slider changes. It subtracts
each renderer's default from its own edited preview before comparing with
the corresponding Lightroom difference. The active V1 process is unchanged.

Use the [private reference set](lightroom-corpus.md) with all six tone
batches, including both midpoint passes. Run from the repo root with Pillow
9.1+ and NumPy available. On Windows append `.exe` to the example path.

```sh
cargo build -p rpe-core --example scene_tone_sweep
python scripts/compare_scene_tone.py "PATH_TO_SET" target/debug/examples/scene_tone_sweep
```

The example streams whole-frame RGBA previews to the script. Each render
reuses a settings-free head at up to 960 pixels on the long edge. The script
averages absolute differences of the signed changes in encoded RGB luma
(Rec. 709 weights, 0–255) on a 240-pixel grid. JPEG decoding can use a
reduced DCT scale before box filtering. Lower values indicate a closer
match. Each photo has equal weight. The last column counts regressions
relative to V1. The comparison assumes matching framing and orientation.
An embedded lens correction or different profile can still affect results.

The second column of errors uses the live V2 pipeline with Adaptive tone
enabled. The default may differ because V2 also applies DNG exposure and
preview noise reduction. To isolate the original pointwise gain with V1
defaults, use `scene_tone::preview` on a whole-frame coarse head without
masks or AI.

Both global and masked adjustments use as-shot log brightness percentiles
from the same bounded grid over the whole active frame. A region never
computes its own range. The linear gain follows denoising and precedes
the user's white balance, exposure and display clipping. Multiplying all
three channels by the same value preserves their ratios at this stage.

The original Adaptive tone response uses only the pixel brightness and
the frame percentiles. Newly enabled edits also sample a coarse brightness map
over the same active sensor area, up to 256 samples on its longer edge.
Similar neighbors receive a more consistent gain so fine texture survives
tone compression. The influence of distant brightness values falls away
across strong edges to limit halos. The map is independent of zoom and
slider values. Lowering Shadows or raising Highlights alone keeps the
original response. A combined edit uses a single bounded gain.

When **Highlights** is negative and **Shadows** is positive, freshly enabled
Adaptive tone reduces the compression where the adjustments overlap. This
helps preserve fine texture in the middle of the range. Bright areas can stay
brighter and some lifted shadows can look darker than in earlier edits. The
deepest shadows keep their full lift and true black stays black.

Where masks overlap, the renderer now adds up Highlights and Shadows
before it applies the tone curve. For example, two masks with Highlights
at −100 and +100 cancel wherever both fully cover the photo. At 50%
opacity, the first mask contributes −50. A feathered edge blends the adjusted
and unadjusted colors. Where the edges overlap, the shared area receives
both adjustments together. The renderer limits each combined control to its slider
range after adding the global setting and all mask contributions.

This behavior starts with `local_contrast_v6`. Earlier revisions calculate
each mask against the global edit and blend the resulting color changes.
From `local_contrast_v4` onward, each control
reduces the opposing adjustment by up to a fifth. As the product of the
two slider amounts rises, the local contrast guide regains weight within
its existing slope bound.
The shadow reduction tapers to zero over the upper half of the five-stop
toe.

To protect backlit subjects, this interaction fades as the top of the
measured range approaches white. The renderer estimates headroom from
the 90th percentile and the file's baseline exposure, except in Linear,
which ignores that tag. The interaction has full strength with at least
1.2 stops of headroom. At white and above, the full combination of
Highlights −100 and Shadows +100 keeps its previous reach. This estimate
is independent of the Exposure slider.
The profile stage still applies file compensation only once.

X-Trans reconstruction and pre-denoise evidence stay the same as in
`local_contrast_v3`.

Run `cargo test -p rpe-core --lib scene_tone` for the pointwise comparison,
texture, step-edge, monotonicity, and full-mask tests. Run
`cargo test -p rpe-core --test viewport` to compare 1:1 windows against
full-size output with combined adjustments.

Below both ramps, positive Shadows adds up to one more stop over five
stops of scene brightness. This preserves ratios and leaves black at zero.
After the profile matrix and exposure shoulder, negative Highlights adds
a smooth roll-off above
85% linear peak intensity. It scales all output channels together. These
steps precede display encoding and use the combined global and local slider
settings. A channel can still reach an endpoint after the profile curve,
color adjustments, sharpening or 8-bit rounding.

Lowering Highlights in newly enabled Adaptive tone edits
(`local_contrast_v9`) builds a grid of color estimates from the RAW
samples. On Bayer and X-Trans, the renderer checks whether the remaining
channels vary across the clipped area and whether nearby colors support
the same estimate on all four sides. The correction fades as the evidence
weakens. A fully clipped area can still lose color. The renderer measures
clipping before noise reduction and adds the correction to the filtered
image, including inside masks. Fit and native windows use the same grid
coordinates. Run `cargo test -p rpe-core --test highlight_continuity --test recovery_views`
to check transitions and compare views.

Earlier versions use a sparse map for negative Highlights. A fully
clipped block gets a neutral estimate without invented texture. Partial
clips use color ratios from at least two consistent nearby donors.

On X-Trans photos, a bright area can stop just below sensor white.
The previous revision checks for consistent nearby color ratios even
there. The estimate favors agreement across several directions. A
match near the limit of the hue tolerance has little influence. At a
color boundary, a continuous patch on one side can supply color at the
edge. Its influence fades with distance into the clipped area. A donor
also has less influence if its own readings approach sensor white or
all reference channels are nearly clipped. A floor of one third
of the neutral lift keeps weak color predictions from undoing recovery.
Similar neighbors on the local contrast grid stabilize the estimate in
noisy areas. This changes the confidence of recovery without blurring
the image. Recent revisions measure clipping before noise reduction so a
smoothed green sample cannot hide a saturated channel. They apply
recovery to the filtered image, including inside masks.

One or two nearly black sites in an otherwise white block can shift the
whole block average. The X-Trans estimate excludes them only when the
surrounding samples are bright, including those at the same sensor
pattern position one period away in each of four directions.

Without reliable donors, the correction gradually raises near-saturated
channels toward neutral based on As Shot white balance. The weakest
remaining measurement limits that correction. At masked
sensor margins, a bright inner block can replace contaminated edge samples.
The estimate cannot distinguish all near-white colors or recover lost texture.
Existing edits keep their original reconstruction, even when undo reuses
the same preview.

Run `cargo test -p rpe-core --test highlight_recovery --test xtrans_highlights`
for synthetic clips, quantized ramps, odd active areas, white balance sweeps,
gradient masks and native or reduced crop checks.
Check real photos separately at 100% for color fringes and lost texture.

## Measure full-size exported photos

Use [the private corpus](lightroom-corpus.md) and the native, upright
sRGB exports from each engine. Keep inputs and reports outside the checkout.
Use Python 3.9+, Pillow 9.1+ and NumPy. Run from the repository root.

```sh
python scripts/test_score_scene_tone.py
python scripts/score_scene_tone.py PATH_TO_SET --engine PATH_TO_V1 --engine PATH_TO_TRIAL --csv PATH_TO_NEW_REPORT.csv
```

Under each engine directory, mirror the case folders inside the reference
set's `Exports` directory. Use the manifest ID as the filename stem and
save 8-bit RGB or opaque RGBA PNG, or high-quality RGB JPEG. Apply rotation
to the pixels. Verify sRGB and actual native size before running. The
scorer reads the encoded values without applying ICC transforms. Keep one
distinct engine directory name per variant.

The default run uses `default`, `highlights-100`, `shadows+100` and
`recovery`. Repeat `--case` to select any of the six tone cases, including
`highlights-50` and `shadows+50`. Repeat `--id` to restrict the run to
particular manifest IDs. Every renderer must provide its own `default`
for each selected ID, even when scoring just one edit. No RAW decoder
or Lightroom installation is required to score exported files.

Optionally provide `timings.csv` inside each engine directory with
columns `id,case,render_ms`. Record one finite nonnegative duration in
milliseconds per measured render. Keep machine, cache state and measured
render stages consistent across variants. Missing render times remain
blank. `evaluation_ms` measures scoring overhead including temporary I/O.
The first selected case includes default decoding and registration.

### DNG lens corrections

Add `--dng-geometry` to the scorer command to try the original's lens
correction when registration of a default pair fails. Keep the corresponding
originals in `RAW` with the manifest IDs as filenames. The option reads local
metadata only. It leaves successful registrations and the checks for framing
changes within each series alone.

The fallback supports classic TIFF DNGs with a single radial
[WarpRectilinear opcode](https://paulbourke.org/dataformats/dng/dng_spec_1_6_0_0.pdf#page=90)
in OpcodeList3, square pixels, full active area and a native default crop.
The input and reference must have the same upright dimensions. The model
uses the green plane and rotates the lens center with the image. It keeps
the distortion coefficients fixed and permits a translation of up to two
pixels per axis and a scale adjustment of at most two pixels at the farthest
corner. Every matched landmark must pass the two-pixel leave-one-out test.
The same radial coverage checks and 90% minimum overlap apply. The CSV
labels these rows `dng` and records `crop_delta` separately from the adjusted
`scale`. An unsupported or unreliable lens map leaves the pair rejected.

Under `--dng-geometry`, a final retry can recover equal-size defaults
whose local magnification varies across a landmark. It samples each
engine search window through the DNG map before matching gradients. It
requires a complete window and limits each source dimension to twice
the search width. Bilinear sampling is confined to this search. Pixel
comparisons still use nearest native samples.

The retry must match every previously accepted landmark center. Each
original shift must agree within two pixels on both axes with the
predicted displacement somewhere in its own template. The scorer tests
the whole-pixel correlation peaks and a subpixel refinement separately.
Both must meet the same registration limits, including the leave-one-out
test at every matched center. A successful retry uses the refined map
and records `landmark_retry=warped` in the CSV. Existing accepted pairs
and comparisons within an edit series keep their original checks.

### Registration and limits

Each pair of defaults defines one map reused for all edits. A 5×5 grid
selects high-gradient details. Native gradient correlation searches up to
48 pixels from the expected centers, skipping weak or ambiguous matches.
Translation requires five or more distributed matches with at least 85%
agreeing to within one pixel per axis. `dx` and `dy` map a Lightroom pixel
to engine coordinates. Ordinary border differences use the common crop.

For lens corrections with spatially varying offsets, the fallback fits a
translation plus a single radial correction. With position `p` relative to
the reference center and radius `r` in units of half the longer dimension,
the extra displacement is `p × (scale + curve × r²)`. At least ten matches
must span the frame and both inner and outer radii. Each match must be
predicted within two pixels per axis when left out of the fit.

If matches are sparse or concentrated, a second 12×12 grid supplies
additional nonoverlapping patches. The retry keeps all original matches.
An inconsistent translation still requires a radial fit between renderers
and remains a rejection within one renderer's edit series. On a dense
retry, a lens model that misses the two-pixel limit can also use a
`quartic × r⁴` term inside the scale. This needs at least 30 matches
spanning 60% of both dimensions, including the center and outer radii.
The same two-pixel limit applies to every match. Unsupported scaling and
lens corrections with too little evidence still fail registration.

The CSV records the model, parameters, agreement, correlation and maximum held-out
error. Nearest native samples preserve clipping and avoid interpolating
edge values. The radial map can repeat or skip engine samples, so inspect
those frames separately when judging small differences.

The scorer requires at least 90% common area, dimensions within 5% between
engines, and consistent framing within each edit series. Unsupported
matches are reported as rejected with a reason, excluded from means, and
cause exit code 1. Check the rejected IDs before comparing variants. Avoid
comparisons across different accepted subsets. Check suspicious results
at 100% zoom. A good registration score cannot certify every local edge.

### Reading the report

The summary separates camera, case, engine and train or holdout split.
Each accepted photo has equal weight. Times are medians and other columns
are means of per-photo scores. Missing metrics appear as `n/a`. The CSV
retains individual rows. The script creates a new report and refuses to
overwrite an existing file.

- Luma MAE uses encoded Rec. 709 weights on 0–255 values. Chroma RMS uses
  the two color differences R−Y and B−Y. Response scores compare signed
  changes from each renderer's own default. Default response is blank.
- Black and white percentages count pixels with any channel at 0 or 255.
  The `all_black_pct` and `all_white_pct` columns require all three channels
  to reach the same endpoint. A saturated red can trip both single-channel
  checks while retaining visible color and detail.
  Extra clipping counts pixels where only the engine hits that endpoint.
  These are display-value proxies and can include JPEG artifacts.
- Texture gain measures fine contrast in an edit relative to that renderer's
  own default. Subtract each pixel's 7×7 mean and fit edited residuals to
  default residuals through zero. A gain of 1 preserves fine contrast.
  Compare the gains with `texture_gain_error`, their absolute difference.
  Both defaults must have luma between 10 and 245, local standard deviation
  between 1.5 and 18, and absolute residual between 1 and 18. Fewer than
  100 qualifying pixels leave gains blank. Noise can also contribute to
  contrast, so read this alongside the edge and color measurements.
- Halo widths estimate overshoot at horizontal or vertical steps selected
  from the Lightroom default. The scorer averages five samples along each
  edge, then checks for at least 32 levels of contrast and stable shoulders.
  On each side it counts a near-edge run beyond the far shoulder median
  by more than three levels or twice the local noise, whichever is larger.
  Widths saturate at 12 reference pixels. The report gives the 95th
  percentile of the wider side and the positive excess over Lightroom
  per step. Fewer than 40 qualifying samples leave the percentile blank.
  Nearby samples may belong to the same edge. Inspect halos visually too.

Processing visits one photo and engine at a time. Pillow decodes one full
image at once. The scorer reads strips from up to four temporary packed
RGB files. Allow about 600 MB of free system temporary space for four
50-megapixel frames. The temporary files close after scoring the pair.

### Optional check for persistent new halos

Run this separate diagnostic on an existing native engine export. It uses
the same manifest, file layout, registration checks and overlap requirements
as the full-size scorer. It leaves the original scores and gates unchanged.
Use one edit per run and a new private CSV path for each report.

```sh
python scripts/test_score_persistent_halos.py
python scripts/score_persistent_halos.py PATH_TO_SET --engine PATH_TO_TRIAL --split train --case shadows+100 --csv TRAIN_REPORT.csv
python scripts/score_persistent_halos.py PATH_TO_SET --engine PATH_TO_TRIAL --split holdout --case recovery --csv HOLDOUT_REPORT.csv
```

Training and Shadows +100 are the defaults. Select holdout only after
freezing the candidate. Each selected ID needs both a default and the edit
in both sets of exports. To retry rejected DNG pairs, repeat `--id SR001`
with the rejected IDs, add `--dng-geometry` and choose a fresh CSV path.
Registration failures and missing pairs produce rejected rows and exit 1.
Compare only matching accepted IDs. Keep scores and coordinates local.

Each observation represents one side of a step on one native scanline.
The diagnostic scans both axes without averaging neighboring lines. It
uses a Lightroom default luma step of at least 12 levels and locates the
strongest same-direction step within two pixels in the registered engine
default. Each edit uses its own default's center. On both defaults the
step needs 32 levels of contrast at two distances, 12–15 and 24–31 pixels
from the transition. A stable side has at most three levels of difference
between these medians and standard deviation at most three over 12–31.

- `eligible_flanks` counts stable sides with at most two pixels of
  overshoot against either distance in both defaults.
- `comparable_flanks` counts the subset that still meets the stability
  and contrast requirements after editing in both renderers.
- `lr_new` and `engine_new` count comparable sides that develop at least six
  contiguous pixels of outward overshoot against both distances in the
  corresponding edit. Each pixel must exceed both three levels and twice
  the local standard deviation. Its outward deviation from each median
  must increase by more than three levels relative to that renderer's
  default. As in the original score, up to two transition pixels can be
  skipped and the maximum width is 12 pixels.
- `engine_only` counts new engine halos where the Lightroom edit still
  has at most two pixels of overshoot. For the strongest such candidate,
  `max_growth_px` gives the qualifying width minus the wider
  default width for that engine side. Inspect `x`, `y` and `flank` at 100%.
  Coordinates start at zero on the Lightroom grid at the first pixel
  after the transition, going right or down.

All counts require matching evidence on the previous and next scanlines
at the same side and polarity. Both centers may move by up to one pixel
per line. One edge can yield many samples or appear on both axes.
With zero comparable flanks, detection counts stay blank in the CSV.
The set of stable edges can change across edits and engines, so check
coverage before interpreting differences in counts.
The check favors clean steps and may miss short, gradual or textured
halos, changes to existing halos and weak edges. Radial registration can
repeat native samples. Inspect candidates visually to distinguish artifacts
from scene structure.
