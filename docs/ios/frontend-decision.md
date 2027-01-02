# iPad frontend decision

**Status** Selected for phase 2 of #357 after physical testing in #360.

**Scope** Spiteroom on iPad under #357, 2027-01-01.

## Recommendation

Build Library and Develop in egui over Metal using the new desktop UI
as the only design reference. Adapt its lenses, glass surfaces, typography
and photo canvas to tablet sizes and input. Exclude the Classic shell,
Classic controls and style switching. The likely release window is 1.0 or
later, with no fixed release commitment. Keep UIKit responsible for scenes, document access and native
system interactions. The physical test establishes that this combination can
run the shared Rust engine on an M4. Validate trackpad gestures, text input,
accessibility and resizing as the new UI reaches each feature.

The alternative is a SwiftUI shell over a wider C interface. It provides
native controls but requires mapping catalog queries, edit history, preview
delivery and cancellation across that interface. Revisit the choice if
gesture arbitration, Pencil fidelity, VoiceOver, focus or window lifecycle
would require a maintained fork of the windowing stack. Neither option by
itself reduces the CPU cost of the shared RAW pipeline.

## Physical evidence

The [prototype](../../ios/spike/README.md) ran on an 11-inch M4 iPad Pro,
iPadOS 27.2.1, with an Apple M4 GPU reported by Metal. Xcode 27.3 launched
a Debug shell linked to an optimized Rust archive. The input was the private
Sony ILCE-1M2 fixture `DSC00121.ARW`. The CPU developed a 2160 × 1440
preview. Metal displayed it through egui. The worker retained the prepared
working image and coalesced queued edits during scrubbing.

| Measurement | V2 defaults, first successful device run |
| --- | ---: |
| Worker start through RAW decode and first CPU render | 1,863.51 ms |
| Worker start through first texture enqueue | 1,866.19 ms |
| Median edit request through texture enqueue | 45.81 ms |
| Slowest of eight automated edits | 59.84 ms |
| Process peak footprint through the sequence | 679.9 MiB |

### Interaction findings on the first build

The photographer found touch and Pencil zoom and pan smooth. Magic Keyboard
trackpad pinch and two-finger pan both failed. At every zoom level the
first build enlarged the same fit texture. That prevented focus checks.
Slider scrubbing felt noticeably choppier than desktop. Scroll behavior,
fine adjustment precision and help discovery without hover still need
testing in a complete lens.

The device log captured 84 manual preview updates over request IDs 9–327.
Median request-to-texture time was 76.66 ms and p95 was 110.27 ms.
These statistics describe updates accepted by the UI. Pending
requests can be replaced during a drag. The first build reported all manual
input under the same label, so these numbers combine input methods.

Keep transforms responsive during gestures, then resolve the visible area
from the original at source detail. At 1:1, one
source pixel maps to one physical display pixel. Reject late results from
previous edits or viewports. While a slider moves, prioritize feedback.
After release, restore the ordinary V2 rendering for the final edit and
refresh any visible high-resolution region.

The automated measurements cover one process launch with eight sequential exposure
and contrast edits ending at neutral. The cold timer excludes UIKit and GPU
initialization. Texture enqueue includes the UI handoff and excludes GPU
presentation and display scanout. The peak comes from the kernel's process
footprint high-water mark. One photo gives no bound on larger inputs,
multitasking, caching, export or the memory available before termination.

The 3.11 MP preview slightly exceeds the 3 MP sizing point proposed in #362.
Its measured footprint is about 168 MiB above the provisional 512 MiB goal.
Prioritize #363 before shipping Develop. Measure on-device headroom and
repeat with a warm library, rapid switching and continuous edits. Preserve
existing saved-edit and export output. A cheaper demosaic and omitted
sharpening change the image and need separate quality evaluation.

## First new UI build on the same M4

