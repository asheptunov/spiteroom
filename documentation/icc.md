# RGB output, display and soft proofing

`rpe-icc` provides the headless transform boundary for #296. The crate takes
explicit profile bytes and packed floating-point rows. The optional
`system-display` feature provides a separate monitor lookup for the GUI.
The CLI selects a profile for a single export. Develop
keeps its own display and soft-proof selections in memory for the session.

## Preview a display or proof profile

Open **Display and soft proof** near Profile in Develop. In the New UI
Preview, expand **Color** first. The initial display is sRGB and proofing
is off.

1. Select **Choose proof profile…** to simulate an RGB output profile on
   the current display. Use **Show soft proof** to compare the preview
   with the original colors. **Clear proof** removes the proof profile.
2. Use **Proof intent** to select relative colorimetric or perceptual
   mapping into the proof profile. A profile missing the requested
   mapping leaves the previous selection in place.
3. Enable **Manual display conversion** only for an unmanaged window.
   On Windows or macOS, select **Use this display’s profile** to check
   the display containing most of the window. Repeat after moving the
   window to another display or changing its profile. **Choose display
   profile…** still opens the file picker for ICC or ICM files.
   **Use sRGB** returns to the default and keeps the proof selection.

Leave sRGB selected if unsure. A second conversion can distort the
preview. The lookup reads the profile supplied by the system at the
time of the request. It does not detect whether this window already
receives automatic color management. A missing or incompatible profile
leaves both previous selections active.

