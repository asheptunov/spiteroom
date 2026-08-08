---
name: release-rpe
description: Create or complete a RawPhotoEditor release — build and upload this platform's installer to a GitHub Release, then finalize (undraft) and mirror it to the public GitLab spiteroom-releases feed. Use for "cut a release", "release vX.Y.Z", "add the Mac/Windows build to the release", "publish the release", or "mirror the release to GitLab". Windows and macOS.
---

# Release RawPhotoEditor

A RawPhotoEditor release is **two installers built on two different machines**,
published to **two hosts**. No single machine can produce a complete release:
the MSI needs Windows + WiX, the DMG needs macOS + Xcode tools. Hosted Actions
would do both, but it is **disabled** (see `docs/ci-status.md`), so releases are
built by hand on each platform.

This skill covers all three legs:

| Mode | Where | What it does |
| --- | --- | --- |
| **create** | first platform | Builds this platform's installer, creates a **draft** GitHub Release with notes + `SHA256SUMS`, uploads. |
| **join** | second platform | Builds this platform's installer, adds it to the **existing draft**, merges `SHA256SUMS`. |
| **finalize** | either | Undrafts the GitHub Release, then mirrors notes + all assets to the public GitLab feed and verifies unauthenticated delivery. |

Typical flow: `create` on machine A → `join` on machine B → `finalize` from
either. `join` and `finalize` are usually run together on the second machine.

**Read `docs/RELEASING.md` before acting.** It is the authoritative procedure;
this skill is the executable form of it. Where they disagree, `RELEASING.md`
wins on policy and this skill wins on the mechanical arch/naming details noted
under "Known divergences".

---

## Ground rules

Release operations are **not feature work**. In any mode:

- **Never retag, move, or recreate a published tag.** If `vX.Y.Z` resolves to
  an unexpected commit, stop and report.
- **Never rebuild or replace an asset another platform already uploaded.**
  Each platform owns exactly its own installer.
