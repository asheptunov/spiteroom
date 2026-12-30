# New UI · December QA pass

Use the native app with `--v2`, a disposable catalog, two imports and a grid long enough to scroll. Keep [parity.xlsx](parity.xlsx) for 1.0 feature coverage. This checklist tracks the finer interactions across features.

**Implemented** means the interaction is wired in this pass. **Partial** records a known limit. The last column is a repeatable manual check, including checks that still need hardware testing.

| Area | State | What to try |
| --- | --- | --- |
| History | Implemented | Open a collection, then a photo. Use mouse Back and Forward and the glass arrows beside the title. Check the selection, scroll position and edits. Branch to another picture and check forward history clears. |
| Context motion | Implemented | Watch the selected tile expand into the next view and return on Back. Check the destination when the source tile has scrolled away. |
| Display scaling | Implemented | Start at 150% Windows scaling. The app starts at 100% of the OS scale. Use Ctrl+Shift plus/minus or Command+Shift plus/minus through 200%. Photo zoom stays independent. |
| File and Add | Implemented | Use the small in-app toolbar. Try importing via + and via File. Check the new catalog action. |
| Glass and menus | Partial | Check padding, hover, quick opening motion, close X and thumbtack across lenses, File and context menus. Audit secondary and legacy dialogs separately. |
| Blur | Partial | Toggle Blur behind glass in File. Check detail behind the controls. Sampled photo and grid textures approximate the backdrop. Some states such as crop use tinted glass alone. |
| Import | Implemented | Open Import. Approach the X diagonally from each direction. Dismiss with X and Escape. Inspect the single dark surface and responsive edge. |
| Destructive actions | Implemented | On disposable photos check the red delete action, confirmation and cancel. Verify the target count before confirming. |
| Mouse and touch | Implemented | Single-click selects and double-click opens both photos and collections. Tap once to open. Try clicking neighboring tiles quickly and scrolling by touch. Test on physical touch hardware. |
| Collections | Implemented | Shift-select a range and Ctrl/Command-click to toggle. Right-click for actions. Selection applies to the photos in those imports. |
| Gallery edges | Partial | Scroll through the top and bottom margins behind the lenses. Edge fades soften the seam. There is no full-width blur pass. |
| Folders | Implemented | Expand nested folders. Check the drawn chevron rotates and no missing glyph appears. Child rows should fade and collapse with the chevron. |
| Filters | Implemented | Collapse Filter, Sort and Group independently. Try Ascending and Descending. Clear filters after combining tags, stars and flags. |
| Bulk actions | Implemented | Use the bottom arc for review, export, import, delete and compare. The right lens still shows properties. |
| Compare | Partial | Select two photos and compare originals side by side. Open one to edit. Single, Wipe, Split and before/after for one edit live in the toolbar, outside scopes. Edited pair comparison remains separate work. |
| Photo review | Implemented | Check the bottom strip fits under a fitted image. Navigate, flag, rate and label. Click the same rating or color again to clear it. |
| Scopes | Implemented | Pin the top lens above a fitted photo. Switch Luma, RGB and Waveform while editing. Check the soft shadow and close with X. The waveform samples preview luminance by horizontal position. |
| Photo edges | Implemented | Zoom a single image past Fit. Pan across the former matte boundary. Check lens controls remain on top. |
| Crop | Implemented | Enter crop. Check there is no extra inset border or instruction banner. Drag inside to move the photo under the frame. Check edges, handles, cancel and undo. |
| Crop motion | Partial | Apply a crop and straighten. Watch the grid fade and result move into place. Reopen it. Quarter turns still follow preview rendering. |
| Tool controls | Implemented | Switch between Adjust, Crop and Mask. Inspect the sliding selection, equal-weight mirror icons and flat aspect lock. |
| Versions | Partial | Make two versions and a named snapshot with distinct exposures. Check thumbnail updates and create, rename and delete icons. Previews omit AI processing. |

## Remaining validation

Repeat on Retina macOS, physical touch hardware, and a slower GPU at high interface scale. Compare scrolling and editing with blur enabled and disabled on the same machine without concurrent builds. Check small windows at 175% and 200%, especially overlapping toolbar targets and pinned lenses.

## December 17 · second pass

