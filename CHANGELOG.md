# Changelog

All notable user-facing changes to Spiteroom are recorded here. The
format follows the spirit of Keep a Changelog, and release versions follow
SemVer with `vX.Y.Z` Git tags.

## Unreleased

### Added

- Compatibility: Drag JPEG or PNG images onto the Send Feedback window to attach them to your report.
- Compatibility: See a local notice when the previous session ended without a normal shutdown.
- Develop: In New UI, see a photo’s camera, lens, exposure, date, and location in Info while editing, or in Properties in the Library.
- Develop: Ask an AI agent to preview camera looks, crop and straighten photos, or refine a subject mask with a brush.
- Develop: Compare two versions of a photo in Overlay, Wipe or Split from the New UI Versions panel or through AI chat.
- Export: Save JPEGs beside each original or in a remembered folder, and let an agent preview proposed edits and export to an approved destination.
- Export: Reveal an exported photo or the batch’s shared destination folder from the export completion notice.
- Import: Group photos into shoots across memory cards and choose whether to copy or move originals into dated folders.
- Library: When you reopen a catalog on a drive with a new location, Spiteroom reconnects verified managed originals and returns to the same photo.
- Library: In preview, connect Claude, ChatGPT, or Antigravity in Settings > AI agents to find, rate, and edit photos; file names and photo details go to its AI service.
- Library: Ask your agent what’s open in New UI or, with photo previews enabled, find a photo among the thumbnails on screen.
- Library: Ask an AI agent to filter, sort or group photos in the New UI grid without leaving the current folder or album.
- Performance: In Performance settings, choose Auto or a compatible GPU for faster V2 Exposure drags in Develop, or select CPU only.

### Changed

