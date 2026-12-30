# Spatial Dehaze comparison (#495)

**Upgrade to V2** turns on Adaptive Dehaze, and new V2 edits have no switch for it.
Photos edited in 0.6.0 keep their choice and the switch above Dehaze.
It changes how the global and masked Dehaze sliders work.
Existing edits keep their saved behavior. To try the current response on a
photo that already has Adaptive Dehaze enabled, turn it off and on again.
At zero global and masked Dehaze the renderer skips the analysis.

## Reproduce the comparison

From the workspace root, choose a fresh directory for each run.

```sh
cargo test -p rpe-core --lib render::haze -- --nocapture
cargo run --release -p rpe-core --example haze_sweep -- --synthetic 75 960 target/haze-positive
cargo run --release -p rpe-core --example haze_sweep -- --synthetic -75 960 target/haze-negative
cargo run --release -p rpe-core --example haze_sweep -- --synthetic 0 960 target/haze-zero
```

Replace `--synthetic` with a local RAW path to inspect a real photograph.
The remaining arguments are the signed amount from −100 to 100, the
maximum long edge in pixels and the new output directory. Keep private
renders outside the checkout. The program decodes once, uses the same
working image and otherwise default edits, then writes `baseline.png` for
the current slider and `candidate.png` for the spatial method. Zero must
match byte for byte. A geometry mismatch also fails the run.

The probe reports elapsed time for both methods and the number of pixels
with any channel at 0 or 255. Check for lost detail in the images before
drawing conclusions about clipping. Both timings include the full render
from a shared working image. Neither includes decoding or PNG encoding.

## Measure native Lightroom responses

Use the [local corpus](lightroom-corpus.md) and upright native-resolution
exports. Supply one directory per engine with `default`, `dehaze-50` and
`dehaze+50` subdirectories. Name each PNG or JPEG by its manifest ID.
For each engine export the same recipe at zero and both signed amounts.
Keep photographs, engine output and reports outside the checkout.

```sh
python scripts/test_score_scene_tone.py
python scripts/lightroom_corpus.py PATH_TO_SET --settings --case default --case dehaze-50 --case dehaze+50 --id SR001
python scripts/score_scene_tone.py PATH_TO_SET --dehaze --engine CONTROL --engine CANDIDATE --split train --id SR001 --dng-geometry --csv LOCAL_REPORT.csv
```

The scorer defaults to training photos. Repeat `--id` for a subset or
omit it for the whole split. Use `--split holdout` only with a frozen
candidate. Missing optional Lightroom pairs are marked `skipped`.
A missing engine counterpart or failed registration rejects that photo
and sign for every engine. Check the accepted counts before interpreting
averages. An all-skipped run exits successfully without providing evidence.

The first engine's default establishes the shared
[native registration](scene-tone.md). The optional `--dng-geometry`
retry uses a validated DNG lens map. Other engine defaults and edits
must match the control framing. The scorer measures signed mean luma
changes and per-pixel luma and chroma response errors relative to each
renderer’s own default. All candidates use the same overlap and texture
samples. The following additional measurements help locate artifacts.

- `texture_shortfall` measures how far the engine's detail gain falls
  below Lightroom's on pixels textured in every default. At least 100
  samples are needed. Noise can also contribute to measured detail.
- `extra_sky_halo_growth_p95_px` measures the 95th percentile of added
  halo width beyond Lightroom's growth at the same edge. Each renderer
  contributes only positive growth over its own default. At least 40
  isolated edges with a smooth bright side at or above 190 on the
  0–255 Lightroom default luma scale are needed. Inspect the selected
  scenes for bright objects that meet this sky proxy and thin branches
  the isolated-edge check can miss.

Missing estimates are shown as `n/a`. Check both signs on clear scenes,
haze at several depths and bright skies behind branches.

## Model of V2.2

`render/haze/scatter.rs` holds the model that edits of V2.2 use. It treats
haze as one color that covers distant parts of the scene more than near ones.

