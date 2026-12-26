# Changelog

All notable user-facing changes to Spiteroom are recorded here. The
format follows the spirit of Keep a Changelog, and release versions follow
SemVer with `vX.Y.Z` Git tags.

## Unreleased

### Added

- Develop: Preserve more color in bright, saturated areas by turning on ProPhoto RGB with the Linear profile in V2.
- Develop: After upgrading to V2, import supported SDR camera profiles and switch DNG white balance from As Shot to Custom without an unexpected color shift.
- Develop: Preview colors with your display’s profile and soft proofing, then convert JPEGs to the proof profile and embed it in Export.
- Develop: In V2, Color noise reduction limits shadow casts and X-Trans edge fringes, while Color Detail and Color Smoothness help preserve texture and reduce blotches.
- Develop: In V2, use high Luminance with Color noise reduction to smooth mottled shadows and reduce bright speckles.
- Develop: In V2, turn on Adaptive tone to retain texture while recovering highlights and lifting shadows, even where masks overlap.
- Develop: Upgrading to V2 restores brightness in some DNGs that opened nearly black, and Camera tone is available for DCP profiles without a tone curve.
- Develop: In V2, use Adaptive Dehaze to bring out distant detail while preserving contrast in clearer areas.
- Develop: In V2, turn on Recover fine detail to reduce false color along fine edges in Bayer and X-Trans RAW photos.
- Develop: Precision sharpening brings out fine detail with fewer halos in V2, and clipping warnings stay hidden while you preview the sharpening mask.
- Develop: In Spiteroom 2.0, set white balance with the picker, which preserves Custom temperature and tint when you sample neutral gray.
- Develop: In Adaptive tone, turn on Reduce highlight casts to soften pink or green tints in clipped whites at any Highlights setting.
- Develop: In V2, turn on Blend Local Noise to increase noise reduction gradually without fading the mask’s other adjustments.
- Develop: With the V2 Camera profile, turn on Smooth Vibrance for gentler color boosts across the photo or inside a mask.
- Develop: Turn on Preserve hue to keep an imported camera profile’s hues when applying Camera tone.
- Develop: In V2, DNG photos with embedded lens profiles automatically correct distortion, color fringing, and corner darkening.
- Library: Choose Try Spiteroom 2.0 from the File menu to rate photos and adjust them in the same view.
- Library: Use Rename photo in a photo’s right-click menu to rename the file with its matching XMP sidecar, and undo it from the Library.

### Changed

- Develop: V2 Color noise reduction preserves the colors of small lights and reduces color spill where bright subjects meet darker backgrounds.
- Develop: Color noise reduction uses less memory, and V2 speeds panning with Color, improves X-Trans Luminance previews with Recover fine detail and preserves overlapping Local Noise mask colors.
- Develop: With As Shot white balance, new Adaptive tone edits reduce color casts at clipped edges and keep bright X-Trans skies smoother during noise reduction.
- Develop: In V2, fully desaturated photos and masked areas stay gray when you lower Vibrance.
- Develop: When you enable Adaptive tone, raising Shadows with Highlights above zero keeps bright details from getting darker.
- Develop: When you enable Adaptive tone in V2, adjusting Highlights and Shadows together gives steadier brightness along backlit edges.
- Develop: With imported dual-illuminant profiles in V2, previews and exports keep working as you fine-tune Custom white balance between nearby temperatures.
- Develop: Zoomed previews update faster when masks with Local Noise fall entirely outside the preview area.
- Develop: At 1:1, Color Smoothness adjusts faster on large photos, especially near the top of the frame.
- Develop: Previews update faster while you adjust a photo with a display profile or soft proofing enabled.
- Develop: Fit previews update faster while you adjust noise reduction with an Auto Mask or range mask overlay visible.
- Develop: At 1:1, previews update faster while you adjust gradients, range masks and brush strokes with Auto Mask off.
- Develop: In V2, bright colors retain more detail when you switch to a local camera profile without its own tone curve.
- Develop: Turn on Adaptive Dehaze in V2 to add haze that varies with the brightness of the photo while preserving detail in bright areas.
- Develop: On low-ISO photos in V2, strong Color noise reduction leaves less stray color along feathers against darker backgrounds.
- Develop: Turn on Adaptive Dehaze in V2 to remove haze with less darkening in clear areas of the photo.
- Develop: With a built-in profile, repeated Adaptive Dehaze adjustments update the preview faster, especially at 1:1.
- Develop: If a new RGB profile lacks your selected rendering intent, you can confirm a compatible alternative for soft proofing or JPEG export.
- Develop: On large RAW photos with manual noise reduction and no masks, the first preview appears sooner when you zoom from 50% to 1:1.
- Develop: In V2, newly selected DCP profiles show more consistent saturated reds, blues and magentas with Camera tone off.
- Develop: When you turn on Adaptive tone in V2, lowering Exposure in a mask can recover bright detail lost to a global Exposure increase.
- Develop: When you enable Adaptive tone in V2, moving a striped pattern slightly within the frame has less effect on shadow brightness elsewhere.
- Develop: In V2, Fit previews of Bayer photos now reflect changes to Luminance Detail below 50 when Luminance is set to 100.
- Develop: When you enable Adaptive tone in V2 and raise Shadows, stripes vary less in brightness as they shift slightly between shots.
- Develop: When you enable Adaptive tone in V2, raising Shadows brings out more detail in backlit subjects.
- Develop: In V2, high Color noise reduction leaves smoother skies and backgrounds along sunlit or diagonal edges without blocky patches or detached halos.
- Develop: On photos newly upgraded to V2, Saturation and Vibrance preserve subject brightness more naturally, moderate skin tones with Smooth Vibrance, and soften negative Vibrance.
- Develop: In V2, Precision sharpening brings out crisper fine detail in feathers, fur and foliage without adding edge halos or background grain.
- Develop: In V2, Recover fine detail produces cleaner high-contrast edges and reduces fine-texture gridding and color moiré on Bayer cameras.
- Develop: In V2, camera profiles preserve brighter highlight detail and open up deep shadows, while high positive Vibrance keeps bright neutral textures calmer.
- Develop: AI Denoise frees memory when idle, keeps results when you return to recent photos, and finishes much faster on Windows PCs with limited graphics memory.
- Library: Spiteroom 2.0 uses larger text and controls across the library, editing panels and menus.
- Library: In Spiteroom 2.0, double-click photos and collections to open them, compare two selections, and check brightness with the waveform.
- Library: Spiteroom 2.0 remembers your theme and interface size when you reopen the app.
- Library: If a catalog can’t open, recovery options now stay above the error details, and you can see how many photos a backup holds before restoring it.
- Library: In Classic UI with thousands of photos, the grid scrolls much more smoothly, and painting masks in Develop is smoother too.
- Performance: In V2, smaller 1:1 previews update faster as you fine-tune Color noise reduction with Luminance enabled.

