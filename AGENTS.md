# Agent Guidance

Single source of truth for agent workflow in this repo. Claude reads it via the
`@AGENTS.md` import in `CLAUDE.md`; Codex and other agents read this file
directly. Keep all shared guidance here — do not add substantive rules to
`CLAUDE.md`, or the two will drift.

This repository may be worked on by multiple agents in parallel. Treat the
working tree as shared: inspect `git status` before editing, preserve unrelated
local changes, and avoid touching files already modified by another agent unless
the task requires that exact area.

All bug fixes and feature work must happen on a dedicated branch in an isolated
worktree, not directly in the main checkout. The expected end state for code,
docs, workflow, and release-system changes is a PR unless the user explicitly
asks for local-only work.

## Start Here

- Read `CONTRIBUTING.md` and `docs/TESTING.md` before changing behavior.
- Use `documentation/README.md` as the entry point for architecture and render
  pipeline docs.
- Before editing, create or enter the dedicated worktree/branch for the active
  issue or feature (see **Parallel work lanes** below).

## Project Shape

- Rust workspace with crates:
  - `rpe-core`: RAW decode, metadata, develop model, render/color pipeline.
  - `rpe-catalog`: SQLite catalog, import, culling, query/session state.
  - `rpe-cli`: thin command-line E2E surface over core/catalog.
  - `rpe-gui`: egui app, view-only over engine/catalog state.
- Keep domain logic out of the GUI. Engine behavior should be testable
  headlessly.

## Editing Rules

- Prefer existing crate/module patterns over new abstractions.
- Keep changes scoped to the active issue/branch.
- Do not revert or overwrite local changes you did not make.
- Use `cargo fmt --all` for formatting when Rust files change.
- When source under `crates/*/src` changes, add or update tests unless the PR
  can justify `no-e2e: <reason>`.
- Never run depth-limited git fetches (`git fetch`/`pull` with `--depth` or
  `--shallow-since`) in this checkout, including from lane worktrees. A
  depth-limited fetch converts the full clone to a shallow one (graft points in
  `.git/shallow`), and all worktrees share the one `.git` store, so it
  truncates history for every lane at once and breaks merge-base computation.
  `--depth=1` is fine only inside `.github/workflows/*.yml`, where it runs on
  throwaway CI runners. If the repo turns up shallow
  (`git rev-parse --is-shallow-repository` prints `true`), recover with
  `git fetch --unshallow`.

## Test isolation

- The environment and current directory are process-global state. Do not mutate
  them in-process with `std::env::set_var`, `remove_var`, or `set_current_dir`;
  Clippy mechanically rejects those calls across the workspace.
- Tests must inject values or paths, exercise a pure resolver, or configure a
  child process with `Command::{env, env_remove, current_dir}`. A mutex,
  `serial_test`, or `--test-threads=1` does not make in-process environment
  mutation safe on Unix and is not an acceptable exception.
- Treat other mutable process globals, including panic hooks, global
  subscribers/registries, and singleton configuration, as shared state too.
  Use injection, a child process, or an explicitly reviewed startup boundary.

## GUI Input Bindings

- Do not add ad-hoc GUI shortcut handling in views. Add a semantic action and
  default binding in `crates/rpe-gui/src/keymap.rs`, then dispatch that action
  from the app.
- If a new mouse or modifier gesture should be user-configurable, extend the
  same input-binding framework rather than hard-coding the gesture at the call
  site. If it is intentionally not configurable, leave a short local rationale.
- **Do not bind `Cmd/Ctrl+V`, `+C`, or `+X` chords (with any modifiers).**
  eframe's winit layer intercepts them as paste/copy/cut *before* egui emits the
  key press: `egui-winit`'s `is_paste_command`/`is_copy_command`/`is_cut_command`
  match on `command && key == V/C/X` **ignoring Shift**, push an
  `Event::Paste`/`Copy`/`Cut`, and `return` without the `Key` event — so
  `input.key_pressed(Key::V)` never fires and the shortcut silently does nothing.
  The keymap's own overlap check can't catch this (the collision is inside
  eframe, not our table). Pick a different letter for the default binding.