| Area | Changes to check |
| --- | --- |
| Large previews | Browse an 8640-pixel photo on a device limited to 8192. Try portrait and landscape, clipping and mask overlays. Export still uses the source. |
| Settings | File → Settings opens a full page. Try Interface, Catalog, Keyboard, Updates and Support. Check Back, unsaved changes, catalog backups, diagnostic export and version. Classic retains its own dialogs. |
| Interface | Test dark, light and system appearance, scale, motion, blur and immediate panel collapse. These visual preferences apply to the session. The clipping flash switch uses the existing settings store. |
| Import | Open from + or drop folders and individual files. Review and cancel without importing. Check Back and Escape, including with a dropdown open. |
| Controls | Check padding and hover on editor segments, toolbar icons, context menus, input hints and dropdowns. The pill follows local selection as sections expand. Try Compare without reopening the menu. |
| Material | Check the crash notice X and red Delete. Inspect tooltips and popup edges over photos and panels. Blur uses sampled imagery and approximates underlying UI with softened shapes. Check custom controls individually. |
| Lenses | Pin each edge independently. Hover off an unpinned panel with immediate exit on and off. Check the safety margin and Escape in filmstrip menus. Inspect Scopes and Info headings, chart background and rating groups. |
| Gallery | Select while moving within a tile. Sweep across a range and reverse direction. Try Shift and Ctrl/Command, blank space, Escape, collections and filmstrip. Touch drags scroll. Hover and selection should respect Reduce motion. |
| Framing | Open Compare and close it without changing fit. Check the slight shadow and brush outline beyond the matte. Check title margins, grid lines starting at photo edges, a 230 ms crop wipe in each direction, a late preview and an unchanged crop. |

Physical touch, macOS, slow GPU frame rates, and an exhaustive visual audit of secondary dialogs remain manual checks.

## Lens and masking QA · December 17

Check both desktop scales and appearances. These are retest instructions, not a record of physical device coverage.

| Surface | Retest |
| --- | --- |
| Glass | Check Open Recent and Info tooltips for green text during transitions. Inspect the smooth edge lighting, circular aspect lock, thumbnail borders and non-resizable Manage tags window. |
| Ratings and scopes | Check group selection pills, gaps around arrows and More, label margins and the gap between scope and curved corners. |
| Navigation | Watch the menu open and close from its button. Check the title stays fixed as history changes. Verify File has Undo and Redo, grid actions retain Delete, and the redundant Add menu is gone. |
| Editing | Check separate Crop, Adjust and Detail lenses, sticky section labels, Color Grading heading, no duplicate Detail label, and spacing on the floating numeric slider. Compare edits from Versions and sweep to the left edge. |
| Crop | Check the full rotated print casts a shadow and the edge fades over one physical pixel. |
| Settings | Relaunch with custom appearance and size. Check right-aligned toggles and dropdown, keyboard group headers, Updates ordering and Support crash folder and review. Check the opaque icon and removal of the Developer drawing. |
| Versions | Independently open Versions, History and Snapshots. Check active outline, one-line history, stable snapshot hover, inline rename, cancel, restore and saving history as a snapshot. |
| Masks | Try thumbnails, rename, reorder, held eye, hover isolation, invert, delete, context menu, coverage switch and Add with nested AI detection. Check old unnamed masks and rename persistence. |
| Mask gestures | Drag strokes and gradient handles quickly. Check symmetric linear handles, elliptical rotation, preview when leaving the image and coverage hidden until slider release. Check pixel refinements after drag. |

### Design trials

- Open Masks, Info and Versions from the left, and Photos from the bottom. Pin Photos and check that the photo moves above it, side panels stop short of it, and dragging its top edge resizes the previews. In Info, compare a photo with and without a location, and one without ISO. Open Adjust opposite Masks, change a local slider, and verify the whole image stays unchanged. Hovering Crop must preserve the target. One click starts a whole-image crop.
- Open each side lens in turn. The panel replaces its lens, the other two stay on their own side of it (both below Masks, both above Detail), and the photo moves clear without shrinking in a default-size window. Pin panels on both sides and Photos, then try the smallest window. Press on the photo with an unpinned panel open: the photo stays still until you let go. In Wipe, grab the line while Versions is closing: there is one image, not two. Drag the Info panel's edge out and back: the photo follows both ways. Zoom out a little, then in, with Adjust pinned: the photo stays centered beside the panel until it fills the window.
- In the Gallery and Import, pin the left and right panels. The grid narrows and stays at the same photos. Unpinned panels only cover it.
- Test Undo and Redo flanking Scopes, Previous and Next flanking Photos, and single-panel replacement on narrow windows. Check click, hover, keyboard activation and reduced motion.
- Try reversible mask groups with Add, Subtract and Intersect. Keep source masks editable. Decide how nested groups, per-component inversion, opacity and context-menu combinations should work before changing saved recipes.
- Rename Range to describe the coverage refinement and prototype a picker, including luminance and color sampling. This limits the affected pixels independently from the adjustment itself.

