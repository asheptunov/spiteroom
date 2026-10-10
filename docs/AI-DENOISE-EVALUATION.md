# AI denoise candidate evaluation

Recorded: 2026-10-10. Audience: Spiteroom implementers and the photographer deciding whether the M2 candidate is useful. This record describes Windows measurements, not release acceptance. See [AI-DENOISE.md](AI-DENOISE.md) for requirements and the pinned model contract.

## Candidate and test environment

The candidate uses the SCUNet color real PSNR ONNX graph and external weights pinned in `crates/rpe-ai/src/denoise.rs`. ONNX Runtime reports version 1.24.2, release build, commit `058787c`; the Rust `ort` binding is 2.0.0-rc.12. Windows acceleration requests DirectML. CPU tests use two inference threads.

Measurements used Windows, an Intel Core i5-13600KF, NVIDIA RTX 3080 with driver 32.0.16.1692, and 32 GiB RAM. Rust benchmark binaries were compiled in release mode. Compilation jobs and Rayon threads were limited to two. GPU memory and per-operator placement were not measured.

The selected Sony A1 II sources are `samples/DSC00121.ARW` (ISO 125) and `samples/DSC08132.ARW` (ISO 5000). Full-resolution output for the latter is 8640 × 5760 pixels, processed in 260 overlapping tiles. Crop coordinates below use the renderer's region input; the benchmark prints the resulting dimensions so a reproduction can detect a mismatch.

## Measurements

Each row is a fresh model session in the same benchmark process. “Model load” is session construction, not disk-cache-cold startup. Inference includes color conversion, tiling, and assembly. Cached render measures an Amount change through the render tail, excluding GUI texture upload. All times are seconds.

| Full ISO 5000 photo, DirectML | Model load | Inference | Cached Amount 50 | Cached Amount 100 |
| --- | ---: | ---: | ---: | ---: |
| Trial 1 | 0.992 | 245.836 | 1.791 | 1.771 |
| Trial 2 | 0.958 | 247.438 | 1.760 | 1.739 |
| Trial 3, contended | 0.910 | 278.299 | 1.778 | 1.880 |

The ordinary full-resolution render completed in 3.748 seconds before AI began; this excludes RAW decoding. Trial 3 overlapped a separate real-model GPU test. That test took 32.116 seconds per tile, versus 1.245 seconds in an earlier isolated test. The third full-photo result therefore needs an isolated rerun before establishing a timing target. Background compilation also ran during the overall evaluation.

Five-second sampling recorded a peak benchmark working set of 8,430,923,776 bytes (7.85 GiB). This is the three-session benchmark process, not the GUI. It includes retained allocator/runtime resources and does not attribute memory to individual components. GUI peak memory and cold startup remain unmeasured.

| 512 × 512 crop, trial | Provider | Model load | Inference | Cached Amount 50 | Cached Amount 100 |
| --- | --- | ---: | ---: | ---: | ---: |
| ISO 125 wing, 1 | DirectML | 1.114 | 2.032 | 0.0112 | 0.0128 |
| ISO 125 wing, 2 | DirectML | 1.013 | 1.567 | 0.0100 | 0.0095 |
| ISO 125 wing, 3 | DirectML | 1.040 | 1.487 | 0.0101 | 0.0110 |
| ISO 5000 feather, 1 | DirectML | 1.089 | 1.470 | 0.0094 | 0.0102 |
| ISO 5000 feather, 2 | DirectML | 0.974 | 1.524 | 0.0095 | 0.0095 |
| ISO 5000 feather, 3 | DirectML | 1.012 | 1.451 | 0.0098 | 0.0103 |
| ISO 5000 background, 1 | DirectML | 1.061 | 1.422 | 0.0093 | 0.0091 |
| ISO 5000 background, 2 | DirectML | 0.909 | 1.338 | 0.0091 | 0.0091 |
| ISO 5000 background, 3 | DirectML | 0.905 | 1.242 | 0.0093 | 0.0090 |
| ISO 5000 background, 1 | CPU | 0.448 | 7.334 | 0.0092 | 0.0091 |
| ISO 5000 background, 2 | CPU | 0.410 | 7.499 | 0.0095 | 0.0090 |
| ISO 5000 background, 3 | CPU | 0.427 | 7.369 | 0.0097 | 0.0099 |

