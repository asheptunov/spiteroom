# Releasing Spiteroom

This project ships user-facing builds from SemVer tags named `vX.Y.Z`. Build
artifacts are packaged as a GitHub Release (two installers for `rpe-gui`: a
Windows MSI, built with WiX Toolset 7 via `wix build`, and a macOS DMG — an
Apple Silicon (arm64) `Spiteroom.app` you drag to `/Applications`,
assembled by `scripts/make_macos_bundle.sh`).

The website and app use public [GitHub Releases](https://github.com/asheptunov/spiteroom/releases). Older installations discover v0.5.0 through the frozen GitLab project 84483823. Keep its final release, packages, and checksums readable.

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
  `xattr -dr com.apple.quarantine /Applications/Spiteroom.app`).

## Changelog policy

The versioned `CHANGELOG.md` section is the source for published release notes,
but PR authors do not edit its prose directly. Each user-visible PR adds a
structured fragment and an independent semantic review under `release-notes/`;
all other PRs declare `release-impact: none - <reason>`.

The dependency-free compiler enforces the objective contract and renders
`Unreleased`:

```bash
python scripts/release_notes.py check
python scripts/release_notes.py render-unreleased
python scripts/release_notes.py review-packet --fragment <issue-or-pr>
```

The semantic reviewer follows [`RELEASE_NOTES.md`](RELEASE_NOTES.md), sees the
whole release context, and returns exact proposed rewrites, merges, or omission
reasons. Its approval is content-addressed and becomes stale after any prose
change. Before release, generate a version-wide packet, curate the complete
set, and commit a passing review at
`release-notes/reviews/versions/X.Y.Z.json`.

Installer caveats live in the changelog exactly once. The publisher does not
append duplicate warning prose.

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
$runtimeDir = Join-Path $targetDir "release"
python -m pip install onnx==1.23.2 onnxconverter-common==1.16.0 numpy==2.5.3
python scripts/prepare_denoise_bundle.py --source "$targetDir/denoise-source" --output "$runtimeDir/scunet-fp16.onnx"
New-Item -ItemType Directory -Force target\wix | Out-Null
& $wix build -acceptEula wix7 -arch x64 `
  -d ProductVersion=$version `
  -d SourceExe=$sourceExe `
  -d SourceRuntimeDir=$runtimeDir `
  -ext WixToolset.UI.wixext `
  -out "target\wix\Spiteroom-$version-x64.msi" `
  "wix\Spiteroom.wxs"
```

Install and uninstall the generated MSI from an elevated shell. Resolve the MSI
path first so PowerShell passes a normal absolute path to Windows Installer:

```powershell
$msi = (Resolve-Path "target\wix\Spiteroom-0.1.0-x64.msi").Path
Start-Process msiexec.exe -ArgumentList @("/i", $msi) -Wait
Start-Process msiexec.exe -ArgumentList @("/x", $msi) -Wait
```

You can also install by double-clicking the MSI and uninstall through Windows
Installed apps.

### Testing the in-app one-click update (#183)

The Updates settings tab's **Install update** button downloads the MSI, verifies
it against the release `SHA256SUMS`, launches `msiexec /i <msi> /passive`, and
exits. Exercise it end-to-end locally with two MSIs of different versions and a
stub feed — no GitHub round-trip, since the feed base URL and asset URLs are
overridable via `RPE_UPDATE_FEED_BASE_URL`.

1. **Build two MSIs**, a lower installed version and a higher "update", using
   the `wix build` command above with `-d ProductVersion=0.1.0` and
   `-d ProductVersion=0.2.0` (any lower < higher pair works). Put the higher
   MSI and a matching `SHA256SUMS` in one directory to serve as the "release":

   ```powershell
   $rel = "target\stub-release"
   New-Item -ItemType Directory -Force $rel | Out-Null
   Copy-Item "target\wix\Spiteroom-0.2.0-x64.msi" $rel
   # SHA256SUMS must use `shasum -a 256 --text` shape: `<hex><2 spaces><name>`
   $h = (Get-FileHash "$rel\Spiteroom-0.2.0-x64.msi" -Algorithm SHA256).Hash.ToLower()
   "$h  Spiteroom-0.2.0-x64.msi" | Set-Content -Encoding ascii "$rel\SHA256SUMS"
   ```

2. **Install the lower version** (`msiexec /i` per above) so a real product is
   registered in Windows Installed apps.

3. **Serve the stub release** so the feed's `/releases/latest` returns the 0.2.0
   release JSON (tag `v0.2.0`, `html_url`, and two assets — the MSI and
   `SHA256SUMS` — with `browser_download_url`s pointing back at the same server)
   and the asset URLs serve the files from step 1. A tiny static server plus a
   hand-written `releases/latest` JSON is enough; point the app at it with
   `RPE_UPDATE_FEED_BASE_URL=http://127.0.0.1:<port>`.

