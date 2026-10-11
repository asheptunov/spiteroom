# AI denoise evaluation and performance investigation

Updated: 2026-10-10. Audience: Spiteroom implementers and the photographer deciding whether the M2 candidate and later performance changes are useful. This record retains the original M2 measurements as historical observations and adds an isolated Windows FP32/FP16 comparison. It does not establish release acceptance. See [AI-DENOISE.md](AI-DENOISE.md) for requirements and the pinned model contract.

## Candidate and test environment

The candidate uses the SCUNet color real PSNR ONNX graph and external weights pinned in `crates/rpe-ai/src/denoise.rs`. ONNX Runtime reports version 1.24.2, release build, commit `058787c`; the Rust `ort` binding is 2.0.0-rc.12. Windows acceleration requests DirectML. CPU tests use two inference threads.

Measurements used Windows, an Intel Core i5-13600KF, NVIDIA RTX 3080 with driver 32.0.16.1692, and 32 GiB RAM. Rust benchmark binaries were compiled in release mode. Compilation jobs and Rayon threads were limited to two. GPU memory and per-operator placement were not measured.

The selected Sony A1 II sources are `samples/DSC00121.ARW` (ISO 125) and `samples/DSC08132.ARW` (ISO 5000). Full-resolution output for the latter is 8640 × 5760 pixels, processed in 260 overlapping tiles. Crop coordinates below use the renderer's region input; the benchmark prints the resulting dimensions so a reproduction can detect a mismatch.

## Historical M2 measurements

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

## Isolated FP32/FP16 comparison — 2026-10-10

The first performance investigation finds a useful Windows candidate: processing the same full-resolution photos with reduced floating-point precision took about 25% less time and substantially less GPU memory. This is an experimental model comparison; the application's installed model, download pins, and default backend have not changed. No numeric acceptance thresholds have been agreed. The project owner, the photographer evaluating these A1 II files, must agree to full-photo time, peak-memory, ordinary-display, cached-Amount, and cancellation limits before authorizing the proposed M3 performance implementation in [specification PR #478](https://github.com/asheptunov/raw-photo-editor/pull/478). This report supplies evidence for that decision; it does not authorize implementation.

### Conditions and timing definitions

Tests used the hardware above, Windows 11 Pro build 26200, and the same release ONNX Runtime 1.24.2 build (`058787c`). Engine source was M2 merge commit `343ea6678231fbe120bbc214bbe30f8b594a1308`. Native inference used two CPU threads and ordinary rendering used two Rayon worker threads. Each condition ran three fresh model sessions sequentially in one process; file caches, allocator state, and runtime resources could remain warm. These are not cold-start measurements.

A preliminary attempt with another GPU application active was stopped and excluded. The valid run began with GPU utilization at 5% and whole-device memory at 1,915 MiB. No other inference or compilation jobs ran during the timed GPU comparisons. Device temperature sampling reached 84–85 °C; one separate clock snapshot showed no active software or hardware thermal slowdown, but continuous throttle status was not recorded.

The diagnostic runner uses the production color conversion, tile assembly, and CPU render functions, with the M2 native session options. The measured executable was initially built separately against those engine crates; the same runner is now [profile_denoise.rs](../crates/rpe-cli/examples/profile_denoise.rs). Its reproduced crop outputs matched the measured runner exactly. It requires explicit DirectML initialization for accelerated Windows runs, rather than silently reporting CPU fallback as a GPU result.

Processing time includes color conversion, all 260 overlapping tiles, native execution, and output assembly. The native subtotal includes runtime execution, output extraction/copy, and finite-value checks; it is not a pure GPU-kernel timer. Preparation/assembly is the remainder. RAW decoding, ordinary rendering, model construction, cached Amount rendering, PNG writing, and GUI texture upload are outside processing time. GUI display latency and cancellation response were not measured.

### Full-photo results

Both photos produced 8640 × 5760 output. FP32 means 32-bit floating point. The FP16 candidate converts floating-point weights and eligible operations to 16-bit precision, retaining FP32 input/output and the converter's default blocked operations.

| Photo | Model | Processing trials, seconds | Median, seconds |
| --- | --- | --- | ---: |
| ISO 5000, DSC08132 | FP32 M2 | 110.746, 111.749, 111.575 | 111.575 |
| ISO 5000, DSC08132 | FP16 candidate | 83.690, 83.785, 83.789 | 83.785 |
| ISO 125, DSC00121 | FP32 M2 | 111.170, 111.958, 111.926 | 111.926 |
| ISO 125, DSC00121 | FP16 candidate | 83.469, 84.106, 86.113 | 84.106 |

The high-ISO reduction is 24.9%; the low-ISO reduction is 24.9%. These comparisons use today's isolated FP32 controls. They do not attribute the difference from the historical 246–278-second runs to an application improvement.

