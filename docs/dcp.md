# Standalone camera profiles

The engine supports local V2 camera profiles. `rpe_core::dcp::CameraProfile::read` opens a
single local file. `CameraProfile::parse` accepts the same data in memory. Neither
operation installs profiles, scans directories, changes catalog settings or renders
pixels. Keep third-party profiles outside the repository.

```rust
use rpe_core::dcp::CameraProfile;

fn inspect(path: &std::path::Path, unique_model: &str) -> rpe_core::Result<()> {
    let profile = CameraProfile::read(path)?;
    if profile.matches_camera(unique_model) {
        println!("{} ({})", profile.name, profile.unique_camera_model);
    }
    Ok(())
}
```

Supply the full DNG UniqueCameraModel. Comparison trims outer whitespace and
ignores ASCII case. The model name alone in a RAW catalog may omit the make.
Check compatibility before using a profile. Never infer compatibility from the filename.

## Choose a profile in Develop

Open a RAW photo in a saved catalog. Select **Upgrade to V2…** if the active version
still uses V1. Review the catalog compatibility warning before confirming.
Select **Import DCP…** and choose a standalone camera profile that matches
the RAW. This applies it to the current version and saves a local copy.
Choose an SDR profile without a gain map. Spiteroom declines new HDR profiles
and profiles with spatial gain maps before copying the file or changing the
edit. A missing dynamic range tag means SDR. Ordinary hue and saturation
tables and look tables are supported.

Use **Profile** to switch among compatible profiles. **Clear profile** returns
to Camera default and keeps the local copy for history and other photos.

**Camera tone** appears for local profiles without an embedded tone curve.
It starts off. Turn it on to add exposure and contrast while keeping the
local profile's color transform. It sets black from the darkest part of the
photo, keeps bright colors apart until the end and turns clipped clouds or
reflections white instead of pink. Changing or clearing the profile resets
Camera tone. Reimporting the same profile preserves it. Copy **Profile** to include this choice when pasting edits.

Photos that already had Camera tone on keep their earlier rendering. To use
the current version, turn Camera tone off and back on.

**Preserve hue** appears on those earlier edits. Turn it on to keep the
profile's hues through the contrast curve. You can compare the two results
without reimporting the profile. Turning off Camera tone hides this choice until
you turn Camera tone back on. Changing profiles clears both choices.
Later slider and mask adjustments can still change the colors.

New V2 profile selections store `dcp_highlights`. For profiles without a tone
curve, Spiteroom scales bright colors down to the top of the look table for
lookup and restores their brightness afterward. Existing edits keep their
original rendering when reopened or relinked. To use the new rendering on an
older edit, choose **Clear profile**, select the profile again and restore
**Camera tone** if you used it before.

The saved V2 setting `dcp_camera_tone` defaults to false and is omitted when
off. When enabled, `Calibration.base_exposure_ev` adds to Exposure before
the profile's look table. The transform applies file and profile compensation
once. New selections also use the Camera highlight roll-off on each linear
ProPhoto channel before the lookup and ease bright colors into the sRGB
range. The display stage applies
`Calibration.base_curve` before slider curves. The profile retains its own
color transform. An embedded profile curve always takes precedence, including
for hand-edited settings.

When pasting edits that include a local profile, incompatible cameras and V1
versions are skipped. Exclude the profile to copy the other adjustments.
Previously registered profiles remain available with their original rendering,
including profiles previously processed as SDR or without their gain map.
If a stored file goes missing, switch to a saved version that uses it and
choose **Import DCP…**
with the exact original file. In the CLI, use `develop set` with `--dcp` on
that version. Spiteroom checks the file contents against the saved ID.
A different file with the same name cannot repair the link. Keep the
`dcp-profiles` folder with the catalog when moving it between machines.

A DCP describes a camera transform and can include a look and tone curve.
Additional creative adjustments from an XMP profile are not included. Compare
brightness and saturation after switching profiles, especially when the DCP
has no tone curve. Spiteroom ships no third-party profile files.

## Bind a local profile to one edit

Use the following commands from the workspace root, substituting the catalog,
asset ID and local profile file. The first V2 edit backs up the catalog and
updates its compatibility level. Older builds may no longer open it.

```sh
cargo run -p rpe-cli -- --catalog photos.rpedb develop set 42 --upgrade-v2 --dcp "/path/to/profile.dcp"
cargo run -p rpe-cli -- --catalog photos.rpedb develop show 42
cargo run -p rpe-cli -- --catalog photos.rpedb render 42 --max-dim 1600 --out preview.png
```

