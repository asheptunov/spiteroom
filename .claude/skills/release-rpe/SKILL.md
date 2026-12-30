---
name: release-rpe
description: Build, verify, and publish native Spiteroom installers to GitHub Releases.
---

# Release Spiteroom

Follow `docs/RELEASING.md`. Hosted tag builds test both installers on Windows and macOS, then produce a draft. When hosted builds are unavailable, create or join the draft from a detached worktree at the reviewed tag, and smoke-test each installer by hand, because nothing else has. Preserve published tags and assets. Never publish an installer that neither the workflow nor a person has opened.

## macOS is arm64-only (read before building macOS)

**Intel macOS is dropped.** `ort 2.0.0-rc.12` (ONNX Runtime) no longer ships
`x86_64-apple-darwin` binaries, so that target cannot link. **Build arm64
only** — do not attempt a `lipo` universal step; it fails at link time and
costs a full build cycle. Do not reinstate Intel without first confirming that
`ort` ships an x86_64 macOS runtime again.

`.github/workflows/release.yml` and `scripts/make_macos_bundle.sh` both match
that reality as of #430: the workflow builds `aarch64-apple-darwin` only, and
the bundle script derives the DMG's arch suffix from `lipo -archs` on the binary
it is handed. Building arm64 therefore yields
`Spiteroom-$version-arm64.dmg` directly — **no rename step**, unlike the
v0.2.0 release, which predates the fix.

The suffix is cosmetic to the update client: `rpe_update`'s `select_asset`
(`crates/rpe-update/src/asset.rs`) matches assets by **file extension only**,
never by the arch suffix, and `SHA256SUMS` is keyed by whatever bare filename
you upload. It must still match between the DMG and its `SHA256SUMS` line, so
checksum the file the script actually wrote.

Release notes must state the arm64-only scope, as v0.2.0's did:

> This macOS release is provided for Apple Silicon (arm64). Intel macOS support
> is not included because the ONNX Runtime dependency no longer provides an
> x86_64 macOS runtime. Windows x64 is provided separately.

---

## Preflight (all modes)

Run the bundled checker first. It verifies auth, tools, tag/commit agreement,
and reports what the release already contains, without changing anything:

```bash
# from the repo root; bash (Git Bash on Windows)
bash .claude/skills/release-rpe/release-check.sh --version X.Y.Z
```

The checker reports authentication, native build tools, tag and version agreement, release metadata, and GitHub assets.

## Mode: create

Use on the **first** platform, when no GitHub Release exists for the tag yet.

### 1. Isolated tagged worktree

Never build a release from a working branch. From the repo root:

```bash
version="X.Y.Z"
repo="$(git rev-parse --show-toplevel)"
git -C "$repo" fetch origin --tags
tag_sha="$(git -C "$repo" rev-parse "v$version^{commit}")"
echo "building from $tag_sha"

lane="$repo/.claude/worktrees/release-$version-$(uname -s | tr '[:upper:]' '[:lower:]')"
git -C "$repo" worktree add --detach "$lane" "v$version"
cd "$lane"
```

Give the lane its own target-dir immediately (per AGENTS.md — a shared one
serializes against other lanes):

```bash
mkdir -p .cargo
target_dir="$HOME/.cache/rpe-target-release-$version"
if command -v sccache >/dev/null 2>&1; then
  printf '[build]\nrustc-wrapper = "sccache"\ntarget-dir = "%s"\njobs = 6\n' "$target_dir" > .cargo/config.toml
else
  printf '[build]\ntarget-dir = "%s"\njobs = 6\n' "$target_dir" > .cargo/config.toml
fi
```

### 2. Build this platform's installer

Follow **Build: Windows** or **Build: macOS** below, then come back here.

### 3. Create the draft release

Extract the notes from `CHANGELOG.md` (never hand-write them):

```bash
python3 scripts/release_metadata.py --version "$version" --notes-out release-notes.md
```

For macOS-arm64-only releases, confirm the notes carry the arm64 scope
paragraph (see "macOS is arm64-only"). If absent, **stop** — it belongs in
`CHANGELOG.md` via the release-prep PR, not patched in here.

Generate `SHA256SUMS` over this platform's artifact, with **bare filenames** and
the two-space `shasum -a 256 --text` shape the client parser requires:

```bash
cd "$artifacts"
shasum -a 256 --text <artifact> > SHA256SUMS   # macOS
sha256sum <artifact>          > SHA256SUMS     # Windows/Git Bash
shasum -a 256 --check SHA256SUMS 2>/dev/null || sha256sum -c SHA256SUMS
```

Create it as a **draft** — it must not go public until both installers are on it:

```bash
gh release create "v$version" \
  --repo asheptunov/spiteroom \
  --title "Spiteroom $version" \
  --notes-file release-notes.md \
  --draft \
  "$artifacts/<artifact>" "$artifacts/SHA256SUMS"
```

Report the draft URL and hand off to the other platform.

---

## Mode: join

Use on the **second** platform, when a draft already exists carrying the other
platform's installer.

1. Re-run preflight. Confirm it reports **draft**, and note which asset is
   already present.
2. Create the tagged worktree exactly as in `create` step 1.
3. Build this platform's installer (below).
4. **Merge**, don't overwrite, the checksums. Download the existing
   `SHA256SUMS` and the other platform's artifact, verify it still matches, then
   append this platform's line:

```bash
gh release download "v$version" --repo asheptunov/spiteroom --dir "$artifacts"
cd "$artifacts"
# verify what the other platform uploaded is intact
shasum -a 256 --check SHA256SUMS
# append this platform's artifact, keeping both lines
shasum -a 256 --text <new-artifact> >> SHA256SUMS
shasum -a 256 --check SHA256SUMS      # both lines must pass
```

5. Upload the new artifact and the merged sums (`--clobber` replaces
   `SHA256SUMS` only):

```bash
gh release upload "v$version" --repo asheptunov/spiteroom \
  --clobber "$artifacts/<new-artifact>" "$artifacts/SHA256SUMS"
```

6. Confirm the draft now holds **both** installers plus `SHA256SUMS`.

---

## Mode: finalize

Follow the tag release checklist in `docs/RELEASING.md` from step 9: confirm the draft's assets and that both `Installer check` jobs passed, verify checksums, publish the GitHub draft, and confirm public delivery. The jobs replace the smoke test by hand only for installers the `Release` workflow built. For a draft made with `create` and `join`, smoke-test the Windows MSI and the Apple Silicon DMG as described under each build below.

## Build: Windows (MSI)

Produces `Spiteroom-X.Y.Z-x64.msi`. Needs WiX Toolset 7.

```powershell
$version = "X.Y.Z"
$wix = "wix"   # or "C:\Program Files\WiX Toolset v7.0\bin\wix.exe" if not on PATH

cargo build -p rpe-gui -p rpe-agent --release
$targetDir = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).target_directory
$sourceExe = Join-Path $targetDir "release\rpe-gui.exe"

# MUST match the tag's commit — catches building from the wrong tree
python scripts/check_git_sha.py $sourceExe

New-Item -ItemType Directory -Force target\wix | Out-Null
& $wix build -acceptEula wix7 -arch x64 `
  -d ProductVersion=$version `
  -d SourceExe=$sourceExe `
  -ext WixToolset.UI.wixext `
  -out "target\wix\Spiteroom-$version-x64.msi" `
  "wix\Spiteroom.wxs"
```

**Smoke-test before uploading** — install over the previous version from an
elevated shell, confirm Windows Installed apps shows the new version, launch it,
then confirm user data survived:

```powershell
$msi = (Resolve-Path "target\wix\Spiteroom-$version-x64.msi").Path
Start-Process msiexec.exe -ArgumentList @("/i", $msi) -Wait
```

Data that **must** be untouched by the `MajorUpgrade`:
`%LOCALAPPDATA%\Spiteroom\catalog.rpedb` and
`%APPDATA%\Spiteroom\keybindings.txt` (hash them before and after).

The MSI is unsigned; an unknown-publisher warning on first launch is expected
and documented, not a packaging failure.

## Build: macOS (DMG, arm64)

Produces `Spiteroom-X.Y.Z-arm64.dmg`. Needs Xcode command-line tools.
**arm64 only** — see "macOS is arm64-only".

```bash
version="X.Y.Z"
export MACOSX_DEPLOYMENT_TARGET=11.0
rustup target add aarch64-apple-darwin

cargo build -p rpe-gui -p rpe-agent --release --target aarch64-apple-darwin

cargo_target="$(cargo metadata --no-deps --format-version 1 |
  python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
binary="$cargo_target/aarch64-apple-darwin/release/rpe-gui"

lipo -archs "$binary"                        # expect: arm64
python3 scripts/check_git_sha.py "$binary"   # must match the tag's short SHA

# Names the DMG from `lipo -archs` on the binary, so an arm64 build yields
# Spiteroom-$version-arm64.dmg.
bash scripts/make_macos_bundle.sh \
  --version "$version" --binary "$binary" --out-dir target/macos

test -f "target/macos/Spiteroom-$version-arm64.dmg"
```

Verify the bundle and image:

```bash
app="target/macos/dmg-stage/Spiteroom.app"
dmg="target/macos/Spiteroom-$version-arm64.dmg"

plutil -lint "$app/Contents/Info.plist"
/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist"  # = $version
codesign --verify --strict --verbose=2 "$app"
hdiutil verify "$dmg"
```

**Smoke-test before uploading** — mount, install through the real drag path,
launch, confirm version, then clean up:

```bash
mount_dir="$(mktemp -d)"
hdiutil attach "$dmg" -mountpoint "$mount_dir"
test -d "$mount_dir/Spiteroom.app" && test -L "$mount_dir/Applications"

test_app="$HOME/Applications/Spiteroom-test-$version.app"
ditto "$mount_dir/Spiteroom.app" "$test_app"
codesign --verify --strict "$test_app"
open "$test_app"
# confirm: launches, responsive, About reports $version,
# ~/Library/Application Support/Spiteroom/ intact

osascript -e 'tell application "Spiteroom" to quit' || true
hdiutil detach "$mount_dir" && rmdir "$mount_dir"
mv "$test_app" "$HOME/.Trash/Spiteroom-test-$version-$(date +%s).app"
```

The app is ad-hoc signed and not notarized, so a *drag-installed* copy from a
downloaded DMG is quarantined and blocked on first launch (right-click → Open,
or `xattr -dr com.apple.quarantine`). That is expected and documented. The
in-app one-click update path is different — it does not set quarantine, so a
swapped bundle launches cleanly.

---

For rollback, follow `docs/RELEASING.md`.