- On Windows, [MonitorFromWindow](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-monitorfromwindow)
  selects the intersecting monitor. The worker asks
  [GetICMProfileW](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/nf-wingdi-geticmprofilew)
  for the current profile of that display device. Automatic lookup
  accepts a regular ICC or ICM file in the local Windows color directory.
  [Advanced Color](https://learn.microsoft.com/en-us/windows/win32/wcs/advanced-color-icc-profiles)
  can change which profile Windows reports. Keep sRGB if the system
  manages the window’s colors.
- On macOS, the [window’s screen](https://developer.apple.com/documentation/appkit/nswindow/screen)
  supplies the display color space. The app copies its
  [ICC data](https://developer.apple.com/documentation/appkit/nscolorspace/iccprofiledata)
  on the main thread when available. Check the window’s color space
  and ColorSync conversion separately. The display profile can differ
  from the color space used by the window server.

To verify manually on Windows, use two displays with different profiles
in Color Management. Check the displayed filename on each, including
after dragging the window across the boundary and repeating the lookup.
On macOS, check the reported color space against each display’s profile
in ColorSync Utility. Move the window and repeat the lookup. On both
platforms, confirm that moving alone leaves the selection unchanged,
proofing remains active and **Use sRGB** clears display conversion.

Both sides of a comparison use the same transform. The preview worker
reuses the decoded RAW and demosaic head. A managed preview renders a
second color pass for the photo texture, adding processing time and
one temporary full-size RGBA buffer at the requested resolution. Scopes,
the white balance picker and clipping indicators use the edited sRGB
values. Mask coverage and the sharpening overlay stay unconverted.
Choices leave saved edits, history, Library thumbnails and exports
unchanged. The profile is held in memory, so choose the file again
after changing it on disk.

For verification on each desktop, use a test catalog and try a valid
profile, cancel a replacement, then choose a malformed file. Check the
current selection, zoom to 100%, compare both sides, change the proof
while a render is pending, and clear it. Compare two exports of the
same edit before and after. Restart and confirm sRGB and proofing off.
Run `cargo test -p rpe-gui --lib screen` for the headless checks.

## Export JPEGs from the app

File → Export starts in sRGB each time. Choose **Choose profile…** to
convert the whole batch to a local RGB ICC or ICM profile. Alternatively,
select **Use proof profile** to copy the current proof profile and its
intent, even when the proof preview is off. The display profile is never
copied. Check **Output intent** and the name before exporting.

The app validates the profile in the background, converts each photo
once before quantizing and embeds the selected profile bytes in each
JPEG. Anyone receiving the file can read the embedded profile, including
its metadata. Cancelling a replacement preserves the selection. If a
replacement fails, choose another profile or confirm the current one.
Select **Use sRGB** to clear a custom profile.

## Export a JPEG from the CLI

From the repository root, substitute your catalog, asset ID, local RGB ICC
file and a new JPEG path. Use quotes for paths containing spaces.

```sh
cargo run -p rpe-cli --bin rpe -- --catalog "library.rpedb" render 1 --out "photo.jpg" --output-profile "output.icc" --intent relative
```

Both Windows and macOS accept native paths. The profile can have any file
extension. The destination must end in `.jpg` or `.jpeg`, case insensitive.
JPEG export uses quality 100 and requires a new filename. Relative
colorimetric is the default. Use `--intent perceptual` for perceptual output.
The CLI validates the profile before decoding the photo, converts its pixels,
then embeds the original profile bytes in the JPEG. Invalid profiles fail
without writing an untagged replacement. The original PNG command remains
available. Omitting `--output-profile` uses the standard sRGB renderer.

## Renderer boundary

`CpuRenderer::render_with_output` accepts an optional AI plate and an
optional `render::OutputTransform`. `render_working_with_output` accepts
the cached head and an optional cancellation flag. The callback receives
packed display RGB after global and masked color adjustments and before
final quantization. After **Use V2**, standard sharpening measures the same
edges in sRGB regardless of the selected display, proof or export profile.
Changing the profile can still change the visible contrast of an edge.

For these upgrades, `sharpen_before_output` records that the renderer must
apply local Sharpness and then global sharpening before the ICC transform.
The standard filter computes its usual byte corrections. The renderer applies
those corrections to the floating-point samples and retains fractional
channel values for the transform. Only the interior rows of each overlapping
strip reach the transform. An identity transform produces the ordinary sRGB
image byte for byte.

Older edits without this setting keep their saved order, with standard
sharpening applied to the converted 8-bit device channels. Precision
sharpening already finishes before conversion. Geometry uses the same
orientation and crop as an ordinary render.

Image workers may call the callback concurrently. Return
`CoreError::OutputColor` on failure. A cancelled preview returns `Ok(None)`
and a failed transform discards the image. The callback processes photo
pixels only. Compute range-mask coverage and sharpening overlays without
the transform, and composite UI overlays separately. Never apply a display
or proof conversion to mask data. The source histogram stays in sensor space.

## Calling the transform

Construct one transform per profile combination and intent. Share it across
workers. Each call consumes a row of encoded sRGB triples in `[0, 1]` before
final quantization. Pass alpha separately. A signed linear working-space
sample needs output mapping and sRGB encoding first. This boundary cannot
recover colors already lost during that mapping.

```rust
use rpe_icc::{Error, Intent, Profile, Transform};

fn proof_for_srgb(profile_bytes: &[u8]) -> Result<Transform, Error> {
    let profile = Profile::from_bytes(profile_bytes)?;
    Transform::proof(&profile, None, Intent::RelativeColorimetric)
}

fn proof_row(proof: &Transform, source: &[f32], out: &mut [f32]) -> Result<(), Error> {
    proof.apply(source, out)
}
```

| Call | Encoded RGB result |
| --- | --- |
| `Transform::output(&profile, intent)` | Output-device RGB for that profile. Keep the original bytes for embedding. |
| `Transform::display(&profile, intent)` | Display RGB for a caller managing the display itself. Avoid double conversion by the compositor. |
| `Transform::proof(&proof, display, intent)` | Simulated output on `Some(&display)`, or sRGB when explicitly passing `None`. |

Proofing applies the selected output intent to the proof device, bounds
device values, then uses a relative colorimetric transform from that device
to the display. The transforms operate in blocks of 256 pixels. Proofing
uses 3 KiB of intermediate RGB scratch per call. The CMS can limit channel
values internally. Each leg rejects nonfinite results and limits remaining
samples to the device interval. Discard the complete destination on error.
These values do not provide a gamut warning or simulate paper, ink density,
ambient light or black-point compensation.

## Profiles and intent

The crate uses the same locked `moxcms` dependency and features as `image`.
It selects the float transform and ICC curves. Supported profiles are RGB
display, output or color-space profiles. A display target cannot be an
output-device profile. XYZ matrix/TRC profiles use one mapping for both
intents. RGB LUT profiles with XYZ or Lab connection space need B2A0 for
perceptual output and B2A1 for relative output. Proof simulation also needs
A2B1 on the proof profile and B2A1 on a LUT display. Missing tables return
errors. CMYK, device links and D2B/B2D transforms are outside this scope.

Limit file reads to `MAX_PROFILE_BYTES + 1` and reject oversized input.
The parser accepts one complete profile of at most 8 MiB with up to 128
directory entries, checks tag ranges and duplicates, and skips descriptive
metadata. It sets the CMS curve limit to 32,768 entries and the classic LUT
grid limit to 4,194,304 points. Preserve the original profile separately.

Run `cargo test -p rpe-icc` at the repository root. Tests generate profiles in
memory, including a reduced-gamut proof target, distinct intent LUTs, a
linear transfer curve, sRGB and Display P3. No external profiles are shipped.
Run `cargo test -p rpe-core --lib render::output::` for cancellation,
fractional precision, mask and AI parity checks. Run
`cargo test -p rpe-cli --test icc` for a synthetic DNG, decoded JPEG samples,
multi-segment ICC embedding and destination validation.
