# AI denoise requirements

Status: M1 and M2 implementation merged in PRs #475 and #477. Full local M2 CI passed; macOS packaged testing and human quality/performance acceptance remain open. The initial FP32/FP16 investigation is complete in PR #479. Alternative-backend and model diagnostics have measured substantial speed improvements; candidate quality, installed-GUI acceptance, and M3 selection remain open. Application optimization is not started.
Updated: 2026-10-11
Audience: Spiteroom users, implementers, and testers evaluating desktop denoise.

## Intent and current situation

A photographer using Sony A1 II RAW files reports that enabling Develop → Detail → Denoise leaves a zoomed image permanently blurry. Normally the quick, low-resolution preview is replaced by a full-resolution render. Waiting several minutes did not restore detail.

Historical baseline: source inspection at commit `a2685d46d` identified a failure path consistent with the original report. At that time, no runtime reproduction or timing measurement had been performed. In [develop_preview.rs](../crates/rpe-gui/src/develop_preview.rs), downsampled previews skip AI inference. Full-resolution rendering requires a model configured by `RPE_AI_FDNCNN_MODEL`; model errors abort that render and leave the preview visible. [ui_develop_view.rs](../crates/rpe-gui/src/ui_develop_view.rs) displays the error only when no image texture is available, so the retained preview hides it. The worker also clears its in-flight indicator when a preview response arrives, before the final pass necessarily finishes.

The historical [FDnCNN backend](../crates/rpe-ai/src/fdncnn.rs) supports only macOS through Core ML. The checkbox remains available on Windows. Amount zero still enters model preparation. This is a general rendering/availability defect, not evidence of a Sony decoding defect. Slow inference on a configured Mac remains a separate possibility requiring measurement.

## Scope and decisions

The user agreed to:

- Preserve normal full-resolution viewing when AI fails and visibly explain the failure and its cause.
- Deliver working denoise on Windows and macOS; Linux is outside this delivery.
- Offer a one-time model download on first use, with offline operation afterward. Bundling the model in the installer is not required.
- Require a clear improvement over manual noise reduction initially. Lightroom AI denoise parity is a later goal, not a release prerequisite.

The requirements below translate those outcomes into a testable experience. The M2 candidate uses ONNX Runtime with the pinned SCUNet color real-photo model. Model quality and packaged acceleration remain subject to acceptance on both platforms. CPU inference is a functional fallback when acceleration is unavailable; CPU speed must be measured rather than assumed equivalent to GPU speed.

## User scenarios and required behavior

| Starting state | Action or trigger | Observable result |
| --- | --- | --- |
| AI off | Open a RAW and zoom to 100% | Existing refinement and manual noise reduction work. AI remains off by default for new edits. |
| AI unavailable or failed | Enable Denoise or load saved edits with AI enabled | Show the ordinary full-resolution render using saved manual noise reduction values. Persistent status beside Denoise explains that AI is not applied, why, and how to recover. |
| Model missing, M2 | Enable Denoise | Offer Download with size information and Cancel. Declining preserves editing and does not cause repeated prompts on every frame. No shell setup is needed. |
| Downloading | Cancel, lose connectivity, or exhaust disk space | Stop or fail visibly, retain editing, and offer a new download attempt. Never load partial or unverified models. |
| Model ready | Enable Denoise | Make the ordinary full-resolution image available while processing; show preparation/processing status and real completed-work progress, then apply the finished result. |
| Processing | Change exposure, Amount, zoom, or pan | Keep editing responsive. Changes that do not alter model input must not restart inference. Apply the latest settings when the result completes. |
| Processing | Cancel, disable AI, change photo, or change catalog | Reject stale results. Cancel leaves ordinary rendering and a canceled status with Retry; disabling restores ordinary rendering. Switching cancels obsolete work. |
| AI complete | Change Amount | Blend the cached result without rerunning inference. At zero, bypass inference and match rendering with Denoise off. |
| Model installed | Restart offline and enable AI | Use the local model without network access. Recomputing the photo result after restart is allowed. |
| Failure corrected | Choose Retry or Download | Make an explicit new attempt. Do not endlessly retry a known failure in the render loop. Clear failure status as recovery progresses. |

The checkbox represents the requested edit; status represents whether AI is applied. Failure or cancellation must not silently rewrite saved edits. Manual Color/Luminance controls remain usable while AI is unavailable, pending, canceled, or failed. Preserve their values while a successful positive-Amount AI result replaces manual reduction. Undo/redo retains ordinary edit semantics.