## New UI QA

Use a disposable catalog with two imports, nested folders, shared tags and a RAW photo. Repeat at 100% and 150% scale. These checks are pending.

| Area | Retest |
| --- | --- |
| Startup | In Classic UI, try each invitation action on separate launches. Check that Not now lasts one session and Never show again survives restart. Try it now should preserve the active photo. Switch back in Interface settings and verify the startup default independently. |
| Settings | Resize the sidebar, switch sections after scrolling and test keyboard rebinding, conflicts, reset and unsaved changes. Try Back, mouse Back and Escape with a dropdown open. |
| Browse | Switch Library and Collections without losing the panel. Expand Imports and Folders, select a nested folder and return to all photos. Manage tags in Properties. Cancel and then confirm a catalog-wide rename or deletion. |
| Filter | With ratings 0, 1, 3 and 5, compare against 3 using all six operators. Check stable hover, Unrated, flag icons, color labels, Unlabeled and Clear filters. Enable Colorblind mode and compare the marks in Filter and Rate. |
| Gallery history | Change different initial ratings in one selection. Undo, redo and branch with another edit. Repeat for flags, colors and tag assignment. Check persistence after reopening. Verify warnings before irreversible actions. |
| Gallery actions | Review filtered or selected photos, compare a pair, open Import and cancel. Check Delete with no selection and with multiple photos. Confirm hidden photos stay untouched. |
| Four arcs | Approach each lens diagonally, cross to its panel, then move to a sibling. Check hover, click, pin, dismissal and keyboard focus. Vary button size, arc depth and growth, relaunch, then try reduced motion and a narrow window. |
| Masks and zoom | Open Masks without changing the target. Select a mask, adjust locally and verify other masks stay unchanged. Zoom and pan while brushing. Drag both linear handles and rotate an ellipse. Check coverage, handles and brush outline at image edges. |
| Detail | Try AI denoise on a supported RAW and an unsupported image. Check progress and switching photos mid-job. Manual noise controls should disable only when AI denoise applies. |
| Reset and help | Hover sliders for a single readable tooltip. Cancel and confirm each panel reset, then undo. Compare with Reset all adjustments from the photo context menu. Check other masks, versions and photos. |
| Crop | From masking, hover Crop without leaving the mask. Click once to frame the whole image. Try switching lenses mid-crop and check both Apply and Cancel. Verify the mask remains available. |

## Interaction QA pass

Use this checklist with motion and blur both enabled and disabled. Check narrow panels and 100% and 150% displays.

- Settings and Import — align title and Back, preserve mouse history across screen changes, animate frosted Settings.
- Diagnostics and delete — compact resizable windows, reliable circular close, Escape, fixed footer outside scrolling content.
- Keyboard — matching outlined keycaps and fonts, no missing symbols, literal equals, blank unbound, circular clear, stable hover. Animate nested links and track clicks even at scroll limits.
- Lenses — magnetic pull down to zero, symmetric arcs, common anchors, no navigation flash. Hover names on actions and exclusive tools, click-only mode, optional pin, explicit crop prompt.
- Editor — genuine sticky sections with right caret, no backing stripe, shared gutter, stable hover and width, dropdown alignment, Detail hierarchy, segmented WB and grading, check wheel spacing.
- Reset — next to pin, explain undo, compact warning. Resize panels and scopes, align clipping triangles to pixels.
- Photo — subtle adjustable motion and shadow, preserve zoom outside panels.
- Masks — feather preview during adjustment, segmented channel, compact combine menus, stable rename pill, eye and invert, thumbnail selection, animated reorder, confirm delete, fixed list and coverage, title add and separate properties.
- Versions and snapshots — matching thumbnail names, sticky headings, inline add, comparison symbols.

### Verification notes

