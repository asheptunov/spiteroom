# Releasing RawPhotoEditor

This project ships user-facing builds from SemVer tags named `vX.Y.Z`. The
distribution channel is GitHub Releases, with two installer artifacts for
`rpe-gui`: a Windows MSI (built with WiX Toolset 7 via `wix build`) and a macOS
DMG (a universal `RawPhotoEditor.app` you drag to `/Applications`, assembled by
`scripts/make_macos_bundle.sh`).

## Release policy

- Keep the workspace version in `Cargo.toml` aligned with the release tag
  without the leading `v`.
- Use `v0.x.y` while the catalog format, UI workflows, and packaging surface
  are still settling.
- Bump patch versions for bug fixes and packaging fixes.
- Bump minor versions for new user-facing features, workflow changes, or file
  format changes that remain backward-compatible.
- Do not cut a release from a red `main`.
- Before tagging or running a manual dry-run, `CHANGELOG.md` must contain a
  non-empty `## X.Y.Z` section for the current workspace version. CI runs
  `scripts/release_metadata.py` so this fails during PR review rather than
  halfway through release packaging.
- Installers are unsigned/un-notarized until signing credentials are available;
  note the expected first-launch warnings in release notes. Windows shows an
  unknown-publisher warning; macOS Gatekeeper blocks the app on first launch
  (open it with right-click → Open, or clear the quarantine attribute with
  `xattr -dr com.apple.quarantine /Applications/RawPhotoEditor.app`).

## Changelog policy

`CHANGELOG.md` is the source of truth for user-facing release notes. PRs that
add, remove, or materially change user-visible behavior must either update the
`Unreleased` section or state why no changelog entry is needed.

Use short entries written for users:

- `Added` for new features or supported workflows.
- `Changed` for behavior, UI, or compatibility changes.
- `Fixed` for user-visible bugs.
- `Removed` for removed behavior.
- `Known limitations` for release caveats such as unsigned installers.

## Local MSI testing

Local MSI builds require WiX Toolset 7. If `wix.exe` is not on `PATH`, set
`$wix` to the full executable path. WiX v7 requires accepting its EULA; use
`-acceptEula wix7` per command or run `wix eula accept wix7` once per
user/machine after confirming the OSMF terms for your use.

```powershell
$version = "0.1.0"
$wix = "C:\Program Files\WiX Toolset v7.0\bin\wix.exe"

cargo build -p rpe-gui --release
$targetDir = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).target_directory
$sourceExe = Join-Path $targetDir "release\rpe-gui.exe"
python scripts/check_git_sha.py $sourceExe
New-Item -ItemType Directory -Force target\wix | Out-Null
& $wix build -acceptEula wix7 -arch x64 `
  -d ProductVersion=$version `
  -d SourceExe=$sourceExe `
  -ext WixToolset.UI.wixext `
  -out "target\wix\RawPhotoEditor-$version-x64.msi" `
  "wix\RawPhotoEditor.wxs"
```

Install and uninstall the generated MSI from an elevated shell. Resolve the MSI
path first so PowerShell passes a normal absolute path to Windows Installer:

```powershell
$msi = (Resolve-Path "target\wix\RawPhotoEditor-0.1.0-x64.msi").Path
Start-Process msiexec.exe -ArgumentList @("/i", $msi) -Wait
Start-Process msiexec.exe -ArgumentList @("/x", $msi) -Wait
```

You can also install by double-clicking the MSI and uninstall through Windows
Installed apps.

## Local DMG testing

Local DMG builds run on macOS and use only the base toolchain (`lipo`,
`codesign`, `hdiutil` ship with Xcode command-line tools). A single-arch local
build is fine for testing the bundle; the release workflow produces the
universal binary.

```bash
version="0.1.0"

cargo build -p rpe-gui --release
python3 scripts/check_git_sha.py target/release/rpe-gui
bash scripts/make_macos_bundle.sh \
  --version "$version" \
  --binary target/release/rpe-gui \
  --out-dir target/macos