Distinguish missing model, download/verification failure, incompatible model, unavailable runtime, and inference failure where the underlying error permits. Show a plain-language reason and expandable diagnostic details. Do not invent a specific cause from a generic backend error. Status must remain visible alongside a successfully rendered image. Actual RAW decode/render failures retain their own error handling; AI fallback cannot repair an unreadable original.

## Shared constraints

- Never modify original RAW files. Download model files into local application storage; do not upload photos.
- Keep inference and model lifecycle behavior testable outside the GUI. Reuse tiled processing and verified-download infrastructure where appropriate. A denoised result is full-resolution image data produced by inference before Amount blending.
- Cache identity includes source identity, model version, and preprocessing inputs. Never reuse another asset's or catalog's result, or one invalidated by source/model changes. Active-photo in-memory caching is required; persistent denoised-image caching is deferred.
- Package runtime dependencies and validate installers on both operating systems. A working development environment is insufficient. Verify model licensing and redistribution rights before selecting its download artifact.
- Use the same model contract for GUI and `rpe render`. If requested AI cannot be applied, the CLI must fail clearly rather than silently export ordinary output as AI-denoised.
- Bound memory and concurrent work. Check cancellation between tiles. A slow native inference call must not freeze the UI or prevent ordinary full-resolution rendering. This specification establishes no unmeasured completion-time promise.

## Milestones and status

| ID | User can now… | Prerequisites | Status / evidence |
| --- | --- | --- | --- |
| M1 | Edit a sharp image and understand an AI failure | None; no new backend/model required | Implemented and automatically verified; PR #475 merged after user approval |
| M2 | Download once and use useful AI denoise on Windows and macOS | M1; model and platform acceptance | Implementation merged in PR #477 (issue #476); full local CI and Windows real-model tests pass; macOS and human acceptance pending |
| M3 | Finish accepted full-resolution denoise sooner | M2; candidate validation and agreed targets | Proposed; alternative diagnostic outcomes recorded, candidate selection and acceptance pending |

### M1 — Recover full-resolution viewing

**Outcome:** Unavailable AI no longer strands the photographer on a blurry preview. This delivery remains useful even without M2.

**User test:**

1. Open a Sony A1 II RAW in Develop and zoom to 100%; observe normal refinement.
2. With no configured model, enable Denoise and try Amount 0, 50, and 100. Each view reaches ordinary full resolution. Positive amounts show an unavailable/missing-model reason; zero requires no model.
3. Change exposure and manual noise reduction; verify updates. Disable AI, then undo/redo the edit.
4. On macOS, repeat with an invalid model. Verify failure status remains visible alongside the fallback image and belongs to the correct photo.

**Work and acceptance:** Separate AI failure from render failure, render with saved manual values on fallback, expose status/recovery, and correct premature completion indicators. GUI/worker regression tests cover preview success followed by AI failure and full-resolution fallback, zero Amount without model access, injected inference failure, and stale responses after photo/catalog changes. Compare fallback output to AI-off output for identical settings. Run human checks on Windows and macOS.

**Boundary:** M1 may explain that this build lacks support or requires model configuration. Automatic model download, real inference progress, and the responsive processing experience arrive in M2. M1 must not require a valid model to demonstrate recovery.

### M2 — Denoise without developer setup

**Outcome:** On Windows and macOS, download a model through the app, denoise a RAW, adjust strength, and keep editing during processing. M1 recovery remains intact.

**User test:**

1. Install packaged builds on Windows and macOS without model configuration. Open an A1 II RAW, enable Denoise, and accept Download.
2. Observe download/processing progress with an ordinary full-resolution image available. Pan, zoom, and change exposure. Cancel once, then retry to completion.
3. Compare AI against manually tuned noise reduction at 100% and fit-to-window. Change Amount repeatedly without restarting inference.
4. Restart offline and repeat. Test failed download, corrupt model, unavailable acceleration with CPU fallback, and inference failure.

**Work and acceptance:** Deliver model installation, cross-platform inference, supported acceleration, CPU fallback, progress/cancellation, cache reuse, and GUI/CLI integration together. Use real-model integration tests plus deterministic fault injection. Validate packaging, image quality, runtime, and memory independently on each OS. CPU-only or stubbed tests do not establish acceptable accelerated performance.

