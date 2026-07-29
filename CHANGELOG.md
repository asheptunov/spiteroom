# Changelog

All notable user-facing changes to RawPhotoEditor are recorded here. The
format follows the spirit of Keep a Changelog, and release versions follow
SemVer with `vX.Y.Z` Git tags.

## Unreleased

### Added

- Develop: See highlight and shadow clipping warnings by Alt-dragging the Whites, Blacks, or Exposure sliders, holding or toggling a hotkey, or clicking the histogram corner triangles.
- Develop: Review each photo's saved Develop history in Versions and restore any earlier complete edit state after switching photos or reopening the app.
- Develop: Paint a brush mask over part of a photo and adjust its exposure, contrast, and color separately from the rest of the image.
- Develop: Draw linear and radial gradient masks, combine multiple parts into one mask, and limit any mask to a luminance or color range.
- Develop: Select a photo's subject automatically as a local-adjustment mask; the selection model downloads once on first use.
- Develop: Adjust Color and Luminance noise reduction from the Develop Detail panel.
- Develop: Hover any Develop or masking slider to see a one-line description of what it does.
- Develop: An AI Select menu masks the sky, vegetation, water, buildings, people, or ground in one click, alongside subject and background.
- Develop: Turn on Auto Mask while brushing a local adjustment so strokes follow edges instead of bleeding across them.
- Develop: Subtract or intersect any mask tool in one click, and constrain a mask to a rectangle you drag on the photo.
- Develop: Select Background masks everything except the photo's subject in one click, the complement of Select Subject.
- Develop: Save the current or a past edit state as a named Develop snapshot, then rename, delete, or restore it anytime.
- Develop: Create alternative edit versions of a photo, separate copies you can switch between, rename, or delete, without duplicating the original file.
- Library: Right-click a photo to copy its file to another folder, reveal it in the system file browser, or delete it.
- Library: Collapse and expand folders in the sidebar to fold away their subfolders; the expanded layout is remembered between sessions.
- Library: Remove a folder from the library without deleting its files or edits, then restore it later from a Hidden section in the sidebar.
- Library: Filter the grid by color label or tag, combined with existing star and flag filters.
- Library: Group the grid into sections by date, rating, label, flag, camera, lens, tag, folder, or import.
- Library: Add or remove keyword tags on one or more selected photos, with matching suggestions, from both Library and Develop.
- Library: Rename or delete a tag across every photo that has it from a new Manage Tags dialog.
- Library: Sort the Library grid by capture date, import date, rating, filename, ISO, or focal length, in either direction.
- Updates: Automatically check for updates in the background and show a dismissible notice when a new version is available.
- Updates: Install updates from the app on Windows while preserving your library, settings, and shortcuts.
- Updates: Install updates from the app on macOS while preserving your library, settings, and shortcuts.

### Changed

- Develop: Adjust a mask's Temp, Tint, Hue, and Dehaze independently from the rest of the photo.
- Develop: Sharpen or reduce noise in a mask independently from the rest of the photo.
- Develop: Pan a zoomed photo with a middle-button drag, including while masking, so you can reposition before painting fine detail.
- Develop: Reorder masks in the mask list to control which one paints on top where they overlap.
- Develop: Start a linear or radial gradient mask in a single click, without first opening the brush tool.
- Develop: Rotate a radial gradient mask to any angle by dragging its rotation handle, so the ellipse can tilt to match your subject.
- Develop: Switch between Edit, Crop, and Mask workspaces to focus the Develop sidebar on the controls for your current task.
- Develop: Move a linear or radial gradient mask by dragging it directly, and adjust a radial mask's feather by dragging its inner ring.
- Develop: Choose Brush, Linear, Radial, Rectangle, Subject, or Background from compact Add, Subtract, and Intersect menus when refining a mask.
- Export: Photos export at maximum quality by default instead of a slightly lossy setting.
- Import: Burst frames are extracted to their own files by default when importing, so any single frame can be deleted independently.
- Library: Single-click a grid photo to select it; double-click to open it in Develop.
- Library: Groups can now be collapsed and reversed, and label and flag groups sort by color and workflow order instead of alphabetically.
- Library: See a colored border on labeled photos and dimmed rejected photos in the grid and filmstrip; ratings and flags now always show in the filmstrip.
- Library: Library filter changes keep the photo grid responsive while matching thumbnails load progressively.
- Performance: The app remains responsive while importing large photo collections.

### Fixed

- Develop: Before/after comparisons now keep the same crop and orientation on both sides.
- Develop: Switching to a before/after comparison now exits masking, so mask handles and the brush no longer draw over the compared image.
- Develop: Masks now stay on the image content they were applied to when the crop changes, instead of shifting or stretching.
- Library: Deleting multiple photos from disk no longer stalls the app on macOS.
- Library: Relink moved originals immediately from thumbnails or Develop when their saved location is no longer available.
- Updates: Checking for and downloading updates now succeeds instead of failing every time.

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
