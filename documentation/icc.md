# RGB output, display and soft proofing

`rpe-icc` provides the headless transform boundary for #296. Current renders,
exports and catalog settings are unchanged. The crate takes explicit profile
bytes and packed floating-point rows. It does no file I/O or display discovery.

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