## GUI Tooltips

- Every develop-panel or masking-panel slider (anything rendered through
  `slider`/`slider_with_response` in `crates/rpe-gui/src/main.rs`) must have a
  one-line hover description, in the shared `"<Name> — <what it does>"`
  format, added as an entry to `slider_description` (next to `slider`'s
  definition). `slider_with_response` attaches it automatically via
  `.on_hover_text`, so a new call site needs no extra code at the call
  site — just the table entry.
- This is enforced mechanically, not just by convention: the test
  `smoke::slider_description_is_complete` renders the full develop panel and
  a masking session (brush geometry + a range refinement) and fails if any
  slider label it finds has no `slider_description` entry. A new slider that
  ships without a description fails this test.
- The same "wire one table, get consistency automatically" pattern is the
  model for other repeated-widget-with-description needs (e.g. future
  checkbox/button tooltips) — prefer a shared lookup keyed by label/id plus a
  completeness test over hand-adding `.on_hover_text` at every call site.

## GUI parity with Lightroom

The render path has a mechanical parity gate
(`crates/rpe-core/tests/parity_baseline.json`). GUI *interaction* has none — it
is reviewed by hand against Lightroom's fine-grained behavior, not just the
headline feature. Match the small stuff, or flag the divergence in the PR up
front rather than letting QA find it.

- **Undo granularity inside modal edit modes.** Undo/redo must work live while a
  mode is open (crop, for instance), with each settled gesture pushed onto the
  develop undo stack — not one entry on apply. Esc-to-revert is itself undoable.
- **Per-zone cursors.** A generic cursor is wrong wherever Lightroom has a
  distinctive one: a crosshair implies a drag-to-define tool, so rotate zones
  need Lightroom's arc-with-arrows glyph (implied center = image center).
- **egui has no custom OS cursors.** Lightroom-style cursors are done by hiding
  the pointer (`CursorIcon::None`) and painting a glyph at the pointer position.