4. **Run the installed lower version** under that env var, open
   **Settings → Updates → Check now**, confirm it reports v0.2.0 available, then
   click **Install update**. Expect: a download-progress line, then the passive
   `msiexec` UI, then the app closes. After the installer finishes, relaunch
   from the Start Menu and confirm the version is now 0.2.0.

5. **Confirm data is preserved:** the catalog
   (`%LOCALAPPDATA%\Spiteroom\catalog.rpedb`), logs, roaming settings, and
   keybindings (`%APPDATA%\Spiteroom\`) are untouched by the
   `MajorUpgrade` — see "Installed app data and upgrades" below.

**Relaunch story:** the app does *not* auto-relaunch after the update. Because
the MSI's `MajorUpgrade` removes the old product and installs the new one, a
helper spawned from the old install would race its own uninstall; the Start Menu
/ desktop shortcut the MSI (re)creates is the correct, race-free entry point.

## Local DMG testing

Local DMG builds run on macOS and use only the base toolchain (`lipo`,
`codesign`, `hdiutil` ship with Xcode command-line tools).

**macOS releases are Apple Silicon (arm64) only.** `ort` (ONNX Runtime) dropped
its `x86_64-apple-darwin` binaries as of 2.0.0-rc.12, so the Intel target no
longer links and no universal binary can be produced. Do not reinstate the
x86_64 leg without first confirming that `ort` ships an x86_64 macOS runtime
again. `.github/workflows/release.yml` builds `aarch64-apple-darwin` only, and
`scripts/make_macos_bundle.sh` names the DMG for the arch its input binary
actually contains (from `lipo -archs`), so a release DMG is
`Spiteroom-X.Y.Z-arm64.dmg` with no rename step.

The suffix is cosmetic to installed clients: `rpe_update`'s `select_asset`
(`crates/rpe-update/src/asset.rs`) matches release assets by file extension
only. It must still match the `SHA256SUMS` line, which is keyed by the bare
filename, so checksum the file the script actually wrote.

```bash
version="0.1.0"

cargo build -p rpe-gui --release
python3 scripts/check_git_sha.py target/release/rpe-gui
bash scripts/make_macos_bundle.sh \
  --version "$version" \
  --binary target/release/rpe-gui \
  --out-dir target/macos
```

The script assembles `target/macos/dmg-stage/Spiteroom.app` (ad-hoc
signed), then produces `target/macos/Spiteroom-$version-<arch>.dmg` and
prints the path it wrote. The `cargo build --release` above is native, so
`<arch>` is `arm64` on an Apple Silicon mac. Verify it:

```bash
plutil -lint target/macos/dmg-stage/Spiteroom.app/Contents/Info.plist
codesign --verify --strict --verbose=2 target/macos/dmg-stage/Spiteroom.app

hdiutil attach "target/macos/Spiteroom-$version-arm64.dmg"
ls /Volumes/Spiteroom                        # Spiteroom.app, Applications
open /Volumes/Spiteroom/Spiteroom.app   # GUI launches
hdiutil detach /Volumes/Spiteroom
```

Install by dragging `Spiteroom.app` onto the `Applications` symlink in the
mounted volume. Because the app is ad-hoc signed and not notarized, macOS
Gatekeeper blocks it on first launch: right-click the app → **Open**, or clear
the quarantine attribute with
`xattr -dr com.apple.quarantine /Applications/Spiteroom.app`. Uninstall by
dragging the app to the Trash (see per-user data below for full cleanup).

### Testing the in-app one-click update (#184)

The Updates settings tab's **Install update** button downloads the DMG, verifies
it against the release `SHA256SUMS`, then hands off to a small `/bin/sh` swap
script and exits. The script waits for the app to quit, `hdiutil attach`es the
DMG, stages the new `Spiteroom.app` next to the installed one, swaps it in
by rename, detaches, and relaunches the new version. Exercise it end-to-end
with two DMGs of different versions and a stub feed — no GitHub round-trip,
since the feed base URL and asset URLs are overridable via
`RPE_UPDATE_FEED_BASE_URL`.

1. **Build two DMGs**, a lower installed version and a higher "update", with
   `scripts/make_macos_bundle.sh` (see "Local DMG testing" above) — e.g.
   `--version 0.1.0` and `--version 0.2.0` (any lower < higher pair works). Put
   the higher DMG and a matching `SHA256SUMS` in one directory to serve as the
   "release":

   ```bash
   rel="target/stub-release"
   mkdir -p "$rel"
   cp "target/macos/Spiteroom-0.2.0-arm64.dmg" "$rel/"
   # SHA256SUMS uses `shasum -a 256` shape: `<hex><2 spaces><name>`
   ( cd "$rel" && shasum -a 256 Spiteroom-0.2.0-arm64.dmg > SHA256SUMS )
   ```

2. **Install the lower version** by mounting its DMG and dragging
   `Spiteroom.app` to `/Applications` (or `~/Applications` — the swap
   resolves the *running* bundle, so test a non-`/Applications` install too).

3. **Serve the stub release** so the feed's `/releases/latest` returns the 0.2.0
   release JSON (tag `v0.2.0`, `html_url`, and two assets — the DMG and
   `SHA256SUMS` — with `browser_download_url`s pointing back at the same server)
   and the asset URLs serve the files from step 1. A tiny static server plus a
   hand-written `releases/latest` JSON is enough; point the app at it with
   `RPE_UPDATE_FEED_BASE_URL=http://127.0.0.1:<port>`.

4. **Run the installed lower version** under that env var, open
   **Settings → Updates → Check now**, confirm it reports v0.2.0 available, then
   click **Install update**. Expect: a download-progress line, then the app
   closes, and a moment later the new version relaunches itself. Confirm
   **About/version is now 0.2.0**, and that the app relaunched **without a
   Gatekeeper first-launch block** (see below).

5. **Confirm data is preserved:** the per-user directory
   `~/Library/Application Support/Spiteroom/` (catalog `catalog.rpedb`,
   `logs/`, keybindings) is untouched by the swap — the script only replaces the
   `.app` bundle, never the app-support folder. See "Installed app data and
   upgrades" below.

**Relaunch story:** unlike Windows, the macOS swap *does* auto-relaunch. It is
safe because the swap script waits for the app's PID to exit before it renames
the bundle, so nothing races the running Mach-O, and it `open`s the freshly
swapped bundle at the end. The swap stages to a `*.new` sibling and swaps by
rename, so a half-copied bundle is impossible and any failure before the final
rename leaves the current install untouched.

**Gatekeeper:** the app is ad-hoc signed and not notarized, so a *drag-installed*
bundle from a downloaded DMG is quarantined and blocked on first launch (right-
click → **Open**, or clear `com.apple.quarantine`, as in "Local DMG testing"
above). The one-click swap is different: the app's own HTTP download does not
set `com.apple.quarantine` on the DMG, and the bundle is copied out of the
attached image by our script rather than by a quarantining agent, so the swapped
bundle launches without the first-launch block. **Verified on macOS hardware
(#184):** a stub-served 0.2.0 DMG downloaded by the app carried no
`com.apple.quarantine`; after the swap, the installed
`Spiteroom.app` reported `CFBundleShortVersionString` 0.2.0, had **no
quarantine attribute** (so it relaunched without the first-launch block), and
`codesign --verify --strict` still passed (the ad-hoc signature copied intact).
`~/Library/Application Support/Spiteroom/` was untouched — the swap only
ever renames the `.app` bundle.

## Installed app data and upgrades

The installed Windows GUI uses per-user writable locations:

- Catalog and local app data: `%LOCALAPPDATA%\Spiteroom\catalog.rpedb`
- Logs and panic reports: `%LOCALAPPDATA%\Spiteroom\logs\`
- Keybindings and roaming settings: `%APPDATA%\Spiteroom\keybindings.txt`

The installed macOS GUI keeps all per-user state under one directory:

- Catalog, logs, panic reports, and keybindings:
  `~/Library/Application Support/Spiteroom/` (catalog `catalog.rpedb`,
  `logs/`, and keybindings).

Uninstalling by dragging `Spiteroom.app` to the Trash leaves that folder in
place. Deleting `~/Library/Application Support/Spiteroom/` is the full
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

Use the release workflow's manual dispatch to build and test installers without
releasing them:

1. Open the `Release` workflow in GitHub Actions.
2. Run it with the workspace version in `Cargo.toml`, such as `0.6.1`; any other
   version is rejected. A version that is already published works too, and is
   tested as an upgrade from the one before it. Manual runs build artifacts
   without publishing a GitHub Release (the `publish` job is skipped).
3. Confirm both the `spiteroom-windows-msi` and
   `spiteroom-macos-dmg` artifacts are produced, and that both
   `Installer check` jobs pass (see [Installer check](#installer-check)).
4. Windows: download the MSI, install it on a clean Windows machine or VM,
   confirm Spiteroom starts from the Start Menu and appears in Windows
   Installed apps, then uninstall it and confirm the app is removed.
5. macOS: download the DMG, mount it, drag `Spiteroom.app` to
   `Applications`, launch it (right-click → Open on first launch), and confirm
   it runs on Apple Silicon; uninstall by moving it to the Trash. (Intel macOS
   is no longer supported — see "Local DMG testing" above.)

## Installer check

Every run of the `Release` workflow, by tag or by hand, tests the two installers
it just built, on `windows-2025` and on `macos-15` (Apple Silicon). `publish`
waits for both jobs, so if one fails there is no draft. Each job:

1. Finds the highest published version below the new one, downloads its installer
   and checks it against that release's `SHA256SUMS`. Drafts and prereleases
   don't count. The job fails if no lower version is published, which only
   applies to 0.1.0, the first release.
2. Installs and opens that version, then saves a collection in its catalog.
3. Installs the new version over it and opens that.
4. Fails if a window doesn't open or closes by itself, if the new version's log
   lacks its version and commit or contains `ERROR` or `panic`, or if the
   collection is gone. On Windows it also checks that only the new version is
   listed as installed and that the settings folder is still there.

The job log shows the app log of both versions and the SHA-256 of each installer.

The check does not cover the Windows and macOS warnings about unsigned apps, real
graphics drivers (both machines draw in software), the Start Menu shortcut,
uninstalling, or the in-app update.

If a job failed because a download or a machine did, use **Re-run failed jobs**.
Do the same if a macOS job was cancelled after 15 minutes without starting:
GitHub had no Mac free. A re-run keeps the installers that were already built. If the app failed, fix `main`
and release a new patch version.

## Tag release checklist

1. Confirm `main` is green.
2. Review the complete `Unreleased` packet, merge or omit entries deliberately,
   and iterate until the semantic editor passes it.
3. Promote the generated section to `X.Y.Z - YYYY-MM-DD` and store the passing
   review at `release-notes/reviews/versions/X.Y.Z.json`. Move the consumed
   fragments and their reviews under `release-notes/archive/X.Y.Z/` so they
   remain auditable but no longer render into the next `Unreleased` section.
4. Confirm `Cargo.toml` workspace version is `X.Y.Z` and run
   `python scripts/release_notes.py check`.
5. Open and merge the release-prep PR.
6. Start the `CI` workflow by hand on the exact commit you will tag, and wait for
   it to pass. It runs the release build's format, lint, test and Lightroom
   comparison checks on Linux, plus clippy on macOS, and publishes nothing. The
   automatic run on `main` is not enough, because it skips macOS:

   ```bash
   gh workflow run ci.yml --ref main
   gh run list --workflow ci.yml --event workflow_dispatch --commit "$(git rev-parse origin/main)"
   ```

   If the macOS job was cancelled after 15 minutes without starting, GitHub had no
   Mac free. Don't tag until the check has passed: rerun that job, or run
   `RUSTFLAGS="-D warnings" cargo clippy --workspace --all-targets` on a Mac at
   that commit. If a check failed, fix `main` first and don't tag. A
   green run on an earlier commit doesn't count.
7. Create and push the tag:

   ```powershell
   git tag vX.Y.Z
   git push origin vX.Y.Z
   ```

8. Watch the `Release` workflow.
9. Confirm the draft GitHub Release contains both the Windows MSI and the macOS DMG
   plus the changelog notes.
10. Confirm that both `Installer check` jobs of that run passed, and look for `WARN`
    lines in the app logs they print. A `WARN` doesn't fail the job. Don't publish
    until you know what caused it, unless the previous version logs it too. The
    jobs replace installing, opening and upgrading
    by hand on both systems. If the release changes signing, graphics startup, the
    Start Menu shortcut, uninstalling or the in-app update, try that part of the
    draft by hand, because [the jobs don't cover it](#installer-check). If the
    installers were not built by the `Release` workflow, nothing has tested them:
    install and open both by hand.
11. Download all draft assets, which include `SHA256SUMS`, into an empty directory and run `sha256sum -c SHA256SUMS` there (`shasum -a 256 -c SHA256SUMS` on macOS). Both installers must say `OK`. Then publish the reviewed draft with `gh release edit vX.Y.Z --draft=false --latest`.
12. Check the anonymous GitHub latest-release endpoint, both website download links, and the app update check.

## Rollback

Mark a broken GitHub release as a prerelease and select the prior working stable version as latest. Publish a corrected patch under a fresh tag. Preserve the legacy bridge installers.

Reinstalling an older version does not downgrade catalogs. Tell users to open
the pre-upgrade backup, and that later changes stay in the newer catalog: see
[Going back to an older version](CATALOG-COMPAT.md#going-back-to-an-older-version).
Say the same in the release notes of a version that changes the catalog format,
and run [the upgrade rehearsal](../scripts/upgrade-rehearsal/README.md) on the
candidate.
