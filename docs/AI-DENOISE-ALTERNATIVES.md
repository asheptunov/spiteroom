# Alternative denoise investigation

> Historical investigation: the later six-photo comparison selected SCUNet FP16 TensorRT RTX. The RawNIND recommendation below is superseded. See [the current denoise specification](AI-DENOISE.md) for the photographer's acceptance and M3 implementation scope.


Updated: 2026-10-11 UTC. Audience: Spiteroom photographers, implementers, and testers choosing the next denoise performance experiment.

This investigation compares NVIDIA execution backends and lighter models on two full-resolution Sony A1 II RAWs. The application still uses the M2 SCUNet model and DirectML/Core ML backends. These are diagnostic results, not an implemented optimization or photographer acceptance.

SCUNet and NAFNet denoise ordinary RGB images; RawNIND jointly denoises and converts Bayer sensor samples into RGB. DirectML, CUDA, and TensorRT RTX are alternative ways for the ONNX Runtime inference engine to execute a model on the Windows GPU. FP32 denotes the original 32-bit floating-point graph; experimental FP16 graphs use 16-bit values where conversion permits, while retaining float32 inputs and outputs.

## Workload and measurement

The machine is Windows 11 Pro, Intel Core i5-13600KF, RTX 3080 12 GiB, NVIDIA driver 616.92, and 32 GiB RAM. Inputs are `samples/DSC08132.ARW` (ISO 5000) and `samples/DSC00121.ARW` (ISO 125), both producing 8640 × 5760 pixels. The exact inputs, graphs, packages, trials, and memory peaks are recorded in [the machine-readable evidence](benchmarks/ai-denoise-alternatives-2026-10-11.json).

`crates/rpe-cli/examples/denoise_exchange.rs` exports full-resolution model inputs through the existing RAW decoder and `DenoiseColor` adapter. `tools/denoise-benchmark/compare_backends.py` processes every pixel using overlapping tiles, validates finite output and dimensions, and records three trials with fresh sessions. RGB models receive identical sRGB input. RawNIND instead receives decoded sensor samples before demosaicing, after normalization; its output is camera RGB.

The primary comparison reports **tiled processing**, including native inference, host transfers, and tile assembly. It excludes RAW decoding, RGB encoding, native session creation, final develop rendering, and GUI texture upload. These numbers cannot alone establish the specification's under-15-second time to completed AI display. Session creation is reported separately; each condition's first trial can include first-use compilation. File export and PNG writing are diagnostic work and excluded from processing times.

The native runtime uses two intra-operation CPU threads. Rust input export and rendering use normal Rayon settings, rather than the earlier benchmark's two-thread cap. GPU trials run sequentially. DirectML and CUDA use ONNX Runtime 1.24.1; TensorRT RTX uses ONNX Runtime 1.31.0 with NVIDIA's 0.4.2 plugin and TensorRT RTX 1.6 DLLs. A TensorRT comparison therefore changes the provider/runtime stack, not only one provider option. GPU memory figures cover the whole device and include the desktop; process memory figures cover the diagnostic process, not the installed GUI.

## Full-photo outcomes

| Model and backend | ISO 5000 median | ISO 125 median | Interpretation |
| --- | ---: | ---: | --- |
| SCUNet FP16, DirectML | 75.44 s | 75.66 s | Same-harness control |
| SCUNet FP16, CUDA | 26.59 s | 26.58 s | Faster than DirectML, still over the provisional target before other work |
| SCUNet FP16, TensorRT RTX | 9.90 s | 10.22 s | Strong backend improvement; existing engine overhead remains |
| NAFNet width32 FP32, DirectML | 10.47 s | 10.49 s | Original graph; RGB decoding/import adds further work |
| NAFNet width32 FP16, DirectML | 7.36 s | 7.36 s | Close to FP32 in the screened crop; softer fine detail than SCUNet |
| NAFNet width32 FP16, TensorRT RTX | 5.73 s | 5.54 s | Faster RGB candidate; softer fine detail in the screened crop |
| RawNIND Bayer FP32, DirectML | 2.25 s | 2.24 s | Largest practical speed margin on the existing Windows backend |
| RawNIND Bayer FP32, TensorRT RTX | 2.65 s | 2.51 s | No measured benefit over DirectML for this candidate |

SCUNet uses 512-pixel RGB tiles with 64-pixel overlap and 260 tiles per photo. NAFNet's published static export uses 768-pixel tiles; the comparison uses 64-pixel overlap and 117 tiles. RawNIND uses 512-pixel packed Bayer tiles, producing 1024-pixel RGB tiles, with 32 packed pixels of overlap and 54 tiles. NAFNet and RawNIND comparisons change the architecture and tile configuration as well as the model; they are complete candidate comparisons rather than controlled architecture-only tests.

