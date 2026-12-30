# Measure manual noise reduction at 1:1

Follow the [private Lightroom workflow](lightroom-corpus.md) and check each reference batch
first. This optional diagnostic needs Python 3.8+, Pillow and NumPy. Keep the photos, renders,
CSV files, measurements and any visual checks outside the checkout.

## Check the controls in Develop

Choose **Upgrade to V2…** on the version you want to test. Inspect a flat shadow,
fine texture and a color boundary at 1:1. Turn off AI denoising and sharpening
for this comparison. Set the corresponding noise reduction amount above zero
before judging each pair of controls.

- Raise **Luminance Detail** to keep fine texture, then check for residual grain.
  Raise **Luminance Contrast** to preserve broader brightness differences.
  Watch for blotches in smooth shadows.
- Raise **Color Detail** to protect small color boundaries. Lower it if you
  still see colored speckles. Raise **Color Smoothness** to reduce broader
  patches of uneven color. Check whether subtle color transitions survive.

On a V2 photo, compare Luminance at 60, 80 and 100. Above 60, look for
less mottling in deep shadows at 1:1. On Bayer photos, compare both
settings of **Recover fine detail**. On X-Trans photos, turn it on to
use the extra shadow smoothing. Increase Detail or Contrast to retain
more structure. At 100, either retention control turns off the extra
smoothing. Fit previews use a separate reduced-resolution filter.

On X-Trans photos with **Recover fine detail**, Fit used to exaggerate
Luminance changes because it smoothed pixels already averaged from the
full reconstruction. The revised preview uses a lighter blend that grows
above Luminance 60 as the native filter also starts treating wider areas.
This applies to Local Noise too. The preview change leaves 1:1 and export
pixels untouched. To try it on a saved V2 edit, adjust Luminance. Undo
restores the previous preview.

For a repeatable check, run `cargo test -p rpe-core --lib manual::edge_tests`.
The Bayer chart measures variation across three and six pixels in a dark
flat area and the response to slanted gratings six and 24 pixels apart.
The crop checks cover global and masked adjustments at frame edges and
away from the transform grid.

Existing V2 edits retain their saved filters. Adjusting a Luminance control
selects the current luminance filter. Color works independently. Editing
Local Noise or pasting manual noise reduction selects both filters for the
whole edit, including other masks. Switching **Recover fine detail** on
or off selects the current color guide and Fit preview. Undo restores
the previous filters.

For X-Trans, inspect a dark edge against a bright colored background at
1:1. Compare Color at 0, 25 and 60. The current filter aligns the guide
to the centers of the sensor blocks and limits how much color bright
surroundings can add to the dark side. Check saturated detail next to
the boundary for any loss of color.

### Blend in more noise reduction with a mask

On a V2 photo, select a mask and open **Detail**. Turn on **Blend Local
Noise** and move **Local Noise** slowly up from 0. At 0 you see the current
noise reduction, including any earlier masks. At 100 you get the strongest
local noise reduction. Intermediate values mix those two results before
tone and color adjustments. The other adjustments on this mask keep their
strength.

Check grain and texture at 1:1. A small blend still runs the full local
filter, so the first change can take longer. **Opacity** and feathering
affect the entire mask, including the blend. AI noise reduction bypasses
manual noise reduction.

The switch defaults to off. With it off, any positive **Local Noise**
amount replaces both **Luminance** and **Color** at full coverage and
opacity. For example, with Luminance at 80 and Color at 25, moving Local
Noise from 0 to 1 sets both amounts to 1 there. Grain can suddenly become
more visible.

Copying masks between V2 photos includes the switch. Pasting a blended
mask onto V1 skips its noise adjustment and copies its other adjustments.
On V1 you can make a separate mask with Local Noise at 100 and adjust its
Opacity to blend the result.

In a fresh V2 edit, Local Noise changes the camera samples before the
other mask adjustments. Try desaturating an area and painting a second
mask with Local Noise across it. The area stays gray. Where two Noise
masks overlap, the later one can blend with the earlier noise reduction.
With its blend switch off, the later mask replaces the earlier noise
reduction at full opacity and coverage.

Existing V2 sRGB edits keep the previous mask order until you change
Local Noise or paste masks containing it. Moving a global Luminance
or Color slider alone keeps the saved order. ProPhoto RGB edits
already apply Local Noise first.

