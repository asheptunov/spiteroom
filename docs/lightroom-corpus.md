# Private Lightroom reference set

Use this optional workflow for #489. The existing CI fixtures and their baselines stay separate.
Keep the set, catalogs, exports, and any mapping to original paths outside the checkout and out of issue attachments.

## Assemble the set

Use a private directory with `manifest.csv`, `RAW/SR001.ARW` and so on, and `Exports/<case>/SR001.jpg`.
Copy originals without sidecars and verify hashes. Use one stable ID from SR001 through SR999 per file.
Include varied ISO, dynamic range, lighting and texture. Keep bursts and related scenes on the same
side of the train/holdout split. Reserve whole camera models for holdout where practical.
Record the Lightroom Classic version, process version, profile exceptions and built-in corrections locally.

```csv
id,camera,iso,split,scene,nr
SR001,A,6400,train,feathers,yes
SR002,B,100,holdout,clouds,no
```

## Export from Lightroom Classic

Add the copies in a separate catalog. Reset Develop settings including embedded edits. Use Adobe Color,
As Shot white balance and the current process. Leave automatic and adaptive edits, optional lens
corrections, crops, masks and AI denoise off. Check baseline sharpening Amount 40, Luminance 0,
Color 25. Start each batch from that baseline. Synchronize **only** the adjusted controls, preserving
each photo's white balance. Disable Auto Sync when done.

Export full-size SDR JPEG, quality 100, sRGB, original stem, no resizing, output sharpening,
watermark or re-import. Export the default batch first, then each adjustment into its own folder.

| Folder under Exports | Photos | Change from baseline |
| --- | --- | --- |
| default | All | None |
| highlights-100 | All | Highlights −100 |
| shadows+100 | All | Shadows +100 |
| recovery | All | Highlights −100 and Shadows +100 |
| nr-0, nr-25, nr-50, nr-100 | nr=yes | Sharpening Amount 0 and manual Luminance 0, 25, 50 or 100 respectively |

Keep Luminance Detail 50 and Contrast 0, Color Detail 50 and Smoothness 50. Check a 1:1 crop.
Each camera may have a different native resolution.

For the optional extended set, add `highlights-50` and `shadows+50` for all photos.
Start each from default and adjust only the named control. Add `nr-color-0` for the
noise subset, starting from `nr-0` with Color Noise Reduction set to zero.

## Verify locally

Run from the repository root with Python 3.8+ and Pillow for JPEG checks and tests.
Replace `PATH_TO_SET` with the private directory. The script reads the files in place.

```sh
python scripts/test_lightroom_corpus.py
python scripts/lightroom_corpus.py "PATH_TO_SET" --raw-only
python scripts/lightroom_corpus.py "PATH_TO_SET" --case default
python scripts/lightroom_corpus.py "PATH_TO_SET"
python scripts/lightroom_corpus.py "PATH_TO_SET" --extended --settings
```

Repeat `--case` to compare a subset. The inventory check verifies IDs, split, ISO, subset and
nonempty RAWs. The export check decodes RGB JPEGs and compares pixel dimensions across selected
cases per ID. The standard eight batches remain sufficient unless you pass `--extended`.
Use `--settings` with JPEGs that retain Lightroom Classic's Camera Raw XMP attributes.
It checks the source stem, Adobe Color look, white balance mode, crop flag, Basic tone,
sharpening Amount and active NR controls. Missing metadata fails this optional check.
Inspect color space, absolute native size, output sharpening and RAW integrity separately.

## Compare tone batches

Build the CLI and run the default pass first. Omit `--case default` to score all four tone
batches. Supply the native executable path on Windows (`target/release/rpe.exe`). The report
prints per-image results and equal-weight means of each photo's CLI scores by camera and split.

```sh
cargo build --release -p rpe-cli
python scripts/score_lightroom_tone.py "PATH_TO_SET" --rpe target/release/rpe --case default
python scripts/score_lightroom_tone.py "PATH_TO_SET" --rpe target/release/rpe --case highlights-50 --case shadows+50
```

To inspect a single recovery export directly, run the existing CLI.

```sh
rpe parity "PATH_TO_SET/RAW/SR001.ARW" "PATH_TO_SET/Exports/recovery/SR001.jpg" --set highlights=-100 --set shadows=100
```

Fit on train only. Report tone and color errors per camera and split. The default parity resize
hides fine noise. Compare matching native-scale flat and textured crops for the manual NR series
with sharpening off in both renderers. Do not replace CI baselines with private results.

