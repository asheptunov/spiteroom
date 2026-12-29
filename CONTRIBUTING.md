# Contributing

This repo follows a lightweight, gated trunk-based workflow. The engine is
decoupled from the UI, so nearly everything is testable headlessly — and CI
enforces that it is.

## Workflow

1. Pick/create an issue. Work is tracked as **GitHub Issues** on the project
   board; milestones (M1, M2, …) set direction, `priority:P0..P2` orders within.
2. **Confirm the issue is still actionable before you start**, then comment
   "in progress" on it so the board shows who's on what. Issues go stale: on a
   fast-moving `main`, the work may have already been fixed, partially
   implemented, or superseded by the time you pick it up. Re-read the issue
   against the *current* code, not the description's premise — a plan built on a
   stale premise wastes a lane. If it's already resolved, say so on the issue
   with evidence (a test that shows it passing) and close it. If it's partially
   done, scope your PR to the genuine remainder and note in the PR what already
   landed. (Example: #38's render half was already fixed by the anchored-WB
   work, so its PR covered only the remaining UI gap plus a regression test.)
3. Branch from `main`: `feat/issue-NN-short-slug` or `fix/issue-NN-short-slug`
   (e.g. `feat/issue-276-versions-gui`, `fix/issue-89-recover-noise-stack`).