Both cursor and undo rules came from QA corrections on the straighten UI
(PR #66); the epic (#45) targets Lightroom parity explicitly, so "close enough"
on ergonomics is a defect, not a polish item.

## Release notes

Every PR must include exactly one release-impact declaration in its body:

- `release-impact: note` for a user-visible change; or
- `release-impact: none - <reason>` for work users cannot observe.

A noted change adds `release-notes/fragments/<issue-or-pr>.json`; do not edit
the `CHANGELOG.md` `Unreleased` prose directly. **When several PRs land under
one issue, key each fragment by its own PR number, not the shared issue
number** — same-issue lanes otherwise collide on a single filename, and a
rebase silently keeps just one of them. Issue #8's label/tag filter note
(PR #265) was lost exactly that way and shipped with no CHANGELOG entry; it had
to be restored later by PR #297. Generate the prose with:

```bash
python scripts/release_notes.py render-unreleased
```

Follow `docs/RELEASE_NOTES.md`. Notes are one sentence, no more than 28 words,
use a canonical visible application area, lead with the user outcome, avoid
implementation details and roadmap language, and use platform-neutral wording
unless explicitly scoped to one platform.

The authoring agent must not approve its own release-note prose. Give the
packet from `python scripts/release_notes.py review-packet --fragment <id>` to
an independent subagent, agent session, or human editor. This instruction
explicitly authorizes a separate review agent for this bounded task. Store the
response at `release-notes/reviews/fragments/<id>.json`, apply every requested
rewrite/merge/omission, and repeat with a fresh packet until it passes. Reviews
are content-addressed, so changing the fragment invalidates the approval.

Every PR also declares `platform-impact: all`, or a scoped `windows`, `macos`,
or `none` value with a reason. Changes involving paths, file deletion, native
dialogs, launching files or URLs, external viewers, shortcuts, installers, or
OS storage locations require explicit Windows and macOS reasoning in the PR's
verification steps. Do not infer cross-platform behavior from the implementer's
machine. Use native terms only in explicitly scoped prose; otherwise use
platform-neutral terms such as `Trash/Recycle Bin` and `system file browser`.
The fragment's `platforms` field must match the product scope.

Release-prep reviews the entire version with `review-packet --version X.Y.Z`
and stores the passing response under `release-notes/reviews/versions/`.
Deterministic and semantic checks both run in the PR gate.

## Verification

Verify on a ladder — narrowest useful check first, broaden as risk warrants,
and reproduce the full hosted CI locally before you touch a PR:

- **Inner loop** (while iterating): narrow `cargo` commands for the code you're
  touching.
  ```bash
  cargo test -p <crate>
  cargo clippy --workspace --all-targets
  cargo fmt --all --check
  ```
- **Commit-worthy checkpoints:** `scripts/ci-local.sh --fast --pr-body-file .git/pr-body.md` - the local-only quick CI jobs (lint, quick-test, transcripts, deny, gate), skipping fixture fetching and coverage.
- **Before opening or updating a PR:** run `scripts/ci/bootstrap-tools.sh` once, then the full `scripts/ci-local.sh --pr-body-file .git/pr-body.md` (no job args). It mirrors every `.github/workflows/{ci,pr-gate}.yml` job, so a green run here is a green hosted CI - run it *before* pushing, not after.
- **Targeted re-runs:** `scripts/ci-local.sh <job> ...` runs just the named jobs
  in order; `scripts/ci-local.sh --list` prints the job names.

`scripts/ci-local.sh` is bash (use Git Bash on Windows) and needs an authenticated `gh` for the fixture jobs (test/parity/bench), python3 >= 3.8 for the gate, and the pinned auxiliary tools installed by `scripts/ci/bootstrap-tools.sh`. Missing selected prerequisites are BLOCKED (exit 3), not project failures. `CONTRIBUTING.md` and `docs/TESTING.md` document the modes in full - this is the agent-facing summary, don't duplicate it there.

Native Windows full CI is expected to go green after the bootstrap step. Any remaining local-only limitations belong in `docs/local-ci-concessions.md`; do not treat required full-mode checks as optional or expected-red.

**A green run only covers the commit it ran against.** If you merge or rebase
`main` into your lane after running local CI, the earlier result no longer
describes what you are about to merge — re-run at least `gate` before handing
back. This is not hypothetical: #305 merged `main` in and merged the PR eight
seconds later, dropping a `CHANGELOG.md` entry that the stale green run could
not have seen. The `pre-push` hook (`scripts/hooks/pre-push`, installed by
`scripts/ci/bootstrap-tools.sh`) re-checks the gate at push time for exactly
this reason; `scripts/ci/check-hooks.sh` verifies it is actually wired up.

**Pass `--base origin/main`, not the default.** `scripts/ci-local.sh` compares
against local `main`, which silently falls behind. A stale base changes which
files count as "changed in this PR", so diff-scoped checks — the release-note
review context, diff coverage — start judging commits that landed weeks ago and
report failures that do not exist. CI now warns when the base is behind its
upstream; do not ignore that warning.

Render/color changes have extra parity expectations. See `docs/TESTING.md` for
the Lightroom parity gate and `crates/rpe-core/tests/parity_baseline.json`.

## Opening PRs

**Check hosted-CI status FIRST — don't discover it by watching a PR.** Read
`docs/ci-status.md` before you open or update a PR. It carries the live on/off
bit. Hosted CI is a private-repo, billing-metered resource that the owner turns
off when free minutes run out, and a disabled state produces **zero** workflow
runs — silent, not a red check — so watching `gh pr checks` for a PR that will
never get a run is exactly the wasted loop this rule exists to prevent.

- **When `docs/ci-status.md` says DISABLED** (the current state): the merge gate
  is a green **full** `scripts/ci-local.sh --pr-body-file .git/pr-body.md` run.
  Run it locally, state the result in the PR body — `local-ci: full run green;
  hosted Actions disabled (see docs/ci-status.md)` — and hand back / merge on the
  human's QA. Do **not** open the PR and poll `gh pr checks`/`gh run watch`; there
  is nothing to watch. If a local prerequisite genuinely BLOCKs the full run,
  name the exact blocked job and use the narrowest green result you can produce.
- **When it says ENABLED:** the two hosted jobs must both be green before
  merging; after opening the PR, watch them to green (`gh pr checks <N>
  --watch`). `scripts/ci-local.sh` stays the recommended pre-push gate — it
  catches fmt/clippy/gate failures without an Actions round-trip.

**Legacy outage annotation (defence in depth).** If `docs/ci-status.md` says
ENABLED but PR checks still fail within seconds and the run annotations say a job
*"was not started"* because of failed account payments or a spending limit
(`gh run view <id>` to read them), hosted CI has gone down since the status file
was last flipped — treat it as DISABLED (use the full-local-CI gate above) and
update `docs/ci-status.md` so the next session doesn't re-discover it.

### PR gate (description quality)

The gate script (`scripts/pr_gate.py`) rejects the PR unless:

1. **`## How to verify`** (or `## How to reproduce`) section exists and is
   non-empty — put concrete CLI commands or GUI click-through steps here,
   not vague prose.
2. **Tests or justification, per crate** — for each crate with changed
   `crates/<name>/src/*.rs` files, the PR must *either* add/modify tests in
   that same crate (test files, or added `#[test]` lines in its diff) *or*
   include a justification line anywhere in the body:
   ```
   no-e2e: <reason, e.g. 'pure refactor, covered by existing smoke tests'>
   ```
3. **Ignored suites stay wired** — every `#[ignore]`-gated suite under
   `crates/*/tests/` must be invoked by name in some `.github/workflows/*.yml`.
   A new harness lands with its CI wiring in the same PR.
4. **Release impact is explicit** — every PR declares `release-impact: note`
   or `release-impact: none - <reason>`. A note adds a structured fragment,
   generated `Unreleased` prose, and a current independent semantic review.
5. **Platform impact is explicit** — every PR declares `platform-impact`;
   Windows- or macOS-only scopes require a reason, and cross-platform native
   behavior requires verification on both supported platforms.
6. **Release notes pass both gates** — objective lint, generated output,
   fragment reviews, and the current version's whole-release review must agree.
7. **`CLAUDE.md` stays a stub** — it must import this file (`@AGENTS.md`) and
   carry no `##` guidance of its own. Add shared rules *here*, not there, so
   Claude and other agents never drift.

The gate re-runs on every push, so fixing the description after the fact works —
just `gh pr edit <N> --body "..."`.

To invoke `pr_gate.py` directly, note that it reads `PR_BODY` and
`CHANGED_FILES` from the **environment only** — it has no flags. The
`--pr-body-file` flag belongs to the `ci-local.sh` / `gate.sh` wrappers, which
translate it into those env vars for you. Driving the Python by hand means
setting them yourself:

```bash
export PR_BODY="$(cat pr-body.md)"
export CHANGED_FILES="$(git diff --name-only origin/main...HEAD)"
python scripts/pr_gate.py
```

### CI (build + tests)

- `cargo fmt --check` and `cargo clippy --workspace` (warnings = errors).
- All `cargo test --workspace` tests pass.
- Engine crates (`rpe-core`, `rpe-catalog`) need **≥ 80 % line coverage** on
  the diff (`cargo-llvm-cov` + `diff-cover`). Binary crates (`rpe-cli`,
  `rpe-gui`) are excluded from line coverage; they rely on smoke tests and the
  manual repro in `## How to verify`.

### Minimal PR body template

```markdown
## Summary
<what changed and why>

no-e2e: <reason>          ← include when no tests were added/changed

## How to verify
<concrete steps — CLI commands or GUI click-through>
```

## Parallel work lanes (git worktrees)

Multiple agent sessions can work different issues concurrently without
contending, each in its own git worktree. The worktrees share one `.git` object
store but have independent working trees, indexes, and branches.

### Invariants

- **One lane = one worktree = one branch = one issue.** Keep a session's context
  to its own lane; do not peek at or build another lane's worktree.
- **Each lane gets its own `target-dir`** via a per-worktree
  `.cargo/config.toml`. This is the only real contention point: a *shared*
  target-dir makes concurrent `cargo build`/`test` block on cargo's build lock,
  silently serializing the lanes. Per-lane dirs avoid that.
- **Use a config *file*, not the `CARGO_TARGET_DIR` env var.** An agent's shell
  may not persist env vars between commands, so an exported var can be dropped on
  the next build. `.cargo/config.toml` is read by cargo on every invocation. It
  is gitignored (`/.cargo/`), so it never dirties the tree or leaks into the PR.
- **The template also caps `jobs = 6`.** Two lanes building concurrently at the
  default (all logical CPUs each) contend hard on a single machine; 6 keeps two
  concurrent lanes at <=12 of this machine's 20 threads. This is separate from
  `scripts/ci-local.sh`'s own background-priority throttle (see its
  `RPE_CI_THROTTLE` env var) — the lane template's `jobs = 6` applies to any
  `cargo` invocation in the lane, not just CI runs.
- **The template repeats `rustc-wrapper = "sccache"`.** A lane's own
  `.cargo/config.toml` shadows the repo-root one *entirely* — cargo does not
  merge `[build]` tables across config files; the nearest file in the walk-up
  wins outright. So a lane that only sets `target-dir` silently drops the root's
  sccache wrapper and cold-builds every dependency from scratch. The template
  must restate the wrapper in each lane so lanes get cache hits too. (This
  matters only if you use sccache; see CONTRIBUTING.md's **Build cache**
  section. If sccache isn't installed, drop the line — a missing wrapper binary
  fails the build.)

### Create a lane

**Before creating the worktree, check free disk space.** A new lane's target-dir
is the exact pressure that exhausts a nearly-full disk, and catching that at
first build is too late — the lane (and its git worktree, its cargo config)
already exists. From the main checkout:

```bash
source scripts/ci/lib.sh
rpe_require_free_space "lane-create" "$((RPE_DISK_RESERVE_GB + RPE_DISK_LANE_BUDGET_GB))"
```

If it blocks, don't widen parallelism to work around it — queue the lane and
free space first (cap the compiler cache, clean an idle lane's rebuildable
target dir, or run `scripts/reap-lanes.sh` for genuinely finished work). This
check is optional tooling (see **Optionality model** below): it protects a
local convenience workflow, not a required gate, and is skippable with
`RPE_DISK_CHECK=0`.

Create the worktree under `.claude/worktrees/<name>`, then **immediately** write
a worktree-local cargo config so it doesn't share the main target-dir:

```powershell
$lane = "issue-NN"   # short slug, e.g. issue-39-slider-calibration
git worktree add ".claude/worktrees/$lane" -b "feat/$lane"
New-Item -ItemType Directory -Force ".claude/worktrees/$lane/.cargo"
Set-Content ".claude/worktrees/$lane/.cargo/config.toml" `
  "[build]`nrustc-wrapper = `"sccache`"`ntarget-dir = `"C:/Users/andri/.cache/rpe-target-$lane`"`njobs = 6"
```

Use the repo's `feat/issue-NN-…` / `fix/issue-NN-…` branch convention. (Claude
Code sessions can use the `EnterWorktree` tool, which creates the worktree on a
`worktree-<name>` branch; rename it with `git branch -m worktree-$lane
feat/$lane` afterward.)

Machine-specific tuning beyond the `jobs = 6` default — CPU affinity masks,
a different jobs count for a single-lane session — belongs in that lane's own
untracked `.cargo/config.toml` or shell env, never in a committed file. For
example, this machine's E-cores are logical CPUs 12-19 (mask `0xFF000`); pin a
build to them with PowerShell's `(Get-Process -Id <pid>).ProcessorAffinity =
0xFF000` if you want a lane to stay off the P-cores entirely.

Note: `CARGO_BUILD_JOBS` (an env var) always outranks `.cargo/config.toml`'s
`jobs` (cargo resolves env before config). `scripts/ci-local.sh` exports
`CARGO_BUILD_JOBS=6` for its own throttled runs unless it's already set in
your shell — so if you raise or lower a lane's `jobs` past 6 for `cargo`
invocations *outside* `ci-local.sh`, also set `CARGO_BUILD_JOBS` in the
lane's shell to match, or `ci-local.sh` runs in that lane will silently fall
back to 6.

### Tear down a lane (after the PR merges)

From the main checkout:

```powershell
$lane = "issue-NN"
git worktree remove ".claude/worktrees/$lane"
git branch -d "feat/$lane"
Remove-Item -Recurse -Force "C:/Users/andri/.cache/rpe-target-$lane"   # optional, reclaim disk
```

### Notes

- The human serializes QA + merge. After lane A merges, rebase the other open
  lanes on the updated `main` (`git rebase main` from within the lane) before
  continuing.
- If a lane runs the GUI, two instances can both open windows, but watch for
  fixed config/cache paths that both instances would read/write; parameterize
  per lane if it matters.

### Admission control

A transcript audit of implementer stalls found the overwhelming majority were
environmental — a full disk, not a design decision — and that starting several
lanes at once on a nearly-full disk can make them **fail simultaneously and
correlatedly**, costing hours per lane. `scripts/reap-lanes.sh` only reclaims
space from finished (merged/closed) lanes; it cannot free a single byte during
a live-lane disk-pressure incident, because it deliberately leaves dirty and
open lanes alone. Cleanup is a recovery lever for finished work, never a fix
for pressure from lanes that are still running.

The mechanism that actually helps is **a gate before work starts**, not a
better janitor:

- **Admission rule:** a new lane should not start unless
  `free space >= reserve + one lane budget` (see the measured, overridable
  thresholds `RPE_DISK_RESERVE_GB` / `RPE_DISK_LANE_BUDGET_GB` /
  `RPE_DISK_WORST_LANE_GB` next to `rpe_require_free_space()` in
  `scripts/ci/lib.sh`). When the arithmetic doesn't allow a lane, **queue it**
  — never widen parallelism because the DAG looks wide.
- **Leave the lane clean.** A dirty lane (uncommitted changes, unmerged
  branch) can never be reclaimed by the reaper and pins its target-dir's
  gigabytes indefinitely. Commit or discard before stepping away from a lane.

#### Optionality model

Everything in this repo's tooling falls into exactly one of three tiers:

| Tier | What it is | Obligation |
| --- | --- | --- |
| Required | Correctness gates every contributor must pass | Must not depend on optional tooling |
| Recommended | Conventions that make lanes cheap and reclaimable | Documented, not enforced |
| Optional | Personal tooling (reaper, skills, tier agents) | Must be ignorable with zero loss |

The governing rule: **no required workflow may depend on optional tooling.**
`scripts/reap-lanes.sh` is Optional, not generic infrastructure — it pins a
specific origin, needs authenticated `gh`, and checks for this repo's
`AGENTS.md` — so nothing required may call it, and a contributor who never
touches it loses nothing. The disk-admission check above is similarly
Optional/Recommended: it can warn and block the *local* `ci-local.sh`
convenience script, but it is not and must not become a required gate that a
contributor without the override env vars can't satisfy or bypass.