- **Never publish to GitHub only.** Installed clients read the *GitLab* feed
  (the GitHub repo is private, so unauthenticated API/asset requests 404 —
  #216). A GitHub-only release is invisible to every existing user.
- **Do not dispatch the `Release` workflow.** Hosted Actions is disabled; the
  run will never start.
- **Do not fix unrelated defects inline.** File them; keep the release clean.
- **Stay on the tag.** Build from a detached worktree at `vX.Y.Z`, never from a
  branch tip that may have moved.

`finalize` is the irreversible step. Everything before it is a draft and can be
discarded; once the release is public and mirrored, installed clients begin
downloading it.

---

## Known divergences (read before building macOS)

Two things in the repo currently describe a **universal** macOS binary that is
no longer buildable. This is deliberate and load-bearing:

- **Intel macOS is dropped.** `ort 2.0.0-rc.12` (ONNX Runtime) no longer ships
  `x86_64-apple-darwin` binaries, so that target cannot link. **Build arm64
  only.** Do not attempt the `lipo` universal step from `release.yml` or
  `docs/RELEASING.md` §"Local DMG testing" — it will fail at link time and cost
  a full build cycle.
- **`scripts/make_macos_bundle.sh` hardcodes `-universal.dmg`.** It names its
  output `RawPhotoEditor-$version-universal.dmg` regardless of the binary's
  actual arch. After running it, **rename to `-arm64.dmg`** and checksum the
  renamed file. v0.2.0 shipped `RawPhotoEditor-0.2.0-arm64.dmg` this way.

  The rename is safe for the update client: `rpe_update`'s `select_asset`
  (`crates/rpe-update/src/asset.rs`) matches assets by **file extension only**,
  never by the arch suffix, and `SHA256SUMS` is keyed by whatever bare filename
  you upload. So the suffix is cosmetic to clients — but it must match between
  the DMG and its `SHA256SUMS` line, which is why you checksum *after* renaming.

Both `.github/workflows/release.yml` (still builds the x86_64 leg) and
`make_macos_bundle.sh` (still hardcodes the name) remain stale. Fixing them is
tracked in **#399** — **do not fix them during a release**, per the ground rules.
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

Exit codes: **0** all checks passed, **1** a check FAILed (resolve before
continuing), **2** usage error (bad or missing `--version`). It names the
specific problem rather than just failing — resolving findings here is much
cheaper than discovering a missing `glab` token after a 20-minute build.

What it checks:

- `gh` and (for `finalize`) `glab` are installed and authenticated.
- Platform toolchain: WiX 7 on Windows; Xcode CLT (`lipo`/`codesign`/`hdiutil`)
  on macOS.
- The workspace version in `Cargo.toml` equals `X.Y.Z`.
- `release_notes.py check` and `release_metadata.py --version X.Y.Z` pass.
- The tag `vX.Y.Z` exists, and prints the commit it resolves to.
- Current GitHub release state (missing / draft / published) and its assets.
- Current GitLab mirror state for that tag.

---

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
paragraph (see "Known divergences"). If absent, **stop** — it belongs in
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
  --repo asheptunov/raw-photo-editor \
  --title "RawPhotoEditor $version" \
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
gh release download "v$version" --repo asheptunov/raw-photo-editor --dir "$artifacts"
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
gh release upload "v$version" --repo asheptunov/raw-photo-editor \
  --clobber "$artifacts/<new-artifact>" "$artifacts/SHA256SUMS"
```

6. Confirm the draft now holds **both** installers plus `SHA256SUMS`.

---

## Mode: finalize

Only after both installers are on the draft and both have been smoke-tested.
This is the irreversible leg.

### 1. Undraft on GitHub

```bash
gh release edit "v$version" --repo asheptunov/raw-photo-editor --draft=false
gh release view "v$version" --repo asheptunov/raw-photo-editor \
  --json url,isDraft,isPrerelease,tagName,assets
```

Expect `isDraft: false`, `isPrerelease: false`, and exactly three assets.

### 2. Mirror to GitLab

Installed clients read **only** this feed. Download the published assets fresh
(so the mirror gets exactly what GitHub serves), then create the mirror release
with identical notes:

```bash
mirror_dir="$(mktemp -d)"
gh release download "v$version" --repo asheptunov/raw-photo-editor --dir "$mirror_dir"
gh release view "v$version" --repo asheptunov/raw-photo-editor --json body -q .body \
  > "$mirror_dir/release-notes.md"
( cd "$mirror_dir" && { shasum -a 256 --check SHA256SUMS 2>/dev/null || sha256sum -c SHA256SUMS; } )

glab release create "v$version" \
  --repo asheptunov/spiteroom-releases \
  --ref main \
  --name "v$version" \
  -F "$mirror_dir/release-notes.md" \
  "$mirror_dir"/RawPhotoEditor-*.msi \
  "$mirror_dir"/RawPhotoEditor-*.dmg \
  "$mirror_dir/SHA256SUMS"
```

`--repo` works from any directory — a local clone of the mirror is **not**
needed (`docs/RELEASING.md` still describes cloning it; that step is optional).
The mirror is releases-only, so `--ref main` just anchors the tag; the commit
content is irrelevant.

If the mirror release already exists, **do not clobber it** — inspect and
reconcile.

### 3. Verify public delivery

Use `curl` (it carries no `gh`/`glab` credentials, so this proves the
*unauthenticated* path real clients use):

```bash
bash .claude/skills/release-rpe/release-check.sh --version "$version" --verify-mirror
```

That asserts every asset returns `200` with a `Content-Length` matching the
GitHub original, and that the feed reports the new tag first. It derives the
expected asset names from GitHub's actual asset list, so it stays correct
regardless of arch suffix.

To eyeball the feed directly — this is the same query, with the same explicit
ordering, that `rpe_update::GitLabReleaseFeed` issues (project ID `84483823` is
stable):

```bash
curl -s "https://gitlab.com/api/v4/projects/84483823/releases?order_by=released_at&sort=desc&per_page=1"
```

### 4. Confirm in-app

On an installed copy of the previous version: **Settings → Updates → Check
now** should offer the new version. This is the only check that exercises the
whole chain the way a user does.

---

## Build: Windows (MSI)

Produces `RawPhotoEditor-X.Y.Z-x64.msi`. Needs WiX Toolset 7.

```powershell
$version = "X.Y.Z"
$wix = "wix"   # or "C:\Program Files\WiX Toolset v7.0\bin\wix.exe" if not on PATH

cargo build -p rpe-gui --release
$targetDir = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).target_directory
$sourceExe = Join-Path $targetDir "release\rpe-gui.exe"

# MUST match the tag's commit — catches building from the wrong tree
python scripts/check_git_sha.py $sourceExe

New-Item -ItemType Directory -Force target\wix | Out-Null
& $wix build -acceptEula wix7 -arch x64 `
  -d ProductVersion=$version `
  -d SourceExe=$sourceExe `
  -ext WixToolset.UI.wixext `
  -out "target\wix\RawPhotoEditor-$version-x64.msi" `
  "wix\RawPhotoEditor.wxs"
```

