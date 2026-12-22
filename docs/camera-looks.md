# Compare camera looks against Lightroom defaults

Use this offline check for #494 to compare two or more render variants on the
same photos and native reference area. Keep all exports, names, CSVs and any
profile files outside the repository. The synthetic tests require no photos.

## Run from the repository root

Use Python with NumPy and Pillow. Prepare the [private reference set](lightroom-corpus.md)
and verify the Lightroom default export. Choose one baseline and one or more
candidate folders with distinct names. Match the reference layout, for example
`BASELINE/default/SR001.png` and `CANDIDATE/default/SR001.png` for
`ROOT/Exports/default/SR001.jpg`. Use native-size 8-bit sRGB RGB or opaque
RGBA PNG or high-quality RGB JPEG. Bake orientation into pixels. Check the
color space separately because this tool does no ICC conversion.

```sh
python scripts/test_score_camera_looks.py
python scripts/score_camera_looks.py ROOT --engine BASELINE --engine CANDIDATE --csv NEW_REPORT.csv
```

Repeat `--engine` for more variants. The scorer defaults to `--split train`.
Repeat `--id SR001` with different IDs to restrict the selected split.
An ID from another split stops the command before scoring. The scorer
skips files for unselected manifest IDs. Unknown file IDs still fail validation.
Run `--split holdout` separately after freezing the candidate and the
acceptance criteria. Use a different report filename for each run.

Omit `--csv` for summary output only. An existing report is never overwritten.
Record renderer settings separately. To isolate
the effect of a camera profile, keep process version, exposure, white balance,
tone controls, noise reduction, sharpening and output options fixed.

## Check coverage by lighting and scene

To compare known lighting conditions, optionally add a `lighting` column to
the private `manifest.csv`. Keep each photo in its original split. Use
consistent labels based on the shoot notes, as in this synthetic example.

```csv
id,camera,iso,split,scene,nr,lighting
SR001,A,100,train,portrait,no,daylight
SR002,A,400,train,chart,no,tungsten
SR003,B,800,holdout,foliage,no,LED
```

```sh
python scripts/score_camera_looks.py ROOT --engine CAMERA --engine DCP --group-by lighting
python scripts/score_camera_looks.py ROOT --engine CAMERA --engine DCP --group-by lighting --group-by scene --csv TRAIN.csv
python scripts/score_camera_looks.py ROOT --engine CAMERA --engine DCP --group-by lighting --group-by scene --split holdout --csv HOLDOUT.csv
```

Use `--group-by scene` for the existing scene labels or combine both flags
for each observed pair. The scorer adds only the requested labels to the
CSV and breaks down each camera and the all-camera summary by those labels.
It prints quoted labels, trims outer whitespace and keeps case distinct.
Missing or blank lighting appears as `unlabeled`. Rejected photos still count
toward the total for their labels. An absent combination has no row.
The scorer never infers lighting or subjects from pixel colors.