Return to the same area in a full-size export with output sharpening off.
Fit view downsamples the image and can hide changes visible at 1:1. V1 edits
keep their previous noise reduction behavior.

## Reproduce a V2 edit from the command line

Use a test catalog and replace 42 with its asset ID. The first V2 edit raises
the catalog's reader requirement after a backup. Omit `--upgrade-v2` for an
existing V2 edit. On V1, the new options fail without that explicit upgrade.

```sh
rpe --catalog test.rpedb develop set 42 --upgrade-v2 --ai-denoise false --sharpen-amount 0 --recover-fine-detail true --luma-nr 50 --color-nr 25
rpe --catalog test.rpedb develop set 42 --luma-detail 60 --luma-contrast 10 --color-detail 50 --color-smoothness 55
rpe --catalog test.rpedb develop show 42
rpe --catalog test.rpedb render 42 --out detail.png
```

Each detail slider accepts 0 through 100. Use `true` or `false` for
`--recover-fine-detail`, `--adaptive-tone`, `--adaptive-dehaze` and
`--precision-sharpening`. Changing one leaves the others alone.
`develop show` lists enabled switches and nondefault slider values.
Enabling Adaptive tone on an edit where it was off selects the local contrast
revision. Reapplying `true` to a saved edit preserves its original revision.
Keep the remaining settings identical across comparison renders.

## Compare the batches

Use the `nr=yes` photos with sharpening off, AI denoising off and no output sharpening.
For `nr-0`, `nr-25`, `nr-50` and `nr-100`, keep Color at 25 and set Luminance to the
number in the name. For `nr-color-0`, set **both** Luminance and Color to 0. Other settings
stay fixed. Each case has its own folder under `Exports`.

Run from the repository root. The first command uses only synthetic photos.

```sh
python scripts/test_lightroom_nr.py
python scripts/score_lightroom_nr.py "PATH_TO_SET" --case nr-25 --case nr-50
python scripts/score_lightroom_nr.py "PATH_TO_SET" --csv "PATH_TO_SET/nr-scores.csv"
python scripts/score_lightroom_nr.py "PATH_TO_SET" --engine "PATH_TO_RENDERS" --case nr-50
```

The script always includes `nr-0`. Omit `--case` to score all five batches. Use a new CSV path
each time. With `--engine`, provide the matching cases directly under the renders directory,
for example `PATH_TO_RENDERS/nr-0/SR001.png`. Use full-size sRGB RGB PNGs or JPEGs with
rotation baked in. Check alignment and cropping first. Equal dimensions alone cannot rule
out a shift from lens corrections or differing active areas. When dimensions differ, register
native crops separately. Resizing changes the noise being measured.

## Read the results

Each photo contributes three flat, three textured and three strong-edge patches. Their
192 × 192 pixel boxes are chosen once on Lightroom's `nr-0` and reused for every case and
source. Only the selection step uses a 4× reduced copy. It ranks disjoint tiles by gradient
strength, preferring weak gradients for flat patches, unusually strong gradients for edges
and widespread gradients for texture. Tiles with over 5% near-black or near-white samples
are excluded. These labels are relative within each scene. Check the actual patches for
smooth gradients, real fine detail and edges before relying on them.

For every patch, the script computes four measures in display-encoded 8-bit units.
Luma uses the Rec. 709 weights on the encoded RGB values.

| Summary column | Measure at native scale | Interpretation |
| --- | --- | --- |
| flat-luma | RMS difference between luma and its four direct neighbors' mean | Fine brightness variation in flat areas |
| texture-detail | RMS magnitude of gradients between adjacent 2 × 2 luma averages | Local contrast in textured areas |
| flat-chroma | Joint RMS of the same fine residuals in red minus luma and blue minus luma | Fine color variation in flat areas |
| edge | 99th percentile of the 2 × 2 gradient magnitudes | Strong edge contrast |

The CSV records the source, anonymous ID, camera, split, ISO, case, patch kind, zero-based
top-left x and y, size, raw measures and ratios. Each ratio divides the measure by its
own source's `nr-0` value at the same location. A blank ratio means a zero denominator.
The console shows median ratios across eligible patches as percentages by split, with
`n/a` for an empty group. A value of 40% means the measured variation fell by 60%.
Ratios above 100% are possible, especially for chroma in `nr-color-0`.