The unchanged `rpe_ai::denoise_tiles::run` engine loop was also measured with a binary bridge to the working TensorRT SCUNet session. Median processing was 17.24 seconds for ISO 5000 and 17.28 seconds for ISO 125, with about 7.8 seconds in native inference. A subsequent three-trial high-ISO profile separated approximately 1.02 seconds of bridge serialization/communication from 8.27 seconds in existing engine preparation/assembly; total processing was 17.07 seconds. These measurements exclude session creation and final rendering. They show why a backend substitution alone has not established the full GUI target. The bridge is diagnostic and is not a proposed production architecture.

RawNIND's full sensor normalization/packing took another 0.25–0.31 seconds, outside tiled processing. Importing its float prediction through the Rust diagnostic into the existing camera-RGB AI plate took about 0.99 seconds, including file reading. NAFNet's sRGB prediction decode/import took about 4.95 seconds. Subsequent cached Amount 50/100 develop renders took about 0.34 seconds for either candidate. These separate measurements expose integration costs; summing them does not measure an installed-GUI job or texture upload.

RawNIND DirectML peaked at about 1.93 GiB of whole-device GPU usage, 3.66–3.79 GiB process working set, and 4.95 GiB private committed memory. The SCUNet DirectML control peaked at about 6.38 GiB whole-device GPU usage and 6.94–7.09 GiB private committed memory. These are one-second samples over each complete diagnostic process, including image writes; they are approximate buffer/runtime comparisons, not application memory budgets.

## Startup, correctness, and rejected paths

The uncompiled SCUNet TensorRT graph ran successfully, but session creation remained expensive: the first full-photo session took 22.93 seconds, with subsequent measured sessions taking roughly 8–17 seconds. Runtime caching did not eliminate that cost. The application currently constructs a native model session for each new photo job in `denoise_job.rs`; session retention and preparation/assembly changes merit profiling before selecting an implementation.

An ahead-of-time compiled SCUNet context was generated, but loading it terminated the isolated process with Windows access violation `0xC0000005`, including a repeat with CUDA graph capture disabled. This context is rejected for application integration. The diagnostic child process contained the failure; existing in-process application fallback has not been proven to recover from it.

The experimental RawNIND FP16 conversion returned nonfinite output on both DirectML and TensorRT RTX and is rejected. The published FP32 graph produced finite, correctly sized output. It requires per-tile mean matching, as specified by its upstream model package; measured gain factors were approximately 1.1 × 10^-6. The failed conversion and unusual internal scale require model-specific numerical investigation before trying FP16 again; the exact overflow operator was not identified. A CPU reference crop confirms that accelerated FP32 output is close after gain correction.

ONNX Runtime profiling placed each screened TensorRT model in one fused TensorRT partition per tile, with no CPU execution-provider nodes in that profile. The DirectML SCUNet crop profile retained 70 CPU nodes per tile alongside 491 DirectML nodes; CUDA retained 70 CPU nodes alongside 1541 CUDA nodes. Optimized graph and copy nodes contribute to these counts, which are provider assignments rather than GPU-kernel timing measurements.

## Image quality and remaining acceptance

The 1024 × 1024 high-ISO screen at source coordinates `(3840, 2560)` includes the bird's eye, beak, feather detail, bright edges, and smooth background. SCUNet TensorRT versus DirectML differed by at most 2/255 in the saved sRGB crop, with mean absolute error 0.098/255; CUDA differed by at most 1/255. RawNIND TensorRT versus CPU differed by at most 1/255, with mean absolute error 0.0096/255; DirectML differed by at most 1/255 with mean error 0.000011/255. These checks support backend consistency; comparing two executions of one model does not establish photographic quality.

NAFNet FP16 DirectML matched the original FP32 DirectML crop within 1/255. NAFNet FP16 TensorRT had a localized discrepancy around the bright beak tip: maximum error 28/255 and 187 pixels differing by more than 3/255 from FP32. Its low average error (0.018/255) hides that worst case. The TensorRT FP16 conversion is not a validated photographic substitute; its numerical discrepancy needs resolution before selection.

Full-photo RawNIND FP32 and NAFNet FP32 DirectML predictions were imported into the real develop renderer and saved at Amount 50 and 100. The manual comparison uses Color 60 and Luminance 35, with remaining edits at defaults; AI results use the same edits, with manual noise reduction bypassed by the existing AI path. Current M2 SCUNet renders from the earlier evaluation provide the model baseline. Local images and comparison sheets are retained under `.cargo/alternatives-2026-10-11/` in the investigation worktree, and are not committed or published.

Engineering inspection covered fit-to-window output, source-scale detail at high-ISO `(3840,2560)` and low-ISO `(3000,1600)`, and smooth-background tile-boundary regions. Both alternatives reduced visible noise; RawNIND changed feather/edge rendering and showed colored fine patterns in the low-ISO feather crop, while NAFNet softened fine feather detail. RawNIND's low-ISO texture is a quality concern to resolve before adoption, despite its speed. No obvious large tile discontinuity or broad color shift appeared in these inspected views, but this is a limited visual screen, not proof of preserved highlights or texture across the images. Photographer acceptance remains open: compare the retained Amount 50/100 files for detail, highlights, color, low-ISO texture, and seams before model adoption.

