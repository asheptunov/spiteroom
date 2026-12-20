# Standalone camera profile reader

This is the ingestion step of #295. `rpe_core::dcp::CameraProfile::read` opens a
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

## Supported data

The reader follows the camera profile tags and color model in the
[Adobe DNG specification](https://www.adobe.com/support/downloads/dng/dng_sdk.html).
It uses the existing rawler tag identifiers. Standalone DCP files begin with
`IIRC` or `MMCR`, followed by an offset to a single TIFF-style directory.
Ordinary TIFF images and embedded DNG profiles are outside this entry point.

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
  curve as `None`. Interpolation, white balance, illuminant blending and rendering
  belong to a subsequent, versioned color pipeline.

## Limits and checks

The reader caps input at 16 MiB, the directory at 512 entries, each text tag at
4 KiB, each table at 262,144 cells and the tone curve at 65,536 knots. It checks
field ranges before allocating arrays. It rejects duplicate tags, invalid
rational denominators, nonfinite floats, inconsistent dimensions, invalid curve
endpoints and non-increasing input coordinates. It accepts one or two standard
illuminants. Custom illuminant data and third illuminants are unsupported.
It skips unconsumed tags after structural validation. Successful parsing alone
does not establish color accuracy or the right to redistribute a profile.

Run `cargo test -p rpe-core --test dcp` from the repository root. The tests construct
synthetic little- and big-endian profiles and malformed cases. They do not require
Lightroom, private RAWs or installed camera profiles.