**Quality acceptance:** Before candidate evaluation, select and record representative low/high-ISO A1 II RAWs with fine texture, edges, smooth shadows, and highlights. Hold other edits constant and compare against documented manually tuned Color/Luminance settings, not only defaults. The user must judge AI a useful visible noise reduction improvement without unacceptable detail loss, color shifts, highlight damage, or tile seams. Record per-image outcomes and rejection reasons. Automated image checks support human acceptance; they do not prove Lightroom parity.

## Investigation and unresolved acceptance targets

These investigations are not standalone delivery milestones and do not block M1.

| Question | User-visible consequence | Resolution before M2 release acceptance |
| --- | --- | --- |
| Which redistributable model fits the pipeline? | A model may execute but damage camera-linear RGB data. | Validate input color space/range, noise conditioning, output meaning (noise residual versus cleaned image), and representative quality. Do not assume the grayscale-per-channel fallback is sufficient. |
| Which acceleration providers work in packaged builds? | Hardware support and speed vary. | Prototype using the existing runtime dependency on both OSes; record provider/runtime versions, supported hardware, and CPU recovery. |
| What timing and memory targets are acceptable? | Eventual completion may still be impractical. | Measure named Windows/Mac hardware and obtain user acceptance of concrete targets; record them here before declaring M2 release-ready. |

For performance measurements use release builds and the selected full-resolution RAWs. Record CPU/GPU/RAM, image dimensions, model/runtime versions, cold model-load time, inference time, time to ordinary full-resolution fallback, peak process memory, cancellation response, and cached Amount-change latency. Run three trials per condition and report each result. Model selection and performance targets remain unresolved engineering acceptance work, not implied user approval of a particular model or speed.

The superseded macOS diagnostic setup used to require users to set `RPE_AI_FDNCNN_MODEL` to a compiled Core ML model directory before launching. The existing [Qualcomm converter](../scripts/export_qualcomm_dncnn_coreml.py) exports a grayscale model; that does not establish the quality bar above. M2 removes manual setup for ordinary users.

## M2 merged implementation

Ordinary users enable Develop → Detail → Denoise and choose **Download denoise model**. The app shows the approximately 77 MB download size, progress, and Cancel. Downloaded files are verified before use; later sessions use them offline. The checkbox and Amount remain saved edits, while status states whether AI is actually applied. Cancel preserves those edits and requires Retry for another attempt.

Windows stores the model in `%LOCALAPPDATA%/Spiteroom/models`; macOS uses `~/Library/Application Support/Spiteroom/models`. GUI and CLI share these locations. The CLI does not download implicitly: install through the app first, then use `rpe render <asset-id>` with saved positive-Amount AI settings. Missing or damaged models cause a clear CLI error. Amount zero uses ordinary rendering. Positive AI requires full-resolution CLI rendering.