- Windows QA covered the eight-photo gallery, frosted Interface screen, keycap rendering and Develop navigation. Recheck the gutter at 150% and test long custom shortcuts.
- Test the right and left edges to resize Scopes, top and bottom for editing panels. Double-click a grip to restore the default. Sizes last for the session. Confirmation dialogs resize horizontally. Check small screens with wrapped footer actions.
- Check the transient red outline when returning to a photo. The navigation button IDs and fade cutoff changed, but the flash needs independent reproduction.
- Confirm the clipping indicators on fractional DPI. Histogram bars and triangles now share pixel-rounded bounds.
- Try the mask reorder preview. Dragging displays the thumbnail and animates the insertion line. Rows change order on release. Check long lists and scrolling the selected tool independently.
- Verify motion at zero and at maximum. Image movement applies to a fitted photo, with a stationary canvas during precision tools and comparison.

## Prism QA pass

Track each row through implementation, automated verification and hands-on checks. Exercise the preview at 100% and 150%, reduced motion and blur off.

| Area | Acceptance |
|---|---|
| Gallery | Center the first row and side gutters between lenses. Dim and soften scrolled edges. Keep Review centered between Add and Delete. Background menus support import and new collections. Rename collections and create from selected photos. |
| Tags | Assign existing or new tags via context menu. Use a collapsible list, empty state, removable pills, stable inline rename and optional persistent confirmation. Share rating controls. |
| Settings | Right-align startup and switch controls. Pad crumbs. Match sticky glass to background. Crossfade content. Capture one shortcut with live keycaps, Escape and validation. |
| Catalog | Copy and refresh icons by paths, right-aligned folder and integrity actions. Separate schedules and backups with relative dates, restore and empty state. Check configurable backup and integrity cadence. |
| Support | Recent check status, refresh, version and SHA. Label diagnostic exports. List dismissed and active reports, review, show folder, mark read or unread, track send attempts and delete. No automatic sending. |
| Safety | Reproduce delete resize lock. Sweep modal close and Escape, toast close placement, neutral cancel, red outline deletes, opt-out warning policy. |
| Lenses | Default click-to-open and no pin. Toggle on second click. Fix keyboard focus versus hover and red debug flashes. Save panel sizes and pins, restore auto sizing and reset layout. Fade title and navigation too. |
| Editor | Stronger moving shadows, correct cropped previews. Disable unavailable navigation. Rate alignment, auto advance toggle and reset. Versions reset and inline creation. Disable unchanged resets. Accessible Before toggle. |
| Scopes | Independent views, orientation switch, centered toggles, drag ordering and scalable waveform. |
| Detail | AI, manual and sharpening sections in order. Download icon, concise copy, slim progress with totals and ETA, icon retry. Gate amount on success. |
| Masks and crop | Stable name height. Mask properties for opacity and combine. Shared stacked sliders and label help. Review mutually exclusive modes and crop auto-apply. |
| Color | One-line white balance and picker. Collapsible color grading and one-line bands. |
| Transfer | Export close, singular count and quality. Selective copy and paste edits from editor, gallery and strip with keyboard bindings and multiple targets. |

### Prism verification and remaining checks

- Windows GUI suite passed 695 tests. Includes an actual resize drag through the delete dialog, layout round trip, multi-target edit transfer and preservation of excluded edits. The resize handler previously queried pointer input inside a context write lock.
- Exercise the gallery with a long collection. First row and side gutters reserve lens space. Edges dim on scroll. Check perceived softness at both scale factors. Review expands centrally with Add and Delete on either side.
- Personal collections and names are local settings keyed by catalog path. Moving a catalog or relinking files can break membership. Catalog backups do not include these preferences. A portable collection schema remains open.
- Click an expanded title or its X to collapse. Every panel replaces its lens. Closing one from the keyboard returns focus to the lens. Double-click a grip to fit content. Pins and sizes persist separately for the grid and photo. Verify clip animations in a debug build and check hover after dismissing Crop and Masks with Escape.
- In Settings, try capturing a chord and cancelling with Escape. Backup and deep integrity schedules run when opening a catalog. Quick checks and pre-migration backups are independent. Review dismissed reports without changing their state. Sending requires confirmation through Review. Sent receipts stay sent. Only tag rename and undoable edit resets support skipping warnings.
- Select Copy edits with Ctrl+Shift+B on Windows or Command+Shift+B on macOS. Choose groups, select targets and paste with Ctrl+Shift+P or Command+Shift+P. The clipboard lasts for the session. Check a non-primary version and a rotated RAW preview. Embedded preview orientation and the white balance picker on highly stylized rendered RGB need visual checks.
- Drag scope labels onto their destination scopes. Waveform resolution adapts in steps. Histogram bins stay fixed. Check readability at 150% and with motion and blur disabled.
- Keep explicit crop confirmation while masking also limits access to Versions. Before is a toggle. Confirm this interaction with touch. Test AI download interruption and retry with a real model. No live crash submissions or destructive operations on a user catalog are part of these checks.