For native tone exports, follow the [full-size comparison workflow](scene-tone.md#measure-full-size-exported-photos)
to check registration, slider response, clipping, chroma, edge halos and timing by camera and split.

For default renders, [compare camera looks](camera-looks.md) on the shared native area of
two or more variants. Inspect neutral, saturated, skin-like and foliage-like colors by camera and split.

## Match a profile or slider to a smaller reference batch

Use the same originals, lens settings, size and sRGB JPEG preset as the default batch.
For `Exports/adobe-standard`, switch only the profile to Adobe Standard. Check that
Adobe Color is absent from the applied look. Its underlying camera profile can also
be Adobe Standard. If a camera lacks this option, omit its ID for this comparison
and note the omission locally.

For `dehaze-50`, `dehaze+50`, `vibrance-50`, `vibrance+50`, `vibrance-100`,
`vibrance+100`, `saturation-50` and `saturation+50`, start each pass from the Adobe
Color default and change just the named slider. These batches are optional.
Neither the standard check nor `--extended` requires them.

Repeat `--id` for every expected photo, including any whose export might be missing.
The checker compares JPEG dimensions with the selected defaults and validates
Lightroom's Camera Raw metadata when `--settings` is set. It still checks the
entire RAW inventory. Keep the originals, exports and reports outside Git.

```sh
python scripts/lightroom_corpus.py PATH_TO_SET --settings --case default --case adobe-standard --id SR001 --id SR002
python scripts/score_camera_looks.py PATH_TO_SET --reference adobe-standard --engine CAMERA --engine DCP --split train --id SR001
python scripts/lightroom_corpus.py PATH_TO_SET --settings --case default --case dehaze+50 --case vibrance-50 --id SR001
python scripts/score_scene_tone.py PATH_TO_SET --engine ENGINE --case dehaze+50 --case vibrance-50 --id SR001
```

The [profile comparison](camera-looks.md) defaults to training photos. Select
IDs from one split per run and use `--split holdout` only after freezing the
candidate. Add `--group-by lighting` or `--group-by scene` to check coverage
against local manifest labels. The comparison reads each engine's `default`
directory and records the selected
Lightroom reference in each CSV row. No other reference substitutes for a missing
export. The slider comparison reads the named subdirectory of both the engine and
Lightroom batches, measuring each change from that renderer's own default.

Use the [paired Dehaze comparison](spatial-haze.md#measure-native-lightroom-responses)
to check both signs across candidates with common geometry, bright-edge
halo growth and texture retention.

## Compare signed Vibrance and Saturation responses

Reuse the same `default` batch and select one slider at a time. The scorer
expects `vibrance-50` and `vibrance+50` by default. For the endpoints, check
`--case default --case vibrance-100 --case vibrance+100` and pass `--amount 100`
to `score_vibrance.py`. For `saturation-50` and `saturation+50`, pass
`--slider saturation`. Each pair can be scored independently.
Keep the other slider at zero for both signs. Check `--settings`
before scoring. Repeat `--id` to select the same photos from one split.
The diagnostic defaults to training IDs. Use `--split holdout` only after
freezing the candidate.

Keep the catalog, exports and reports outside the checkout. Use a separate
test catalog with the same RAWs and unedited settings. Save full-size sRGB PNGs
to matching folders under `ENGINE`. For example, replace `ID` with the catalog
ID for the example stem `SR001` and create the output folders first. This
example uses V2 Camera and explicitly resets both color sliders for the default.

```sh
rpe --catalog TEST_CATALOG develop set ID --upgrade-v2 --profile camera --vibrance 0 --saturation 0
rpe --catalog TEST_CATALOG render ID --out ENGINE/default/SR001.png
rpe --catalog TEST_CATALOG develop set ID --saturation=-50
rpe --catalog TEST_CATALOG render ID --out ENGINE/saturation-50/SR001.png
rpe --catalog TEST_CATALOG develop set ID --saturation=50
rpe --catalog TEST_CATALOG render ID --out ENGINE/saturation+50/SR001.png
```

Verify the matching Lightroom exports, then score the Saturation pair.

```sh
python scripts/lightroom_corpus.py PATH_TO_SET --settings --case default --case saturation-50 --case saturation+50 --id SR001
python scripts/score_vibrance.py PATH_TO_SET --engine ENGINE --slider saturation --split train --id SR001
```

For Vibrance, reset Saturation to zero and render the two Vibrance values
into their own folders. You can reuse the same default PNG.

```sh
python scripts/lightroom_corpus.py PATH_TO_SET --settings --case default --case vibrance-50 --case vibrance+50 --id SR001
python scripts/score_vibrance.py PATH_TO_SET --engine ENGINE --split train --id SR001
python scripts/test_score_vibrance.py
cargo test -p rpe-core --test vibrance_response -- --nocapture
```

The Python tool checks image geometry, uses the native overlap, and
subtracts each renderer's own default. It reports signed CIELAB lightness
and chroma changes and RMS errors in those changes. Hue error is the
absolute wrapped difference in rotation, in degrees, only where chroma
is at least 8 in all four frames. The clipping proxy counts pixels where
a previously interior channel first reaches 0 or 255. This can include
rounding or JPEG artifacts. It cannot measure the original scene gamut.

The same Lightroom-default pixels define each group for both signs.
Skin-like and foliage-like describe colors, without identifying subjects.
The summary averages per-photo results within each camera, sign and group.
Empty color or hue groups have no estimate. Registration requires at least
90% native overlap. Add `--dng-geometry` to try the [validated DNG lens
map](scene-tone.md#measure-full-size-exported-photos) if registration between
the two defaults fails. The scorer reuses that alignment for both signs.
Missing files, a changed crop within a slider series, or unreliable
registration fail the comparison.

The Rust test uses a synthetic color grid across exposure and Saturation.
With the standard fixtures available it also checks both signs on public
Bayer and X-Trans samples. These checks exercise the slider without
requiring independent Lightroom exports of those photos. Keep the
existing absolute Lightroom parity gate as a separate check.

## Compare every slider with Lightroom

Two scripts measure how closely the V2 sliders follow Lightroom, on private photos (#704). Both use the
case list in `scripts/lightroom_cases.py`: about 240 cases such as `shadows+100`, `mask-background-dehaze-50`
or `combo-recovery`. They need Python 3.11+, and scoring also needs numpy, Pillow and scipy.

First list your photos in `PATH_TO_SET/photos.toml`. Each photo needs a full-size Lightroom export at default
settings in `Exports/default/ID.jpg`, because the scripts read the photo's settings from it:

```toml
[photos.SR001]
profile = "Camera Model Adobe Standard.dcp"  # for our render, from Adobe's camera profile folder
groups = ["mixed", "color", "noise"]         # "mixed": varied light, "color": strong colors, "noise": fine detail
raw = "elsewhere/photo.ARW"                  # optional, if the file isn't RAW/SR001.*
settings_from = "SR002"                      # optional, if there is no export. Same camera and defaults.
```

Every photo is used for the general cases. Mask cases use only `mixed`, color features `color`, and noise and
sharpening `noise`.

**1. Make the references.** Photoshop's Camera Raw renders each case into `References/CASE/ID.jpg`, so nothing has
to be exported by hand. A full set of 30 photos takes about 50 GB. Existing files are skipped, so you can stop and
continue. The macOS path of this script hasn't been run yet.

```sh
python scripts/render_lightroom_cases.py PATH_TO_SET --case "shadows.*"
```

**2. Render and score ours.** The camera profiles and Adobe Color come from the folder where Adobe apps install
them. Without an Adobe app, put them in one folder and pass `--profiles`.

```sh
cargo build --release -p rpe-cli
python scripts/score_lightroom_cases.py render PATH_TO_SET RENDERS --rpe target/release/rpe --case "shadows.*"
python scripts/score_lightroom_cases.py score PATH_TO_SET RENDERS
```

`slider-error` is the average difference between how much a slider changes the photo in our render and in
Lightroom's, in CIELAB units (CIE76). Lower is better, and 0 is a match. It compares averages over blocks of
40 x 40 pixels, so it can't judge noise or fine detail. Use full-size crops for those. The table has no filenames
and can be posted. With `--per-photo` it lists the photo IDs, so keep that private.

`render` skips features we don't have, and also white balance and color grading: nobody has checked yet that their
numbers mean the same in both apps.

Use new RENDERS folders for each version of the app, because existing renders are kept. Run the tests with
`python scripts/test_lightroom_cases.py`.

## Score open review asks

The owner's repeated points are tracked in #715. The private directory also holds `lr-tracker.toml`,
which links each ID to photos, crops, measures and target ranges. Save full-size renders as
`RENDERS/<photo>_<case>.png`, then run:

```sh
python scripts/score_lr_asks.py "PATH_TO_SET" RENDERS
```

Besides overall measures there are three for spots that averages hide. `cross-lines` finds fine lines
at right angles to the reference's, `bright-color` compares color in bright areas only, and `edge-noise`
compares noise 3 to 6 px outside a bright edge.

Three more watch real color. `color-lost` is the share of clearly colored pixels that turned as gray as
their surroundings, `patch-color` compares the color of a small patch, and `color-edge` tells whether
color runs across edges.

`sensor-color` doesn't use Lightroom at all, because Lightroom lets color run across faint edges too. It
averages the RAW samples around a spot and tells how far the render's color is from them, in CIELAB
a\*/b\* units. It needs `rawpy` and a second render with Color noise reduction at 0, saved as
`RENDERS/<photo>_<case>_plain.png`. To check any spot directly, run
`python scripts/sensor_color.py RAW X0,Y0,X1,Y1 PLAIN RENDER...`.

The script exits with 1 while any target is missed. The table has no filenames or positions, so it can be posted.
To turn a review screenshot into a crop, run `scripts/locate_screenshot.py`. It also finds spots drawn
in a marker color. See `--help` for options. Keep its output private, because it lists filenames.
