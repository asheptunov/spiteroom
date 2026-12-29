# V2 manual noise reduction on local RAW files

Use this manual probe to separate decoding, demosaicing, slider updates and
histograms in the CPU preview path. It never opens a catalog or writes photos.
Run these commands from the workspace root on a quiet machine.

```sh
cargo test -p rpe-core --example preview_nr_raw
cargo build --release -p rpe-core --example preview_nr_raw
RAYON_NUM_THREADS=2 target/release/examples/preview_nr_raw --repeats 5 /path/a.raw /path/b.raw > /tmp/preview.jsonl
```

For PowerShell, after the same build, use

```powershell
$env:RAYON_NUM_THREADS = '2'
& .\target\release\examples\preview_nr_raw.exe --repeats 5 'D:\photos\a.raw' 'D:\photos\b.raw' | Set-Content -Encoding utf8 "$env:TEMP\preview.jsonl"
```

Choose a Bayer and an X-Trans mosaic. Pass the first file again at the end
to measure a return to that photo. Each argument starts a fresh decode while
the previous RAW and cached resolutions are still live. Keep measurements
private. Output uses input order, sensor dimensions and CFA size in place of
filenames. A 1:1 pass processes the entire frame and can require several GiB.
Use `--fit-only` to skip zoom and return. Small photos may already fit at 1:1.

## Reading the JSON lines

The probe upgrades a fresh edit through the same V2 path as Develop.
Compare the four noise settings on the `config` line across builds.
Older reports without these fields used the first V2 defaults. The
signed Color guide applies at native resolution. The probe checks that
the cached reconstruction matches the edit before timing a render.

The probe exercises the whole-frame path in `develop_preview_worker.rs`.
The default pass order is an 800-pixel proxy,
a 1600-pixel fit preview, a proxy before zoom, full-frame 1:1, then the
proxy and fit preview again. These are maximum dimensions. Equal resolutions
skip redundant passes. Explicit GUI zoom levels can have other targets.

Treat the 1:1 numbers as a full-frame baseline. Both Develop views can refine
a zoomed photo by rendering the visible rectangle plus a 128-pixel margin
on each side. Small pans reuse that refinement. Larger pans keep the same
whole-photo background and histogram until an edit or source change requires
a fresh one. White balance sampling uses the native pixels where visible.
Comparison, crop and mask tools, clipping indicators, sharpening mask previews,
AI denoise and Auto Mask brush edits still use the whole-frame path. The
headless probe does not simulate gestures or measure native refinements.

- `decode` measures RAW loading. `head` measures building the camera RGB
  buffer and evicting the oldest head when necessary. A hit reuses it.
  `ds` is the integer downsample. The worker builds before eviction.
- `first` renders each resolution at Color 25 and Luminance 50, with
  default sharpening and Camera default. Other edits stay at their defaults.
  At proxy, fit and 1:1, `luma` varies Luminance while holding Color at 25.
  Then `color` varies Color with Luminance at 50. Each sweep takes
  `--repeats` equally spaced steps from above zero through 100 (default 5).
  Compare the individual values as well as medians for each asset, view and
  slider. Try `--fit-only --repeats 20` to see smaller steps. After a radius
  change, Color and Color Smoothness can reuse the final filter level while
  its tap spacing stays the same. A change in Color Detail or a jump in
  spacing can still rebuild the filter. On larger Fit previews, new V2 upgrades
  keep as much of the last Color level as fits and recalculate the rest
  on demand if that level leaves luminance unchanged. This reduces work
  during Color drags, but a later Exposure change can cost more on these
  previews. This pyramid holds up to 32 MiB per preview. Older edits keep the
  previous policy of caching the complete level or a fixed result. Check the pixel comparison with
  `cargo test -p rpe-core --lib radius_drag_reuses_full_steps`.
- V2.1 and later can reuse the exact filtered camera RGB on Exposure and
  other edits that leave noise reduction untouched. Fit heads above 2,097,152
  pixels use this cache in place of the pyramid. Native windows can use it
  alongside the Luminance correction. Each eligible head keeps one result,
  up to 48 MiB (4,194,304 pixels including padding). Larger previews and
  full-resolution exports compute the filter directly.
- `ms` is elapsed wall time for the named stage. For completed renders
  `hist_ms` measures the 256-bin histogram separately. Each resolution runs
  independently so a slider sample excludes the other resolution. Real drag
  requests can be coalesced, cancelled or refined. GUI scheduling, texture
  upload, overlays, AI inference and frame presentation are outside this probe.
