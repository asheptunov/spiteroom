# Compare scene-relative tone response (#492)

This offline experiment measures what moving a slider changes. It subtracts
each renderer's default from its own edited preview before comparing with
the corresponding Lightroom difference. The active V1 process is unchanged.

Use the [private reference set](lightroom-corpus.md) with all six tone
batches, including both midpoint passes. Run from the repo root with Pillow
9.1+ and NumPy available. On Windows append `.exe` to the example path.

```sh
cargo build -p rpe-core --example scene_tone_sweep
python scripts/compare_scene_tone.py "PATH_TO_SET" target/debug/examples/scene_tone_sweep
```

The example streams whole-frame RGBA previews to the script. Each render
reuses a settings-free head at up to 960 pixels on the long edge. The script
averages absolute differences of the signed changes in encoded RGB luma
(Rec. 709 weights, 0–255) on a 240-pixel grid. JPEG decoding can use a
reduced DCT scale before box filtering. Lower values indicate a closer
match. Each photo has equal weight. The last column counts regressions
relative to V1. The comparison assumes matching framing and orientation.
An embedded lens correction or different profile can still affect results.

The candidate estimates two log intensity anchors on a white-balanced
camera preview and applies a shared gain to the three linear channels.
This preserves channel ratios before clipping. The gain is pointwise once
the anchors are fixed. It cannot distinguish texture from a local change
in illumination. Compare regional contrast, halos, hue shifts, saturation
and timing separately before considering a new process. Full-resolution,
region, mask and AI inputs are intentionally excluded from this experiment.
Keep full-resolution parity and native noise tests separate.