- Compatibility: Once you switch a photo to V2, earlier versions can’t open your catalog, but 0.6.1 can open the backup made just before.
- Compatibility: Open Settings from the native macOS application menu or with Command-comma.
- Compatibility: Import and Feedback show matching rounded drop outlines during compatible file drags.
- Develop: On photos switched to V2 in this version, raising Vibrance gives deeper, richer blues and keeps more texture in bright fabric.
- Develop: On photos switched to V2 in this version, Camera tone with an imported DCP profile gives slightly darker shadows and midtones, and less exaggerated midtone colors.
- Develop: On photos switched to V2 in this version, negative Dehaze fades backgrounds without turning dark areas gray, and Dehaze in masks is stronger.
- Develop: On photos switched to V2 in this version, Highlights and Shadows adapt to each photo's brightness, and both are stronger in masks.
- Develop: With Camera tone enabled in V2, global Contrast adapts to the brightness of each photo.
- Develop: Linear gradient masks in V2 now fade more gently at both ends, and the overlay follows the same fade.
- Develop: With Camera tone enabled in V2, raising Whites brightens dark photos more, while raising Blacks keeps deep shadows from turning gray.
- Develop: In New UI, the Photos strip now runs along the bottom instead of the left side, and rating controls have moved to Info.
- Develop: Dehaze in V2 is less likely to pick up a color cast from small bright lights or reflections.
- Develop: Lowering Highlights in V2 now darkens small bright subjects more against dark backgrounds.
- Develop: In New UI, side panels open where their buttons were, your photo moves aside for them, and Library and Import thumbnails make room for panels you pin.
- Develop: In V2, strong negative Dehaze softens dark silhouettes and fades bright details such as sunlit branches against a dim sky.
- Develop: In V2, the Global and Midtones luminance sliders in Color Grading now brighten and darken photos more gradually.
- Develop: In V2 Color Grading, the Shadows and Highlights wheels tint more of the midtones while leaving strongly saturated colors closer to their original hues.
- Develop: In V2 Color Grading, the Global wheel gives warm and cool tints a stronger effect, especially in the midtones.
- Develop: In V2, lowering Blacks on photos with deep shadows darkens the midtones less.
- Develop: With Camera tone in V2, Whites brightens midtones more gradually above +50 and gives small highlights in dark photos more lift at +100.
- Develop: When you move between photos in Develop, the next preview starts loading immediately.
- Develop: See measured progress for AI model downloads with known totals and compact status text while the model gets ready.
- Develop: Drag to place a new linear, radial, or rectangular mask and press Escape to cancel placement.
- Develop: See routine save confirmation in the New UI Develop header.
- Develop: Use bracket keys to resize the masking brush and adjust small brush sizes more precisely on the slider.
- Develop: Temporary mask overlays are labeled approximate while pixel-aware coverage is pending.
- Develop: Duplicate a mask component as an independent Add mask with neutral adjustments.
- Develop: Duplicate a whole composite mask and edit the copy independently.
- Develop: Pasting AI masks onto another photo recomputes coverage for that photo and keeps the paste undoable.
- Develop: Choose a surviving version to become Primary before deleting the current Primary version.
- Export: The Export dialog shows both destination options and marks which one is selected.
- Export: Choose an export destination from a dropdown and edit custom folder paths without opening the folder picker.
- Import: Discover photos faster when opening large folders for import.
- Import: Browse discovered photos while the folder scan runs, cancel the scan, and review the photos found before importing.
- Import: Hover over a shoot timeline tick to see its capture time, and click to scroll to the nearest photo.
- Import: Open Settings from Import and return to the same checked photos.
- Import: See why an exact-path duplicate is skipped during Import.
- Import: Sticky Import group headers now have an opaque background.
- Import: Open Settings from a compact gear button in the New UI Import workspace.
- Import: See the photo count as Import scans, with an activity indicator and a message explaining when confirmation is waiting.
- Import: Opt in to keeping identical single-frame photos at distinct paths when using Add in Place.
- Library: Choose V2 image processing once per catalog for new photos and photos without edits, while edited photos keep their look until you switch them.
- Library: Screens are less cluttered: repeated hints are removed or moved to tooltips, and remaining helper text is smaller and more subtle.
- Library: Section arrows rotate when opening or closing New UI panels and Import groups, respecting reduced motion.
- Library: See how many files have been processed during deletion and keep Filter reset buttons accessible at narrow widths.
- Library: Start bulk denoise from the selected photos’ context menu and see how many photos it will apply to.
- Library: Search Settings as you type and jump directly to matching controls.
- Performance: In Develop, V2 previews update more often as you drag sliders and show fine detail sooner when you release them.
- Performance: See fine detail sooner when opening a RAW photo at Fit in Develop after switching it to V2.
- Performance: Fine detail returns sooner as you pan at 100% in Develop or move back to a previous view.
- Performance: On Mac, Exposure adjustments appear sooner as you drag the slider in Develop with the New UI.
- Performance: After you shrink the window or move it to a smaller display, the first slider release in Develop shows the finished photo sooner.
- Performance: Spend less time checking the catalog for shared originals when deleting files from large libraries.
- Performance: Keep browsing more smoothly while photos are added during a large import.
- Performance: See compact status text in standalone dialogs such as profile setup and update checks, and progress bars when export or update progress is available.

### Fixed