1. **Cells.** The active sensor area is averaged into at most 256 × 256 cells.
   This depends on the RAW alone, so it is measured once per photo.
2. **Haze color.** Clip values above 1.4. For each cell, take the darkest
   channel in a 5 × 5 neighborhood, then average those minima over another
   5 × 5 neighborhood. This favors broad bright areas over narrow glints.
   Average the original cell colors in the top 0.5% by this score, including
   ties at the cutoff.
3. **Map.** The darkest channel relative to the haze color shows how much haze
   could be there. A guided filter smooths it but follows the edges of the
   photo. The result is two numbers per cell. With the brightness of a pixel
   they give the haze depth at full resolution.
4. **Negative amounts** mix the haze color into the linear pixel. **Positive
   amounts** remove a part of the same mix, about a sixth of the depth.

Haze only adds light. Channels brighter than the haze color, such as white
clouds and windows, keep their value in both directions.

Both happen in linear light before the tone curve, and nothing follows after
it. Near-black areas therefore stay dark. The Exposure slider scales the haze
like the rest of the photo and does not change its strength.

A mask adds 1.2 times its amount to the global slider at each pixel, up to a
total of 100. A mask at -50 therefore matches the global slider at -60. Both
use the same haze color and map, measured on the whole photo.

The constants were fitted on 19 photos to renders of Lightroom's engine. The
11 holdout photos of the local corpus were not used for the final fit.

The result uses basic arithmetic and square roots instead of `exp` and `powf`,
because those can round differently on Windows and Linux.

## Model of V2.0 and V2.1, and limits

Each render builds one field shared by global and masked adjustments.
Coverage and opacity scale local contributions in slider units. Opposing
contributions cancel before the final clamp. Range masks and automatic
brushes derive coverage from the globally corrected display image.
Local noise reduction and scene mapping reuse the same haze correction.
The remaining local adjustments follow in display space.

The estimate samples at most 256 × 256 complete CFA blocks on the full
active sensor area. Sampling uses the current white balance, exposure and
camera transform. It runs before spatial denoising, adaptive tone and
the display shoulder, so changes to those operations do not redefine the
estimate. The output uses the normal denoised and scene-adjusted pixels,
then applies scattering before display encoding. The field and the
per-pixel transform use the same RGB primaries and luminance weights.
Camera profiles imported from DCP files use linear ProPhoto RGB. Full-resolution
crops and coarser heads use the same normalized sensor coordinates. Haze
needs no native-sized scratch frame or extra crop padding. Ordinary
sharpening, noise reduction and mask rasterization retain their own costs.
The retained veil uses at most 256 KiB. Temporary filter planes use the
same bounded grid. Each additional output pixel costs a bilinear lookup
and a bounded RGB correction.

The bright, neutral-weighted population estimates atmospheric light.
The local dark-channel mean and spread suggest a veil. A small median
filter rejects isolated twigs in that estimate. Luminance guides the
transmission filter. The actual output pixel limits the correction near
black, saturated colors and bright skies. Positive amounts invert part
of the veil with transmission bounded below by 0.52. Negative amounts
add scattering, including a small contribution on initially clear scenes.

The renderer applies one quarter of the optical correction for positive
amounts. For negative amounts the scene-aware response uses one
sixty-fourth and the original response uses one thirty-second. A separate
display curve controls midtone brightness and color strength. For positive
amounts the current curve uses the darkest 2nd to 6th percentiles and
the median to estimate how much contrast to restore. A common RGB gain
leaves rounding room near black and white before sharpening. Check both
signs on clear scenes as well as scenes with haze.

This is a single-image estimate. It can mistake a pale object for haze,
miss structures between sensor samples or suppress a genuine effect in
a nearly flat frame. The synthetic chart tests stability and behavior,
not photographic preference or Lightroom parity. Check real paired
renders for sky tint, false edges, distant detail and contrast in
already clear subjects when judging the result.