## Patina QA pass

| Area | Request | Verification |
| --- | --- | --- |
| Gallery | Remove edge bands on empty margins and during zoom. Preserve fading on scrolling photos. Open photo(s) in Properties. | Overflow and empty margins tested in both themes. |
| Import | Checkbox selection, drag, Ctrl and Shift. Clarify shared burst sources and extracted files. | Checkbox and sweep tests passed, including duplicates, reversal and modifiers. |
| Settings and recovery | Center Copy icon. Use application version wording in the update result. | Mock update checks passed. Check icon optically at high DPI. |
| Denoise | Clarify local processing. Stabilize estimates and show suitable units. | Tested unit changes, throttling, restart and completion with simulated progress. |
| Color | Keep grading on one line. Align white balance controls, tint sliders and channel buttons. | Grading row tested at 385 points. Check colors at display scale. |
| Picker | Show magnified pixels and a dropper cursor, vacate the button and support Escape. | Zoom and edge sampling and cancellation tested. |
| Crop and masks | Remove empty space. Show Combine before opacity with no internal divider. | Crop and mask suites passed. Check visual spacing in the editor. |
| Versions | Left-align relative times. Fit thumbnail glass to cropped images. | Version and snapshot tests passed. Check portrait and panorama crops visually. |
| Editor | Fade Back with the title. Space, align and label the controls beside auto-advance. | Idle header, navigation and rating control tests passed. |

## Iris QA pass

| Area | Scope | Check |
| --- | --- | --- |
| Import layout | Source and destination, options, filter and import lenses. Collapsible sections, right-aligned handling and RAW bursts, subfolder switch, title count and frosted transitions. | Verified Add → Import and Folders → Scan with four RAW samples on Windows. Confirm import includes a final summary. |
| Import grid | Animated thumbnails, separate highlighting and checkmarks, dim unchecked files, multi-photo sweeps, Escape and background clearing, persistent exit warning. | Headless drag, group toggle and Escape tests passed. Verified Back and Stay in Import on Windows. |
| Gallery | Add lens with New catalog, collection actions and import. Sort and direction icons. | Verified New catalog in Add. Sort controls use shared icon buttons. |
| Shared controls | Dropdown width feedback, tooltip timing, scroll jitter, idle light pills, sliders and hamburger outline flash. | Dropdown width, light theme and scroll boundary tests passed. Check rapid transitions and wheel feel manually. |
| Interface | Accessibility and lens groups, reset layout alignment. | Updated Interface groups and reset row. Check touch accessibility on hardware. |
| Recovery | Process cancellation focus crash, read state on review and stuck Working status. | Tested Cancel without a visible opener. Verified Review clears the test toast. No report was sent. |
| Time | Minute granularity in History and shared relative dates. | Tested sub-minute and minute thresholds. |
| Denoise | Distinct model download, cancellation, failure and retry actions with a single labeled button. | Tested failure and cancellation states with simulated outcomes. Real download and GPU timing remain manual. |
| Canvas | Stationary photo, moving shadow, consistent crop falloff. | Tested shared rotated shadow geometry. Check perceived intensity on target displays. |
| Editor | Before and After toggle, Escape, clear stars, reset all ratings, split scope state and rotating icon. | Comparison, rating reset and undo, and scope layout tests passed. |

## Opale QA pass

