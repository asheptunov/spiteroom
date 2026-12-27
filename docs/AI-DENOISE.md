# AI denoise requirements

The Windows and macOS builds include the SCUNet model. Windows also offers optional NVIDIA acceleration. The six-photo model comparison passed photographer review. Packaged performance, physical Mac testing and the owner's workflow review remain open for [#705](https://github.com/asheptunov/spiteroom/issues/705).
Updated 2026-12-26
Audience: Spiteroom users, implementers, and testers evaluating desktop denoise.

## Original report and historical baseline

A photographer using Sony A1 II RAW files reports that enabling Develop → Detail → Denoise leaves a zoomed image permanently blurry. Normally the quick, low-resolution preview is replaced by a full-resolution render. Waiting several minutes did not restore detail.

Historical baseline: source inspection at commit `a2685d46d` identified a failure path consistent with the original report. At that time, no runtime reproduction or timing measurement had been performed. In [develop_preview.rs](../crates/rpe-gui/src/develop_preview.rs), downsampled previews skip AI inference. Full-resolution rendering requires a model configured by `RPE_AI_FDNCNN_MODEL`; model errors abort that render and leave the preview visible. [ui_develop_view.rs](../crates/rpe-gui/src/ui_develop_view.rs) displays the error only when no image texture is available, so the retained preview hides it. The worker also clears its in-flight indicator when a preview response arrives, before the final pass necessarily finishes.

The historical [FDnCNN backend](../crates/rpe-ai/src/fdncnn.rs) supports only macOS through Core ML. The checkbox remains available on Windows. Amount zero still enters model preparation. This is a general rendering/availability defect, not evidence of a Sony decoding defect. Slow inference on a configured Mac remains a separate possibility requiring measurement.

## Scope and decisions

The user agreed to:

- Preserve normal full-resolution viewing when AI fails and visibly explain the failure and its cause.
- Deliver working denoise on Windows and macOS; Linux is outside this delivery.
- Let photographers start offline with the bundled model. Keep the verified download available for installations missing the model.
- Require a clear improvement over manual noise reduction initially. Lightroom AI denoise parity is a later goal, not a release prerequisite.

The requirements below translate those outcomes into a testable experience. The M2 candidate uses ONNX Runtime with the pinned SCUNet color real-photo model. Model quality and packaged acceleration remain subject to acceptance on both platforms. CPU inference is a functional fallback when acceleration is unavailable; CPU speed must be measured rather than assumed equivalent to GPU speed.

Following the six-image comparison, the selected M3 direction is the same SCUNet model in its tested FP16 conversion on TensorRT RTX for compatible Windows NVIDIA hardware. The photographer could not distinguish it from DirectML SCUNet FP16 or FP32. Retain DirectML/Core ML and CPU recovery for other hardware. NAFNet and RawNIND are not selected: the photographer preferred SCUNet's detail and observed softness, moiré, or artifacts in the alternatives. Manual color halos are separate backlog issue [#480](https://github.com/asheptunov/spiteroom/issues/480).

## User scenarios and required behavior