```

The script assembles `target/macos/dmg-stage/RawPhotoEditor.app` (ad-hoc
signed), then produces
`target/macos/RawPhotoEditor-$version-universal.dmg`. Verify it:

```bash
plutil -lint target/macos/dmg-stage/RawPhotoEditor.app/Contents/Info.plist
codesign --verify --strict --verbose=2 target/macos/dmg-stage/RawPhotoEditor.app

hdiutil attach "target/macos/RawPhotoEditor-$version-universal.dmg"
ls /Volumes/RawPhotoEditor                        # RawPhotoEditor.app, Applications
open /Volumes/RawPhotoEditor/RawPhotoEditor.app   # GUI launches
hdiutil detach /Volumes/RawPhotoEditor
```

Install by dragging `RawPhotoEditor.app` onto the `Applications` symlink in the
mounted volume. Because the app is ad-hoc signed and not notarized, macOS
Gatekeeper blocks it on first launch: right-click the app → **Open**, or clear
the quarantine attribute with
`xattr -dr com.apple.quarantine /Applications/RawPhotoEditor.app`. Uninstall by
dragging the app to the Trash (see per-user data below for full cleanup).

## Installed app data and upgrades

The installed Windows GUI uses per-user writable locations:

- Catalog and local app data: `%LOCALAPPDATA%\RawPhotoEditor\catalog.rpedb`
- Logs and panic reports: `%LOCALAPPDATA%\RawPhotoEditor\logs\`
- Keybindings and roaming settings: `%APPDATA%\RawPhotoEditor\keybindings.txt`

The installed macOS GUI keeps all per-user state under one directory:

- Catalog, logs, panic reports, and keybindings:
  `~/Library/Application Support/RawPhotoEditor/` (catalog `catalog.rpedb`,
  `logs/`, and keybindings).

Uninstalling by dragging `RawPhotoEditor.app` to the Trash leaves that folder in
place. Deleting `~/Library/Application Support/RawPhotoEditor/` is the full
cleanup.

The command-line catalog path remains available for development and explicit
catalog testing. Keybindings still support `RPE_KEYBINDINGS` and
`RPE_CONFIG_DIR` overrides.

The MSI `ProductVersion` is set from the release version and appears in Windows
Installed apps. The installer uses a stable `UpgradeCode` plus `MajorUpgrade`,
so installing a higher version removes the older installed product during the
upgrade. Same-version local dry-runs also replace earlier test installs instead
of accumulating duplicate Installed apps entries.

## Dry-run packaging

Use the release workflow's manual dispatch before the first real tag release:

1. Open the `Release` workflow in GitHub Actions.
2. Run it with a SemVer version such as `0.1.0`; manual runs build artifacts
   without publishing a GitHub Release (the `publish` job is skipped).
3. Confirm both the `raw-photo-editor-windows-msi` and
   `raw-photo-editor-macos-dmg` artifacts are produced.
4. Windows: download the MSI, install it on a clean Windows machine or VM,
   confirm RawPhotoEditor starts from the Start Menu and appears in Windows
   Installed apps, then uninstall it and confirm the app is removed.
5. macOS: download the DMG, mount it, drag `RawPhotoEditor.app` to
   `Applications`, launch it (right-click → Open on first launch), and confirm
   it runs on both Apple Silicon and Intel; uninstall by moving it to the Trash.

## Tag release checklist

1. Confirm `main` is green.
2. Move relevant `CHANGELOG.md` entries from `Unreleased` to `X.Y.Z - YYYY-MM-DD`.
3. Confirm `Cargo.toml` workspace version is `X.Y.Z`.
4. Open and merge the release-prep PR.
5. Create and push the tag:

   ```powershell
   git tag vX.Y.Z
   git push origin vX.Y.Z
   ```

6. Watch the `Release` workflow.
7. Confirm the GitHub Release contains both the Windows MSI and the macOS DMG
   plus the changelog notes.
8. Smoke-test the published MSI on Windows and the DMG on macOS.

## Rollback

If a release is broken, mark the GitHub Release as a prerelease or delete the
asset, then cut a patch release. Do not retag a different commit with the same
version after the tag has been pushed.