**Smoke-test before uploading** — install over the previous version from an
elevated shell, confirm Windows Installed apps shows the new version, launch it,
then confirm user data survived:

```powershell
$msi = (Resolve-Path "target\wix\RawPhotoEditor-$version-x64.msi").Path
Start-Process msiexec.exe -ArgumentList @("/i", $msi) -Wait
```

Data that **must** be untouched by the `MajorUpgrade`:
`%LOCALAPPDATA%\RawPhotoEditor\catalog.rpedb` and
`%APPDATA%\RawPhotoEditor\keybindings.txt` (hash them before and after).

The MSI is unsigned; an unknown-publisher warning on first launch is expected
and documented, not a packaging failure.

## Build: macOS (DMG, arm64)

Produces `RawPhotoEditor-X.Y.Z-arm64.dmg`. Needs Xcode command-line tools.
**arm64 only** — see "Known divergences".

```bash
version="X.Y.Z"
export MACOSX_DEPLOYMENT_TARGET=11.0
rustup target add aarch64-apple-darwin

cargo build -p rpe-gui --release --target aarch64-apple-darwin

cargo_target="$(cargo metadata --no-deps --format-version 1 |
  python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
binary="$cargo_target/aarch64-apple-darwin/release/rpe-gui"

lipo -archs "$binary"                        # expect: arm64
python3 scripts/check_git_sha.py "$binary"   # must match the tag's short SHA

bash scripts/make_macos_bundle.sh \
  --version "$version" --binary "$binary" --out-dir target/macos

# The script hardcodes "-universal" but the binary is arm64-only, so rename.
# Guarded so this becomes a no-op once make_macos_bundle.sh is fixed to derive
# the suffix — otherwise a fixed script would fail the release here.
if [[ -f "target/macos/RawPhotoEditor-$version-universal.dmg" ]]; then
  mv "target/macos/RawPhotoEditor-$version-universal.dmg" \
     "target/macos/RawPhotoEditor-$version-arm64.dmg"
fi
test -f "target/macos/RawPhotoEditor-$version-arm64.dmg"
```

Verify the bundle and image:

```bash
app="target/macos/dmg-stage/RawPhotoEditor.app"
dmg="target/macos/RawPhotoEditor-$version-arm64.dmg"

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
test -d "$mount_dir/RawPhotoEditor.app" && test -L "$mount_dir/Applications"

test_app="$HOME/Applications/RawPhotoEditor-test-$version.app"
ditto "$mount_dir/RawPhotoEditor.app" "$test_app"
codesign --verify --strict "$test_app"
open "$test_app"
# confirm: launches, responsive, About reports $version,
# ~/Library/Application Support/RawPhotoEditor/ intact

osascript -e 'tell application "RawPhotoEditor" to quit' || true
hdiutil detach "$mount_dir" && rmdir "$mount_dir"
mv "$test_app" "$HOME/.Trash/RawPhotoEditor-test-$version-$(date +%s).app"
```

The app is ad-hoc signed and not notarized, so a *drag-installed* copy from a
downloaded DMG is quarantined and blocked on first launch (right-click → Open,
or `xattr -dr com.apple.quarantine`). That is expected and documented. The
in-app one-click update path is different — it does not set quarantine, so a
swapped bundle launches cleanly.

---

## Overrides

By default `finalize` targets the **latest** release. Honor explicit user
overrides:

- *"finalize v0.3.1"* → operate on that tag, not latest.
- *"mirror only"* → skip the undraft; run only finalize step 2–3. Legitimate
  when GitHub was published earlier and the mirror leg was missed.
- *"don't mirror yet"* → stop after undrafting, and **say plainly** that the
  release is invisible to installed clients until mirrored.

Only `finalize` should ever act on an already-published release. If `create`
or `join` finds the release already public, stop and report — uploading to a
published release changes what users are actively downloading.

## Teardown

After the release is public, mirrored, and verified:

```bash
git worktree remove "$lane"
rm -rf "$HOME/.cache/rpe-target-release-$version"   # optional, reclaims disk
```

## Rollback

If a release is broken: mark the GitHub Release as prerelease or delete the bad
asset, and **delete the mirror release** (`glab release delete vX.Y.Z --repo
asheptunov/spiteroom-releases`) so `GitLabReleaseFeed` falls back to the
previous one. Then cut a patch release. Never retag a published version on
either host.