For the high-ISO photo, median native time fell from 102.540 to 74.594 seconds; preparation/assembly remained about 9.1–9.2 seconds. Native execution accounts for approximately 92% of FP32 processing, making it the main target. Median model construction was 0.939 seconds for FP32 and 0.978 for FP16. Across both photos, cached Amount-render trials ranged from 1.708 to 2.779 seconds; no improvement to cached editing latency is established. These renders exclude GUI texture upload and use the two-thread benchmark limit rather than the app's ordinary runtime thread selection.

### Memory and execution placement

The sampler queried the Windows process and NVIDIA device every five seconds. Working set is resident process RAM; private bytes describe committed process memory, not physical RAM use. The process peak-working-set counter can capture a peak between samples. Device memory is sampled whole-device usage, including desktop applications; it is not isolated per-process GPU memory. Each row covers all three sessions of that condition.

| Photo | Model | Process peak working set, GiB | Sampled peak private bytes, GiB | Sampled whole-device GPU peak, GiB |
| --- | --- | ---: | ---: | ---: |
| ISO 5000 | FP32 | 2.37 | 11.60 | 11.38 |
| ISO 5000 | FP16 | 2.37 | 7.08 | 6.68 |
| ISO 125 | FP32 | 2.37 | 11.61 | 11.36 |
| ISO 125 | FP16 | 2.38 | 7.26 | 7.18 |

FP16 materially reduced GPU memory and committed process memory. Resident process RAM stayed approximately the same. These are headless benchmark processes, not the installed GUI; the GUI has different image copies, textures, and lifetime behavior.

The original and FP16 third-trial crop traces each recorded 491 DirectML-assigned operations and 70 CPU-assigned operations. CPU work comprised 56 Reshape and 14 Sub operations. In the original trace, their summed duration was 435 microseconds versus 331,232 microseconds for DirectML operations. These host trace durations are not complete device-kernel measurements and cannot account for all native time. They show that expensive CPU model fallback was not the dominant issue in this crop; they do not prove identical placement for every platform or model variant.

### Numeric and visual comparison

Compare FP16 against M2 FP32 with identical develop settings, not against the hand-selected manual baseline as a quality acceptance test. The following differences cover every RGB channel of the full rendered 8-bit images; alpha is excluded. A channel level is one step out of 255. The 99th percentile is the smallest absolute difference containing at least 99% of channel samples.

| Photo | Amount | Mean absolute difference, levels | 99th percentile, levels | Maximum, levels |
| --- | ---: | ---: | ---: | ---: |
| ISO 5000 | 50 | 0.082 | 1 | 2 |
| ISO 5000 | 100 | 0.374 | 2 | 3 |
| ISO 125 | 50 | 0.103 | 2 | 2 |
| ISO 125 | 100 | 0.323 | 2 | 3 |

The mean signed channel shift was below 0.043 levels in magnitude. Separate 512-pixel feather crops had a maximum difference of two levels. The fixed-shape FP32 control produced exactly identical crop images to the original M2 model, supporting the precision comparison.

The author inspected feather crops and 512-pixel regions around the largest full-image differences at 100%, without observing obvious new artifacts. This is not photographer quality acceptance. The comparison holds edits at defaults; representative exposure/shadow adjustments, highlights, seams, and the manually tuned noise-reduction quality bar still require human checks. Every full-photo tile passed finite-output and shape checks.

FP16 also completed three CPU feather-crop runs: 8.036, 8.124, and 8.044 seconds. The paired FP32 CPU crop median was 8.387 seconds, with a trial reaching 9.105 seconds. The small apparent CPU difference is not a reliable speed conclusion; conditions were not interleaved and varied. Full-photo CPU runtime remains unmeasured. No macOS, other GPU, CUDA, alternate tile size/overlap, or lighter-model performance is established here.

### Reproduce the experiment

The source graph/weights remain the pinned pair documented in [AI-DENOISE.md](AI-DENOISE.md). [benchmark_scunet_fp16.py](../scripts/benchmark_scunet_fp16.py) checks both hashes, fixes input/output dimensions to 1 × 3 × 512 × 512, and uses `onnxconverter-common` 1.16.0 with `keep_io_types=True`. ONNX 1.23.2 validates the derived graph. Default conversion clamps very small constants and replaces negative infinity with a large negative value; the image checks above assess the resulting candidate, not an assumption of exact arithmetic equivalence.

The single-file FP16 graph is 40,307,256 bytes, SHA-256 `6ab5f92c932e1a7d8eed0a713fa3d5e6fa9145c6c51dd21d3f2d5e75e0d00161`. The standalone FP32 control is 76,890,514 bytes, SHA-256 `fffc913a82615554389d6c5d995c1ce5b60a6d84a2106c5c8edb86b44a83b2ba`. Diagnostic graphs are generated locally and are not committed or installed by this work.