The new UI uses a photo canvas, a collapsible Light panel and Fit and 1:1
controls. The panel sits beside the image in landscape and below it when
space is narrow. UIKit handles continuous scroll and indirect pinch events.
Direct touch and Pencil remain on the existing input path. The photographer confirmed smooth
slider control and working Magic Keyboard pinch. Trackpad pan on the first
build crossed the horizontal and vertical axes in landscape. The trackpad
fix below leaves the direct-touch gesture path independent.

The Interactive scheme requested 36 exposure changes, waited for the final
fit render, selected 1:1 and returned to neutral Fit. In a subsequent manual test, 175 interactive
updates reached texture enqueue at a median of 25.41 ms and a p95 of
41.11 ms. The earlier manual run measured 76.66 ms and 110.27 ms. The two
runs used different gestures, so this is an observational comparison.

| Device observation | Result |
| --- | ---: |
| Cold CPU decode and render | 2,150 ms |
| Interactive previews accepted | 32 of 36 |
| Median request through texture enqueue | 24.98 ms |
| P95 / slowest accepted update | 33.69 / 107.23 ms |
| Last input to settled fit, including 120 ms quiet interval | 184.37 ms |
| First 2080 × 1776 source region through texture enqueue | 884.36 ms |
| Process peak through the return to Fit | 761.5 MiB |

The slowest update was the first. The worker uses a 1080 × 720 working
image while scrubbing and returns to the 2160 × 1440 V2 fit image after
the last edit. The active source measures 8640 × 5760. This version
rendered 1024-pixel tiles into a single texture. A 6,291,456-pixel limit
and 4096-pixel side limit on the assembled result left the fit texture
visible until around 63% zoom on the test device. The host fixture test reproduced a
single native crop byte for byte across tile boundaries and verified that
a new edit discards obsolete detail. See the [test instructions](../../ios/spike/README.md).

Keep #363 open. The memory budget, the first slow scrub frame and the wait
for native detail all need further work. Measure repeat pans and background
pressure before adding thumbnail caches and export to this process.

## Display sampling and pan reuse

Use the drawable size of the photo canvas in physical pixels. Screen PPI
does not change the number of display pixels that the image must supply.
Reevaluate the target after zoom, window resize, rotation and panel changes.
With the test RAW at 40%, the displayed photo needs 3456 pixels across.
A 2160-pixel fit texture is undersampled. A twofold reduction gives 4320
pixels across the photo while allowing the renderer to work on just the
visible portion. At 1:1, request the original samples.

The desktop [zoom calculation](../../crates/rpe-gui/src/zoom.rs) uses the
integer part of the reciprocal display scale, with a minimum of one.
[Desktop pan reuse](../../crates/rpe-gui/src/develop_preview_pan.rs)
retains the last two compatible windows. A 128-pixel margin absorbs short
drags. When enough pixels overlap, the desktop worker copies matching pixels
and renders the uncovered strips. The [shared native head cache](../../crates/rpe-core/src/render/viewport/cache.rs)
retains the sensor guide across regions.

Use the shared viewport renderer and sensor guide on iPad. Retain aligned
textures so the UI can paint the overlapping part of a previous view while
new regions arrive. Prioritize visible work, then prepare nearby tiles.
Discard prior-edit textures when slider settings change. Keep the fit
texture as a fallback for areas that have no matching detail.

The iPad cache holds up to 48 textures of 512 × 512 RGBA pixels and
queues up to eight completed tiles for upload. If the requested level
cannot fit at the worst grid alignment, choose a coarser level. These
limits cover tile payloads only. The decoded RAW, guide and renderer
also contribute to the process footprint.

On the 11-inch M4, the interactive scheme at `a3910e53` filled 20
visible tiles at 40% zoom with 2× reduction. The first tile reached
the texture in 144 ms. All eight scripted pan frames retained at least
12 ready tiles and the destination reached complete coverage. At 1:1,
the first tile took 446 ms and all 15 visible tiles completed. These
first-tile times exclude the wait for the remaining tiles. The run
returned to neutral Fit and sampled a peak footprint of 753 MiB.
The slider produced 32 interactive textures from 36 requests with a
33.73 ms median and 123.58 ms maximum.