By default the reference is the Lightroom default. For a matched Adobe
Standard comparison, add `--reference adobe-standard` after checking the
[profile batch](lightroom-corpus.md#match-a-profile-or-slider-to-a-smaller-reference-batch).

For a strict comparison, put Camera first and add `--check-de76`. This enables
shared geometry and fails if any photo is rejected or any candidate increases
that photo's mean ΔE76 over Camera on the common area. Ties pass. For a
profile without an embedded curve, record whether **Camera tone** was enabled.
Inspect skin tones and pale highlights separately even when the check passes.

## Check comparability first

By default each export registers independently to the selected Lightroom reference with the
[native tone workflow](scene-tone.md#registration-and-limits). Only the
intersection of all accepted footprints contributes. It must cover at least
90% of the largest frame. Expect small residual errors from radial mapping,
JPEG encoding and slight disagreements in edge position. Inspect outliers at
100% zoom. Scoring reads native strips and uses temporary storage of roughly
three bytes per pixel per image, including the reference. Three variants of
a 50-megapixel photo need about 600 MB of free temporary storage.

Add `--dng-geometry` to retry failed registrations with lens metadata from
the matching original in `RAW`. Use upright native renders of the full DNG
default crop. Each engine must independently pass the [tone registration
checks](scene-tone.md#registration-and-limits). Existing accepted matches
keep their original mapping. A successful lens retry records `dng` in the
CSV model column. The same shared area and split rules apply to both the
default and Adobe Standard batches.

### Compare looks from the same renderer

When only the look changes, a color or tone difference can move a landmark
match by a pixel. Use `--shared-geometry` for variants known to share the
same native pixel grid. Choose the first `--engine` as the control before
comparing scores and keep the order fixed across runs.

```sh
python scripts/score_camera_looks.py ROOT --engine CAMERA --engine DCP --shared-geometry --dng-geometry --csv TRAIN_SHARED.csv
```

Every look still registers independently to Lightroom. The same 90% overlap
rule applies to the intersection of all those mappings. Each additional look
must also match the control's dimensions and pass a zero-shift landmark check
against it. The DNG retry only applies to the independent Lightroom matches.
A substantial tone change or a lack of clear landmarks can prevent that
additional check from succeeding. Inspect the exclusions and use independent
registration for variants with genuinely different borders.

On the common reference area, the scorer samples all looks at the control's
nearest native coordinates. The CSV names that engine in `geometry_control`
and reports its mapping in the usual registration fields, including `model`.
Fields starting with `independent_` preserve each look's own registration
diagnostics. Both modes keep the same split and color-group rules.

### Exclusions

A missing selected export, unsupported geometry or inadequate shared area excludes the
photo from **every** variant. The report records a reason and the command
returns 1 after scoring the remaining photos. Invalid manifests, duplicate IDs,
unreadable files or missing directories stop the run with exit code 2.
Compare variants in one invocation. Adding another variant can change both
the accepted photos and the evaluated area.

## Read the results

The CSV gives per-photo group scores, pixel counts, shared overlap percentage
and registration diagnostics. An accepted photo with zero pixels in a group
has status `empty` and blank scores there. The summary shows the number of
contributing photos, accepted photos and selected photos, in that order.
It averages each contributing photo equally per camera and across cameras
within each split. Check pixel counts before drawing conclusions from rare
colors. Tune on train only and keep holdout results separate.

The scorer converts sRGB to CIELAB using D65 as the reference white. It
selects every group from the Lightroom pixels alone, so changing a candidate
cannot move difficult colors out of the comparison. C* is Lab chroma and h
is the hue angle from the positive a* axis toward positive b*.

| Group | Lightroom selection |
| --- | --- |
| all | Every shared pixel |
| neutral | C* ≤ 8 |
| saturated | C* ≥ 45 |
| skin_like | 30° ≤ h < 75°, 12 ≤ C* < 55, 20 ≤ L* < 90 |
| foliage_like | 95° ≤ h < 155°, C* ≥ 12, 20 ≤ L* < 90 |
| shadows, midtones, highlights | L* < 25, 25 ≤ L* < 75, L* ≥ 75 respectively |

Color groups may overlap. The skin-like and foliage-like labels are color
proxies only. They can include unrelated subjects and miss actual skin or
leaves. The exposure bins describe rendered lightness, which also depends on
the tone curve and cannot identify a sensor exposure offset.

- `de76` averages pixelwise Euclidean Lab distances. `lightness_mae` and
  `chroma_mae` average absolute L* and C* errors.
- `hue_component_mae` averages √max(0, Δa*² + Δb*² − ΔC*²) in Lab units.
  This term approaches zero for neutral colors. It gives no direction in degrees.
- Signed biases use candidate minus Lightroom. Positive `lightness_bias` means
  lighter and positive `chroma_bias` means more colorful. Positive `a_bias`
  points toward red and positive `b_bias` toward yellow.
- `extra_clip_pct` counts the percent of group pixels with a candidate channel
  at 0 or 255 where all Lightroom channels are interior. This flags possible
  gamut or tone clipping. An encoded endpoint alone cannot establish lost detail.

These scores measure agreement with this Lightroom export recipe. They cannot
establish scene color accuracy or attribute a difference solely to the profile.
Keep private-corpus findings separate from CI parity baselines.
