# Spatial Dehaze comparison (#495)

This is an offline candidate. Existing edits, previews and exports still
use the calibrated Dehaze slider. There is no new saved setting.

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

The probe reports map dimensions, linear atmospheric RGB, elapsed time
and counts of output pixels with any RGB channel at 0 or 255. A count
alone cannot distinguish a legitimate endpoint from lost detail. Read
it alongside the pictures. The baseline time covers the ordinary render
from the shared head. Add preparation and render for the candidate's first
frame. Later slider changes can reuse preparation. Both exclude RAW decode,
head creation and PNG encoding. Compare multiple runs with the same
thread count and build profile before drawing latency conclusions.

## Model and limits

`render::haze::Candidate::prepare` takes a renderer, a working image,
its original RAW, fixed settings and an optional cancellation flag.
Call `render(amount, cancel)` to replace the global Dehaze amount. Rebuild
when any other edit or the working image changes. The candidate accepts
Dehaze-only masks and rejects mixed local adjustments. Coverage and opacity
scale each local contribution in slider units. Opposing contributions
cancel before the final clamp. Range and automatic masks derive coverage
from the globally corrected image.

The estimate samples at most 256 × 256 complete CFA blocks on the full
active sensor area. Sampling uses the current white balance, exposure and
camera transform. It runs before spatial denoising, adaptive tone and
the display shoulder, so changes to those operations do not redefine the
estimate. The output uses the normal denoised and scene-adjusted pixels,
then applies scattering in linear sRGB before the shoulder. Full-resolution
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

The render trial uses one quarter of the positive optical correction and
one thirty-second of the negative correction. A separate display response
controls midtone brightness and color strength. A shared RGB gain limits
chroma at the output boundary. This reduces the tendency of the physical
model alone to lift deep shadows too far when adding haze. Compare both
signs on clear scenes as well as scenes with haze.

This is a single-image estimate. It can mistake a pale object for haze,
miss structures between sensor samples or suppress a genuine effect in
a nearly flat frame. The synthetic chart tests stability and behavior,
not photographic preference or Lightroom parity. Check real paired
renders for sky tint, false edges, distant detail and contrast in
already clear subjects before considering activation.