| Area | Changes to check | Verification |
| --- | --- | --- |
| Import | File handling, Browse rows, source tree with folder inclusion, in-place mirror, dated destination and edge fade. | Windows checked 4 → 6 photos with recursion, branch deselection, disabled mirror and Copy controls. Only folders with scan candidates appear. Dated preview shows the pattern until metadata is read. |
| Gallery | Compact Add lens and reveal a file in its folder. | Opened Add in Windows. Tested Explorer quoting for spaces, Unicode and UNC paths and missing-file errors. Native file selection still needs a live check. |
| Diagnostics | Red outlines when changing stacked scopes, toggling sections and moving between views. | Reproduced egui’s debug overlay in a regression test. Verified suppression in both themes while preserving duplicate ID diagnostics. |
| Masks | Hold eye to hide panel, component thumbnails, operations, removal and transfers, geometry fields, AI properties, Enter. | Tested Enter, component rows, transfers under all three operators and gradient midpoint. AI selections are raster masks with refinement. |
| AI | First-use denoise and selection, shared progress, model info, clear tooltips and product-neutral copy. | Checked shared first-use copy and retry states. Model downloads and GPU execution remain manual. |
| Compare | Wipe without slider, blur in all modes, cold previews for Before and masks. | Tested both comparison lanes, stale texture rejection and embedded orientation before cropping. Check perceived blur on hardware. |
| Copy edits | Group toggles, collapsible sections and select all or none. | Verified all groups cover the settings once and tested selective profile paste through Color. |

## Agate QA pass

| Area | Behavior to verify | Status |
| --- | --- | --- |
| Gallery and Import | Match lens clearance to Add width. Fill each folder row. Distinguish Frames from burst handling. | Tested clearance symmetry and field bounds. Shared heading typeface and divider apply to Frames. |
| Shared controls | Keep selected dropdown fills stable between rows. Use one glass dialog surface. Place readable info markers beside AI labels. | Tested dropdown surface recognition in both themes and keyboard help. |
| Color | Flat sections, display and proofing last, labeled rows, option help, process variants. | Tested aligned profile rows at two scales, keyboard profile changes, section independence and process options. |
| Review rules | Update shared reviewer and check visible wording, state changes and alignment. | Updated the shared UI reviewer. Reworded AI, proof, reset, backup and import copy. |
| Diagnostics | Expand individual previews, align switches and footer, verify local-only export. | Tested switch alignment, independent expansion, selected ZIP contents, save failure and cancellation. Crash submissions cannot carry ZIP files. |
| Ratings | Advance on stars, flags and colors. Size feedback per action. Add optional action and shortcut display. | Tested keys 6–9, the review queue, toast sizing, shortcut display and exclusion of text input. Unlabeled gestures have no echo. |
| Masks | Preview without expansion, respect coverage, selectable tint, inline delete, shared creation menu, operations and child names, eye and remove controls, refinement reset. | Tested eye previews, coverage, component label persistence, name precedence and settings migration. |

## Mica QA pass

| Area | Verification |
| --- | --- |
| Panel structure | Count one divider per adjacent pair. Close the last section and watch the bottom edge. Check Sort, Auto Mask and Display and soft proof. |
| Sizing | Drag Masks with and without an active layer. Compare with Adjust. Double-click either grip to fit. Check field alignment at scrollbar onset and rename insets. |
| Gallery | Change Filter, Sort and Group independently. Reset a single section, then reset the lens. Check defaults and disabled states. |
| Scopes | Use three columns at minimum width. Drag the single-line labels to swap scopes. |
| Accessibility | Enable Show recent actions. Switch photos, adjust sliders and check the red cue for Reset panel layout. |
| Diagnostics | Track standalone uploads and optional crash attachments together in [#504](https://github.com/asheptunov/spiteroom/issues/504). |

## Opal QA pass

| Area | Regression check |
| --- | --- |
| Gallery and Import | Change thumbnail size in the top lens. Try the keys under “Keyboard position and selection” in the README: arrows, Home, End, Page Up and Page Down, alone and with Shift or Ctrl/Command, then Space, Escape and Ctrl/Command+A. Rate with number keys. Enter opens a photo or toggles the highlighted import group. Leave a photo with Back by mouse and by keyboard. Clear an offscreen selection, scroll back and check for flashes. |
| Browsing | Hold Right across many RAWs, then jump deep into a large grid. Check bounded preview memory and that visible thumbnail requests overtake queued work. |
| Edits | Compare two edited photos from the context menu. Hold backslash to see originals. Check edited thumbnails in Gallery and Photos. Resize Photos by its top edge. |
| Properties and rename | Check multi-selection title and tag button. Try the editor pencil and gallery rename on disposable copies. Check extension retention, shared frames and collision refusal. |
| Import | Check actual dated folders against checked files, no burst warning for ordinary photos, burst extraction warning for applicable options, and minimize/restore progress. |
| Adjust and Masks | Shift-drag across the full range and hold against a screen edge. Check local temperature and tint beyond ±100. |
| Crop | Reopen an off-center crop, Space-drag at fit and zoom, and pull a locked landscape corner across the diagonal to portrait. |
