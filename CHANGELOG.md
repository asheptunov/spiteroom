# Changelog

All notable user-facing changes to RawPhotoEditor are recorded here. The
format follows the spirit of Keep a Changelog, and release versions follow
SemVer with `vX.Y.Z` Git tags.

## Unreleased

### Added

- Updates (Windows): the "Update available" panel now has an **Install update**
  button that downloads the MSI, verifies it against the release `SHA256SUMS`,
  hands off to Windows Installer (`msiexec /passive`), and exits — a one-click
  in-app upgrade that preserves your catalog, settings, and keybindings (#183).
  The button is disabled with a reason on non-Windows platforms (macOS is
  #184); the release-page link remains as the manual path there.

### Changed

- Library: a **single click** on a grid photo now only selects it;
  **double-click** to open it in Develop (#191, matching Lightroom). Modifier
  clicks (Shift range, Cmd/Ctrl toggle) and the Develop filmstrip behave as
  before.

### Changed

- The editor stays responsive during a large import (#159): the library now
  merges each newly-imported photo into the view incrementally instead of
  reloading the entire catalog every frame (which was O(n) — ~48 ms/frame at
  5,000 photos — and cleared the thumbnail cache each time). You can switch to
  Develop and edit an already-imported photo without the import stalling the UI.

### Fixed

- Before/after comparison now shows the **same crop and orientation** on both
  halves — previously the "before" was rendered full-frame (uncropped) while
  "after" carried the crop, so the two didn't line up. Only the tonal/color
  edits differ between the halves now (#161).
- Release builds now verify the binary embeds its git commit — a release
  build that can't resolve a real git SHA fails at compile time instead of
  silently shipping `"unknown"`, and both installer pipelines check the
  built binary for a real SHA before packaging.

## 0.1.0 - 2026-07-13

### Added

- Release pipeline: the `release.yml` `publish` job now generates and
  publishes a `SHA256SUMS` asset alongside the MSI/DMG; `rpe-update` gains
  download-to-temp with SHA-256 verification against it (progress-reporting,
  hard failure + cleanup on mismatch) for the GUI update-download flow to
  build on (#182).
- GUI: **general settings persistence + Updates tab** — a new `settings.json`
  (roaming) holds an auto-check-for-updates toggle and the update channel,
  editable from a new Settings → Updates tab (the channel is shown read-only
  until a second channel exists). Local update-check state (last check,
  skipped version) persists separately under the local app-data dir.
- GUI: **manual check for updates** (#180) — File → Check for Updates (also
  bound to Ctrl/Cmd+Shift+K) and a "Check now" button in the Updates settings
  tab query GitHub for the latest release on a background thread. Reports one
  of three outcomes: up to date; a newer version available, with a release-
  notes summary and a button opening the GitHub release page in the browser;
  or the check failed, with the reason shown explicitly. The Updates tab also
  shows the last-checked time. Auto-check-on-startup and downloading/
  installing updates are separate, later work (#181–#185).
- Library: **filter bar for star rating and pick/reject** (#165) — above the
  grid, Lightroom-style: click a star for "rated N or more" by default, with
  Lightroom's ≥ / = / ≤ comparator toggle beside the stars for exact-count or
  at-most filtering; *Unrated* shows photos with no stars yet, and *Picked* /
  *Unflagged* / *Rejected* filter flag state. Filters compose with the
  sidebar's folder/import selection and also narrow the Develop filmstrip;
  every control is a toggle and *Clear* resets the bar.
- Import: **extract burst/roll frames to standalone files** (opt-in) — a
  multi-frame RAW burst can now be unpacked into one standalone, single-frame
  **DNG per frame** (bit-identical to the source frame), so each frame owns
  exactly one physical file and deleting one frame never touches the others.
  Enable it with the import dialog's *"Extract each frame to its own file"*
  checkbox or the CLI's `rpe import --extract-frames` (requires `--rolls=unpack`;
  costs ~N× the container's storage). When adding in place, the original burst
  container is moved to the Trash once every frame is verified; when copying,
  the frames land in the copy destination and the source is left untouched. Any
  per-frame failure rolls back and falls back to the shared-container behaviour,
  so a roll is never left half-extracted. Each extracted DNG embeds a preview
  and thumbnail JPEG, so it shows an image immediately in the Library grid and
  in external viewers (Finder/Quick Look, Lightroom).
- GUI: **multi-select in the Library grid and filmstrip** — plain click selects
  one, **Shift+click** selects the range from the last click, **Cmd/Ctrl+click**
  toggles one, and **Cmd/Ctrl+A** selects every visible photo (`Esc` collapses
  back to the active photo). Cull actions batch over the selection: with several
  photos selected, a rating or flag keystroke applies to all of them at once.
- GUI: **delete photos** — select one or more in the Library and press
  `Delete`/`Backspace` (or File → Delete Photo(s)…) for a Lightroom-style
  choice: **Remove from Catalog** (keeps the file) or **Delete from Disk**
  (moves the file to the OS Trash, recoverable). A file shared by several roll
  frames is only deleted once its last frame is removed, and files on an
  unavailable location (e.g. an unplugged external drive) are skipped rather
  than dropped from the catalog.
- GUI: **fullscreen the image in Develop** — press `F` to hide the filmstrip and
  controls sidebar and show only the photo edge-to-edge; press `F` again or
  `Esc` to exit. The binding lives in the keymap (`develop.toggle-fullscreen`)
  and is rebindable.
- Interop: read/write XMP sidecars (`<name>.xmp`) for Lightroom compatibility —
  round-trips star rating (`xmp:Rating`), color label (`xmp:Label`), white
  balance, the tone/color sliders, dehaze, Detail-panel sharpening, crop, and
  orientation through Adobe's `crs:`/`tiff:` namespaces. Parsing accepts both
  the attribute and element forms Lightroom emits and ignores unknown tags.
- GUI: developer debug overlay (top-left) showing frame timing/FPS, last
  render time, memory use, and build/version info. Toggle from Settings →
  Developer or Ctrl/Cmd+Shift+D.
- macOS DMG installer (universal): drag RawPhotoEditor to Applications;
  uninstall by moving it to the Trash.
- Catalog: each import run is now recorded as an import event; list with
  `rpe imports`, filter with `rpe list --import <id>` / `--untracked`, group
  with `rpe groups import`. Pre-existing photos fall into an `(untracked)`
  bucket.
- GUI: Library sidebar gains an Imports section — click an import to see just
  that run's photos; older photos appear under (untracked).
- Develop: 90° rotate left/right and mirror horizontal/vertical (Ctrl+[ /
  Ctrl+] / Ctrl+Shift+H / Ctrl+Shift+U), composing correctly with crop and
  straighten.
- Catalog: `rpe catalog info/check/backup/backups/restore` — CLI commands to
  inspect schema version and backups, run an integrity check, take a manual
  backup, and recover a corrupted catalog from backup.
- Catalog: a catalog that fails to open now shows a recovery screen (lists
  backups, restores one, retries) instead of silently quitting; a successful
  open that upgraded the schema shows a one-time banner naming the backup
  taken; "Back Up Catalog Now" and "Check Catalog Integrity…" menu items.
- Import: Lightroom-style import dialog with a thumbnail selection grid and
  per-import options.
- Import: imports run in the background with a progress bar and cancel; the
  library fills in live.
- Import: optional copy-to-folder file handling with dated subfolders,
  verified copies, and duplicate detection (same bytes are never copied twice).
- Import: burst/roll files (e.g. CR3 rolls) unpack into per-frame photos.
- Import: corrupt or partial files are reported and skipped instead of
  breaking the import.
- Library: folder sidebar mirroring where photos live on disk; the grid,
  filmstrip, and arrow-key navigation follow the selected folder.
- Library: relink missing originals — point at a moved file or folder and
  sibling photos are recovered by content match.
- Develop: raw develop pipeline (demosaic → white balance → color → tone →
  output) calibrated against Lightroom reference renders.
- Develop: exposure, contrast, highlights/shadows, whites/blacks,
  vibrance/saturation, temperature/tint, and dehaze sliders; Color and
  Monochrome profiles.
- Develop: Detail panel with capture sharpening on by default
  (amount/radius/detail/masking) and an Alt-drag masking overlay.
- Develop: crop with draggable rectangle, aspect-ratio presets with lock and
  flip, and straighten via corner rotate or ruler line.
- Develop: live preview with zoom and pan — fit ↔ 1:1 toggle, Ctrl+wheel /
  pinch zoom, click to zoom into a point.
- Develop: before/after compare — hold `\` for before, plus wipe and split
  views.
- Develop: live histogram (luma + RGB), undo/redo for all adjustments,
  double-click slider reset, and Shift fine-adjust.
- Develop: filmstrip with arrow-key photo navigation.
- Export: full-resolution JPEG export with labelled, determinate progress.
- Keyboard shortcuts are rebindable through a keymap config file.
- Raw formats: Sony ARW, Canon CR2/CR3, Nikon NEF, Fujifilm RAF (X-Trans),
  and DNG.
- Windows and macOS GUI builds; first Windows MSI installer with Start Menu
  entry and clean upgrades.
- Installed GUI launches write app logs and panic reports under the user's
  local app data logs directory.

### Changed

- Catalog: library filter/sort/paging now run in SQLite (`Catalog::query`),
  pushing the filter — and, for the common sorts, the ordering and page — into
  the database so large catalogs stay responsive without loading every asset
  into memory. Results are identical to the previous in-memory behavior.
- GUI: the rating keys (`1`–`5`) now **toggle** — pressing the digit an image
  already has clears the rating to 0 (Lightroom behavior), matching the star
  strip, which already toggled on click.

### Fixed

- Library: **burst frames extracted to DNGs now show a preview** instead of a
  grey "(no preview)" tile. Extracted frames store only the raw mosaic (no
  embedded JPEG), so when a file has no embedded preview the grid, filmstrip, and
  develop fallback now render a proxy straight from the raw sensor data. This
  also covers frames extracted before this change (no re-import needed) and any
  other preview-less RAW.
- Develop: the white-balance panel now shows the camera's as-shot
  temperature/tint in **both** As-shot and Custom modes (it previously showed a
  placeholder 5500/0 and hid the sliders in As-shot). Switching to Custom seeds
  from the as-shot reading, so As-shot ↔ Custom toggles with no visible change.
- GUI: Import moved into File → Import… (Ctrl/Cmd+Shift+I); opening it now
  shows the import dialog directly instead of launching the folder picker.
- Develop: crop mode now supports zoom and pan (Ctrl+scroll, Ctrl+=/-, Space)
  instead of being locked to fit; drag the crop rect's center anchor to move
  it, drag elsewhere to pan. The preview also keeps a gutter around the fit
  image in every mode, so the crop hint no longer overlaps the top handle.
- Portrait photos: thumbnails and previews now honor the camera's EXIF
  orientation instead of showing sideways.
- White balance: "As shot" and an equivalent custom temperature/tint now
  render the same.
- Develop photo scrubbing now preserves zoom across preview/render swaps and
  advances one photo per discrete mouse-wheel tick.
- Installed Windows builds create the default catalog under the user's local
  app data directory instead of trying to write beside the executable.
- Windows release builds use the GUI subsystem so normal app launches do not
  open a terminal window.

### Performance

- Slider drags re-render only the settings-dependent part of the pipeline, so
  the preview tracks smoothly even on large raws.

### Known limitations

- macOS builds are ad-hoc signed and not notarized — first launch requires
  right-click → Open (or clearing the quarantine attribute).
- Windows installers are unsigned until code-signing credentials are added.
- Updates are manual: install newer versions from GitHub Releases.
- A first-run catalog selector is a planned follow-up.