| Starting state | Action or trigger | Observable result |
| --- | --- | --- |
| AI off | Open a RAW and zoom to 100% | Existing refinement and manual noise reduction work. AI remains off by default for new edits. |
| AI unavailable or failed | Enable Denoise or load saved edits with AI enabled | Show the ordinary full-resolution render using saved manual noise reduction values. Persistent status beside Denoise explains that AI is not applied, why, and how to recover. |
| Model missing | Enable Denoise | Offer a verified download with size information and a way to cancel. Keep editing available. |
| Downloading | Cancel, lose connectivity, or exhaust disk space | Stop or fail visibly, retain editing, and offer a new download attempt. Never load partial or unverified models. |
| Model ready | Enable Denoise | Make the ordinary full-resolution image available while processing; show preparation/processing status and real completed-work progress, then apply the finished result. |
| Processing | Change exposure, Amount, zoom, or pan | Keep editing responsive. Changes that do not alter model input must not restart inference. Apply the latest settings when the result completes. |
| Processing | Open another photo in the same catalog | Keep the original job running in the background. Show its photo, progress and cancellation control. Only the selected photo and version may update the viewer. |
| Processing | Cancel, disable AI or remove the photo | Stop that job and discard partial output. Preserve an ordinary render for any open photo. |
| Processing | Change catalogs or quit | Stop the outgoing queue. Only completed results can be reused. |
| Multiple photos selected | Choose **Denoise selected photos** in Library | Enable AI for eligible photos and process them one at a time. Preserve existing AI edits. Overlapping requests share matching work. |
| AI complete | Change Amount | Blend the finished result without running the model again. Show a reduced denoised preview during adjustment, then refine to full resolution. With manual NR after AI, keep the previous image until refinement finishes. |
| AI complete | Export a selection | Reuse matching results even when the selection exceeds the in-memory limit. For missing results, identify the current photo and offer progress and cancellation. |
| Saved catalog | Restart offline and open or export the same photo | Reuse the matching saved result. Recompute locally if the result is missing, damaged or stale. |
| Failure corrected | Choose Retry or Download | Make an explicit new attempt. Do not endlessly retry a known failure in the render loop. Clear failure status as recovery progresses. |

Use the checkbox to turn Denoise off. Newly enabled edits start at Amount 30 unless the user chose **Set as default**. Amount ranges from 1 to 100. Enabling AI sets manual Luminance and Color to zero. Adjusting either afterward affects the result. Disabling AI restores the previous manual strengths. Preserve older edits until the user explicitly enables AI again.

Keep the saved edit separate from processing status. A failed attempt must leave the photo editable. Undo and redo follow normal Develop history.

Distinguish missing model, download/verification failure, incompatible model, unavailable runtime, and inference failure where the underlying error permits. Show a plain-language reason and expandable diagnostic details. Do not invent a specific cause from a generic backend error. Status must remain visible alongside a successfully rendered image. Actual RAW decode/render failures retain their own error handling; AI fallback cannot repair an unreadable original.

## Shared constraints

- Never modify original RAW files. Download model files into local application storage; do not upload photos.
- Keep inference and model lifecycle behavior testable outside the GUI. Reuse tiled processing and verified-download infrastructure where appropriate. A denoised result is full-resolution image data produced by inference before Amount blending.
- Store the edit in the catalog and the losslessly compressed result under `denoise-v1` in local application data. Match catalog, source content and path, frame, lens preparation, model and processing version before reuse. Amount changes and toggles must neither move nor rewrite a result.
- Protect results referenced by any enabled version. In Develop → Detail → **Denoise storage**, show **Enabled** and **Unused** separately. The default 20 GiB limit applies only to unused results across catalogs. Remove the oldest unused results first and warn when disk space runs low.
- Package runtime dependencies and validate installers on both operating systems. A working development environment is insufficient. Verify model licensing and redistribution rights before selecting its download artifact.
- Use the same model contract for GUI and `rpe render`. If requested AI cannot be applied, the CLI must fail clearly rather than silently export ordinary output as AI-denoised.
- Bound memory and concurrent work. Check cancellation between tiles. A slow native inference call must not freeze the UI or prevent ordinary full-resolution rendering. This specification establishes no unmeasured completion-time promise.

## Milestones and status

| ID | User can now… | Prerequisites | Status / evidence |
| --- | --- | --- | --- |
| M1 | Edit a sharp image and understand an AI failure | None; no new backend/model required | Implemented and automatically verified; PR #475 merged after user approval |
| M2 | Download once and use useful AI denoise on Windows and macOS | M1; model and platform acceptance | Implementation merged in PR #477 (issue #476); full local CI and Windows real-model tests pass; macOS and human acceptance pending |
| M3 | Finish full-resolution denoise sooner on compatible Windows NVIDIA hardware | M2 and accepted SCUNet quality | Integrated. Packaged timing, memory, recovery and owner acceptance remain open. |