Compare noise suppression at similar texture and edge retention. Inspect absolute measures
as well, because the two renderers can start from different noise and sharpening levels.
These proxies mix detail, noise, tone response and compression artifacts. They cannot
distinguish real texture from amplified noise or diagnose halos and color bleed alone.
Inspect representative crops at 1:1, fit on train only, and report holdout results separately.
Keep the existing CI baselines unchanged.

## Color noise and small lights

After choosing **Upgrade to V2** on a V1 photo, check a dark subject against
a bright background at 1:1. Compare **Color** at 25, 60 and 100. At higher
settings, the filter reduces color spreading into the darker side of the
edge. It can also mute real color close to a bright boundary. Check small
colored details before settling on a high value. The same protection
applies to strong **Local Noise**. Check at 1:1 or on a full-size export.
Fit estimates the same adjustment at a smaller size. Use 1:1 to judge
detail and color bleed.

For a photo newly upgraded to V2, compare **Color** at 37 and 38, then
at 70 and 71. You should see smaller changes between adjacent values
near high-contrast edges. Try the same steps with **Color Smoothness**
at 0 and 100, and with a mask covering the edge. Sharp color transitions
can still change visibly in a single step.

Earlier V2 edits with stepped Color settings keep those steps, even
after resetting the photo. Edits with continuous Color settings keep
their saved appearance until you adjust Color noise reduction or Local
Noise. New V2 upgrades use the latest filter immediately.

To check edge color on a low-ISO photo, compare Color at 25 and 60 with
Luminance at 35 and AI Denoise off. At 60, inspect fine feathers or hair
against a darker background. At strong settings the filter checks the
color of nearby pixels on the same side of the edge to reduce stray tint.

For a newly upgraded photo, also check Color at 20, 25 and 26 with
Luminance at 0. Compare neighboring pixels along a bright edge at 1:1.
Small differences in brightness should produce fewer abrupt color
changes. Existing V2 photos keep their earlier edge response at Color
25, even when you adjust Color or paste noise reduction settings.

[LightCraft's Color filter notes](https://github.com/storytold/lightcraft/blob/main/docs/nr-color-joint.md)
describe estimating noise at several spacings and checking brightness and
spatial support before removing an isolated color speck. These are useful
tests for a filter even when its working space and scale differ.

Current V2 edits average color only across blocks of similar brightness and
color (see [the render pipeline](../documentation/render-pipeline.md)). Older V2
edits predict two color differences from a quarter-resolution brightness
guide in linear camera space. A small blue light next to a large warm surface
can have few samples at its brightness. The guide may then predict *red* at
the light's center. Their Color and mask Noise fade back to
the measured color when the peak rises above the surrounding blocks and
multiple nearby blocks support both its brightness and hue. A lone speck
on a flat area lacks this support. Reopening a saved recipe preserves the
previous filter until a new Color or local Noise adjustment.

Run `cargo test -p rpe-core --test color_nr`. On the synthetic Bayer chart,
the blue spot nearest the warm ramp averaged +48 blue minus red levels with
Color off and −24 with the previous filter at 100. The test requires retention
within 10% of the original at 25 and 100, with and without sharpening. It also
checks neutral lights across sensor phases and requires at least 40% less
color variation on the noisy gradient with less than one level of tint drift.
These are synthetic checks, independent of Lightroom pixel comparisons.

## Color and Luminance in deep shadows

At 1:1 on a high-ISO RAW, choose Upgrade to V2, set Color to 25,
and sweep Luminance from 0 to 100. Repeat at +2 EV, with sharpening off
and then at 40. Check for bright speckles, dark areas losing tonal steps
and changes to narrow colored edges. Compare fine grain separately from
broad mottling. Raising exposure can reveal both effects.

In new V2 edits the native filter combines the Color and Luminance
corrections before clipping negative channels. A saved V2 edit keeps
the previous behavior until you adjust Luminance, Luminance Detail,
Luminance Contrast or Local Noise. Editing Color alone keeps the saved
Luminance behavior. Compare history steps at native zoom and in exports.
Fit uses a separate reduced-resolution approximation.

Run `cargo test -p rpe-core --test demosaic` for synthetic checks of
bright speckles, zero settings, masked pans and AI bypass.
