# Spiteroom iPad spike

Verified with Xcode 27.3 and Rust 1.96.1. The private RAW requires either a
verified local fixture cache or GitHub release access for this repository.
Keep the fixture, signing values and compiled archive in the ignored Local directory.

Build the arm64 iOS Rust static library and stage it with the verified RAW
fixture from the repository root.

```sh
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
rustup target add aarch64-apple-ios
cargo build --locked --manifest-path ios/rust/Cargo.toml \
  --target aarch64-apple-ios --release --target-dir /tmp/spiteroom-ios-rust
scripts/fetch-sample.sh
mkdir -p ios/spike/Local
cp /tmp/spiteroom-ios-rust/aarch64-apple-ios/release/libspiteroom_ios.a ios/spike/Local/libspiteroom_ios_prototype.a
cp samples/DSC00121.ARW ios/spike/Local/
```

Build the unsigned app for a generic arm64 device.

```sh
xcodebuild -project ios/spike/SpiteroomSpike.xcodeproj -scheme SpiteroomSpike \
  -configuration Debug -destination 'generic/platform=iOS' \
  -derivedDataPath /tmp/spiteroom-ios-derived CODE_SIGNING_ALLOWED=NO build
```

To run from Xcode on an iPad, set the local signing values in
`ios/spike/Local/Signing.xcconfig`.

```xcconfig
DEVELOPMENT_TEAM = YOUR_TEAM_ID
PRODUCT_BUNDLE_IDENTIFIER = dev.example.spiteroom.spike
```

Open `ios/spike/SpiteroomSpike.xcodeproj`, select the connected iPad as the run
destination, and run the `SpiteroomSpike` scheme. Xcode uses automatic signing.
The app target links the staged Rust archive and copies the staged Sony RAW
into the app bundle. The `Local` directory is ignored.

## Compare the fit previews

All schemes use the same app and bundled RAW. The settled fit preview is
2160 × 1440 (3.11 MP). Run each
scheme in a fresh process on the same iPad with the same build and debugger
settings.

| Run scheme | Preview recipe |
| --- | --- |
| `SpiteroomSpike` | Interactive testing. The settled image uses regular V2 settings. |
| `SpiteroomSpike-Interactive` | Adds `--bench-interactive` to exercise a continuous adjustment, 40% zoom, a pan, 1:1 and return to Fit. |
| `SpiteroomSpike-Edits` | Adds `--benchmark-edits` for the eight isolated edits measured in the first build. |
| `SpiteroomSpike-BoundedFit` | Adds `--bounded-fit` for direct sensor block averaging with sharpening disabled. This is a different visual recipe and may lose fine detail. |

In the Edits scheme, let the eight automatic Exposure and Contrast updates
finish before touching the controls. The last update restores neutral settings. Capture the
`[ios-prototype]` console lines and compare the same fields across runs.

- `decode_and_render_ms` measures worker startup through the first CPU preview,
  including RAW decode. It excludes the earlier UIKit and Metal setup.
- `through_texture_ms` measures worker startup or slider submission through
  the UI's egui texture update. It includes CPU rendering, queue time and the
  UI handoff. GPU presentation and display scanout are outside this interval.
- `sampled_peak` reports Darwin's process-lifetime physical footprint high-water
  mark at the time of sampling in MiB. It includes transient allocations and
  covers the app process. Compare it at matching points after a fresh launch.
- The auto summary reports the median and maximum of eight texture-update
  samples. Manual scrub logs cover frames accepted by the UI. The worker may
  coalesce slider updates during a continuous drag.

Compare both renderings at fit and zoom when evaluating whether the bounded
recipe's performance and memory tradeoffs are acceptable.

## Check interaction and source detail

Use the normal scheme for manual tests. Fit shows the whole image. At 1:1,
one active image pixel occupies one physical display pixel. Once the displayed photo exceeds the settled fit
texture by more than 3%, the worker requests more detail from the source.
It selects the reduction factor using the physical display scale and
the number of tiles needed to cover the viewport. At 40% on the 11-inch
M4, expect 2× reduction. At 1:1, expect native detail. During a pan,
look for the overlap to stay sharp as newly visible regions fill in.
The worker prioritizes visible tiles, then prefetches adjacent ones.
During a pan, the next edge in the direction of travel gets priority
within the existing prefetch area. Try reversing direction mid-pan.
Panning at Fit has no effect when the entire image already fits.
At 1:1 with the Magic Keyboard pointer over the photo, swipe two fingers
right and then down. On the test setup the image should move left and
then up, as on the Mac with Natural scrolling disabled. A direct touch
or Pencil drag should move the image with the drag. Check that a trackpad
pinch keeps the point under the pointer stable.

Run the input, viewport and tile tests on the host without a signed app
or a connected iPad. The UIKit orientation transform still needs a device
check.

```sh
RUSTC_WRAPPER= cargo test --release --offline --locked \
  --manifest-path ios/rust/Cargo.toml --target-dir /tmp/spiteroom-ios-rust \
  --test interaction
```

For this fixture, a continuous slider adjustment uses a 1080 × 720 preview.
After 120 ms without a new request, the worker refines the fit image at
2160 × 1440 and refreshes visible tiles at the selected resolution.
A new adjustment cancels obsolete refinement and detail work.

The local fixture test compares the final image with a direct render and
checks that the tiled result matches a single native crop. Prepare the
samples as above. With dependencies cached, run from the repository root.

```sh
RUSTC_WRAPPER= cargo test --release --offline --locked \
  --manifest-path ios/rust/Cargo.toml --target-dir /tmp/spiteroom-ios-rust \
  --test render_worker -- --ignored --nocapture
```