Installed-GUI time to ordinary display and completed AI texture, live cancellation, editing responsiveness, GUI peak memory, full CPU fallback, and macOS performance were not measured by these diagnostics. They remain required before M3 acceptance. Cached develop renders through the engine can be reported separately, but cannot establish GUI texture-upload latency.

## Provenance, packaging, and recommendation

NAFNet is the published width32 SIDD checkpoint exported in the official [darktable-ai 5.6.0 release](https://github.com/darktable-org/darktable-ai/releases/tag/release-5.6.0). Its model card identifies MIT licensing, consistent with the inspected upstream NAFNet license. RawNIND is that release's Bayer UtNet2 model; its card identifies GPL-3.0 licensing and RawNIND training data. The package also contains a linear Rec.2020 model, which was not substituted for the Bayer candidate.

RawNIND input follows the package's `bayer_v1`, `force_rggb`, `mirror_cropped`, `wb_norm: none`, and `match_gain` contract. Both Sony files use an RGGB color filter array (CFA), with an even `(12,12)` crop origin, black level 512, and white level 15360. The diagnostic normalizes each sensor site, packs red, two green, and blue sites into four channels, mirrors missing edge pixels, mean-matches each output tile, and supplies camera RGB for later application white balance/color processing. Other CFA patterns are rejected by the adapter rather than guessed.

The [NVIDIA TensorRT RTX plugin](https://github.com/NVIDIA/TensorRT-RTX-EP-ABI/releases/tag/v0.4.2) contains roughly 283 MB of DLLs before the ONNX Runtime host. Its plugin code is Apache-2.0; the bundled NVIDIA runtime has its own terms. CUDA adds separate CUDA/cuDNN DLL dependencies. These experimental packages do not alter the application's installer. Weight/runtime redistribution conditions and RawNIND's GPL-3.0 scope must be settled before adopting or bundling a candidate; this investigation does not approve redistribution.

**Recommended next decision:** prioritize RawNIND FP32 on the existing DirectML backend for a focused RAW-domain quality and integration prototype because it has the largest practical speed margin without adding NVIDIA runtime packages. The prototype must connect Bayer normalization, packed model input, gain correction, and camera-RGB output to the existing full-resolution AI plate, progress, cancellation, and fallback paths; then measure actual time to completed GUI display on these files. Settle the model's GPL-3.0 scope before adopting or bundling it. Keep SCUNet on TensorRT RTX as the comparison that changes photographic behavior least, and profile its engine preparation/assembly and safe session reuse. NAFNet on DirectML remains a secondary RGB option if the photographer accepts its detail tradeoff. No candidate has yet demonstrated the installed-GUI target or cross-platform release acceptance.

## Reproduction

Build `cargo build --release -p rpe-cli --example denoise_exchange`. Use `denoise_exchange export <RAW> <input-directory>` to create `metadata.json`, `srgb.f32` (interleaved little-endian float32), and `sensor.u16` (little-endian sensor samples). Photos and generated images remain local.

Download the pinned packages above; the `.dtmodel` files are ZIP archives containing model directories, `config.json`, and ONNX graphs. Extract them with Python's `zipfile` module. Install `onnxruntime-directml==1.24.1`, `onnxruntime-gpu[cuda,cudnn]==1.24.1`, and `onnxruntime==1.31.0` in separate local directories so the runtime packages cannot overwrite each other. The last runtime hosts the separately extracted TensorRT RTX plugin. Select one directory through `PYTHONPATH`, plus the existing benchmark dependencies. The exact NVIDIA dependency versions are recorded in the evidence file; pin them when reproducing this run. CUDA requires the script's explicit cuDNN sublibrary preloading; the initial attempt without it failed before completing inference.

The SCUNet FP16 conversion is described in [the earlier evaluation](AI-DENOISE-EVALUATION.md). Alternative FP16 graphs use `onnxconverter-common==1.16.0` with `keep_io_types=True` and are identified separately by hashes in the evidence file. Conversion does not establish correctness: the RawNIND FP16 graph failed validation on both tested backends.

Run `python tools/denoise-benchmark/compare_backends.py <graph> <input-directory> <new-output-directory> --provider dml|cuda|trt`. For TensorRT add `--plugin <onnxruntime_providers_nv_tensorrt_rtx.dll> --runtime-cache <cache-directory>`. Add `--raw` only for the RawNIND Bayer graph. Use `--crop 3840,2560,1024,1024 --profile` for screening; omit `--crop` for all full-photo trials. Default trial count is three. New output directories prevent accidental replacement of results. `--prediction` saves an interleaved full float32 prediction for `denoise_exchange srgb|camera` quality rendering.

The engine bridge uses `denoise_exchange bridge <RAW> <output-directory> <python> tools/denoise-benchmark/bridge_server.py <config.json>`. The config names the graph, plugin DLL, and runtime cache. It uses the existing 512-pixel engine tile loop, measures native inference separately, and writes Amount 0/50/100 develop renders. Only SCUNet is compatible with this bridge. Native session compilation is excluded from its processing figure and reported separately.