- Compatibility: Import photos into existing V2 catalogs without upgrading their format, preserving compatibility with earlier app versions.
- Develop: Color noise reduction on photos switched to V2 in this version no longer bleeds a background’s color into an equally bright subject’s outline.
- Develop: Switching from a zoomed-in photo to a smaller or cropped photo in Develop now keeps the view zoomed in instead of zooming out.
- Develop: In the New UI, panels set to Keep open now reappear when you open another photo from the Library, and after a restart.
- Develop: Dragging to rotate a radial mask now turns the ellipse on wide photos.
- Develop: Change photos with smaller scroll movements and delete the final mask without accidentally creating a brush mask.
- Develop: A discrete mouse wheel notch advances one photo when the photo navigation gesture is active on macOS.
- Develop: Start geometric masks from the matte, preview linear coverage during placement, and create brush masks on the first stroke.
- Develop: Align the Info lens header and content margins so the panel uses less screen space.
- Develop: Keep navigating in Develop after a rating or color label removes the selected photo from the filtered filmstrip.
- Develop: Undo or redo a multi-photo paste in Develop as one history step across its eligible destination photos.
- Develop: Linear-gradient resize handles are easier to grab in the New UI, and the cursor and highlight agree with the drag action.
- Develop: See masked Color Grading changes as you drag the wheel, with the mask tint returning on release.
- Develop: The radial mask rotation handle follows your drag and stays in place when you release it, including on wide images.
- Develop: Masks follow the edited photo when you rotate, flip or reset its orientation and crop.
- Export: Keep the full Export dialog visible when the app window is resized.
- Import: Successful import notifications now disappear on their own, while import errors stay visible until dismissed.
- Import: Keep shoot groups collapsed as photos arrive, accept small pointer movements on checkboxes, and update gallery order faster when importing older photos.
- Import: Cancel scan still responds when the pointer moves slightly inside the button.
- Import: Click common Import and empty Gallery buttons more reliably when the mouse moves slightly before release.
- Installation: Installed apps now show Spiteroom in the macOS application menu and in Windows Task Manager and file properties instead of an internal program name.
- Library: In the New UI, Catalog settings start with General instead of the catalog name, and long Settings sidebar labels shorten to fit narrow windows.
- Library: See photo counts for the current collection, highlight shared-cover cards separately on hover, and follow moves to the Trash or Recycle Bin without misleading missing-file badges.
- Library: Search for missing originals while you keep working, with a Cancel search button in the New UI.
- Library: During Delete from Disk, photos leave the Gallery as soon as they are successfully removed.
- Library: Click New UI lens controls more reliably when the pointer moves slightly before release.
- Library: Library navigation, filter resets, and dialog entry buttons respond more reliably to slight mouse movement before release.
- Library: Settings opens on Interface, the first section.
- Library: Section headers, switches, segmented choices, and more Import, review, and masking controls respond more reliably to slight mouse movement.
- Library: The macOS title bar follows Spiteroom’s Light, Dark, and Match system appearance settings.
- Performance: Keep Gallery scrolling responsive while imported photos are written to the catalog.
- Updates: In the New UI, update notices, checks, and downloads now match the interface layout and show a progress bar.

## 0.6.1 - 2026-12-27

### Added

- Compatibility: Report a problem or make a suggestion from the File menu, and add screenshots, images, the app log or your email address if you choose.
- Develop: Keep AI Denoise results after closing Spiteroom and choose how much disk space unused results can take.
- Develop: On photos not yet switched to V2, Develop invites you to try V2 image processing and asks you to confirm before anything changes.
- Library: Select multiple photos in Library and start AI Denoise for the entire selection in one step.
- Updates: Read what’s new in an update before installing it, from the update notice or Settings.

### Changed

- Compatibility: Photos you edited with V2 in 0.6.0 keep their exact look, and only photos you switch to V2 from now on get the newer processing.
- Develop: In photos newly switched to V2, Camera tone with an imported DCP profile gives smoother highlights, deeper blacks in hazy photos, and no pink clouds.
- Develop: In photos newly switched to V2, Precision sharpening shows crisper fine detail and Luminance noise reduction leaves fewer stray bright and dark dots.
- Develop: In photos newly switched to V2, Color noise reduction leaves fewer color blotches at high ISO, and zoomed-out previews match exports more closely.
- Develop: In photos where you newly turn on AI Denoise, low amounts leave fewer color speckles, and you can adjust manual noise reduction and save a starting amount.
- Develop: AI Denoise continues when you open another photo and processes additional photos in order.
- Develop: AI Denoise shows which acceleration it used for the last photo.
- Develop: Use AI Denoise offline immediately after installing Spiteroom.
- Develop: Turning on AI Denoise in Develop now recovers fine detail automatically in Bayer and X-Trans RAW photos.
- Develop: Move freely around a zoomed photo with two fingers or a mouse wheel, and hold Alt (Option on Mac) while scrolling to change photos.
- Develop: Switching a photo to V2 now turns on its tone, color, detail and sharpening improvements together, with no extra switches to find.