The M1 and M2 tests below describe the original milestone builds, including the old Amount range and download prompt. For current packages, [verify the current workflow](#verify-the-current-workflow-on-windows-and-macos).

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

For performance measurements use release builds and the selected full-resolution RAWs. Record CPU/GPU/RAM, image dimensions, model/runtime versions, cold model-load time, inference time, time to ordinary full-resolution fallback, peak process memory, cancellation response, and cached Amount-change latency. Run three trials per condition and report each result. Keep diagnostic runs separate from packaged acceptance results.

The superseded macOS diagnostic setup used to require users to set `RPE_AI_FDNCNN_MODEL` to a compiled Core ML model directory before launching. The existing [Qualcomm converter](../scripts/export_qualcomm_dncnn_coreml.py) exports a grayscale model; that does not establish the quality bar above. M2 removes manual setup for ordinary users.

## M2 merged implementation

This section records the original M2 behavior. For current controls, bundling, navigation and saved results, use [User scenarios and required behavior](#user-scenarios-and-required-behavior) and [Shared constraints](#shared-constraints).

Ordinary users enable Develop → Detail → Denoise and choose **Download denoise model**. The app shows the approximately 77 MB download size, progress, and Cancel. Downloaded files are verified before use; later sessions use them offline. The checkbox and Amount remain saved edits, while status states whether AI is actually applied. Cancel preserves those edits and requires Retry for another attempt.

Windows stores the model in `%LOCALAPPDATA%/Spiteroom/models`; macOS uses `~/Library/Application Support/Spiteroom/models`. GUI and CLI share these locations. The CLI does not download implicitly: install through the app first, then use `rpe render <asset-id>` with saved positive-Amount AI settings. Missing or damaged models cause a clear CLI error. Amount zero uses ordinary rendering. Positive AI requires full-resolution CLI rendering.

`rpe-ai::denoise::{GRAPH, WEIGHTS}` pins the graph and external tensor data from [Heliosoph/scunet-onnx](https://huggingface.co/Heliosoph/scunet-onnx/tree/6d11417ee2fbcc73783c502a238ac115097754fe), revision `6d11417ee2fbcc73783c502a238ac115097754fe`. The export identifies the upstream [SCUNet](https://github.com/cszn/SCUNet) color real PSNR checkpoint and Apache 2.0 license. The app includes that license and attribution under Model information. Photos are not uploaded; weights are not stored in this repository.

| Artifact | Bytes | SHA-256 |
| --- | ---: | --- |
| `scunet_color_real_psnr.onnx` | 3,798,678 | `231be201ab413dbc999d7951caa9844846b93a12a40a41e037d6b5888ed4e88c` |
| `scunet_color_real_psnr.onnx.data` | 73,138,176 | `98825ea1210b641c71e5f052f582c70c49fd44b35387ebe2c034268c17df3feb` |

The model receives 512 × 512 sRGB tiles and returns cleaned RGB, rather than a noise residual. `crates/rpe-core/src/denoise_color.rs` converts camera RGB and fixed as-shot white balance into that space, then applies the model's change back in camera space while retaining the original out-of-range signal. Tiles overlap by 64 pixels and feather their edges. Exposure, Amount, zoom, and pan do not alter this model input.

The Develop render worker first delivers ordinary rendering with manual noise reduction. A separate AI worker reports preparation and completed tiles; after success, the latest develop settings blend a cached full-resolution result. `denoise_job.rs` owns the active-photo cache, model identity, cancellation, and failures. Source/model changes invalidate the cached result. Switching photos cancels obsolete work and rejects stale results. Cancellation is checked between tiles; an already-running native call must return before its worker stops. The model stays installed across photos, but denoised results stay only in memory, for the active photo and the few opened before it.

A shared permit allows one native AI job across the main and comparison preview workers. Catalog switches and successful restores preserve that permit, so a new worker waits for a canceled native call to finish before allocating another photo input. Each preview worker also retains its retiring job until completion. Tiled output uses compact 16-bit RGB and weights, and rejects images above 128 megapixels. These limits do not establish an acceptable peak-memory target; installed-app memory acceptance remains required.

Windows requests DirectML acceleration with the bundled FP16 graph, and falls back to the downloaded FP32 model when that graph is missing or damaged. On an 8 GB RTX 3070 Ti Laptop GPU, FP32 filled the card and spilled into system memory: a 2048 × 2048 crop took 98.6 seconds, against 17.9 seconds and a 5.0 GB device peak with FP16. The rendered crops differed by at most 3/255. macOS requests Core ML with fixed input dimensions. Session creation falls back to CPU if acceleration cannot initialize. A failure during inference is reported through ordinary-render fallback and Retry. The Windows MSI includes `DirectML.dll`; ONNX Runtime is statically linked in both builds. The macOS bundle still requires native packaged verification. Provider selection does not prove every operator executes on the GPU.

See [AI-DENOISE-EVALUATION.md](AI-DENOISE-EVALUATION.md) for reproducible Windows measurements and remaining acceptance work. Diagnostic tests can override the model directory with `RPE_DENOISE_MODELS_DIR`; ordinary app use needs no environment variable or conversion script. The old FDnCNN helpers remain diagnostic code and are not the M2 application backend.

## Performance work after M2

### Baseline and purpose

The isolated investigation in merged [PR #479](https://github.com/asheptunov/spiteroom/pull/479) measured two 8640 × 5760 Sony A1 II RAWs on Windows with an RTX 3080 12 GiB. Median full-photo processing took 111.6/111.9 seconds with the current SCUNet FP32 model and 83.8/84.1 seconds with experimental FP16. Each condition had three trials. The older 245–278 second measurements are historical and unsuitable as the control for that comparison. See [AI-DENOISE-EVALUATION.md](AI-DENOISE-EVALUATION.md) for exact inputs, hardware, timings, image differences, memory, and limitations.

The photographer considers roughly 84 seconds unacceptable and reports Lightroom denoising similarly sized photos on this machine in under 15 seconds. That Lightroom timing is user-reported, not a controlled measurement in this repository. Use **under 15 seconds to completed full-resolution AI display on this RTX 3080** as the provisional working target for the next investigation. Measure from enabling positive-Amount Denoise on an already opened photo with its model installed, including preparation, inference, assembly, final rendering, and texture upload. Record first-use model/runtime initialization separately and include it in a separately reported cold run; downloads are excluded. Diagnostic processing time alone cannot establish this GUI target. Final release limits still require owner agreement after evidence.

This historical DirectML result did not select FP16 for shipment by itself. The later TensorRT and pipeline experiments below provide the selected M3 direction. Preserve M2 image quality, fallback, cancellation, progress, offline downloads, and cache behavior.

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

The earlier RawNIND prototype recommendation is superseded by photographer review. Across ISO 100, 125, 500, 1000, 5000, and 6400, the photographer preferred SCUNet and found its FP16 and FP32 versions visually indistinguishable. NAFNet was softer, with feather moiré and square artifacts in its FP16 spiderweb render. RawNIND repeatedly showed compression-like texture and colored edge artifacts. The photographer subsequently reviewed TensorRT SCUNet on all six photos and found any differences imperceptible, accepting this candidate's visual quality.

The accepted comparison set is identified below. The local gallery retains the Amount 50/100 outputs; these private photographs are not committed to the repository.

| RAW identifier | ISO | Subject |
| --- | ---: | --- |
| DSC04003 | 100 | Additional low-ISO reference |
| DSC00121 | 125 | Dove feathers |
| DSC05473 | 500 | Starling feathers |
| DSC04386 | 1000 | Ibis |
| DSC08132 | 5000 | Robin |
| DSC05121 | 6400 | Heron and spiderweb |

The retained-session TensorRT quality harness processed all six complete images in 9.68–10.74 seconds, with finite output from all 1,560 tiles. Its first tile remained bit-identical after the six-photo sequence. At Amount 100, full-image differences from DirectML FP32 reached 3/255 for five photos; the ISO 6400 image had nine pixels above 3/255, with a maximum of 14/255. These sparse differences were included in the accepted visual comparison, rather than silently excluded. [Retained numerical quality evidence](benchmarks/ai-denoise-tensorrt-quality-2026-10-21.json) records input/output hashes, per-image measurements, and the session-reuse check; private photos remain in the local gallery.

A native-inference prototype retaining the original engine's color math and integer tile blending reduced three-trial medians from 18.62 to 11.88 seconds on the ISO 5000 robin and 18.66 to 12.50 seconds on the ISO 125 dove. Every optimized 16-bit AI plate was bit-identical to the unchanged-engine result. The prototype cached source color calculations and used six CPU conversion workers, but added about 1.11 GiB of full-image cache. Session creation cost another 7.66 and 7.30 seconds. RAW loading, final develop rendering, and GUI texture upload were excluded. The production implementation must bound the cache and measure the actual installed application; these figures do not satisfy the full-display target.

### M3 — Finish a full-resolution denoise sooner

**Outcome:** The photographer enables Denoise through Develop and gets an accepted full-resolution result sooner on named supported hardware while retaining ordinary editing during processing. Necessary profiling and benchmark tools belong to this delivery; they are not separate user milestones.

**Prerequisites and status:** M2 is merged. The owner selected SCUNet FP16 TensorRT RTX, accepted its six-image visual comparison, and explicitly authorized implementation. Completing this investigation does not complete M3. Under 15 seconds from the request to completed AI display on the named RTX 3080 remains the provisional goal, not a release guarantee. Record first-use initialization and retained-session runs separately so startup cost is not hidden.

**User test:** Install the candidate on the selected Windows and macOS hardware, open the named A1 II RAWs, enable Denoise, and compare completion time against the packaged M2 baseline. Pan, zoom, edit exposure, cancel/retry, and change Amount after completion. Verify visibly useful quality with no new seams or color/detail damage and no loss of M2 recovery behavior.

**Implementation constraints:** Use a native worker isolated from the editor for the newer TensorRT runtime; the Python diagnostic bridge is not a production dependency. Retain a healthy session across photos without retaining another photo's pixels. Bound prepared color data to at most 128 MiB, including very wide images; do not adopt the full-image prototype cache. Preserve tile order, integer blending, clipping/highlight behavior, real completed-tile progress, and the shared one-job permit. Canceled or failed worker sessions must be discarded, stale jobs must never install a plate, and native crashes must leave the editor's ordinary full-resolution view available. Use verified, pinned artifacts and disclose download size and applicable runtime notices. Do not adopt the compiled-context path that crashed during investigation.

**Acceptance:** Repeat three isolated trials against the packaged M2 baseline, reporting ordinary-display time, total AI-display time, cached Amount latency, cancellation latency, peak process/accelerator memory, and responsiveness. Exercise first-use download, offline restart, supported NVIDIA acceleration, unsupported hardware fallback, native-worker failure, cancellation/retry, and photo/catalog switching. Confirm GUI and CLI share model and color contracts. Production color-cache tests must preserve exact reference pixels and the 128 MiB cap; actual whole-application peak memory and final responsiveness ceilings require measured owner acceptance. The under-15-second goal includes startup and final GUI upload; a faster warm result alone does not complete M3. macOS retains its existing backend and requires regression/package verification; it inherits no Windows speed claim.

### Deferred proposal — See denoised zoom detail before the full photo finishes

Processing the visible region first could improve perceived wait time without reducing total full-photo work. This is an optional later user experience, not an approved M3 requirement. Before implementation, agree how partial-result status, panning to an unprocessed area, Amount changes, exports, and cancellation behave. A partial result must never be represented as a completed full-photo result. Persistent denoised-photo caching also remains deferred.

### Open decisions

| Decision | Consequence | Resolution |
| --- | --- | --- |
| Final packaged performance and memory acceptance | Defines whether the integrated optimization is practically useful | Implementation is authorized. Measure the provisional under-15-second total-display goal, startup, whole-app peak memory and responsiveness before claiming M3 acceptance; the prepared-color cache has a 128 MiB implementation limit |
| Backend/model selection | Determines quality and hardware coverage | Resolved: the owner accepted SCUNet FP16 TensorRT RTX quality on all six photos. NAFNet and RawNIND are not selected; other hardware keeps M2 fallback |
| Visible-region-first processing | Changes the meaning and display of partial progress | Optional later scope; requires a separate user-experience decision and does not block benchmarking |

## Verification and tracking

Follow [TESTING.md](TESTING.md), render parity requirements, and [AGENTS.md](../AGENTS.md). Implementation PRs follow the merge gate in [ci-status.md](ci-status.md). Inject configuration or use child-process environments in tests; never mutate process-global environment variables.

Keep implementation, automated verification, and human acceptance distinct in the status table. Link implementation PRs, model provenance, benchmark records, and human comparison results as they become available. See AI-DENOISE-EVALUATION.md for measured Windows results and the outstanding macOS and human acceptance work.

### Verify the current workflow on Windows and macOS

Use a disposable catalog with four distinct 50 MP RAW copies. Record the build, OS, hardware, actual backend and any warnings. Repeat the interaction checks in both interfaces. Keep photos and performance traces private.

1. Start Denoise on A. Once tiles are processing, open B. Let A finish, then return to A. Confirm that B never showed A's result and A required just one model run. Repeat with a fresh photo and cancel from the other photo. Verify that retry completes. Check that an idle model unloads after two minutes.
2. Queue all four in Library and submit an overlapping selection. Adjust Amount on one completed photo. Export all four. Check the current photo and progress, confirm that each uncached input runs once and verify that export adds no runs. Repeat after an offline restart with the same catalog and compare the exported JPEG hashes.
3. In a separate test with one version of A, turn AI off and back on. Confirm that storage moves between the usage totals after refresh while the result path and modification time stay unchanged. Use a nonzero unused limit with ample free space.
4. For the release comparison, measure ordinary display, first AI feedback and final full-resolution texture upload separately. A completed tile count or an Applied status can precede the final upload. Separate first initialization from reuse in the same process.

For an independent model-run count, use a separate test account. Copy the bundled `scunet_color_real_psnr.onnx` and `scunet_color_real_psnr.onnx.data` from beside the installed Windows executable or from the Mac app’s `Contents/Resources` into the test account’s empty models folder (`%LOCALAPPDATA%/Spiteroom/models` on Windows or `~/Library/Application Support/Spiteroom/models` on macOS). Leave the unused storage limit at 20 GiB.

Build with `cargo build -p rpe-gui --features stress-harness`. Run the resulting executable from the Cargo target directory with `--measure-denoise-selection A.ARW B.ARW C.ARW D.ARW`, substituting absolute paths to the four copies. Set `RPE_MEASURE_CATALOG` to the absolute path of a fresh, saved test catalog. Leave `RPE_MEASURE_REOPEN` unset on the first run. Repeat in a new process with `RPE_MEASURE_REOPEN=1` and the same inputs. Expect four runs after both queue and export on the first invocation, zero at both checkpoints on the second, and matching hashes. The harness writes temporary exports and does not exercise the installed UI.

Record physical Mac evidence in [#681](https://github.com/asheptunov/spiteroom/issues/681) and [#721](https://github.com/asheptunov/spiteroom/issues/721). The owner records packaged performance and responsiveness acceptance in [#481](https://github.com/asheptunov/spiteroom/issues/481) and confirms the real-set workflow in [#705](https://github.com/asheptunov/spiteroom/issues/705).

## M3 implementation details (verification in progress)

Tracked in [issue #481](https://github.com/asheptunov/spiteroom/issues/481).

The Windows MSI packages `scunet-fp16.onnx`, generated by `scripts/prepare_denoise_bundle.py` from the pinned M2 graph and weights. The build verifies SHA-256 `6ab5f92c932e1a7d8eed0a713fa3d5e6fa9145c6c51dd21d3f2d5e75e0d00161` for its 40,307,256-byte output. Python and conversion tools run at build time only; installed application inference is native.

The installer includes the base SCUNet graph and weights. Eligible Windows users can opt into a separate NVIDIA runtime download during setup or later in Develop. Declining leaves the existing denoiser available. Runtime files are installed under the shared models directory in `rtx-0.4.2`. `crates/rpe-ai/src/rtx_store.rs` pins archive and DLL sizes, SHA-256 hashes, and official download sources. The installer extracts only allowlisted files and vendor notices; the worker verifies every runtime DLL and graph before loading them. The selected stack is ONNX Runtime 1.31.0 and NVIDIA TensorRT RTX EP 0.4.2 with TensorRT RTX 1.6.

The application launches its own executable with private worker arguments before normal GUI or CLI startup. A readiness handshake precedes fixed-size, little-endian float32 RGB tile exchanges over anonymous pipes. The child contains the newer runtime and any native crash. Startup failure tries the existing backend. Inference failure discards the session, reports ordinary-render fallback, and disables TensorRT for that model identity until its files change; Retry uses the existing backend. Cancellation polls every 50 ms and kills a blocked child. The parent rejects malformed or nonfinite output and never installs a partial plate.

The shared GUI job gate retains a healthy session across photos. Its identity includes model, runtime, and bundled-graph file metadata. Photo changes switch preview subscriptions while the catalog queue retains the job. Model file changes and explicit downloads invalidate the session. Cancellation discards an interrupted worker without marking the runtime permanently failed. The session is unloaded after two minutes without a job (#572), because a loaded model holds several gigabytes. Completed AI photo pixels belong to one source file, frame and lens correction. Each preview worker keeps those of recently opened photos, up to 640 MiB, so returning to a photo doesn't run the model again. The bounded tile loop prepares at most 128 MiB of color values, uses up to six conversion threads, and preserves original tile order and integer blending. macOS retains Core ML/CPU execution and uses the same bounded color loop; it receives the base model without the TensorRT runtime or FP16 graph.

On Windows only one process at a time has an accelerated model loaded (#624). A SCUNet DirectML session used up to 6.6 GB on an 8 GB laptop card, and two at once locked up its NVIDIA driver for minutes. Limiting only the calculations was not enough: with both models still loaded, both processes hung while closing. `denoise_turn` therefore ties the turn to the life of the model. A second process waits, and canceling ends the wait. An idle session is dropped within about a quarter of a second of a request, so its next photo pays the load time again. Windows frees the turn of a process that dies. CPU sessions take no turn. macOS does not take turns, and two sessions there are untested.

Implementation and automated checks do not constitute completed M3 release acceptance. Packaged Windows display timing, whole-application memory, responsiveness, and macOS package/regression evidence remain separate checks. Andriy must explicitly accept the measured results before M3 is marked complete.

### Production tile-loop measurement, 2026-10-22

The bounded implementation used the accepted graph through the actual isolated native worker. On the same RTX 3080 machine, three full-resolution 8640 x 5760 trials per condition gave a 10.24-second median for both the ISO 5000 robin and ISO 125 dove, versus 17.44 and 17.20 seconds for the original tile loop using that same worker. Every optimized AI-plate pixel matched the reference in all six optimized trials. The cache was capped at 128 MiB. See [all trial values and method limitations](benchmarks/ai-denoise-native-2026-10-22.json).

One cold session initialization sample per photo took 15.07 and 14.98 seconds, separately from processing; RAW decode plus working-image preparation took about 0.32 seconds each. These are native release-benchmark measurements, excluding final develop rendering and GUI upload. They do not establish the under-15-second full-display target, whole-application peak memory, or macOS performance. Session reuse avoids initializing a new worker for each successfully processed photo; canceling or failing a worker requires initialization again.

### Packaging and failure verification

A local Windows MSI was built with WiX 7.0.0 and extracted without installation. Its payload contained the release GUI executable, DirectML DLL, and the exact accepted FP16 graph. The extracted GUI executable successfully ran the private native worker against the verified installed runtime and returned one complete finite tile. This checks installer contents and the native entry point; it does not establish installed-GUI timing or macOS packaging.

The automated process harness checks independent inputs through a retained pipe connection, malformed startup/output, native exit, cancellation during startup and inference, and recovery with a new worker. Startup/inference cancellation must finish within three seconds in those tests. With the optional verified runtime installed beside the test configuration, it also runs the actual TensorRT worker and confirms that returning to the original input after a different tile gives identical output. Normal fixture-free tests need no NVIDIA runtime; native hardware evidence is reported separately.
