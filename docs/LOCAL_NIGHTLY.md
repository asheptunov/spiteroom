# Local Mac nightly

This opt-in maintainer workflow updates /Applications/Spiteroom.app on Apple
Silicon. It uses the same settings and catalogs. It creates no release, feed,
tag, or schedule. The app's Updates page still offers stable builds. Leave
those alone while using nightly. Accepting a stable update could replace
nightly with a build that cannot read your catalog.

Use a trusted full clone with origin pointing to asheptunov/spiteroom, Xcode
command line tools, Rust per rust-toolchain.toml, Python 3.9+, and gh signed
in with Actions read access. Start in the clone root. Run setup once with
these paths unused. If any of the worktree, target cache or runner already
exist, skip setup only for your own previous installation. Verify the
worktree with `git -C .claude/worktrees/nightly-main status -sb` (detached
HEAD with no changes), check its .cargo/config.toml against the block below
and compare the copied script with the trusted original using cmp. Leave an
unfamiliar setup untouched and choose fresh paths for all three.

```sh
git fetch origin main
bash -c 'source scripts/ci/lib.sh && rpe_require_free_space lane-create "$((RPE_DISK_RESERVE_GB + RPE_DISK_LANE_BUDGET_GB))"' || exit 1
git worktree add --detach .claude/worktrees/nightly-main origin/main || exit 1
mkdir -p .claude/worktrees/nightly-main/.cargo
printf '[build]\ntarget-dir = "%s/.cache/rpe-target-nightly-main"\njobs = 6\n' "$HOME" > .claude/worktrees/nightly-main/.cargo/config.toml
mkdir -p -m 700 "$HOME/Library/Application Support/SpiteroomNightly"
cp scripts/nightly_mac.py "$HOME/Library/Application Support/SpiteroomNightly/"
```

Run from the clone root in each session.

```sh
cd .claude/worktrees/nightly-main
runner="$HOME/Library/Application Support/SpiteroomNightly/nightly_mac.py"
python3 "$runner" stage
```

Stage builds the latest main only after its exact push CI succeeds. Check
the installed SHA against the previous successful runner output if saved.
Compare verified main with `gh api repos/asheptunov/spiteroom/commits/main --jq .sha`. The two pairs printed under catalog are the base and
maximum from each commit's rpe-catalog store.rs, installed then candidate. The signed
bundle includes the MCP binary and pinned models. The runner checks the
embedded SHA and runs the GUI keybinding probe in a temporary profile.

Before enabling, make a verified backup of every catalog you will use with
the app closed. Keep originals backed up separately. V2.2 edits can require
format 10 and library organization can require 11. Stable readers through
9 cannot reopen those catalogs. When the candidate limits are 8 and 11 and
you accept this change, close the app and MCP and run the following from
that same shell. Keep them closed until the command finishes.

```sh
python3 "$runner" enable --backed-up-accept-formats 8 11
```

After the runner prints installed nightly, verify the identity in Terminal.
The following value must end in the full verified main SHA. Stable bundles
lack this key. Open the app as usual and confirm the expected catalog.

```sh
plutil -extract SpiteroomNightlyVersion raw /Applications/Spiteroom.app/Contents/Info.plist
```

Use `python3 "$runner" update` in that worktree for subsequent runs. This
requires an installed nightly and unchanged catalog limits. On a format
change, review compatibility and repeat the backup and explicit enable step
with the reviewed limits. If the app is busy, rerun after it closes. Never
force quit. The Mac must be awake with network access, credentials and
write permission in /Applications on the same volume as the staging folder.

A successful atomic swap prints the previous bundle path. Keep that backup
and the printed SHAs. For recovery, stop scheduling updates, quit the app
and MCP, preserve the current app elsewhere, and use Finder to restore the
previous bundle to /Applications. Only do this if it can read your current
catalogs. Otherwise keep the newer reader and recover a separate copy of a
pre-upgrade backup for use with the old app. Never overwrite the live
catalog. A restored nightly remains eligible for updates if scheduled again.
The runner leaves staged and previous bundles in the private staging folder.
Remove obsolete ones after verifying a successful launch and backup.
