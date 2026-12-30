# New UI design reference

**Whenever one image is on screen, the full editor is available.** A photographer reviewing a shoot can lift the shadows, decide to keep the frame, advance, and come back to exactly that edit. The same interaction should feel natural on an illustration or a composite.

This is the reference for the redesign, agreed 16 December 2026. **1.0 (V1)** means the existing application and its continuing maintenance. **2.0 (V2)** means the new workspace. These are generation names. The [workspace manifest](../../Cargo.toml) still determines shipped versions. The initial V1 inventory reflects commit `1d9cb54` (package 0.5.0).

Use the [parity spreadsheet](parity.xlsx) to track carryover. Use this document to decide how a capability should feel in V2. Keep the [architecture](../architecture.md), [render pipeline](../render-pipeline.md) and [catalog compatibility rules](../../docs/CATALOG-COMPAT.md) authoritative for existing data and rendering contracts.

## The workspace

Think of a print on a gallery wall. Give the work a quiet, neutral matte on all four sides. Keep the image centered at fit, with enough space to place each lens halfway between the work and its corresponding window edge. Give controls breathing room on both sides. Use the same composition for comparison, Library and Collections, with a slightly narrower matte around grids. Scroll the content inside the matte. Opening a panel should preserve the framing and zoom. At every zoom level the photo moves over and centers on the room that the panels leave. Zooming in stays centered there until the photo reaches the nearer edge of the window, then follows the pointer. The photo holds still during a press and follows a panel edge exactly while it is dragged. In a window of the default size, one side panel leaves a landscape photo at its full size (#691). In the grids only a pinned panel moves the photos, so a quick look never rearranges them.

```text
  ‹  Quiet water                  Analyze
     436 images                      ◇

                ┌─────────────────────────────┐
                │                             │
  Navigate  ◇   │       image or grid         │   ◇  Modify
                │                             │
                └─────────────────────────────┘

                                     ◇
                                  Evaluate
```

**Back and the title are the persistent exception.** Place a quiet back arrow beside the current title at top left. Use the filename for a single photo, the collection name inside a collection and the view name at the root. Secondary text can show position or count. Offer Back whenever there is a destination, even after the lenses disappear. Restore the actual path, scroll anchor, filters, selection and focus. From Collections → Quiet water → photo, two presses return to Quiet water and then Collections. From a filtered Library, one press returns to those results. Advancing through a cull should not require backing through every frame. Keep history separate from edit undo. Route future mouse and keyboard navigation through semantic actions.

### Four lenses with stable purposes

A lens is a small glass control that expands into a working surface. Preserve the purpose of each position as its contents change. The following map sets the defaults. The precise collection property controls and optional remapping remain open.

| Context | Left · navigate | Top · analyze | Right · modify | Bottom · evaluate |
|---|---|---|---|---|
| Library or collection grid | Browse Library, Collections, Imports and Folders | Undo, Filter, Redo | Properties, tags and Compare | Review, Import and Delete |
| Collections overview | Same Browse menu | Filter the overview | Collection management | Review an eligible selection |
| One image | Masks, Info with ratings, Versions | Undo, Scopes, Redo | Crop & Geometry, Adjust, Detail | Previous, Photos, Next |
| One image in a cull | Same lenses, with rating and auto-advance in Info | Same history and scopes | Same editing controls | Step through the queue in Photos |
| Masking | Select and order masks | Same history and scopes | Adjust and Detail target the selected mask. Clicking Crop leaves masking and starts a whole-image crop directly | Same navigation and ratings |
| Two images | Navigate the pair | Comparison layout | Edit the selected image | Choose A or B |

In the photo workspace, the left arc selects the editing target. The right arc changes it. Keep Info and Adjust centered on opposite sides. Adjust groups Light and Color. The upper and lower arcs pair horizontal actions around Scopes and Photos. Photos is a strip across the bottom, so its previews can grow without covering the sides. It stays low: no title, one line under each photo, and its buttons at the right end. Info shows ratings, what the camera recorded and, for a photo with a location, a pin on a bundled map. The map never uses the network. Only **Open in OpenStreetMap** sends the location anywhere (#690). Hover previews a panel. Clicking a side lens keeps it open alongside the opposite strip where space permits. Switching between siblings replaces the previous panel on that side. A side panel takes the place of its lens at the window edge, as the top and bottom panels do, and its neighbors keep to their own side of it: those above it move to its top end, those below it to its bottom end, and two at one end stand in a row. In the same way, Add and Delete stack to the right of Review & compare. When the window is too short for that, they stand beside the panel.

By default, space centers 67 logical points apart and bend each outer lens four points toward the print. Grow the nearest lens by up to 23% with a soft falloff and slight attraction. Adjust button size, arc depth and magnetic growth in Interface settings. Measure from a fixed hit target so the control never chases the pointer. Reduced motion retains lighting and stationary controls.

Keep Settings off these four anchors. Its eventual home, possibly a platform menu or status bar, is undecided. Essential actions must remain available while a more permanent home is being designed.

### Reveal and dismissal

1. **At rest** the unpinned controls fade away. Leave the title and Back available. A pinned panel, active gesture, focused field or keyboard interaction takes precedence over idle hiding.
2. **On movement** a small deliberate motion reveals the lenses. Filter pointer jitter. Crossing the image should be safe. Let users take in the whole composition without opening a panel.
3. **On approach** use the chosen soft falloff. A distant lens is a faint outline. Moving closer changes highlight angle, strength and shadow direction smoothly. The pointer lights the material. Avoid a bright patch over the image or matte.
4. **On intent** hover briefly, click, tap or focus and activate to expand a lens. Open from its exact location, reverse toward it on dismissal, and allow the transition to reverse mid-flight. Keep a continuous travel path between anchor and content.
5. **On departure** dismiss a temporary panel after a short grace period. Cancel the pending close on re-entry. Apply this to the whole surface, including empty space, drop-downs and Filter. Never depend on entering a particular thumbnail. Escape or an outside tap dismisses the topmost transient surface and restores focus.

Use one material and motion system for lenses, toolbars, buttons, menus and panels. A restrained edge glint and a soft shadow establish depth. Use readable fills over very dark, bright and busy images. Animate openings, closings and changes of geometry. Keep feedback immediate even when a transition is unfinished. Tune durations on hardware. The prototypes established the behavior, not exact timings.

**Input and accessibility.** Every action must work without hover. On touch, tapping the matte can reveal controls and tapping a lens opens it. Preserve canvas gestures for the current tool. Pencil hover is optional. Provide generous hit areas, visible keyboard focus, accessible names, predictable traversal, numeric entry and text or shape cues alongside color. Support reduced motion and reduced transparency. At narrow widths move controls below the work or use a scrollable surface so the subject and active value remain visible. Verify with keyboard alone, Narrator, VoiceOver and direct touch.

**Keyboard position and selection.** In the Gallery, the Photos lens, Collections and Import, moving the cursor never changes the selection. This differs from Lightroom, Windows Explorer and Finder on purpose (#617). One soft outline marks the keyboard position (the cursor). It is see-through, catches the pointer's light like a lens edge and keeps at least 3:1 contrast. A fill marks selected photos. The cursor is also the focused tile, so a tile never gets the general focus ring as well. Cmd replaces Ctrl on macOS.

| Keys | Result |
| --- | --- |
| Arrows, Home, End, Page Up, Page Down, alone or with Ctrl | Move the cursor only |
| Shift + those, Shift + click or drag | Select from where the cursor was, replacing the selection |
| Ctrl + Shift + those, or with a click or drag | Add or remove another run of photos and keep the rest |
| Space, Ctrl + Space, Ctrl + click | Add or remove one photo |
| Click | Select that photo alone |
| Enter | Open the cursor photo and keep the selection |
| Escape | Clear the selection and keep the cursor |
| Ctrl + A | Select everything and keep the cursor |

A run adds photos when it starts on an unselected one and removes them when it starts on a selected one. Straight after Space, Ctrl + click or a drag, it repeats what that did.

Ratings, flags, labels, tags, Delete and Export act on the selection, or on the cursor photo when nothing is selected. An open photo that is not selected is always acted on alone. When the open photo is the only one selected, stepping to another selects that one instead. Rating, flag and label keys work with a button or lens focused, and not while typing or with a menu open. With a photo open, Left and Right always step it. Space zooms until you Tab into the Photos lens or use another of these keys there. In the Photos lens a thin outline marks the open photo when it is neither selected nor at the cursor, and only Enter, a click or Left and Right change which photo is open.

In Collections, selecting a card selects every photo in it, and a card is filled when all its photos are selected. Enter or a double-click opens the collection with nothing selected and the cursor on its first photo. Back returns to its card. Rating keys act on selected photos only, never on the card at the cursor.

In Import, the same keys highlight photos, and only checks decide what is imported. Enter works like a click on the checkbox at the cursor: it checks or unchecks that photo, or the whole highlighted group when the photo is in it. The cursor passes over photos that are already in the catalog. There is no rating.

## Behavior by task

### Browse, compare and cull

- Keep both grids continuous. Virtualize visible rows, cache thumbnails within a memory budget and preserve a stable anchor as items load. Test thousands of assets, empty filters and missing files. Collections can group by date, rating or a user-defined album. Opening one scopes Library to its contents.
- The top funnel opens advanced filters in the same position and material as Scopes. Combine criteria, expose active filtering when closed and offer a clear way back to all results. Preserve V1 grouping, sort and filter options.
- Offer Compare from the right lens. Select two images in the grid, identify A and B, then choose side by side, a draggable sweep or an A/B flip through the layout lens. Keep the active image clear. Separately preserve the V1 original-versus-edited Single, Wipe and Split views for one asset.
- Culling adds a review queue to the ordinary editor. Keep the bottom ratings strip available over the photo independently of the left filmstrip. Pick, reject, clear, star, step, undo a decision and toggle auto-advance without losing edits. Use a stable queue so changing a rating under an active filter cannot skip the next frame. Finishing the queue can leave the current image open. Back returns to its source.
- Treat decode level and preview refinement as internal details. Allow editing as soon as a frame opens. Preserve edits per asset and version. Prevent late loads from moving an adjustment, overlay or histogram onto the wrong image.

### Edit and measure

Use a scrollable section selector in Edit. Begin with Light, Color and Detail and preserve access to profiles, grading, effects, geometry, masks and versions. Keep groups coherent as the list grows. A long flat row of fixed buttons will crowd the work.

During a drag, fade the surrounding panel and float the active slider with its live number and units. Keep the control under the pointer, preserve fine adjustment, numeric entry and reset, then restore the panel in place. One settled gesture produces one history entry.

Give scopes their own compact top-center lens. Let the user keep a histogram or waveform visible while moving between Light and Color. Preserve RGB and luma histogram views. A waveform is a V2 design goal. Simultaneous layouts remain open. Scope updates must correspond to the preview being displayed.

### Crop and rotate

Use a **fixed measuring grid** on the ordinary neutral matte. Propagate it outward quickly on entry. Light only the lines under the pointer with a faint glint. Keep the grid stationary as the image turns. The fixed geometry is the reference.

Drag inside the crop to move the image beneath the boundary. Use handles to resize, distinct cursors for different zones and a glass toolbar for ratio, straighten, rotation, reset, cancel and apply. Keep excluded edges visible and dim during rotation. On apply, fade the excluded area and settle the retained image into its new fit. On cancel, return to the previous framing. Respect reduced motion and preserve per-gesture undo, redo and cancellation history.

### Masking and future layers

The left lens answers “What am I editing?” In masking it becomes the ordered mask list. The right lens names the target and exposes all supported local adjustments, including detail and grading. Make the distinction between local and global edits unmistakable. Changing tools must never silently retarget a gesture.

Continue gradient guides faintly into the matte, like an overlay above the print. After the pointer leaves the image, fade idle guides to reveal the actual result. Restore them on return. Keep them present while drawing, dragging or focusing a control. A hidden guide never disables a mask. Preserve compound masks, brush refinement, range constraints, AI selections, ordering and before/after inspection.

### Directions to preserve for later

- **Customization.** Allow users to assemble Essentials from controls across sections. An optional preset can seed photography, illustration or hybrid workflows. Avoid duplicating Light by default. Onboarding, section placement and the preset editor need further design.
- **Artwork.** Keep the workspace usable for arbitrary images. The mask list suggests a future layer model. Painting, vector tools and creating a blank canvas require separate product decisions.
- **Platform details.** Resolve the Settings entry, history bindings, Pencil input, touch dismissal and multiwindow behavior on actual devices. Keep these open questions separate from V1 carryover.

## Engineering direction and evidence

Retain the Rust engine and catalog. Start with egui and eframe on desktop and a wgpu photo surface with custom glass and compositing. On Windows, prefer Direct3D 12 and keep Vulkan as a fallback. The lab results below favored Vulkan, but in the full app its driver kept taking GPU memory until it held 1.8 GB after eight hours, while Direct3D 12 stayed flat and drew frames as fast ([#529](https://github.com/asheptunov/spiteroom/issues/529)). Target Metal on Apple hardware. Keep a Glow recovery option, particularly for the existing [WSLg workaround](../../crates/rpe-gui/src/platform.rs). Select adapters with power use in mind. Qt Quick, Flutter and Slint were considered architecturally. The lab measured native backends and the browser study.

### What the lab measured

Windows laptop, Core i9-12900H, Intel Iris Xe and RTX 3070 Ti Laptop, 240 Hz, 2304 × 1296 physical window. Native scene tests used egui/eframe 0.34.3 and wgpu 29.0.3. Each cell below is the median of three runs’ 95th-percentile UI callback intervals, in milliseconds, after 45 warmup frames and 225 measured intervals per run. Lower is better.

| Workload | Iris Glow | Iris DX12 | Iris Vulkan | RTX DX12 | RTX Vulkan |
|---|---:|---:|---:|---:|---:|
| Moving panel, lenses and scope | 4.65 | 8.52 | 7.66 | 5.13 | 5.07 |
| 48 cached thumbnails | 4.74 | 8.46 | 6.95 | 4.70 | 4.66 |
| Fresh 1600 × 900 upload | 8.53 | 8.44 | 6.32 | 6.08 | 5.13 |
| Approximate GPU tone and regional blur | — | 8.30 | 5.25 | 8.34 | 4.74 |

Glow performed well on simple scenes. Vulkan offered consistent results across both adapters and a path to programmable effects. The tests used cached or repeated pixels and approximate effects. Callback intervals include scheduling and presentation pacing. They cannot establish actual display latency, shader color accuracy or sustained performance of the complete app. Some runs exceeded the 120 Hz budget.

**Scheduling had the largest practical effect.** With cached demosaic results from Canon S2 IS, Canon R6 and Fuji X-T1 fixtures, the CPU exposure and shadows pass including histogram took 4.38–5.50 ms at p95 with an 800-pixel cap and 10.80–18.49 ms with a 1600-pixel cap. These are caps, not exact dimensions. Single decode samples took 31–79 ms.

A separate four-second Canon R6 drag simulation on Iris Xe with Vulkan targeted 120 inputs per second. The figures are medians of three runs. Updates count images accepted by the UI, including refinements, before screen presentation.

| Policy during motion | Image updates/s | UI interval p95 | Accepted image age p95 |
|---|---:|---:|---:|
| Attempt full refinement after each proxy | 62.75 | 10.32 ms | 12.77 ms |
| Cancel superseded proxies and defer refinement | 117.00 | 7.38 ms | 8.69 ms |
| Finish one proxy and keep the newest queued edit | 119.75 | 7.24 ms | 8.89 ms |

The [existing worker](../../crates/rpe-gui/src/develop_preview_worker.rs) already caches, coalesces and refines. During continuous input, finish a cheap proxy and keep only the newest pending edit. Within one gesture, allow monotonically newer completed previews. On release, refine the exact final state and reject stale results. Invalidate pending work immediately when the photo or version changes. Move conversion off the UI thread where practical and prefetch adjacent photos within a byte budget.

### Performance and platform goals

- Target p95 UI frame intervals below **16.67 ms** on baseline machines and **8.33 ms** on high-refresh hardware. Measure actual presentation, input latency, accepted image age, dropped updates, memory and idle power separately.
- Repaint on input, animation or new pixels. Stop continuous repaint at rest. Bound blur to affected regions, cache reusable work and fall back to simpler translucent or opaque fills under pressure. Protect input and image accuracy first.
- Keep CPU rendering and export authoritative until accelerated paths pass the [existing parity tests](../../docs/TESTING.md). Compare settled pixels after dragging, zooming and masking. Preserve the V1 catalog, originals, metadata, history and versions.
- A minimal Rust dependency check passed for Apple Silicon macOS and iOS with Metal, eframe and rpe-core. Linking, packaging, full app dependencies, lifecycle, Pencil and hardware performance remain unverified. Validate Windows and macOS first, then physical iPad. Include older integrated graphics, high DPI, large catalogs and sustained editing.

## Build order and parity

Keep V1 runnable for comparison. First build the neutral matte, Back and title, lens transitions and a real RAW preview. Connect one floating adjustment, independent scopes and ratings. Use this scenario as the first integration check.

1. Open a filtered collection and start reviewing photos.
2. Raise Shadows to +36, flag the frame and advance. Check the next photo retains its own value.
3. Return and verify +36, the rating and the scope. Finish reviewing and continue editing in place.
4. Use Back to restore the filtered grid at its previous position. Reopen and verify the persisted edit against V1.

Then expand Library and comparisons, crop and masking, remaining develop controls, history, export and application services. Address destructive actions, recovery and catalog compatibility before testing with irreplaceable data.

### Working with the [parity tracker](parity.xlsx)

Each row identifies a V1 capability, an initial verification scenario and a starting file under [crates/rpe-gui/src](../../crates/rpe-gui/src). Use the stable ID in issues and changes. The initial inventory is a source review. A Gap means V2 has yet to demonstrate the behavior, even if the engine already supports it. A browser prototype never closes a row.

| Status | Meaning | Open |
|---|---|---|
| Gap | No verified V2 implementation yet | Yes |
| In progress | Someone owns an active port | Yes |
| Partial | Some behavior works. Record the remaining difference | Yes |
| Blocked | Record the dependency and next action | Yes |
| Matched | The V1 outcome and relevant interactions pass | No |
| Improved | The V1 outcome passes and V2 adds a benefit. Record it and move on | No |

Record the owner, observed difference and evidence including build or commit, platform and test. Verify Windows and macOS separately where relevant. An improvement with a missing V1 behavior stays Partial. Reopen regressions. Split independent gaps into new rows with unused IDs and keep existing IDs stable. Add discoveries and V1 maintenance changes as they appear. Insert within the table and extend the summary and validation ranges if the inventory grows past 1,000 entries.

For parallel work, report changes by ID in the related issue or PR and have one integrator reconcile them in the latest workbook. Excel files cannot merge independent edits line by line. Aim for zero open carryover gaps. Track genuinely new V2 features separately so they cannot offset missing V1 capabilities.