For a photo already on V2, omit `--upgrade-v2`. Add `--camera-tone true` to
`develop set` when importing a profile or to enable it for the existing
selection. This requires a matching local profile without an embedded tone
curve. Use `--camera-tone false` to disable it even if the photo or profile
is offline. To clear the local profile and keep the other edits, run
`cargo run -p rpe-cli -- --catalog photos.rpedb develop set 42 --profile camera`.
The default render process for new edits is unchanged.

Since [V2.1](V2_VERSIONS.md), Camera tone works in scene light. A V2.0 edit
keeps the display curve and roll-off described above. In order, V2.1:

1. Raises channels clipped at the sensor to the selected white. A single
   clipped channel beside dark ones is a real color and is left alone.
2. Subtracts a black level measured from the darkest 1% of the whole photo,
   with a small red and blue offset at high ISO. Every crop, zoom level and
   export uses the same value, and it scales with Exposure.
3. Applies the profile's look table, then the creative look's table. The
   creative table is read at 0.79 of scene brightness in shadows and midtones,
   falling to 0.52 in highlights.
4. Maps the lightest and darkest channels through one fitted curve and places
   the middle one between them, in linear light for dark colors and encoded
   light for bright ones.
5. Converts to sRGB and clips each channel.

The curve and black level were fitted to Lightroom's rendering of 12 photos
from two cameras and checked on 10 others. `dcp_preserve_hue` and
`Calibration.base_curve` have no effect in V2.1.

V2.2 keeps these steps, with step 2 and the curve in step 4 fitted again to 20
photos from three cameras:

- The black level includes what the sensor reads above its stated black at high
  ISO. That is the same in every camera channel, so white balance and the file's
  own exposure decide its color.
- Dark and middle tones are up to about 1.5 units of lightness darker.
- The profile's look table is read at 0.60 of scene brightness in shadows and
  midtones, rising to 1 in highlights, which keeps middle tones from getting too
  colorful. The creative table is read at 0.82, falling to 0.48.
- The points of a creative look's curve are joined with a natural cubic spline.

For edits with the earlier version, use `--preserve-profile-hue true` with `develop set` to enable both Camera
tone and Preserve hue. Use `--preserve-profile-hue false` to return to the
per-channel curve. Existing recipes omit `dcp_preserve_hue` and use the
per-channel response. Both modes use the same base curve for the highest
and lowest display channels. Preserve hue places the middle channel at
its original fraction of that range before applying slider curves.

GUI and CLI use `rpe_catalog::dcp::ProfileStore::for_catalog(catalog_path)`.
Pass the actual database path the application opened. The store is a sibling
`dcp-profiles` directory. Catalogs in that folder share it. For a session with
no database, supply a trusted application-owned directory to `ProfileStore::new`.
Never take the directory or the profile selection path from saved edit data.

```rust
// The user has already enabled V2 and selected a profile file.
let store = rpe_catalog::dcp::ProfileStore::for_catalog(catalog_path);
let input = rpe_core::raw::dcp_input(raw_path, &raw.metadata)?;
store.bind(&mut settings, &input, selected_profile_path)?;
// Commit settings through the usual edit history after successful binding.

// On load, build a renderer for this RAW and the saved settings.
let renderer = rpe_catalog::dcp::renderer_for(Some(catalog_path), &raw, raw_path, &settings)?;
let image = renderer.render_working_checked(&head, &raw, &settings, cancel)?;
```

Registration copies the selected bytes into the store under their lowercase
SHA-256 digest plus `.dcp`. It validates the model and as-shot transform first.
Keep the profile files private and observe their distribution terms when
moving a catalog folder. History and snapshots carry only the profile ID.
Selecting a built-in profile or resetting edits clears the current reference.
It leaves the file available for undo or other photographs.

Resolve again when the RAW or profile changes and on export. Use the same
decoded file for the input path, metadata and cached working image. Resolution
checks the stored digest, compatibility and transform. Display errors to the
user and stop that render. If a file is missing, select the original DCP again.
If the stored copy changed, move it out of the store before re-registering the
original. Registration never overwrites an existing file. Built-in profiles
need no lookup. The existing preview API returns `None` for cancellation or a
profile error. The checked API distinguishes these cases.