From the repository root on Windows, use Python 3.12 available as `python`, a fresh diagnostic dependency directory, and the model pair already downloaded by the app. Replace the model directory below. Build before timing; close other GPU workloads and run conditions sequentially:

```powershell
$taskModels = 'C:/path/to/installed/model-directory'
python -m pip install --target .cargo/denoise-python -r scripts/denoise_benchmark_requirements.txt
$env:PYTHONPATH = "$PWD/.cargo/denoise-python"
python scripts/benchmark_scunet_fp16.py "$taskModels/scunet_color_real_psnr.onnx" .cargo/denoise-fp16.onnx
cargo build -p rpe-cli --release --example profile_denoise
$env:RAYON_NUM_THREADS = '2'
& .\target\release\examples\profile_denoise.exe samples/DSC08132.ARW "$taskModels/scunet_color_real_psnr.onnx" .cargo/eval-fp32 full
& .\target\release\examples\profile_denoise.exe samples/DSC08132.ARW .cargo/denoise-fp16.onnx .cargo/eval-fp16 full
```

The converter refuses an existing output path; choose a new path for another conversion. Repeat the two runs with `samples/DSC00121.ARW` and new output directories. Each invocation prints all three trials and saves the manual reference plus AI Amount 50 and 100 from the final trial. For native traces, replace `full` with `crop=3550,2950,512,512 profile`; for low-ISO feather crops use `crop=2950,1950,512,512`. Add `cpu` to explicitly test CPU execution. CPU mode is a separate condition, never evidence of acceptable accelerated speed.

Start [sample-memory.ps1](../tools/denoise-benchmark/sample-memory.ps1) in a second terminal just before the timed runs, with `-OutputPath .cargo/denoise-memory.jsonl`. It samples `profile_denoise` until no matching process has existed for 20 seconds. NVIDIA queries suppress child console windows. The helper is a Windows diagnostic; macOS memory, runtime packaging, and Core ML performance require separate native procedures.

Exact trial values, artifact hashes, selected native trace counts, memory summaries, and full-image differences are in [the machine-readable record](benchmarks/ai-denoise-2026-10-10.json). Photos, rendered comparison images, and downloaded weights remain local.

### Recommendation and remaining decisions

Recommend FP16 for the next Windows candidate evaluation: it offers a measured 25% processing-time reduction and more GPU headroom with small numeric differences on both selected photos. It still takes roughly 84 seconds, so this does not settle the acceptable wait time or approve an application change.

Before adopting it in the Windows app, the project owner must agree to the numeric limits above and judge image quality acceptable against M2 FP32 and a documented manually tuned baseline. An implementer must then verify the packaged candidate on the named hardware: three full-photo trials meet those limits; 100% and fit-to-window comparisons at Amount 50/100 and representative exposure/shadow edits show no unacceptable detail, color, highlight, or seam defects; ordinary rendering and editing stay available during processing; cancel/retry, offline restart, verified download, CPU recovery, and stale-result rejection after photo/catalog changes retain M2 behavior. Failure of a limit or an accepted quality/recovery condition rejects the candidate until corrected. Installed-GUI measurements are required; these headless figures cannot satisfy display, cancellation, or GUI-memory limits.

Native macOS and other hardware need their own acceptance evidence before a cross-platform default changes. A larger improvement requires another measured experiment, such as a different execution provider or a lighter model; none is claimed faster by these results.

## Image comparison and acceptance

The benchmark saves ordinary rendering with Color 60 / Luminance 35, plus AI Amount 50 and 100, holding all other develop settings at their defaults. These hand-selected manual settings are an initial comparison, not an accepted optimum for each photograph. Quality acceptance still requires a documented, manually tuned baseline.

The author's inspected feather crops show reduced grain and smoother fine texture at Amount 100. Amount 50 provides a milder change. This observation does not establish that the tradeoff is useful to the photographer. The automated flat-field test reduces noise error from 0.0005333 to 0.000001357 while retaining channel means; it does not assess natural texture, highlights, or seams.

Before accepting M2, the photographer must compare both photos at 100% and fit-to-window, including feathers, edges, smooth shadows, bright highlights, and tile boundaries. Record the chosen manual settings, useful Amount range, per-image acceptance or rejection, and any color/detail defects. No human image-quality approval or Lightroom parity is claimed here.

## Reproduce M2 app acceptance checks

The commands in this section exercise the original M2 pinned-model backend and its app acceptance work; they do not reproduce the FP32/FP16 experiment above. For that comparison, use `profile_denoise` and the separate derived graph path in **Reproduce the experiment**.

Install the original pinned graph and weights through the app, or use a directory containing byte-identical copies of that pair. `MODEL_DIR` below refers to that directory. `benchmark_denoise` verifies the original pins and rejects changed models; it does not accept the derived FP16 graph. Keep diagnostic graphs outside the application's model directory. Fetch the repository's sample fixtures using [TESTING.md](TESTING.md). From the M2 worktree, run:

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
