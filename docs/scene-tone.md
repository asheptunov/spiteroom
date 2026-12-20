# Compare scene-relative tone response (#492)

In Develop, choose **Use V2** above Profile and enable **Adaptive tone**
below Exposure. Existing V1 and V2 edits keep their previous tone response
until you opt in. Undo or turn the switch off to restore that response.

The comparison measures what moving a slider changes. It subtracts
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

The second column of errors uses the live V2 pipeline with Adaptive tone
enabled. The default may differ because V2 also applies DNG exposure and
preview noise reduction. To isolate the gain with V1 defaults, use
`scene_tone::preview` on a whole-frame coarse head without masks or AI.

Both global and masked adjustments use as-shot log brightness percentiles
from the same bounded grid over the whole active frame. A region never
computes its own range. The linear gain follows denoising and precedes
the user's white balance, exposure and display clipping. Multiplying all
three channels by the same value preserves their ratios. The current gain
remains pointwise after the percentiles are fixed. Very similar brightness
values receive the same gain even in different surroundings.

Pulling Highlights down also blends in a reconstruction for saturated sensor
blocks. A partial clip needs at least two nearby donors with consistent
color ratios. A fully clipped block gets a neutral estimate without invented
texture. No evidence means no partial repair. The first negative adjustment
builds a sparse map, reused on subsequent edits to the same head.
Run `cargo test -p rpe-core --test highlight_recovery` for synthetic
one-, two- and three-channel clips and native or reduced crop checks.
Check real photos separately at 100% for color fringes and lost texture.