### Fixed

- Compatibility: Crash reports and diagnostic files no longer reveal parts of your file paths or photo names that contain spaces.
- Compatibility: Restoring a catalog from the command line no longer replaces one saved by a newer version unless you add `--force`.
- Develop: In photos newly switched to V2, Recover fine detail leaves fewer stray dots, jagged edges and false grids over feathers and other fine lines in Bayer files.
- Develop: On Windows with NVIDIA acceleration, AI Denoise can be ready sooner for the next photo after a pause in processing.
- Develop: AI Denoise stays visible in Develop while you adjust Amount.
- Develop: In photos newly switched to V2, Color noise reduction keeps the natural color of thin lines and edges, with less blue-green tint and fewer gray pixels.
- Develop: In photos newly switched to V2, bright oranges and yellows keep their natural color with Camera tone and a creative look, instead of turning greenish or cream.
- Develop: Switching photos in Develop no longer starts AI Denoise on a photo with Denoise turned off.
- Develop: In photos newly switched to V2, hard edges between light and dark areas show fewer stray green, purple or blue pixels in exports and close-up views.
- Export: Export reuses finished AI Denoise results still available in Develop, even after you adjust Amount.
- Export: Export shows which photo AI Denoise is processing, updates progress as it works and lets you cancel the remaining exports.
- Library: In the Classic UI, arrow keys move through the grid, and rating, flag and color label keys apply to every selected photo.
- Library: Rescanning from the command line restores a missing photo only if its contents match, so another shot with the same name can’t take over its edits.

### Known limitations

- Compatibility: macOS builds support Apple Silicon only.
- Compatibility: On macOS, this version has had only automated testing, so you may run into problems that haven’t been found yet.
- Compatibility: If you go back to 0.6.0, photos you switched to V2 in this version show the older V2 look there.
- Installation: If macOS blocks the first launch, you can allow the app to open in System Settings under Privacy & Security.
- Installation: Windows may show an unknown-publisher warning during installation.

## 0.6.0 - 2026-12-25

### Added

- Develop: V2 is new image processing that you turn on per photo with Use V2 above Profile.
- Develop: In V2, Color noise reduction leaves fewer color casts near edges and in shadows, and Color Detail and Color Smoothness help preserve texture and reduce blotches.
- Develop: In V2, use high Luminance with Color noise reduction to smooth mottled shadows and reduce bright speckles.
- Develop: In V2, turn on Adaptive tone to recover highlights and lift shadows while retaining texture and steady brightness along backlit edges, even where masks overlap.
- Develop: In Adaptive tone, turn on Reduce highlight casts to soften pink or green tints in clipped whites at any Highlights setting.
- Develop: In V2, turn on Adaptive Dehaze to bring out distant detail with less darkening in clear areas, or to add haze while preserving bright detail.
- Develop: In V2, turn on Recover fine detail to reduce false color along fine edges in Bayer and X-Trans RAW photos.
- Develop: In V2, turn on Precision sharpening to bring out fine detail with fewer halos.
- Develop: Switching to V2 applies the lens profile embedded in some DNGs, correcting distortion, color fringing and dark corners.
- Develop: In V2, turn on Blend Local Noise to increase a mask’s noise reduction gradually without fading its other adjustments.
- Develop: In V2, Saturation and Vibrance change colors while keeping subjects closer to their original brightness.
- Develop: In V2 with the Camera default profile, turn on Smooth Vibrance for gentler color boosts across the photo or inside a mask.
- Develop: In V2 with the Linear profile, turn on ProPhoto RGB to preserve more color in bright, saturated areas.
- Develop: In V2, import SDR camera profiles (DCP), and use Camera tone and Preserve hue with profiles that have no tone curve.
- Develop: Preview colors with your display’s profile and soft proofing, then convert JPEGs to the proof profile and embed it in Export.
- Develop: In New UI, set white balance by picking a neutral gray area in the photo.
- Library: From the File menu, choose Try New UI for an optional interface with larger text and controls where you rate and adjust photos in one view.
- Library: In New UI, group photos into collections, copy edits between photos, compare two photos side by side, and check brightness with a waveform.
- Library: Use Rename photo in a photo’s right-click menu to rename the file with its matching XMP sidecar, and undo it from the Library.

