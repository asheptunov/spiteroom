# Releasing RawPhotoEditor

This project ships user-facing builds from SemVer tags named `vX.Y.Z`. Build
artifacts are packaged as a GitHub Release (two installers for `rpe-gui`: a
Windows MSI, built with WiX Toolset 7 via `wix build`, and a macOS DMG — an
Apple Silicon (arm64) `RawPhotoEditor.app` you drag to `/Applications`,
assembled by `scripts/make_macos_bundle.sh`).

The **update feed and client downloads** are a separate, public mirror:
<https://gitlab.com/asheptunov/spiteroom-releases> (GitLab project ID
`84483823`). `asheptunov/raw-photo-editor` is private, so unauthenticated
requests against its GitHub API/assets 404 (#216) — every installed client
checks and downloads from the GitLab mirror instead, never GitHub. **Every
release must be published to both places**: the GitHub Release is the
canonical source artifact and packaging record; the GitLab mirror release is
what installed clients actually see. See "Publish to the GitLab mirror" below.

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
   Copy-Item "target\wix\RawPhotoEditor-0.2.0-x64.msi" $rel
   # SHA256SUMS must use `shasum -a 256 --text` shape: `<hex><2 spaces><name>`
   $h = (Get-FileHash "$rel\RawPhotoEditor-0.2.0-x64.msi" -Algorithm SHA256).Hash.ToLower()
   "$h  RawPhotoEditor-0.2.0-x64.msi" | Set-Content -Encoding ascii "$rel\SHA256SUMS"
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
   (`%LOCALAPPDATA%\RawPhotoEditor\catalog.rpedb`), logs, roaming settings, and
   keybindings (`%APPDATA%\RawPhotoEditor\`) are untouched by the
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
`RawPhotoEditor-X.Y.Z-arm64.dmg` with no rename step.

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

The script assembles `target/macos/dmg-stage/RawPhotoEditor.app` (ad-hoc
signed), then produces `target/macos/RawPhotoEditor-$version-<arch>.dmg` and
prints the path it wrote. The `cargo build --release` above is native, so
`<arch>` is `arm64` on an Apple Silicon mac. Verify it:

```bash
plutil -lint target/macos/dmg-stage/RawPhotoEditor.app/Contents/Info.plist
codesign --verify --strict --verbose=2 target/macos/dmg-stage/RawPhotoEditor.app

hdiutil attach "target/macos/RawPhotoEditor-$version-arm64.dmg"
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

### Testing the in-app one-click update (#184)

The Updates settings tab's **Install update** button downloads the DMG, verifies
it against the release `SHA256SUMS`, then hands off to a small `/bin/sh` swap
script and exits. The script waits for the app to quit, `hdiutil attach`es the
DMG, stages the new `RawPhotoEditor.app` next to the installed one, swaps it in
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
   cp "target/macos/RawPhotoEditor-0.2.0-arm64.dmg" "$rel/"
   # SHA256SUMS uses `shasum -a 256` shape: `<hex><2 spaces><name>`
   ( cd "$rel" && shasum -a 256 RawPhotoEditor-0.2.0-arm64.dmg > SHA256SUMS )
   ```

2. **Install the lower version** by mounting its DMG and dragging
   `RawPhotoEditor.app` to `/Applications` (or `~/Applications` — the swap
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
   `~/Library/Application Support/RawPhotoEditor/` (catalog `catalog.rpedb`,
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
`RawPhotoEditor.app` reported `CFBundleShortVersionString` 0.2.0, had **no
quarantine attribute** (so it relaunched without the first-launch block), and
`codesign --verify --strict` still passed (the ad-hoc signature copied intact).
`~/Library/Application Support/RawPhotoEditor/` was untouched — the swap only
ever renames the `.app` bundle.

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
   it runs on Apple Silicon; uninstall by moving it to the Trash. (Intel macOS
   is no longer supported — see "Local DMG testing" above.)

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
6. Create and push the tag:

   ```powershell
   git tag vX.Y.Z
   git push origin vX.Y.Z
   ```

7. Watch the `Release` workflow.
8. Confirm the GitHub Release contains both the Windows MSI and the macOS DMG
   plus the changelog notes.
9. Smoke-test the published MSI on Windows and the DMG on macOS.
10. Publish the same release to the GitLab mirror (below) — installed clients
    never see a release that only exists on GitHub.

## Publish to the GitLab mirror

Every tagged release must also land on the public mirror
(<https://gitlab.com/asheptunov/spiteroom-releases>), or installed clients'
update checks won't see it. There is no hosted-CI automation for this yet
(`GITLAB_TOKEN` secret + a mirror-publish job on `release.yml` is future work,
and Actions is billing-blocked anyway — see #216) — do it manually with
`glab` after the GitHub Release is confirmed:

1. Get `glab` authenticated as a GitLab account with at least Developer role
   on the mirror project (`glab auth status`; on Windows the binary may not
   be on `PATH` — `%LOCALAPPDATA%\Programs\glab\glab.exe`).
2. Download the release assets from the GitHub Release (`gh release download
   vX.Y.Z --repo asheptunov/raw-photo-editor --dir <dir>`): the MSI, the DMG,
   and `SHA256SUMS`.
3. Create the GitLab release from a local checkout of the mirror repo,
   attaching all three files. GitLab releases need a tag; the mirror is
   releases-only, so tag its default branch (`main`) — the commit content is
   irrelevant:

   ```powershell
   glab release create vX.Y.Z --repo asheptunov/spiteroom-releases --ref main `
     -F changelog-notes.md `
     <dir>\RawPhotoEditor-X.Y.Z-x64.msi `
     <dir>\RawPhotoEditor-X.Y.Z-arm64.dmg `
     <dir>\SHA256SUMS
   ```

   With `--repo`, this runs from any directory — a local clone of the mirror is
   not required, so step 3's checkout is optional. Use the DMG's actual
   filename; releases are arm64-only (see "Local DMG testing").

   Use the same release notes as the GitHub Release (e.g. `gh release view
   vX.Y.Z --repo asheptunov/raw-photo-editor --json body -q .body` as
   `-F`'s input) so both hosts show identical notes.
4. Verify the assets download unauthenticated (no ambient `glab`/`gh`
   credentials in the checking shell):

   ```bash
   curl -sIL "https://gitlab.com/asheptunov/spiteroom-releases/-/releases/vX.Y.Z/downloads/RawPhotoEditor-X.Y.Z-x64.msi"
   ```

   Expect a `200` after following the redirect, with `Content-Length`
   matching the original asset.
5. Confirm the feed: `curl -s
   "https://gitlab.com/api/v4/projects/84483823/releases?order_by=released_at&sort=desc&per_page=1"`
   should return the new release (`rpe_update::GitLabReleaseFeed` requests
   this same explicit ordering rather than relying on the API's default).

`rpe_update::GitLabReleaseFeed` (the client's default feed) reads the
mirror's `GET /api/v4/projects/84483823/releases` unauthenticated; there is
nothing to configure client-side per release.

## Rollback

If a release is broken, mark the GitHub Release as a prerelease or delete the
asset, then cut a patch release. On the GitLab mirror, delete the broken
release (`glab release delete vX.Y.Z`) so `GitLabReleaseFeed` falls back to
the previous one; do not retag a different commit with the same version on
either host after the tag has been pushed.