## Magic Keyboard orientation

In landscape right, the photographer saw up move the photo right, right
move it down, down move it left and left move it up. The recognizer
reported identical translations for the window and its attached view.
The measured view-to-fixed-screen transform mapped the horizontal basis
to (0, 1) and the vertical basis to (−1, 0), matching that quarter-turn.

Convert the endpoints of each incremental scroll vector from the display’s
fixed coordinate space into the Metal view, subtracting the transformed
origin. This applies (dy, −dx) in the measured orientation and accounts for
window offsets. The photographer confirmed this corrected the crossed axes.
For Magic Keyboard scrolling, reverse the resulting delta once at the Rust
input boundary. This matches the test Mac with Natural scrolling disabled
and the desktop app’s reverse-movement preference off. The prototype uses
a fixed mapping and does not sync desktop preferences. Keep the pointer
anchor, pinch, touch and Pencil unchanged.
The scripted pan exercises the viewport and cache. Verify the physical
directions separately with the pointer over the photo at 1:1.

## Memory and first detail

Move the integer sensor samples out of the decoder instead of duplicating
them. On the Mac, the median decode-only peak for the Sony RAW fell from
261.75 to 166.11 MiB across three fresh processes per revision. All
50,158,848 samples matched. The full application reaches its peak later.

Reuse matching Metal texture allocations for same-size updates. Keep
visible and prefetched tiles, then retain up to eight additional recent
tiles once visible coverage is complete. Returning to Fit keeps up to
eight recent tiles for quick reuse. A new edit still invalidates them.

At 1:1, the iPad asks the shared native cache to compute Color Levels
through the requested rows plus up to 512 sensor rows of lookahead.
If a later request passes that boundary and the full target fits the
48 MiB limit, build it once. The first such pan can cost more if it
outruns prefetch. On the Mac, the first five new tiles below the
cached region took 478 ms versus 251 ms with the original full target.
The next two groups took 255 and 234 ms versus 255 and 237 ms.
The desktop keeps its original full-target policy.

### M4 interactive benchmark

One baseline and two fresh runs of `b42bc280` on the same iPad and RAW
gave the following observations. Full coverage starts at the zoom request
or final pan step and ends when all requested visible tiles are ready.
First-tile time starts at worker submission and ends at texture enqueue.

| Measurement | Baseline | Run 1 | Run 2 |
| --- | ---: | ---: | ---: |
| First native tile (ms) | 447 | 381 | 375 |
| All 15 native tiles (ms) | 1225 | 1212 | 1159 |
| First 40% tile (ms) | 128 | 138 | 137 |
| All 20 tiles at 40% (ms) | 2565 | 2830 | 2650 |
| Full coverage after last 40% pan (ms) | 774 | 901 | 790 |
| Median slider update (ms) | 25.0 | 41.5 | 25.0 |
| Peak through return to Fit (MiB) | 717.8 | 714.4 | 747.5 |

All three retained at least 12 tiles across eight scripted pan frames.
Current footprint at native coverage was 665 and 690 MiB in the final
runs, compared with 707 MiB in a separate run with only the decoder
change and phase instrumentation. Overall peak varies and remains above
the 512 MiB goal. At 40%, each 512-pixel tile reconstructs 1024 sensor
pixels per side before reduction. Neither tested change to demosaic work
partitioning improved throughput, so that path remains unchanged.

### Bounded fit (#363)

