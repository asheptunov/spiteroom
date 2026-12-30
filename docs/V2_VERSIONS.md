# Changing V2 without changing saved edits

**A photo that someone already edited must keep its look after an app update.**
V2 therefore has a minor version, saved with every V2 edit. If a change would
make a saved photo look different, it needs a new minor version.

| Version | Released in | Saved as |
| --- | --- | --- |
| 2.0 | 0.6.0 | no `v2_minor` value |
| 2.1 | 0.6.1 | `"v2_minor": 1` |
| 2.2 | not yet | `"v2_minor": 2` |

People still choose "V2" in the app. The number is internal.

## Do I need a new version?

Yes, if any pixel of a saved V2 edit could change. That includes a fixed bug, a
new constant and a better filter.

No, for a change to the interface, or for a speedup with identical output.

All such changes in one release share one version. If the newest version has not
been released yet, change it freely. There is one number for all of V2. Don't
add a flag for one change.

## How edits get their version

- Spiteroom asks once per catalog whether to use V2. After a yes, new photos and
  photos without edits use the newest version. `v2_choice.rs` in `rpe-catalog`
  stores the answer and applies it.
- Switching an edited photo adds a version called "V2". The edited version
  doesn't change.
- An edit keeps its version when its sliders change, when it is reset, copied,
  saved as a snapshot or restored from History.
- Pasting settings never changes the version of the photo that receives them.
  Between 2.0 and a later version, it also leaves that photo's improvements
  (see below) as they were.
- V1 edits ignore the number.

`DevelopSettings::v2_minor` holds the version and `V2Minor` in
`crates/rpe-core/src/develop/v2_minor.rs` lists them all. Older flags such as
`smooth_mottling` select steps within 2.0, exactly as they did in 0.6.0. They
never select code of a later version.

## Improvements that used to be switches

2.0 has a switch for each of these, all off at first: Adaptive tone, Reduce
highlight casts, Adaptive Dehaze, Smooth Vibrance, Recover fine detail and
Precision sharpening. From 2.1 they all start on, a reset keeps them on, and
Develop has no switch for them. `develop/v2_options.rs` decides this.

They are still saved with each edit, so one that is off stays off and shows its
switch. The command line can turn each off for comparisons.

Don't add a switch for a new improvement. Make it part of the next version.

## Where 2.0 lives

| Files under `crates/rpe-core/src` | Contents |
| --- | --- |
| `denoise/v2_0.rs`, `denoise/v2_0/` | Noise model and Color noise reduction |
| `render/v2_0.rs`, `render/v2_0/` | Luminance noise reduction and Precision sharpening |
| `render/demosaic/v2_0.rs` | Recover fine detail |

These are the sources of 0.6.0. Never change what they compute. They still call
some helpers that later versions use too, such as the guide planes, the block
transform in `luma_candidate/dct.rs`, `bayer_chroma.rs` and `fill_tiled`. Before
you change such a helper, copy the old one into the 2.0 module.

Small differences are a branch on `uses_v2_0` instead. See
`render/preview_nr.rs`, `render/float_sharpen.rs` and `uses_scene_camera_tone`.

AI Denoise is the exception. Its newer brightness blend applies to any edit that
has `ai_denoise.prior_manual`, including V1 edits. A 2.0 edit never gets that
value, so it keeps the blend of 0.6.0.

## Adding a version

1. Add it to `V2Minor` and point `V2Minor::LATEST` at it.
2. Copy the code you are about to change into a module named after the version
   that is now frozen, such as `render/v2_1/`. Dispatch on the version at the
   same few points as 2.0.
3. Check the caches. Anything saved between renders must depend on the version
   if the version changes its contents. Today these are the reconstructed photo
   (`demosaic::Head`), the preview pyramid, and the Luminance, stronger Color
   and mask Noise results.
4. Before the release, save reference renders of the version you are about to
   ship. See the next section.
5. Raise the catalog format number. See the next section.
6. Add a row to the table at the top.

## Raise the catalog format number too

