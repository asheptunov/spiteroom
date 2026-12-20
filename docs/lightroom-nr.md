# Measure manual noise reduction at 1:1

Follow the [private Lightroom workflow](lightroom-corpus.md) and check each reference batch
first. This optional diagnostic needs Python 3.8+, Pillow and NumPy. Keep the photos, renders,
CSV files, measurements and any visual checks outside the checkout.

## Check the controls in Develop

Choose **Use V2…** on the version you want to test. Inspect a flat shadow,
fine texture and a color boundary at 1:1. Turn off AI denoising and sharpening
for this comparison. Set the corresponding noise reduction amount above zero
before judging each pair of controls.

- Raise **Luminance Detail** to keep fine texture, then check for residual grain.
  Raise **Luminance Contrast** to preserve broader brightness differences.
  Watch for blotches in smooth shadows.
- Raise **Color Detail** to protect small color boundaries. Lower it if you
  still see colored speckles. Raise **Color Smoothness** to reduce broader
  patches of uneven color. Check whether subtle color transitions survive.

Return to the same area in a full-size export with output sharpening off.
Fit view downsamples the image and can hide changes visible at 1:1. V1 edits
keep their previous noise reduction behavior.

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
