# Changelog

## 9.9.9

### Added

- Import: extract burst/roll frames to standalone files by unpacking one bit-identical DNG per frame, moving the original container to the Trash after verification, rolling back every per-frame failure, and embedding JPEG previews for Finder/Quick Look.
- GUI: delete photos through Remove from Catalog or Delete from Disk, which moves files to the OS Trash while reference-counting shared roll containers and preserving unavailable originals.
- GUI: fullscreen the image in Develop with `F`; the binding lives in the keymap as `develop.toggle-fullscreen` and is rebindable.
- Interop: read/write XMP sidecars while round-tripping xmp:Rating, xmp:Label, white balance, tone and color sliders, sharpening, crop, and orientation through Adobe crs:/tiff: namespaces.
- Catalog: use `rpe catalog info/check/backup/backups/restore` to inspect schema versions, run integrity checks, create backups, and recover corrupted catalogs.

### Changed

- Catalog: library filter/sort/paging now run in SQLite so common queries avoid loading every asset into memory.

### Performance

- Slider drags re-render only the settings-dependent part of the pipeline, so the preview tracks smoothly even on large raws.

### Known limitations

- macOS builds are ad-hoc signed and not notarized; first launch requires clearing the quarantine attribute.
- Windows installers are unsigned until code-signing credentials are added.
- A first-run catalog selector is a planned follow-up.
