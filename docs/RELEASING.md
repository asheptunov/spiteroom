# Releasing RawPhotoEditor

This project ships user-facing builds from SemVer tags named `vX.Y.Z`. The
first supported distribution channel is GitHub Releases with a Windows MSI
installer for `rpe-gui`. Installer builds use WiX Toolset 7 via `wix build`.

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
- Windows installers are unsigned until signing credentials are available; note
  the expected Windows warning in release notes.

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

## Installed app data and upgrades

The installed Windows GUI uses per-user writable locations:

- Catalog and local app data: `%LOCALAPPDATA%\RawPhotoEditor\catalog.rpedb`
- Logs and panic reports: `%LOCALAPPDATA%\RawPhotoEditor\logs\`
- Keybindings and roaming settings: `%APPDATA%\RawPhotoEditor\keybindings.txt`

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
2. Run it with a SemVer version such as `0.1.0`; manual runs build artifacts without publishing a GitHub Release.
3. Download the `raw-photo-editor-windows-msi` artifact.
4. Install it on a clean Windows machine or VM.
5. Confirm RawPhotoEditor starts from the Start Menu and appears in Windows
   Installed apps.
6. Uninstall it from Windows Installed apps and confirm the app is removed.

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
7. Confirm the GitHub Release contains the Windows MSI and the changelog notes.
8. Smoke-test the published MSI on Windows.

## Rollback

If a release is broken, mark the GitHub Release as a prerelease or delete the
asset, then cut a patch release. Do not retag a different commit with the same
version after the tag has been pushed.