### Fixed

- Compatibility: Reopen a Spiteroom 0.1.0 catalog to resume an upgrade interrupted in this version, and no longer see incomplete backups after the disk fills up.
- Develop: After upgrading to V2 or enabling Adaptive tone, small Exposure and Highlights adjustments keep bright colors from turning abruptly pale in the Camera profile.
- Develop: After upgrading to V2, standard sharpening and local Sharpness protect dark and bright detail from clipping.
- Develop: After upgrading to V2, standard sharpening stays consistent when you switch display, soft proof or export profiles.
- Develop: At 1:1, photo pixels stay aligned with screen pixels as you pan, keeping fine detail sharp.
- Develop: On photos newly upgraded to V2, high Color noise reduction settings leave less of a color cast across neutral shadows near bright colors.
- Develop: On photos newly upgraded to V2, increasing Color noise reduction above 25 produces smoother changes near edges at 1:1.
- Develop: On photos newly upgraded to V2, the Linear profile keeps bright colors from changing abruptly as you adjust Highlights in sRGB.
- Develop: When you turn on Adaptive tone in V2 and lower Highlights, bright edges are less likely to change color abruptly.
- Develop: On photos newly upgraded to V2, small brightness differences near an edge cause fewer sudden color shifts at the default Color noise reduction setting.
- Develop: After upgrading to V2, standard sharpening and Color noise reduction produce smoother color transitions along bright edges in RAW photos with 10-bit or 12-bit white levels.
- Develop: On X-Trans photos newly upgraded to V2, Color noise reduction leaves less green tint in lifted shadows beside bright edges.
- Develop: You can raise AI Amount after setting it to zero, where manual noise reduction takes over.
- Develop: Previews refresh when you return to a previous slider value or zoom position, and AI Denoise stays with the intended photo when you switch photos.
- Develop: Photos with a long edit history open without freezing the window.
- Develop: Small RAW (sRAW, mRAW) and linear DNG files, which can’t be edited or exported, now show the camera’s preview instead of a pink, doubled picture.
- Develop: On Windows PCs with NVIDIA cards, accelerated AI Denoise in two Spiteroom windows no longer risks freezing the PC; the second waits for the first.
- Develop: In V2, strong Color noise reduction keeps vivid subjects from bleeding color into neutral edges of similar brightness.
- Develop: On later frames of a burst file, use Update mask to correct AI masks that an earlier version based on the first frame, keeping your adjustments.
- Develop: In V2, raising Vibrance keeps dark shadows and warm neutral tones more natural without adding red or pink blotches.
- Develop: In V2, Preserve hue keeps deep saturated shadows smooth without creating bright bands.
- Develop: In V2, Color noise reduction no longer leaves thin color fringes along sharp high-contrast edges.
- Export: JPEG exports now include AI Denoise when it’s enabled for a photo.
- Import: Importing burst frames as separate DNGs now keeps the original RAW file unless you choose to move it to the Trash/Recycle Bin.
- Installation: On Windows, the Start menu and File Explorer show the Spiteroom icon instead of a placeholder.
- Library: Spiteroom no longer crashes when you open a photo with an unusually large preview.
- Library: Keyboard shortcuts no longer change the photo behind an open dialog, and Undo in Classic UI's Library now reverses tag changes.
- Library: Thumbnails now show your edits, every frame in a burst file opens and exports correctly, and exports no longer overwrite files without asking.
- Library: Delete from Disk now keeps a photo file if its contents have changed since you imported it, including when another photo has taken its filename.
- Library: In Classic UI, folder arrows, mask order buttons and the badge on edited photos no longer appear as empty boxes.
- Library: Large catalogs now open much sooner on the first launch each day, when Spiteroom backs them up.
- Library: Removing photos from a large catalog with many saved edits no longer freezes the window.
- Library: Rating, flagging, labeling or tagging thousands of photos at once no longer freezes the window for many seconds.
- Library: Undo now reverses every rating, flag and label change, one step at a time, including while a photo is open.
- Performance: Spiteroom no longer redraws continuously while idle, and damaged photos that crash preview loading no longer stop other thumbnails from appearing.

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