### Changed

- Develop: AI Denoise frees memory when idle, keeps results when you return to recent photos, and finishes much faster on Windows PCs with limited graphics memory.
- Library: If a catalog can’t open, recovery options now stay above the error details, and you can see how many photos a backup holds before restoring it.
- Library: In Classic UI with thousands of photos, the grid scrolls much more smoothly, and painting masks in Develop is smoother too.
- Performance: At 1:1, large photos usually update faster as you adjust sliders and masks, except with AI Denoise, Auto Mask brushes, clipping warnings or before/after comparison.

### Fixed

- Compatibility: If this version is interrupted while upgrading a Spiteroom 0.1.0 catalog, reopening it resumes the upgrade, and a full disk no longer leaves incomplete backups.
- Develop: In V2, small Exposure and Highlights adjustments no longer change bright colors abruptly with the Camera default or Linear profile.
- Develop: Switching to V2 restores normal brightness in some DNGs that open nearly black.
- Develop: In V2, standard sharpening and local Sharpness no longer clip dark and bright detail.
- Develop: In V2, fully desaturated photos and masked areas stay gray when you lower Vibrance.
- Develop: At 1:1, photo pixels stay aligned with screen pixels as you pan, keeping fine detail sharp.
- Develop: Photos with a long edit history open without freezing the window.
- Develop: Small RAW (sRAW, mRAW) and linear DNG files, which can’t be edited or exported, now show the camera’s preview instead of a pink, doubled picture.
- Develop: On Windows PCs with NVIDIA cards, accelerated AI Denoise in two Spiteroom windows no longer risks freezing the PC; the second waits for the first.
- Develop: On later frames of a burst file, use Update mask to correct AI masks that an earlier version based on the first frame, keeping your adjustments.
- Export: JPEG exports now include AI Denoise when it’s enabled for a photo.
- Export: Exports can no longer overwrite an original photo, or a file added to the folder while a batch export is running.
- Import: Importing burst frames as separate DNGs now keeps the original RAW file unless you choose to move it to the Trash/Recycle Bin.
- Installation: On Windows, the Start menu and File Explorer show the Spiteroom icon instead of a placeholder.
- Library: Spiteroom no longer crashes when you open a photo with an unusually large preview.
- Library: Keyboard shortcuts no longer change the photo behind an open dialog, and Undo in Classic UI’s Library now reverses tag changes.
- Library: Undo now reverses every rating, flag and label change, one step at a time, including while a photo is open.
- Library: If some photos can’t be copied to a folder, a list now shows which ones and why.
- Library: Thumbnails now show when a photo’s file is missing, and update without a restart when the file returns.
- Library: Screen readers now announce a photo’s name, rating, label and selection, and read slider values as numbers instead of percentages.
- Library: Thumbnails now show your edits, and every frame in a burst file opens and exports correctly.
- Library: Delete from Disk now keeps a photo file if its contents have changed since you imported it, including when another photo has taken its filename.
- Library: In Classic UI, folder arrows, mask order buttons and the badge on edited photos no longer appear as empty boxes.
- Library: Large catalogs now open much sooner on the first launch each day, when Spiteroom backs them up.
- Library: Rating, flagging, labeling, tagging or removing thousands of photos at once no longer freezes the window for many seconds.
- Performance: Spiteroom no longer redraws continuously while idle, and damaged photos that crash preview loading no longer stop other thumbnails from appearing.

### Known limitations