- `cancel` requests cancellation of a new Color 43, Luminance 70 render after
  10 ms. Check `signal_ms` for the actual signal time. `after_signal_ms`
  measures time until return and is null if the render finished first.
  `cancelled` records whether the renderer stopped without producing a frame.
  `resume` replays the initial edit and verifies its RGBA digest in memory.
- `native_guide_bytes` measures the current head's native guide buffers
  after each ordinary render, including a retained pair for Color above 25.
  It is zero at reduced resolution. The pair adds up to 32 MiB per native
  head. A larger pair is used only during rendering.
- `rss_before`, `rss_end` and `rss_peak` are process physical memory in bytes,
  sampled around decode, head creation and ordinary renders and about every
  5 ms during those operations. Unavailable readings are null. Short spikes
  can be missed. End samples include the returned image. `cached_rgb_bytes`
  counts just the retained camera RGB arrays. It excludes NR caches, decoded
  samples, output frames and temporary buffers. Compare `released` after
  dropping the photos against the first decode's starting point. Allocators
  and the OS can retain pages after the application frees them.

Record CPU, thread count, build flags and system load for comparisons. The
probe has no pass/fail speed threshold. The existing `preview_nr_latency`
example isolates synthetic fit-preview slider drags without RAW files.

## Measure the Develop worker during a drag

The headless GUI test runs a sequence of Luminance and Color changes. It
checks that the last edit matches a settled reference byte for byte at fit
and at 1:1, then returns to fit. The standard test uses a synthetic Bayer strip.
For a full-sized RAW, set `RPE_PREVIEW_PROBE_RAW` for the test process.

```sh
RPE_PREVIEW_PROBE_RAW="/path/to/photo.arw" cargo test --release -p rpe-gui --lib slider_drag_settles -- --nocapture
```

In PowerShell, set `$env:RPE_PREVIEW_PROBE_RAW` to the path before running the
same Cargo command and remove the variable afterward. Use an image large
enough for a separate native window. The probe uses V2 with Recover fine
detail, Luminance 35 and Color 60. Fit uses a fourfold reduction. The centered
native window covers up to 1920 × 1080 pixels plus the usual pan margin.

Each real-photo drag queues five requests 40 ms apart before the final edit.
Times start at the final request. `first_ms` ends at the first accepted
whole-photo texture, or at the native texture when the base is reused.
`settled_ms` ends at the final fit or native texture. Polling
at about 2 ms includes worker scheduling and CPU-side texture preparation.
GPU upload and presentation are outside the measurement. Compare repeated
runs at the same thread count and record other machine load. Keep local
photographs, paths and results outside the repository.

The first native adjustment matters separately from repeated edits.
Recover fine detail processes every sensor sample when building a fresh
whole-photo preview. If the matching fit image has at most 4,194,304 pixels,
the worker retains up to 48 MiB of camera RGB for that image and averages
complete blocks into a temporary zoom background. This can change rounding
in the reduced background. The 1:1 window still uses the sensor samples, and
the temporary image never replaces the original fit image in the cache.
Larger fit images and unsupported modes use the regular proxy path.

## Compare CPU and GPU Exposure drags

In New UI on Windows or macOS, open Settings > Performance. Auto uses a
compatible display GPU for supported V2 Camera previews. Choose CPU only to
compare the same photo. Restart after choosing a different GPU. Open a RAW
with default V2 adjustments, let Fit settle, then drag Exposure. Check the
processor for the last drag in Performance. Repeat after adjusting Shadows
or enabling a display profile to exercise CPU fallback. Release and pause
always use the exact CPU renderer.

For a repeatable comparison, run one command at a time in a quiet checkout
with the sample files available. These examples use a POSIX shell.

```sh
cargo run --profile ci-release -p rpe-gui --example exposure_gpu -- samples/DSC00121.ARW 480 high
RPE_PREVIEW_PROBE_RAW="$PWD/samples/DSC00121.ARW" cargo test --profile ci-release -p rpe-gui --lib exposure_drag_cadence_at_fit -- --nocapture
RPE_PREVIEW_PROBE_RAW="$PWD/samples/DSC00121.ARW" RPE_PREVIEW_PROBE_GPU=high cargo test --profile ci-release -p rpe-gui --lib exposure_drag_cadence_at_fit -- --nocapture
```

Use absolute paths for the test if the runner changes directories. Try
`low` on a dual-GPU machine and check the adapter name. The first command
compares sharpened pixels at 21 exposure values. The worker test reports
idle preparation separately from 60 input steps at 16 ms intervals. Set
`RPE_PREVIEW_INTERVAL_MS=8` to simulate faster input. Compare the number of
accepted textures, longest gap and release time. Screen presentation is
outside the test. The GPU run fails if no GPU preview completes.