`rpe-ai::denoise::{GRAPH, WEIGHTS}` pins the graph and external tensor data from [Heliosoph/scunet-onnx](https://huggingface.co/Heliosoph/scunet-onnx/tree/6d11417ee2fbcc73783c502a238ac115097754fe), revision `6d11417ee2fbcc73783c502a238ac115097754fe`. The export identifies the upstream [SCUNet](https://github.com/cszn/SCUNet) color real PSNR checkpoint and Apache 2.0 license. The app includes that license and attribution under Model information. Photos are not uploaded; weights are not stored in this repository.

| Artifact | Bytes | SHA-256 |
| --- | ---: | --- |
| `scunet_color_real_psnr.onnx` | 3,798,678 | `231be201ab413dbc999d7951caa9844846b93a12a40a41e037d6b5888ed4e88c` |
| `scunet_color_real_psnr.onnx.data` | 73,138,176 | `98825ea1210b641c71e5f052f582c70c49fd44b35387ebe2c034268c17df3feb` |

The model receives 512 × 512 sRGB tiles and returns cleaned RGB, rather than a noise residual. `crates/rpe-core/src/denoise_color.rs` converts camera RGB and fixed as-shot white balance into that space, then applies the model's change back in camera space while retaining the original out-of-range signal. Tiles overlap by 64 pixels and feather their edges. Exposure, Amount, zoom, and pan do not alter this model input.

The Develop render worker first delivers ordinary rendering with manual noise reduction. A separate AI worker reports preparation and completed tiles; after success, the latest develop settings blend a cached full-resolution result. `denoise_job.rs` owns the active-photo cache, model identity, cancellation, and failures. Source/model changes invalidate the cached result. Switching photos cancels obsolete work and rejects stale results. Cancellation is checked between tiles; an already-running native call must return before its worker stops. The model stays installed across photos, but denoised photo results stay only in memory for the active photo.

A shared permit allows one native AI job across the main and comparison preview workers. Catalog switches and successful restores preserve that permit, so a new worker waits for a canceled native call to finish before allocating another photo input. Each preview worker also retains its retiring job until completion. Tiled output uses compact 16-bit RGB and weights, and rejects images above 128 megapixels. These limits do not establish an acceptable peak-memory target; installed-app memory acceptance remains required.

Windows requests DirectML acceleration; macOS requests Core ML with fixed input dimensions. Session creation falls back to CPU if acceleration cannot initialize. A failure during inference is reported through ordinary-render fallback and Retry. The Windows MSI includes `DirectML.dll`; ONNX Runtime is statically linked in both builds. The macOS bundle still requires native packaged verification. Provider selection does not prove every operator executes on the GPU.

See [AI-DENOISE-EVALUATION.md](AI-DENOISE-EVALUATION.md) for reproducible Windows measurements and remaining acceptance work. Diagnostic tests can override the model directory with `RPE_DENOISE_MODELS_DIR`; ordinary app use needs no environment variable or conversion script. The old FDnCNN helpers remain diagnostic code and are not the M2 application backend.

## Performance work after M2

### Baseline and purpose

The isolated investigation in merged [PR #479](https://github.com/asheptunov/raw-photo-editor/pull/479) measured two 8640 × 5760 Sony A1 II RAWs on Windows with an RTX 3080 12 GiB. Median full-photo processing took 111.6/111.9 seconds with the current SCUNet FP32 model and 83.8/84.1 seconds with experimental FP16. Each condition had three trials. The older 245–278 second measurements are historical and unsuitable as the control for that comparison. See [AI-DENOISE-EVALUATION.md](AI-DENOISE-EVALUATION.md) for exact inputs, hardware, timings, image differences, memory, and limitations.

The photographer considers roughly 84 seconds unacceptable and reports Lightroom denoising similarly sized photos on this machine in under 15 seconds. That Lightroom timing is user-reported, not a controlled measurement in this repository. Use **under 15 seconds to completed full-resolution AI display on this RTX 3080** as the provisional working target for the next investigation. Measure from enabling positive-Amount Denoise on an already opened photo with its model installed, including preparation, inference, assembly, final rendering, and texture upload. Record first-use model/runtime initialization separately and include it in a separately reported cold run; downloads are excluded. Diagnostic processing time alone cannot establish this GUI target. Final release limits still require owner agreement after evidence.

FP16 remains a comparison condition, not the next shipping milestone. The gap requires roughly a sixfold improvement over its measured processing time. About nine seconds of preparation and assembly were measured with conservative CPU thread limits, so model speed alone may be insufficient; remeasure that work with normal application settings. Preserve M2 image quality, fallback, cancellation, progress, offline downloads, and cache behavior.

### Investigation — Compare more impactful alternatives

The photographer authorized these experiments after the initial FP16 comparison. Their measured outcomes are recorded in [AI-DENOISE-ALTERNATIVES.md](AI-DENOISE-ALTERNATIVES.md), with exact trials and provenance in its linked evidence file. This is an investigation, not a delivery milestone or approval to change the application's model or default backend. Its output lets the photographer select a candidate for M3, request a focused prototype, or reject candidates that are too slow or damage image quality.

The investigation uses this order, with crop screening before full-photo trials:

1. **Current SCUNet on NVIDIA backends.** Compare DirectML against CUDA and TensorRT RTX where compatible, including FP32/FP16 as supported. Keeping the model fixed isolates the backend's effect. Confirm actual operator placement and measure transfers, initialization/compilation, warm inference, and memory. TensorRT RTX documents support for RTX 30-series GPUs; that does not prove this graph works or meets the target. Record unsupported operators, failures, runtime size, licensing, and recovery implications. See [ONNX Runtime CUDA](https://onnxruntime.ai/docs/execution-providers/CUDA-ExecutionProvider.html) and [TensorRT RTX](https://onnxruntime.ai/docs/execution-providers/TensorRTRTX-ExecutionProvider.html).
2. **NAFNet width32.** Evaluate the published SIDD real-image denoising checkpoint as a lighter RGB-model candidate on the same photos. Validate its color/range contract, output meaning, export, and artifact provenance before timing. Published benchmark scores do not establish Sony A1 II quality or speed. Compare against both current SCUNet and experimental FP16, using a comparable backend where possible to separate model and backend effects. See the [official NAFNet models](https://github.com/megvii-research/NAFNet).
3. **RawNIND sensor-data candidate.** Evaluate the Bayer model identified by [darktable-ai](https://github.com/darktable-org/darktable-ai) before ordinary demosaicing, which converts sensor samples into full RGB pixels. Its packed four-channel input and demosaicked RGB output require a separate diagnostic path, not the existing sRGB adapter. Validate CFA pattern/crop alignment, black and white levels, white balance, output camera color space, highlights, and compatibility with the Sony files. Record the integration changes needed and verify code/weight redistribution terms before recommending adoption. Adobe describes [joint denoising and demosaicing](https://blog.adobe.com/en/publish/2023/04/18/denoise-demystified); this motivates evaluating the architecture, not assuming equivalent quality or speed.

Screen representative feather/detail, edge, smooth-shadow, highlight, and tile-boundary crops for valid output and visible defects. Reject incompatible or clearly damaging candidates with an explicit reason. Run both full photos for every remaining promising candidate; crop throughput extrapolation is only a screening estimate. If a candidate is unavailable or cannot be exported/run, record the blocker and continue the independent comparisons rather than substituting an unlabelled model.

Profile preparation, color conversion, assembly, allocations, and transfers alongside inference. Evaluate buffer reuse, GPU-resident processing, tile sizes, and batching only where the profile supports meaningful benefit. Recheck seams, memory, cancellation, and editing responsiveness after such changes. A faster preview or downsampled image does not satisfy the full-resolution target.

The investigation is complete when the comparison records each candidate's measured result or concrete blocker, image-quality findings, and a recommendation against the under-15-second working target. If none qualifies, report that outcome and the next evidence needed; do not select FP16 merely because it is faster than FP32. DirectML remains the existing Windows path and Core ML the existing macOS path during investigation; NVIDIA findings do not establish other hardware's performance.

Use samples/DSC08132.ARW (ISO 5000) and samples/DSC00121.ARW (ISO 125), each producing 8640 × 5760 output, on the recorded Windows 11 Pro machine with an Intel Core i5-13600KF, RTX 3080 12 GiB, and 32 GiB RAM. Record the actual driver and runtime used in every new run. The macOS test machine is not yet selected; selecting and recording it is required before macOS M3 implementation acceptance, but does not block this Windows investigation. Run release builds with these two A1 II RAWs. Use crops for preliminary checks, but decide full-photo speed from full-resolution runs. Hold edits and model input constant. Record hardware, operating system, driver, runtime/provider, artifact hashes, precision, tile configuration, thread limits, and whether the build is packaged or diagnostic. Record three trials per condition, each result and the median, with model construction separated from processing; distinguish warmed startup from cold startup. Do not compare a crop timing against a full-photo timing.

For every candidate record time to ordinary full-resolution display, total time to completed AI display (including texture upload in GUI runs), processing time, cached Amount latency, peak process and accelerator memory, cancellation latency, and editing responsiveness. Compare candidates against an isolated baseline on the same hardware under the same conditions. CPU fallback and macOS measurements are separate conditions; Windows evidence cannot establish macOS speed.

Quality comparisons must hold edits constant and include the current M2 output plus a documented manually tuned noise-reduction baseline. Inspect Amount 50 and 100 at 100% and fit-to-window: feathers/fine texture, edges, smooth shadows, highlights, color, and tile seams. Automated finite-output, shape, deterministic fault, and image-error checks support but do not replace photographer acceptance. Report regressions even when a candidate is faster.

### Outcomes and proposed next step

The Windows diagnostics show that the earlier roughly 84-second result is not a limit of this GPU. In the common tiled-processing harness, SCUNet FP16 took about 75.5 seconds on DirectML, 26.6 seconds on CUDA, and 10 seconds on TensorRT RTX. NAFNet width32 took 10.5 seconds in FP32 and 7.4 seconds in FP16 on DirectML; TensorRT FP16 took 5.5–5.7 seconds but showed a localized highlight discrepancy against FP32. RawNIND Bayer FP32 took about 2.25 seconds on existing DirectML and 2.5–2.7 seconds on TensorRT RTX. These figures exclude session creation, final develop rendering, and GUI texture upload. They do not establish the under-15-second GUI target.

The existing engine tile loop with SCUNet TensorRT took about 17.2 seconds, including diagnostic bridge overhead, with approximately 7.8 seconds in native inference. A subsequent profile separated about 1.02 seconds of bridge work from 8.27 seconds of existing engine preparation/assembly. Profile that engine work and safe native-session reuse before selecting a backend-only implementation. Uncompiled TensorRT SCUNet worked, but loading its experimental ahead-of-time context caused a native access violation. RawNIND's experimental FP16 conversion produced nonfinite output on both backends; retain its validated FP32 graph for further evaluation.

The proposed next step is a focused RawNIND FP32 quality and RAW-pipeline prototype on existing DirectML because it has the largest practical speed margin without extra NVIDIA runtime packages. Full-photo Amount 50/100 develop renders have been saved locally for comparison against current M2 and manual Color 60/Luminance 35. Engineering screening found altered fine-detail rendering and colored low-ISO feather patterns; photographer review must judge low-ISO texture, highlights, color, and tile seams. Connect packed Bayer input, gain correction, and camera-RGB output to existing AI progress, cancellation, plate, and fallback behavior, then measure completed GUI display. Resolve its GPL-3.0 scope before adopting or bundling it. Keep SCUNet TensorRT plus pipeline profiling as the comparison that preserves the current model, and NAFNet DirectML as a secondary option with a visible feather-detail tradeoff. This recommendation is not model selection or approval to ship it; installed-GUI performance, recovery, macOS, and photographer acceptance remain required.

### M3 — Finish a full-resolution denoise sooner

**Outcome:** The photographer enables Denoise through Develop and gets an accepted full-resolution result sooner on named supported hardware while retaining ordinary editing during processing. Necessary profiling and benchmark tools belong to this delivery; they are not separate user milestones.

**Prerequisites and status:** M2 implementation is merged. M3 is proposed and blocked on candidate selection, focused quality/integration validation, and agreement on numeric timing/memory targets. Alternative diagnostics provide evidence for that decision, but M3 is not ready for implementation or release acceptance: the owner must select the candidate and settle open limits after reviewing the results. Completing diagnostics does not complete M3. Under 15 seconds on the named RTX 3080 is the investigation target, not yet a release guarantee.

**User test:** Install the candidate on the selected Windows and macOS hardware, open the named A1 II RAWs, enable Denoise, and compare completion time against the packaged M2 baseline. Pan, zoom, edit exposure, cancel/retry, and change Amount after completion. Verify visibly useful quality with no new seams or color/detail damage and no loss of M2 recovery behavior.

**Acceptance:** Before implementation, record a concrete full-photo time target, minimum improvement over the isolated baseline, peak-memory ceiling, ordinary-display/Amount latency limits, and cancellation limit for each supported test machine. The Windows investigation uses the provisional under-15-second target above; final limits for each machine remain open until candidate evidence and user agreement. Merely being faster is not release acceptance. Select only evidence-backed optimizations, validate actual provider use and packaged dependencies, and repeat the three-trial protocol plus M2 regression and human quality checks. A platform without measurements remains unaccepted rather than inheriting another platform's result.

### Deferred proposal — See denoised zoom detail before the full photo finishes

Processing the visible region first could improve perceived wait time without reducing total full-photo work. This is an optional later user experience, not an approved M3 requirement. Before implementation, agree how partial-result status, panning to an unprocessed area, Amount changes, exports, and cancellation behave. A partial result must never be represented as a completed full-photo result. Persistent denoised-photo caching also remains deferred.

### Open decisions

| Decision | Consequence | Resolution |
| --- | --- | --- |
| Numeric speed, memory, and responsiveness targets | Defines whether an optimization is practically useful | Use under 15 seconds as the provisional RTX 3080 investigation target; agree final limits after alternative testing, before M3 implementation selection and acceptance |
| NVIDIA backend, NAFNet, RawNIND, or supporting pipeline changes | May change quality, hardware coverage, memory, or packaging | Select from measured comparisons; no candidate is preapproved |
| Visible-region-first processing | Changes the meaning and display of partial progress | Optional later scope; requires a separate user-experience decision and does not block benchmarking |

## Verification and tracking

Follow [TESTING.md](TESTING.md), render parity requirements, and [AGENTS.md](../AGENTS.md). Implementation PRs require full local CI against `origin/main`; hosted PR checks are currently absent under the tag-only policy in [ci-status.md](ci-status.md). Inject configuration or use child-process environments in tests; never mutate process-global environment variables.

Keep implementation, automated verification, and human acceptance distinct in the status table. Link implementation PRs, model provenance, benchmark records, and human comparison results as they become available. See AI-DENOISE-EVALUATION.md for measured Windows results and the outstanding macOS and human acceptance work.