An app that doesn't know a version refuses to load the edit, because rendering
it differently would be worse. But one such edit stops the whole catalog from
opening. The app says only "Spiteroom couldn't open this catalog" and hides the
reason under "Error details". With a higher format number, the older app says
"This catalog requires Spiteroom X.Y.Z or later" and offers to check for updates
instead. 0.6.0 and 0.6.1 both do this for any format above 9.

In `crates/rpe-catalog/src`:

1. Add 1 to `MAX_READABLE_SCHEMA` in `store.rs`.
2. Add a baseline like `V2_2_BASELINE` in `compatibility.rs` with the new number
   and the first release that can read it, or `None` until that is known. A test
   fails when the app's version changes and it is still `None`.
3. Return it from `required` for edits of the new version only. `require_process`
   then raises the number, after a backup, when someone saves such an edit. Add
   it to `attach` too.
4. Test that a catalog at the old number opens unchanged, that older edits keep
   its number, and that an edit of the new version raises it.

Say in the release notes that older apps can't open the catalog afterwards.

2.2 raised it to 10. 2.1 did not raise the number. 0.6.0 opens catalogs with 2.1 edits and shows them
as 2.0, as described at the end of this page.

## How 2.2 differs from 2.1

Keep the 2.1 behavior of each of these changes intact.

- Color noise reduction: how different two areas may be in color and still mix.
  `Limit` in `denoise/color_levels/areas.rs` holds both rules and is part of the
  cache key.
- Vibrance: `Rule` in `render/color_adjust.rs` selects `render/vibrance_table.rs`
  for 2.2. Earlier versions raise color at the same luminance.
- Camera tone: `camera_tone` in `render/scene_black.rs` selects the fitted curve
  and the brightness for reading the look tables (`ToneFit`), the black
  level (`black` or `sensor_black`), and how the points of a creative look are
  joined (`MonotoneSpline` or `NaturalSpline`).
- Highlights and Shadows: `render/scene_balance.rs` replaces the curve in
  `scene_tone.rs` and its local guide. `Mapping` in `render/scene_mapping.rs`
  selects it and also drops the extra roll-off of bright tones. A mask is 1.2
  times as strong as the global slider.
- Dehaze: `Kind` in `render/haze.rs` selects `render/haze/scatter.rs` for 2.2.
  Earlier versions use `field.rs`, `mist.rs` and `removal.rs`. The kind is part of
  the cache key.
- Linear gradients use a smooth S-curve between the start and end lines.
  `smooth_gradient` in `mask.rs` selects the same fade for the photo and the
  mask overlay. Earlier edits keep their straight ramp.

## Reference renders

`crates/rpe-core/tests/v2_reference/2.0/` holds renders made with the real 0.6.0
code, and `2.1/` holds renders of 2.1 edits made with the code for 0.6.1. `2.2/`
is not released yet. This test compares all of them with the current code:

```sh
cargo test -p rpe-core --test v2_reference
```

If it fails, a saved edit changed. Fix the code. Never regenerate the references
of a released version to make the test pass.

The test compares every pixel exactly. The math function `powf`, which Vibrance
and other steps use, can round its last bit differently on Windows and Linux.
Rarely, that moves a single pixel by one of 255 levels, and the test then fails
on one system only. To handle that in an unreleased version, render the case on
both systems and compare all pixels. If only a few pixels differ, by one level,
add the second system's hash to `other_systems` of that case in
`manifest.json`. Never use it to accept a changed look.

Until a version is released, its look may still change. If you change it on
purpose, commit the change, run `scripts/render-references.sh HEAD 2.2` and add
the new references to the same pull request. Without them the test fails. Once
2.2 is released, never replace its references. Add version 2.3 instead.

To make references, name the version and the release tag, or a commit if it
is not released yet:

```sh
scripts/render-references.sh v0.6.0 2.0
```

## Edits that move between app versions

- **Edits from 0.6.0** have no version and load as 2.0.
- **Edits from development builds** made between 0.6.0 and 0.6.1 have none
  either, so they also load as 2.0. They can look different from when they were
  made.
- **A 2.1 edit opened in 0.6.0** loads without an error. 0.6.0 ignores the
  number and renders the photo as 2.0. If 0.6.0 saves the edit, the number is
  lost and the photo stays at 2.0 afterwards.