4. Commit using [Conventional Commits](https://www.conventionalcommits.org/)
   (`feat:`, `fix:`, `perf:`, `refactor:`, `docs:`, `test:`, `chore:`). Keep the
   subject to one line.
5. Open a PR into `main`. Fill in the PR template (see **PR requirements**).
6. CI must be green and the PR approved; merge is **squash**.

Every PR declares `release-impact: note` or `release-impact: none - <reason>`.
Noted changes add a structured, independently reviewed fragment under
`release-notes/fragments/`; `CHANGELOG.md` `Unreleased` is generated from those
fragments. Releases are cut from SemVer tags (`vX.Y.Z`) through
[`docs/RELEASING.md`](docs/RELEASING.md). The current workspace version must
have a matching non-empty `## X.Y.Z` section in `CHANGELOG.md`; CI validates
this because the release workflow uses that section as GitHub Release notes.

**Pre-push gate (install this).** `scripts/ci/bootstrap-tools.sh` points
`core.hooksPath` at `scripts/hooks`, which installs a `pre-push` hook that runs
the same PR gate against your branch's live PR body and blocks the push when it
fails. This matters most while hosted CI is disabled, because a local run only
proves the commit it ran against — merging `main` into your branch afterwards
silently invalidates it, and the push is the last chance to re-check.

Verify the wiring with `scripts/ci/check-hooks.sh`. Git accepts a
`core.hooksPath` that points at a missing directory and then runs **no** hooks
at all — not even the defaults in `.git/hooks` — without printing a warning, so
a broken pointer is otherwise invisible. Bypass in an emergency with
`git push --no-verify`.

**Enforcement on `main`:** the repo is public, so GitHub rulesets mechanically
protect `main` (PR required, required hosted CI status checks, up-to-date branch
before merge, no force-push or deletion). We always branch → PR → green → squash.

## PR requirements (enforced by CI)

The **PR gate** check fails your PR unless:

- The **"How to verify / reproduce"** section is filled with concrete steps
  (CLI commands and/or GUI click-through). This is how features get verified
  without reading the diff.
- For each crate with changes under `crates/<name>/src`, tests changed **in
  that same crate** too — _or_ you add a justification line in the PR body:
  `no-e2e: <reason>`.
- Every `#[ignore]`-gated suite under `crates/*/tests/` is invoked by name in
  some workflow under `.github/workflows/`. Ignored suites only run when a
  workflow asks for them, so **a test harness and its CI wiring ship in the
  same PR** — otherwise the "gate" never gates.
- Every PR contains exactly one `release-impact` declaration. A `note`
  declaration adds a structured fragment and a passing independent semantic
  review; `none` requires a concrete user-observability reason. The gate also
  checks the generated `Unreleased` section, canonical headings/areas,
  one-sentence and 28-word limits, implementation and platform vocabulary,
  planned-work language, duplicates, and content-addressed review freshness.
  See [`docs/RELEASE_NOTES.md`](docs/RELEASE_NOTES.md).
- Every PR declares its platform impact. Windows- or macOS-only work requires
  a reason; cross-platform filesystem, deletion, launch, viewer, shortcut,
  installer, and storage behavior needs explicit reasoning and verification on
  both supported platforms rather than assumptions from one development OS.
  Fragment platform metadata must agree with the claimed product scope.
- `CLAUDE.md` stays a stub that imports `AGENTS.md` (`@AGENTS.md`) and adds no
  `##` guidance sections of its own. All shared agent guidance lives in
  `AGENTS.md` so Claude and other agents read one source; putting rules back
  into `CLAUDE.md` is how the two drift.
- The workspace package version has a matching non-empty `CHANGELOG.md`
  `## X.Y.Z` section and a passing whole-release semantic review. A
  release-prep PR promotes the generated notes before publication.

**End-to-end tests are the default, not a bonus** (by convention — the gate
can't judge test *shape*). A behavior change ships with a test at the
**outermost surface it affects**, not only a unit test next to the code:

- engine behavior → an integration/E2E test in `crates/*/tests/` driving the
  full flow (e.g. import → cull → develop → render);
- anything a user sees (new command, flag, output line, exit code) → a CLI E2E
  in `crates/rpe-cli/tests/cli.rs` black-boxing the `rpe` binary
  (`assert_cmd`);
- needs a real RAW → gate on `rpe_core::test_support::fixtures_or_skip` and
  ship the fixture in the same PR (`test-fixtures` release +
  `scripts/fetch-sample.sh` + provenance in `samples/SOURCES.md`). CI sets
  `RPE_REQUIRE_SAMPLES=1`, so a missing fixture **fails** there — no
  soft-skipped suites.

Unit tests alone are enough only for pure internal logic with no observable
flow change; otherwise say why with `no-e2e: <reason>`.

The **CI** check additionally requires: `cargo fmt --check`, `cargo clippy`
(warnings = errors), and all workspace tests passing (uninstrumented by default;
per-crate test coverage is enforced by the PR gate, and on-demand `llvm-cov` +
`diff-cover` reports are available via `scripts/ci-local.sh --coverage`).

The **parity** check gates render changes on non-regression vs a Lightroom
reference, ratcheted against `crates/rpe-core/tests/parity_baseline.json` —
see [`docs/TESTING.md`](docs/TESTING.md) for the policy.

## Releases

See [`docs/RELEASING.md`](docs/RELEASING.md). The first app release target is a
Windows MSI attached to a GitHub Release. Installers are unsigned until signing
credentials are added, and updates are manual by installing a newer release.

## Testing layers

See [`docs/TESTING.md`](docs/TESTING.md) for the full strategy. In short:

- **Unit** — pure logic, in-crate `#[test]`.
- **Integration / E2E (engine)** — full flows in `crates/*/tests/` (no UI needed).
- **CLI golden transcripts** — black-box the stack through `rpe` (readable,
  runnable by anyone).
- **Render snapshots** — developed output vs. reference image (once the pipeline
  is real).
- **UI smoke** — headless no-panic checks; richer UI tests via `egui_kittest`
  later.

## Running locally

```bash
cargo test --workspace          # unit + integration + E2E
cargo fmt --all                 # format
cargo clippy --workspace --all-targets  # slow; hosted CI runs it on every PR

# Decode/render E2E need the RAW fixture (private release asset):
scripts/fetch-sample.sh         # requires an authenticated `gh`

# Apps:
cargo run -p rpe-cli -- --catalog /tmp/t.rpedb import ./samples
cargo run -p rpe-gui -- /tmp/t.rpedb
```

### Shorthands (`cargo gui`, `cargo rpe`)

The two app commands above have tracked aliases, so day-to-day launching is
short:

```bash
cargo gui                       # debug rpe-gui, default per-user catalog
cargo gui /tmp/t.rpedb          # open a specific catalog
cargo gui-release               # optimized build (real-speed decode/render)
cargo rpe --catalog /tmp/t.rpedb import ./samples
```

They live in the committed `.cargo/aliases.toml`, but cargo only auto-loads
`config.toml` — so they activate via an `include` line from the repo-root
`.cargo/config.toml`, which is **gitignored** (see **Build cache** below). A
fresh clone therefore has the alias file but no aliases until it creates that
config:

```toml
# .cargo/config.toml — machine-local, not committed
include = ["aliases.toml"]
```

`scripts/setup-sccache.sh` creates this file for you, along with the build cache
settings below. Worktree lanes inherit everything in it: cargo merges config files
from parent folders key by key.

To reproduce the full CI suite on your machine — for when hosted CI is
unavailable, or to catch platform-specific failures that hosted CI can't (it
runs only on Linux, plus `clippy` on macOS before a release) — run
`scripts/ci-local.sh`, which mirrors the jobs in
`.github/workflows/{ci,pr-gate}.yml`:

```bash
scripts/ci/bootstrap-tools.sh                         # install pinned local CI tools
scripts/ci-local.sh --pr-body-file .git/pr-body.md    # full CI parity (ends with a timing table)
scripts/ci-local.sh --fast --pr-body-file .git/pr-body.md
scripts/ci-local.sh gate arch fmt --pr-body-file .git/pr-body.md
scripts/ci-local.sh --list
```

Full mode skips `quick-test` (which stays in `--fast` and `--list`) because
`test` already runs the full workspace test suite, doc tests, and hermetic shell
tests. Coverage instrumentation in `test` is diff-scoped: when no covered crate
`.rs` file (any workspace crate other than `rpe-cli`/`rpe-gui`) or coverage
harness file changed against `--base`, `test` runs the full workspace suite
uninstrumented (pass `--coverage` or `RPE_FORCE_COVERAGE=1` to force coverage).
See the **Running CI locally** section of [`docs/TESTING.md`](docs/TESTING.md)
for details (fixture fetch, required tools, and the PR-gate reproduction).

### Build cache (sccache) — recommended per-machine setup

Every worktree lane has its own `target-dir` (see **Parallel / agent work**), so
a fresh lane compiles every dependency from scratch.
[sccache](https://github.com/mozilla/sccache) stores compiled crates once per
machine, and every lane reuses them. Set it up once, from any checkout:

```bash
scripts/setup-sccache.sh
```

It installs a pinned sccache and writes the settings to the main checkout's
`.cargo/config.toml` (gitignored). That covers the main checkout and every
worktree inside it, such as `.claude/worktrees/`. If you already have that file,
the script prints the settings for you to merge instead. A worktree somewhere else
needs the same settings in its own `.cargo/config.toml`.

What to expect:

- In a second fresh lane at the same commit, `scripts/ci-local.sh arch lint parity`
  took 6m 41s instead of 9m 45s. Building all tests took 7m 22s instead of 10m 28s,
  and 11m 08s instead of 13m 48s in a second comparison. Those are single runs on
  an i9-12900H with Windows and other work running (2026-12-27). Running the tests
  takes as long as before.
- A full test build reused 439 of 440 cacheable compiles. The time left goes to our
  own programs and tests, which are always compiled and linked. If `--show-stats`
  shows far fewer hits, compare the `CARGO_*` environment variables of the two builds: sccache
  treats some of them as part of a compile.
- It helps new lanes, not everyday edits. Cargo already reuses a lane's own builds.
- Programs, tests, and clippy on our own crates are never cached.
- Turning sccache on or off does not force a rebuild. On Windows, setting the linker
  (below) rebuilds each lane once.
- The cache lives in `~/.cache/sccache` and stops growing at 20 GB.

`sccache --show-stats` shows hit rates once `SCCACHE_DIR` points at that folder.

**Keep the `SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS` setting.** Our own crates are shared
between lanes too, and some test code contains the path of the worktree it was
compiled in. This setting keeps those crates separate, so a test never reads
another lane's files.

**On Windows the script also sets a linker.** Rust's `x86_64-pc-windows-gnu`
toolchain links with its own GNU ld 2.42, which leaves some Windows functions out
of a program's import table. The program then crashes with an access violation when
it calls one, such as `MapViewOfFile`. The script points cargo at
`x86_64-w64-mingw32-clang` from [llvm-mingw](https://github.com/mstorsjo/llvm-mingw),
which links with LLD and does not have the problem. Download and unpack a llvm-mingw
release for `ucrt-x86_64`, and put its `bin` folder on `PATH` before you run the
script. Without it, the script says so and leaves cargo on GNU ld. Don't switch a lane to the `x86_64-pc-windows-gnullvm` toolchain to
get around the crashes: lanes on different toolchains share nothing.

The config names the programs by their full paths. If another environment reads the
same checkout, such as WSL reading a Windows one, sccache's path will not exist there
and every build will fail. Set `CARGO_BUILD_RUSTC_WRAPPER=` (empty) in that
environment.

### Self-updating dev app (macOS)

For a double-clickable dev build that tracks `main`, run:

```bash
scripts/make_selfupdating_macos_app.sh          # installs to /Applications
scripts/make_selfupdating_macos_app.sh --out-dir ~/Applications
```

The generated `Spiteroom.app` is a thin launcher, not a frozen binary: on
each launch it fast-forwards *this* clone, rebuilds `rpe-gui` only if the source
moved, then opens the fresh build — falling back to the last good build when
offline or on a build error (update output goes to
`~/Library/Logs/Spiteroom-update.log`). The clone path is baked in at
generation time, so re-run the script only to move the app or after relocating
the clone. This is a maintainer convenience; the distributable, frozen bundle is
still `scripts/make_macos_bundle.sh` (see [`docs/RELEASING.md`](docs/RELEASING.md)).

## Parallel / agent work

Independent issues (e.g. across `core` vs `gui`) can be developed concurrently,
including by separate agents in isolated git worktrees, each opening its own PR.
The crate boundaries keep conflicts low; coordinate on shared types via the
issue tracker.

### Reaping completed lanes

The repository-owned reaper removes only clean worktrees whose terminal GitHub
PR and commit identity prove they are safe, unclaimed `rpe-target-*` Cargo
caches, and local branches whose exact PR head is merged into local `main`.
Every ambiguity keeps data. Remote branches are never changed.

Preview a run from the primary checkout before scheduling it:

```bash
/bin/bash scripts/reap-lanes.sh --dry-run
```

Dry-run does not fetch, prune refs or worktrees, delete branches, remove files,
or otherwise change repository state. A real run takes an atomic per-checkout
lock, refreshes `origin`, and aborts before deletion if Git, complete worktree
enumeration, or GitHub PR lookup fails. Daily logs and branch restore SHAs are
written under `~/scratch/rpe-cleanup`; restore a logged branch with the exact
`git branch <name> <sha>` command shown before its deletion.

**Optional: reclaim a lane on a closed issue, not just a terminal PR.** Some
lanes (e.g. a fixture-checksum fix that never shipped as its own PR) never get
MERGED/CLOSED PR proof even though the underlying GitHub *issue* is closed. Pass
`--issue-proof`, or set `RPE_REAP_ISSUE_PROOF=1`, to also derive an issue number
from the lane's branch (`fix/issue-232-...`) or directory name (`issue-232`) and
treat a `CLOSED` issue as reclaimable. This is **opt-in and default off** —
existing PR-based proof always takes precedence, an **OPEN** issue is logged and
treated as a reason to *keep* the lane, and any `gh` failure (auth, network,
rate limit, missing issue) is inconclusive and also keeps the lane. **The
scheduled hourly job does not enable this flag unless you opt in yourself** —
see the install steps below, which run the unmodified default (PR-proof only).
Because a closed issue doesn't prove a dirty lane's contents are disposable
(that's why the default path refuses dirty lanes at all), every issue-proof
reclaim first archives the lane to
`~/scratch/rpe-lane-archive/<lane>-<UTC timestamp>/` (`uncommitted.patch`,
`untracked.txt`, `meta.txt`, `RESTORE.md`) before removing it; if the archive
write fails for any reason, the lane is kept, never deleted first.

On macOS, install the hourly LaunchAgent only from the primary checkout:

```bash
/bin/bash scripts/reap-lanes-macos.sh install
/bin/bash scripts/reap-lanes-macos.sh status
launchctl print "gui/$(id -u)/com.asheptunov.rpe-lane-cleanup"
```

Installation first runs a distinct one-shot `--dry-run` probe in the actual
launchd context, then installs the repository script with `/bin/bash` at minute
`47` of every hour. It refuses checkouts under Desktop, Documents, or Downloads
because background shells do not inherit a terminal application's access to
those macOS-protected folders. Move the checkout to an unprotected location
such as `~/src`; do not grant broad Full Disk Access to a shell. Inspect
`~/scratch/rpe-cleanup/launchd.out.log`, `launchd.err.log`, and the dated reaper
log when diagnosing a scheduled run. Do not kickstart the destructive job just
to validate installation; the one-shot probe is the supported check.

Reinstallation is idempotent. To remove only the owned scheduler definition
while preserving run logs:

```bash
/bin/bash scripts/reap-lanes-macos.sh uninstall
```

On Windows, install the current-user Task Scheduler definition from the primary
checkout:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\reap-lanes-windows.ps1 install
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\reap-lanes-windows.ps1 status
```

Installation performs an interactive dry-run before replacing the owned
`RPE Lane Cleanup` task. The task runs hourly at minute `47` through a hidden
PowerShell host, so background cleanup does not flash a console window. The
manager derives the repository from its own location and invokes the single
cleanup core with Git Bash explicitly; it contains no user-specific checkout
path. Confirm the scheduled account has working `git` and authenticated `gh`
access, then perform the required native scheduled-context smoke check with
`Start-ScheduledTask -TaskName "RPE Lane Cleanup"` and inspect `status` plus the
dated log. A Windows file-lock removal failure keeps the worktree directory,
cache, and branch for the next hourly retry.

Uninstall only the owned task while preserving logs:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\reap-lanes-windows.ps1 uninstall
```

**Stacked PRs (B based on A, C based on B):** merge bottom-up, and **delete
each head branch as its PR merges** — GitHub only retargets the next PR in the
stack onto `main` when its base branch is deleted. Merging an upper PR while
it still targets an already-merged (undeleted) stack branch marks it "merged"
without its commits ever reaching `main`. (This happened to #95/#96; repo now
has auto-delete-on-merge enabled, but verify the base flipped to `main` before
merging each stacked PR.) After any near-simultaneous merges, check the CI run
on `main` itself — two individually-green PRs can conflict semantically.