The DCP supplies the base look. Its file and profile compensation apply once,
with user exposure before the look table. Custom white balance uses offsets
from the editor's calibrated As Shot label. For DNGs with AsShotWhiteXY,
a V2 upgrade sets `profile_xy_white` so these offsets start at the selected
profile's interpolated camera neutral, including analog balance and matching
camera calibration. Existing edits retain the decoder's Custom reference.
Tone sliders, color, local edits, sharpening and geometry then follow the
common display path.

## Supported data

The reader follows the camera profile tags and color model in the
[Adobe DNG specification](https://www.adobe.com/support/downloads/dng/dng_sdk.html).
It uses rawler tag identifiers where available. Standalone DCP files begin with
`IIRC` or `MMCR`, followed by an offset to a single TIFF-style directory.
Ordinary TIFF images and embedded DNG profiles are outside this entry point.

Before registering a new file, the catalog calls `CameraProfile::import_requirements`
on the selected bytes. It validates `ProfileDynamicRange` using the
[DNG 1.7.1 specification, pp. 94–95](https://helpx.adobe.com/content/dam/help/en/camera-raw/digital-negative/jcr_content/root/content/flex/items/position/position-par/download_section_733958301/download-1/DNG_Spec_1_7_1_0.pdf#page=94).
The version field distinguishes the [big-endian payload used by ExifTool](https://raw.githubusercontent.com/exiftool/exiftool/master/lib/Image/ExifTool/Exif.pm#:~:text=ProfileDynamicRange)
from one using the directory's byte order. Only the dynamic range flag selects HDR. The output
hint never selects it. Parsing alone remains compatible with saved profiles.

The same check detects `ProfileGainTableMap2` (pp. 86–88), which varies gain
by location and brightness. It also declines `ProfileGainTableMap` (p. 71)
if that earlier image tag appears in a standalone profile. These checks apply
only to the imported DCP file. They leave RAW and DNG image decoding unchanged.

- Profile name, full camera ID and the first nonsingular 3 × 3 ColorMatrix are
  required. The signature, copyright, embedding policy and profile exposure offset
  are optional. BaselineExposureOffset and the RAW's BaselineExposure are distinct.
- The two calibrations retain their file order and their own illuminant codes.
  A single calibration can omit the illuminant. A second requires distinct,
  nonzero codes and both color matrices. ColorMatrix maps XYZ into camera space.
  ForwardMatrix, when present, maps balanced camera values into XYZ D50.
- Hue/saturation corrections belong to the respective calibration. The look table
  stays separate for later use after exposure adjustments. Store table dimensions
  as hue, saturation and value. For indices `h,s,v`, the cell offset is
  `(v * hue_count + h) * saturation_count + s`. Each cell contains a hue rotation
  in degrees, a saturation multiplier and a value multiplier. Preserve the linear
  or sRGB value encoding when sampling.
- Tone curve samples are linear input/output pairs. The reader retains an absent
  curve as `None`.

## Evaluate the profile

Call `profile.prepare(temperature_kelvin)?` once per white balance. Supply the
correlated color temperature of the selected white in kelvin. For dual profiles,
the reader uses the nominal temperatures of EXIF illuminants 17–24 (A, B, C,
D55, D65, D75, D50 and ISO studio tungsten). Other dual illuminants return an
error. Single profiles need no temperature lookup. The prepared state blends
both sets of matrices and correction tables by reciprocal temperature, clamped
at the endpoints. A single camera map applies across the whole range. A pair
of matrices that becomes singular when blended cannot be used.

The prepared `color_matrix` and optional `forward_matrix` are in the same
coordinates as the parsed matrices. Apply the appropriate camera transform
separately. The caller handles camera calibration, analog balance and white
balance. Supply **normalized linear ProPhoto RGB** to these distinct steps.

1. `apply_hue_sat(rgb)` applies the camera correction. Hue wraps through red.
   The lookup interpolates across hue, saturation and value, with a constant
   result along any single-sample axis. For sRGB-encoded 3D tables, encode
   only the HSV value, perform lookup and scaling there, then decode it.
2. Apply exposure and other scene adjustments outside these helpers.
3. `apply_look(rgb)` applies the creative table using the same lookup rules.
4. `apply_tone(rgb)` evaluates a natural cubic spline on the darkest and
   brightest channels and keeps the third channel's relative position.

Missing steps pass their input through unchanged. Active steps restrict inputs
and outputs to the SDR range [0, 1] and replace nonfinite inputs with black.
Do not feed them signed or extended values requiring later highlight recovery.
The helpers leave process selection, RAW headroom, exposure offsets, output
conversion and display encoding to the renderer. Calling them does not
activate a profile in the editor.

## Render a local diagnostic

From the repository root, supply a RAW, a matching local profile and a fresh
output path outside the repository. The optional longest edge defaults to 960
pixels. The example uses the renderer's integer downsampling and respects EXIF
orientation. It exits on an incompatible camera or existing destination.

```sh
cargo run -p rpe-core --example dcp_preview -- "/path/to/input.dng" "/path/to/profile.dcp" "/path/to/preview.png" 960
```

The preview is an 8-bit sRGB PNG. The command reports the camera, profile,
interpolated temperature, exposure terms and presence of forward matrices
and tone curve. It bypasses Develop edits, noise reduction, sharpening and
the editor's default look. This is a color diagnostic for RGB mosaics.
It makes no claim of matching Lightroom's rendering or highlight recovery.

### Camera conversion

1. Call `raw::dcp_input(path, &raw.metadata)?` on the decoded file. For a native
   RAW the decoder supplies make, model and reciprocal white balance coefficients.
   For a DNG use the root UniqueCameraModel, AsShotNeutral or AsShotWhiteXY,
   AnalogBalance, camera calibration and BaselineExposure. Missing analog balance
   and per-unit calibration default to identity. Use the two camera calibration
   slots in file order only when the camera and profile signatures match exactly.
   [DNG 1.7.1, page 36](https://helpx.adobe.com/content/dam/help/en/photoshop/pdf/DNG_Spec_1_7_1_0.pdf#page=36)
   allows SHORT or RATIONAL for AsShotNeutral. With three positive SHORT values,
   a selected DCP uses the unit-peak neutral for white balance, scene analysis
   and highlight recovery. Upgrading a photo to V2 sets `normalize_short_neutral`
   so built-in looks use the same scale for rendering, slider labels and the
   picker. Earlier edits retain the original decoder gains. AsShotWhiteXY
   and AnalogBalance require RATIONAL. The `short_neutral_gains()` method on
   `DecodedRaw`, `CameraInput` and `ResolvedProfile` returns the normalized
   as-shot multipliers for a SHORT source without further file access.
2. Call `profile.transform(&input)?` once per selected white. For a different
   white, set `input.white` to `CameraWhite::Xy([x, y])` or
   `CameraWhite::Neutral([r, g, b])` first. Camera neutrals are scaled to unit
   peak. The transform iteratively estimates illuminant weights from the
   camera neutral. It approximates correlated temperature by finding the
   closest Planckian white in CIE 1960 uv, keeping the selected tint.
3. Feed each pre-WB sample from `WorkingImage::camera_rgb()` directly to
   `transform.linear_prophoto(sample)` for signed linear values. It undoes
   analog balance and calibration, then uses the reference neutral to balance
   the channels before the forward matrix. Without a forward matrix it inverts
   the selected ColorMatrix and uses linear Bradford adaptation to D50.
   See the [DNG camera transform](https://paulbourke.org/dataformats/dng/dng_spec_1_6_0_0.pdf#page=87).
4. For the diagnostic, pass that same **camera** sample to
   `transform.render_srgb(sample)`. This includes step 3. It applies the camera
   HSV map at unit peak for extended highlights and restores the peak before
   exposure. It adds the file and profile EV terms once, with missing terms
   contributing zero. The look table, tone curve and sRGB gamut mapping
   follow. With no tone curve, the look table uses the same peak scaling as
   the camera map. Profiles with a curve keep their original SDR limits.

## Limits and checks

The reader caps input at 16 MiB, the directory at 512 entries, each text tag at
4 KiB, each table at 262,144 cells and the tone curve at 65,536 knots. It checks
field ranges before allocating arrays. It rejects duplicate tags, invalid
rational denominators, nonfinite floats, inconsistent dimensions, invalid curve
endpoints and non-increasing input coordinates. It accepts one or two standard
illuminants. Custom illuminant data and third illuminants are unsupported.
It skips unconsumed tags after structural validation. Successful parsing alone
does not establish color accuracy or the right to redistribute a profile.

Run `cargo test -p rpe-core --lib --test dcp --test dcp_transform` from the repository root. The tests construct
synthetic little- and big-endian profiles and malformed cases. They do not require
Lightroom, private RAWs or installed camera profiles.

For edit round trips, cached and full rendering, and local storage failures,
run `cargo test -p rpe-core --test dcp_binding` and
`cargo test -p rpe-catalog --test dcp_store`.
Use `cargo test -p rpe-cli --test dcp --test cli_trycmd` and
`cargo test -p rpe-gui --lib dcp` for CLI, preview and export checks.