The fit renderer now caps both its longest side (2160) and working pixel
count (3,110,400), limits demosaic scratch to four workers and filters Color
Levels in overlap-padded bands. Interaction keeps the 1080 × 720 proxy on a
single grid. The settled fit retains the existing V2 reconstruction and
sharpening. The native guide is reused across tiles and pans, then released
before a new fit edit. See [preview and export verification](../TESTING.md#bounded-whole-photo-previews)
for the engine allocation and pixel comparisons.

A fresh physical run of the permanent Debug app, linked with optimized Rust,
on the same 11-inch M4 (iPadOS 27.2.1) and Sony RAW used the issue-363
working build on base revision `0bb57592`, before the lifecycle integration.
The scripted benchmark measured the following kernel high-water marks:

| Phase | Peak physical footprint (MiB) |
| --- | ---: |
| Decode | 327.4 |
| Fit head | 427.3 |
| First fit CPU render | 498.3 |
| First texture | 510.0 |
| Scrub and settle | 546.7 |
| Intermediate zoom and pan | 563.3 |
| Native 1:1 coverage | 675.1 |
| Return to neutral Fit | 714.3 |

The cold render reached texture enqueue in 2,331 ms. The worker accepted
32 of 36 scrub frames, with a 16.67 ms median and 106.17 ms maximum. The
settled result arrived in 195.20 ms (including the 120 ms quiet interval).
All 20 intermediate and 15 native tiles completed. At least 12 tiles remained
ready across all eight pan steps. The run isolated fit-stage improvement;
physical footprint varies with allocator and GPU behavior. The scripted run
before native guide eviction peaked at 733.8 MiB through return to Fit.
The 512 MiB whole-app goal remains open in #977. The progressive native
cache now computes Color Levels in overlapping bands of 128 guide rows,
retaining the same target and pan cache behavior. The desktop native cache
retains its existing implementation. On the 50 MP Sony fixture,
the optimized Mac allocation benchmark for a 512-pixel native window at the
far edge measured 196.3 MiB above retained RAW before and 130.2 MiB after.
Native camera-head preparation peaked at 118.6 MiB above RAW in both runs.
Head preparation plus the tile render took 402 and 534 ms, respectively.
The two rendered tiles were byte-identical. The fixture guard caps native
working allocations at 160 MiB above RAW. The result excludes retained fit
heads, textures, and the GPU working set. Physical-device memory, warm
library, asset-switching, background-pressure and repeated-pan measurements
are still required.

## Integration findings

The iPad reported a limit of 15 inter-stage shader variables. The default
request for 16 caused eframe to log an error and exit cleanly before the
first frame. Keep adapter-aware configuration and route startup failures
to the platform log. The bridge attaches winit's UIKit window to the
connected window scene. Exercise backgrounding, scene recreation, resizing,
rotation and external keyboards before relying on this bridge in production.

## Consequences for the issue stack

| Issue | Phase 2 direction |
| --- | --- |
| #364 | Limit the C interface to native services, scoped access and lifecycle callbacks. Keep catalog and preview calls in Rust. |
| #365 | Supply a reproducible Rust build and Xcode target, automatic signing, scene integration, startup diagnostics and simulator and device launch tests. The throwaway project uses a staged archive. |
| #366 | Keep the native Files picker, coordinated reads, bookmark recovery and folder rebind tests. Support an external SSD in place before card ingest. Defer Spiteroom cloud sync. |
| #367 | Build the new UI’s virtualized grid with touch-sized controls. Test inertial scrolling, selection, flagging and keyboard focus on a large catalog. |
| #368 | Reuse the develop model and undo semantics. Test the new UI’s Light and Color lenses, sustained scrubbing, full-resolution inspection, cancellation and cross-platform edit parity against the same fixture. |
| #369 | Check gesture conflicts, precise Pencil input, Magic Keyboard trackpad gestures, touch pan and pinch, crop and brush interactions on physical hardware. |

Keep semantic commands from `rpe-gui/src/keymap.rs` available to Magic
Keyboard users. Separate the command definitions from desktop key matching.
Use existing slider descriptions for accessible labels and explicit help
that can be opened by touch. Avoid requiring pointer hover to discover a
control. Keep the permanent app independent of the spike's private fixture
and signing overrides.