CPU functionality is demonstrated on crops. Full-photo CPU completion time is unmeasured; do not extrapolate this table into a speed promise.

## Image comparison and acceptance

The benchmark saves ordinary rendering with Color 60 / Luminance 35, plus AI Amount 50 and 100, holding all other develop settings at their defaults. These hand-selected manual settings are an initial comparison, not an accepted optimum for each photograph. Quality acceptance still requires a documented, manually tuned baseline.

The author's inspected feather crops show reduced grain and smoother fine texture at Amount 100. Amount 50 provides a milder change. This observation does not establish that the tradeoff is useful to the photographer. The automated flat-field test reduces noise error from 0.0005333 to 0.000001357 while retaining channel means; it does not assess natural texture, highlights, or seams.

Before accepting M2, the photographer must compare both photos at 100% and fit-to-window, including feathers, edges, smooth shadows, bright highlights, and tile boundaries. Record the chosen manual settings, useful Amount range, per-image acceptance or rejection, and any color/detail defects. No human image-quality approval or Lightroom parity is claimed here.

## Reproduce and finish verification

Install the pinned graph and weights through the candidate app, or use the verified files in a diagnostic model directory. Fetch the repository's sample fixtures using the commands in [TESTING.md](TESTING.md). From the candidate worktree, run:

```sh
cargo run -p rpe-cli --release --example benchmark_denoise -- samples/DSC08132.ARW MODEL_DIR OUTPUT_DIR full
cargo run -p rpe-cli --release --example benchmark_denoise -- samples/DSC00121.ARW MODEL_DIR OUTPUT_DIR crop=2950,1950,512,512
cargo run -p rpe-cli --release --example benchmark_denoise -- samples/DSC08132.ARW MODEL_DIR OUTPUT_DIR crop=3550,2950,512,512
cargo run -p rpe-cli --release --example benchmark_denoise -- samples/DSC08132.ARW MODEL_DIR OUTPUT_DIR crop=6800,2400,512,512
cargo run -p rpe-cli --release --example benchmark_denoise -- samples/DSC08132.ARW MODEL_DIR OUTPUT_DIR cpu crop=6800,2400,512,512
```

Use a different output directory for each condition. Each invocation prints three trials and writes `manual-color60-luma35.png`, `ai-amount50.png`, and `ai-amount100.png`. Run each condition without other GPU jobs for acceptance measurements.

The Windows MSI was built with WiX 7.0 and decompiled into an isolated directory. Its extracted application and DirectML runtime hashes matched the release build. This validates installer contents, not an installed GUI session. The Windows candidate still needs installed-app checks for download/cancel/retry, offline restart, corrupt-model recovery, catalog switching, and visible full-resolution editing during inference.

A headless integration test exercised the production GUI worker with an empty temporary model directory and explicit download consent. It downloaded and verified both pinned files, delivered ordinary rendering first, applied the real model using the latest edits, and reused the result for another Amount change. It passed in 54.77 seconds. A separate installed-model worker run passed in 3.21 seconds. Neither run substitutes for the installed-app checks above.

On a native macOS machine, build/install the app bundle, download through Develop, and repeat the same image and failure cases. Record the macOS version, Apple hardware, selected provider, three-trial timings, peak process memory, and cancellation latency. Verify CPU recovery when acceleration cannot initialize. macOS compilation, packaged inference, and performance have not been performed on this Windows host.

Cancellation latency, GUI peak memory, installed offline use, isolated full-photo trial 3, a full-photo CPU condition, and acceptable timing/memory targets remain open. An already-running native inference call is not interruptible; cancellation stops subsequent tiles and rejects the result. Agree on measured targets with the photographer before calling M2 release-ready.
