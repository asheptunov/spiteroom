# Changelog

All notable user-facing changes to RawPhotoEditor are recorded here. The
format follows the spirit of Keep a Changelog, and release versions follow
SemVer with `vX.Y.Z` Git tags.

## Unreleased

### Added

- Initial release process: curated changelog, release checklist, and Windows
  installer automation.
- Installed GUI launches now write app logs and panic reports under the user's
  local app data logs directory.

### Fixed

- Develop photo scrubbing now preserves zoom across preview/render swaps and
  advances one photo per discrete mouse-wheel tick.
- Installed Windows builds now create the default catalog under the user's local
  app data directory instead of trying to write beside the executable.
- Windows release builds use the GUI subsystem so normal app launches do not
  open a terminal window.

### Known limitations

- Windows installers are unsigned until code-signing credentials are added.
- Updates are manual: install newer versions from GitHub Releases.
- macOS packaging and a first-run catalog selector are planned follow-ups.

## 0.1.0 - TBD

### Added

- First Windows installer release for RawPhotoEditor.