- Compatibility: macOS builds support Apple Silicon only.
- Compatibility: On macOS, this version has had only automated testing, so you may run into problems that haven’t been found yet.
- Compatibility: Spiteroom 0.5.0 can’t open a catalog once this version has opened it, but it can open the backup made just before the upgrade.
- Installation: If macOS blocks the first launch, you can allow the app to open in System Settings under Privacy & Security.
- Installation: Windows may show an unknown-publisher warning during installation.

## 0.5.0 - 2026-12-05

### Added

- Develop: Download the AI denoise model once, keep editing while photos are processed, and adjust denoise strength without rerunning it.
- Library: Create, open, and switch catalogs from the File menu, inspect their locations and backups, and reopen your last catalog automatically.

### Changed

- Develop: Denoise photos faster on supported NVIDIA GPUs after downloading optional acceleration.
- Updates: Check for new versions and download verified installers directly from GitHub.

### Fixed

- Develop: Zoomed photos still reach full resolution when AI denoise fails, with a visible reason and usable manual noise reduction.

### Known limitations

- Installation: If macOS blocks the first launch, you can allow the app to open in System Settings under Privacy & Security.
- Installation: Windows may show an unknown-publisher warning during installation.
- Compatibility: macOS builds support Apple Silicon only.

## 0.4.0 - 2026-10-07

### Added

- Updates: Check which version you are running, and see the app's cat artwork and its artist credit, in the new About Spiteroom window.

### Changed

- Installation: The app is now called Spiteroom, and your existing catalog and settings move to it automatically the first time you open it.
- Library: Switching between Library and Develop now uses larger tabs in their own row, making them easier to see and click.
- Updates: Install a new version directly from the update notice, which is now legible on light and dark themes.

### Fixed

- Compatibility: Crash reports you review and send from an installed app now reach Spiteroom support.

### Known limitations

- Installation: macOS requires right-clicking the app and choosing Open on first launch.
- Installation: Windows may show an unknown-publisher warning during installation.
- Compatibility: macOS builds support Apple Silicon only.

## 0.3.0 - 2026-09-14

This macOS release is provided for Apple Silicon (arm64). Intel macOS support
is not included because the ONNX Runtime dependency no longer provides an
x86_64 macOS runtime. Windows x64 is provided separately.

### Added

- Compatibility: Review and send a crash report on Windows after RawPhotoEditor closes unexpectedly.
- Develop: Reduce noise on macOS with an optional AI denoise control, adjustable by amount.
- Develop: Preview a photo without the mask you are editing, while keeping global edits and your other masks visible.
- Develop: Right-click photos in the filmstrip to copy, reveal, export, or delete one photo or the current selection.
- Develop: Drag the filmstrip's top edge to resize it, showing larger or smaller photo thumbnails.
- Develop: Keys 6 through 9 now assign red, yellow, green, and blue color labels, and a brief on-image note confirms the rating or label you just applied.
- Develop: Hold Shift while dragging a crop handle to keep the current proportions, and release to go back to adjusting them freely.
- Export: Review privacy-redacted diagnostic details, exclude individual sections, and save the exact selected bundle locally for support.

### Changed

- Develop: Drag anywhere inside the crop to move it; hold Space to pan the view, and press Z to toggle zoom while cropping.
- Develop: Straighten a crop by dragging anywhere outside it, not just the corners, with a clearer curved rotate cursor.
- Import: Scrolling the import grid stays smooth while thumbnails load, photos you scroll to load first, and reopening a folder shows its thumbnails almost immediately.
- Performance: Browsing and scrolling a large photo library stays smooth as the catalog grows to tens of thousands of photos.

### Fixed

- Develop: Zooming into a detail and stepping through photos now keeps the same part of the frame in view instead of jumping back to the center.
- Develop: Your customized shortcuts survive an update that adds a new default on a key you had already assigned.
- Develop: Opening a photo from a folder with hundreds of photos no longer freezes the window for several seconds.

## 0.2.0 - 2026-07-28

### Added

- Develop: See highlight and shadow clipping warnings while adjusting Whites, Blacks, or Exposure.
- Develop: Review edit history, save named snapshots, and create alternative edit versions without duplicating the original.
- Develop: Use brush, gradient, range, and AI selections to make local adjustments to a photo.
- Develop: Adjust Color and Luminance noise reduction from the Develop Detail panel.
- Develop: Hover any Develop or masking slider to see a one-line description of what it does.
- Develop: Turn on Auto Mask while brushing a local adjustment so strokes follow edges instead of bleeding across them.
- Develop: Refine local masks by combining tools or limiting selections to rectangles, colors, and luminance.
- Develop: Use Color Grading wheels for shadows, midtones, highlights, and the whole image, with blending and balance controls globally or within masks.
- Library: Copy, reveal, or delete a photo from its context menu.
- Library: Hide folders without deleting their files or edits, and keep your sidebar folder layout between sessions.
- Library: Organize the grid with tags, labels, filters, sorting, grouping, and collapsible groups.
- Updates: Get automatic update notices and install updates in the app while preserving your library, settings, and shortcuts.

### Changed

- Develop: Adjust color, sharpening, and noise reduction independently in each local mask.
- Develop: Pan a zoomed photo while masking for precise local adjustments.
- Develop: Reorder, reposition, rotate, and feather masks to refine overlapping local adjustments.
- Develop: Switch between Edit, Crop, and Mask workspaces to focus the Develop sidebar on the controls for your current task.
- Export: Photos export at maximum quality by default.
- Import: Extract burst frames into individual files by default so you can delete a single frame.
- Library: Single-click a grid photo to select it; double-click to open it in Develop.
- Library: See labels, ratings, flags, and rejected status more clearly in the grid and filmstrip.
- Library: Keep the photo grid responsive while filter results load.
- Performance: The app remains responsive while importing large photo collections.

### Fixed

- Develop: Before/after comparisons preserve framing and hide active masking controls.
- Develop: Local masks remain aligned with the image when you change the crop.
- Library: Deleting multiple photos from disk no longer stalls the app on macOS.
- Library: Relink moved originals directly from a thumbnail or Develop.
- Updates: Check for and download updates reliably.

## 0.1.0 - 2026-07-13

### Added

- Library: Browse photos by folder or import session, then filter them by rating or pick/reject status.
- Library: Select multiple photos and apply ratings or flags to the whole selection.
- Library: Remove photos from the library or move their files to Trash/Recycle Bin.
- Library: Relink moved originals by choosing a matching file or folder.
- Library: Back up, check, and restore a damaged library from within the app.
- Import: Select photos from thumbnails, import in the background, cancel running imports, and watch new photos appear in Library.
- Import: Copy originals into dated folders without creating duplicate files.
- Import: Extract frames from RAW bursts as separate DNG files that display normally in the app and compatible viewers.
- Develop: Adjust tone, color, white balance, dehaze, sharpening, and monochrome appearance.
- Develop: Crop, straighten, rotate, and mirror photos with aspect-ratio presets and non-destructive editing.
- Develop: Zoom, pan, view full screen, compare before and after, and navigate photos from the filmstrip.
- Develop: Use a live RGB histogram, undo or redo adjustments, and reset or fine-adjust individual controls.
- Performance: Browse large libraries and adjust large RAW files responsively.
- Export: Save full-resolution JPEG files with visible export progress.
- Compatibility: Read and write Lightroom image metadata using XMP sidecars.
- Compatibility: Open Sony ARW, Canon CR2/CR3, Nikon NEF, Fujifilm RAF, and DNG files.
- Updates: Check for new releases from the File menu or Settings and open their GitHub release pages.
- Installation: Install RawPhotoEditor on Windows or macOS with native installer packages.

### Known limitations

- Installation: macOS requires right-clicking the app and choosing Open on first launch.
- Installation: Windows may show an unknown-publisher warning during installation.
- Updates: New versions must still be installed manually from their GitHub release page.
