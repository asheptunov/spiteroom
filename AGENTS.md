# Agent Guidance

Single source of truth for agent workflow in this repo. Claude reads it via the
`@AGENTS.md` import in `CLAUDE.md`; Codex and other agents read this file
directly. Keep all shared guidance here — do not add substantive rules to
`CLAUDE.md`, or the two will drift.

Several agents may work this repo at once. Treat the working tree as shared:
check `git status` first, preserve unrelated local changes, and don't touch
files another agent is editing unless the task needs that exact area. All work
happens on a dedicated branch in its own worktree, never in the main checkout.
Follow the user's global guidance for commits, pushes, merges and releases.
Apply the checks below and complete any required PR through merge.

## Start Here

- Read `CONTRIBUTING.md` and `docs/TESTING.md` before changing behavior.
- Use `documentation/README.md` as the entry point for architecture and render
  pipeline docs.
- Check `scripts/` before writing ad-hoc harnesses — offline Lightroom corpus,
  NR, tone, camera-look, and vibrance scorers are indexed in `docs/TESTING.md`.
- Before editing, create or enter the dedicated worktree/branch for the active
  issue (see **Parallel work lanes** below and `docs/parallel-lanes.md`).

## UI verification

Prefer headless checks for Spiteroom. Exercise controls and keyboard navigation
with the existing `rpe-gui` egui_kittest harnesses and test layout geometry at
multiple widths. Use offscreen rendering when available. Provide a clickable
test build with an isolated catalog for interactive review. Keep the desktop
free during builds and waits. Use Computer Use only when the user requests it
or a specific check requires native interaction. Finish that interaction
promptly and respect any interruption.

## Project Shape

Rust workspace: `rpe-core` (RAW decode, metadata, develop model, render/color),
`rpe-catalog` (SQLite catalog, import, culling, query/session state), `rpe-cli`
(thin E2E surface over both), `rpe-gui` (egui, view-only over engine/catalog
state), plus `rpe-update` and `rpe-ai`. Keep domain logic out of the GUI; engine
behavior must be testable headlessly.

## Editing Rules

- Prefer existing crate/module patterns over new abstractions.
- Keep changes scoped to the active issue/branch.
- Do not revert or overwrite local changes you did not make.
- Use `cargo fmt --all` for formatting when Rust files change.
- When source under `crates/*/src` changes, add or update tests unless the PR
  can justify `no-e2e: <reason>`.
- Never run depth-limited git fetches (`--depth`, `--shallow-since`) in this
  checkout, including from lane worktrees: all worktrees share one `.git`, so a
  shallow fetch truncates history for every lane at once and breaks merge-base
  computation. `--depth=1` is fine only in `.github/workflows/*.yml`, on
  throwaway runners. If `git rev-parse --is-shallow-repository` prints `true`,
  recover with `git fetch --unshallow`.

## Test isolation

- The environment and current directory are process-global state. Do not mutate
  them in-process with `std::env::set_var`, `remove_var`, or `set_current_dir`;
  Clippy mechanically rejects those calls across the workspace.
- Tests must inject values or paths, exercise a pure resolver, or configure a
  child process with `Command::{env, env_remove, current_dir}`. A mutex,
  `serial_test`, or `--test-threads=1` does not make in-process environment
  mutation safe on Unix and is not an acceptable exception.
- Panic hooks, global registries, and singleton config are shared state too.
  Use injection, a child process, or a reviewed startup boundary.

## Saved edits keep their look

A change that would make an already saved photo look different needs a new V2
minor version, even if it fixes a bug. All such changes in one release share one
version. Interface changes and speedups with identical output don't need one.
Never add a flag for a single change, and never edit a `v2_0` module or
regenerate its reference renders. `docs/V2_VERSIONS.md` has the steps.

## GUI Input Bindings

- Do not add ad-hoc GUI shortcut handling in views. Add a semantic action and
  default binding in `crates/rpe-gui/src/keymap.rs`, then dispatch that action
  from the app.
- If a new mouse or modifier gesture should be user-configurable, extend the
  same input-binding framework rather than hard-coding the gesture at the call
  site. If it is intentionally not configurable, leave a short local rationale.
- **Do not bind `Cmd/Ctrl+V`, `+C`, or `+X` chords, with any modifiers.**
  `egui-winit` matches `command && key == V/C/X` **ignoring Shift**, emits
  `Event::Paste`/`Copy`/`Cut`, and returns without the `Key` event — so
  `key_pressed(Key::V)` never fires and the binding silently does nothing. The
  keymap's overlap check can't catch it (the collision is inside eframe, not our
  table). Pick a different letter.

## GUI Tooltips

Every develop- or masking-panel slider (anything through `slider` /
`slider_with_response`) needs a `slider_description` entry in the shared
`"<Name> — <what it does>"` format, next to `slider`'s definition.
`slider_with_response` attaches it via `.on_hover_text`, so the call site needs
nothing. The test `smoke::slider_description_is_complete` renders the full
develop panel and a masking session and fails on any slider with no entry.

Prefer that pattern — one shared lookup keyed by label plus a completeness test
— over hand-adding `.on_hover_text` for any future repeated widget.

## GUI parity with Lightroom

The render path has a mechanical parity gate
(`crates/rpe-core/tests/parity_baseline.json`). GUI *interaction* has none — it
is reviewed by hand against Lightroom's fine-grained behavior, not just the
headline feature. Match the small stuff, or flag the divergence in the PR up
front rather than letting QA find it. Epic #45 targets parity explicitly, so
"close enough" on ergonomics is a defect, not a polish item.

- **Undo granularity inside modal edit modes.** Undo/redo must work live while a
  mode is open (crop, for instance), with each settled gesture pushed onto the
  develop undo stack — not one entry on apply. Esc-to-revert is itself undoable.
- **Per-zone cursors.** A generic cursor is wrong wherever Lightroom has a
  distinctive one: a crosshair implies a drag-to-define tool, so rotate zones
  need Lightroom's arc-with-arrows glyph (implied center = image center). egui
  has no custom OS cursors — hide the pointer (`CursorIcon::None`) and paint a
  glyph at its position.

## Architecture budgets

Size and coupling limits, enforced by `tools/arch-budget/` via the `arch` job:
**20 methods** / **400 `impl` lines** / **15 fields** per type (fields only bite
past 5 methods), **400 production** and **600 total** lines per `.rs` file,
**200** lines in an inline `#[cfg(test)]` module and **1,000** in a
`#[cfg(test)] #[path]` sibling, **50** lines in `src/main.rs`, **8** direct
deps per crate. A crate with a `[[bin]]` must declare a `[lib]`, and an internal
dependency must point at a strictly lower `[layering.ranks]` entry.
`docs/architecture-budgets.md` has the reasoning and the refactor plan (#373).

```bash
scripts/ci-local.sh arch --base origin/main               # what CI runs
cargo run --manifest-path tools/arch-budget/Cargo.toml    # just the check
```

**`arch-budget.toml` records known violations, and may only shrink.** CI
compares it against the merge base: an added `id` fails, so a violation cannot
be waived in the commit that introduces it — fix the code. A gone violation
fails too; delete the entry or run `--fix --issue <N>`, which regenerates the
list and keeps surviving issue numbers. `issue = 0` is rejected. **Raising a
budget fails the same way** — a looser threshold would make its entries look
fixed. Tightening is always allowed.

**Moving code does not clear a budget.** An `id` embeds a path, so relocating an
oversized file's contents raises a *new*, unwaivable violation. Split it.

Inline tests past 200 lines move to a `#[cfg(test)] #[path = "<stem>_<mod>.rs"]
mod <mod>;` sibling — same target, same privacy, so no test changes meaning — or
to `crates/<crate>/tests/` when only the public API is needed.

## Release notes

Every PR must include exactly one release-impact declaration in its body:

- `release-impact: note` for a user-visible change; or
- `release-impact: none - <reason>` for work users cannot observe.

A noted change adds `release-notes/fragments/<PR>.json` — **keyed by its own PR
number, not the shared issue number**, or same-issue lanes collide on one
filename and a rebase silently keeps just one (that is how PR #265's note was
lost). Never edit the `CHANGELOG.md` `Unreleased` prose directly; regenerate it in
place with `python scripts/release_notes.py render-unreleased --write`.

Follow `docs/RELEASE_NOTES.md`: one sentence, ≤28 words, a canonical visible
application area, user outcome first, no implementation detail or roadmap
language, platform-neutral unless explicitly scoped.

**The authoring agent must not approve its own prose.** Give the packet from
`review-packet --fragment <id>` to an independent subagent, session, or human —
this instruction authorizes that separate review agent — store the reply at
`release-notes/reviews/fragments/<id>.json`, apply every rewrite, and repeat
until it passes. Reviews are content-addressed, so editing the fragment
invalidates the approval. Release-prep does the same per version
(`--version X.Y.Z` → `release-notes/reviews/versions/`).

Every PR also declares `platform-impact: all`, or a scoped `windows`, `macos`,
or `none` with a reason. Paths, file deletion, native dialogs, launching files
or URLs, external viewers, shortcuts, installers, and OS storage locations need
explicit Windows *and* macOS reasoning in the verification steps — never infer
one platform's behavior from the other. Use platform-neutral terms
(`Trash/Recycle Bin`, `system file browser`) outside explicitly scoped prose.
The fragment's `platforms` field must match the product scope.

## Verification

Verify on a ladder — narrowest useful check first, and let hosted GitHub Actions
run the heavy full suite when `docs/ci-status.md` is **ENABLED**:

- **Inner loop** (while iterating): narrow `cargo` commands for the code you're
  touching.
  ```bash
  cargo test -p <crate>
  cargo clippy --workspace --all-targets
  cargo fmt --all --check
  ```
- **Before opening or updating a PR (when hosted CI is ENABLED — current state):**
  run the fast local pre-push check instead of a full local CI pass:
  ```bash
  scripts/ci-local.sh gate arch lint --base origin/main --pr-body-file .git/pr-body.md
  ```
  Plus `scripts/ci-local.sh parity` if you changed render/color code. **Do not
  run a full `scripts/ci-local.sh` locally by default** when hosted CI is
  ENABLED — pushing and letting GitHub Actions run `test`, `parity`, `bench`,
  `transcripts`, and `deny` in parallel avoids saturating local CPU and disk.
- **Full local CI (when hosted CI is TAG-ONLY/DISABLED, or for Windows/macOS debugging):**
  `scripts/ci/bootstrap-tools.sh` once, then
  `scripts/ci-local.sh --base origin/main --pr-body-file .git/pr-body.md`.
  It runs cheap gates first (`gate arch lint deny test parity bench transcripts`)
  and **fails fast** on the first failing job (pass `--keep-going` to continue).
- **Targeted re-runs:** `scripts/ci-local.sh <job> ...`; `--list` names them.
  Pass `--coverage` only when you specifically want an on-demand `llvm-cov` +
  `diff-cover` report (off by default).

`ci-local.sh` is bash (Git Bash on Windows) and needs authenticated `gh` for the
fixture jobs, python3 ≥ 3.8 for the gate, and the tools `bootstrap-tools.sh`
pins. Missing prerequisites are BLOCKED (exit 3), not failures. Full Windows CI
is expected green after bootstrap; genuine local-only gaps belong in
`docs/local-ci-concessions.md`, never treated as expected-red. `CONTRIBUTING.md`
and `docs/TESTING.md` document the modes in full — don't duplicate them.

**A green run only covers the commit it ran against.** Merge or rebase `main`
into your lane afterwards and the result no longer describes what you are about
to merge — re-run at least `gate`. #305 merged `main` in and merged the PR eight
seconds later, dropping a `CHANGELOG.md` entry the stale run could not have
seen. `scripts/hooks/pre-push` re-checks the gate at push time for this reason;
`scripts/ci/check-hooks.sh` verifies it is wired up.

**Pass `--base origin/main`, not the default**, which is local `main` and
silently falls behind. A stale base changes which files count as changed, so
diff-scoped checks (release-note context, diff coverage) start judging commits
that landed weeks ago. CI warns when the base is behind; don't ignore it.

Render/color changes have extra parity expectations. See `docs/TESTING.md` for
the Lightroom parity gate and `crates/rpe-core/tests/parity_baseline.json`.

## Opening PRs

**Read `docs/ci-status.md` FIRST — don't discover hosted CI's state by watching
a PR.** It has been turned off before, and a disabled state produces **zero**
workflow runs, silent rather than red, so polling `gh pr checks` for a
run that will never exist is the exact waste this rule prevents.

- **ENABLED** (the current state): both hosted workflows (`CI` and `PR gate`)
  run automatically on every PR and must be green before merging — watch them
  with `gh pr checks <N> --watch`. Run the fast local pre-push check
  (`gate arch lint` + targeted `cargo test -p <crate>`) before pushing instead
  of a full local `ci-local.sh`.
- **TAG-ONLY or DISABLED:** no PR gets hosted runs, so the merge gate falls back
  to a green **full** `scripts/ci-local.sh --base origin/main --pr-body-file
  .git/pr-body.md` run. State it in the PR body — `local-ci: full run green;
  hosted Actions is tag-only (see docs/ci-status.md)`. Do **not** poll
  `gh pr checks`/`gh run watch`. If a prerequisite genuinely BLOCKs the full
  run, name the blocked job and use the narrowest green result you can produce.
- **ENABLED but checks fail within seconds**, with annotations saying a job
  *"was not started"* over payments or a spending limit (`gh run view <id>`):
  hosted CI went down since the file was flipped. Treat it as DISABLED and
  update `docs/ci-status.md`.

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
   `crates/*/tests/` must be invoked by name in a `scripts/ci/jobs/*.sh` that
   a workflow itself invokes. A new harness lands with its wiring in the same PR.
4. **Release impact is explicit** — every PR declares `release-impact: note`
   or `release-impact: none - <reason>`. A note adds a structured fragment,
   generated `Unreleased` prose, and a current independent semantic review.
5. **Platform impact is explicit** — every PR declares `platform-impact`;
   Windows- or macOS-only scopes require a reason, and cross-platform native
   behavior requires verification on both supported platforms.
6. **`CLAUDE.md` stays a stub** — it must import this file (`@AGENTS.md`) and
   carry no `##` guidance of its own. Add shared rules *here*, not there, so
   Claude and other agents never drift.
7. **The workspace version is releasable** — `[workspace.package] version` has
   a matching non-empty `## X.Y.Z` section in `CHANGELOG.md`.
8. **Release notes pass both gates** — objective lint, generated output,
   fragment reviews, and the current version's whole-release review must agree.

The gate re-runs on every push, so fixing the description afterwards works —
`gh pr edit <N> --body "..."`. `pr_gate.py` itself has no flags; it reads
`PR_BODY` and `CHANGED_FILES` from the environment only (`--pr-body-file`
belongs to the `ci-local.sh` / `gate.sh` wrappers, which set them for you).

### CI (build + tests)

- `cargo fmt --check` and `cargo clippy --workspace` (warnings = errors).
- All `cargo test --workspace` tests pass (uninstrumented by default; per-crate
  test additions are enforced by `pr_gate.py`).
- On-demand LLVM line coverage (`cargo-llvm-cov` + `diff-cover` ≥ 80% on
  non-CLI/GUI crates) is opt-in via `--coverage` or `RPE_FORCE_COVERAGE=1`.

### Minimal PR body template

```markdown
## Summary
<what changed and why>

no-e2e: <reason>          ← when no tests were added/changed

## How to verify
<concrete steps — CLI commands or GUI click-through>
```

(Plus `release-impact:` and `platform-impact:` lines, per the sections above.)


## Parallel work lanes (git worktrees)

Several agent sessions can work different issues at once, each in its own git
worktree under `.claude/worktrees/<lane>`. **`docs/parallel-lanes.md` has the
commands, the tuning knobs, and the reasoning** — read it before creating or
tearing down a lane. The invariants:

- **One lane = one worktree = one branch = one issue.** Do not peek at or build
  another lane's worktree.
- **Each lane gets its own `.cargo/config.toml`** setting `target-dir` to
  `~/.cache/rpe-target-<lane>` (the exact `rpe-target-*` prefix under `~/.cache`
  is required so `scripts/reap-lanes.sh` can reclaim the cache when the lane
  finishes — never invent ad-hoc cache names outside `~/.cache/rpe-target-*`),
  `jobs = 6`, and (if you use sccache) `rustc-wrapper`. A lane config shadows
  the repo-root one entirely — cargo does not merge `[build]` tables — so a
  lane that sets only `target-dir` silently loses the cache. The file is
  gitignored, so lane tuning never lands in a PR.
- **Check free disk before creating a lane**, not at first build:
  `rpe_require_free_space "lane-create" "$((RPE_DISK_RESERVE_GB + RPE_DISK_LANE_BUDGET_GB))"`
  after sourcing `scripts/ci/lib.sh`. If it blocks, queue the lane — do not
  widen parallelism because the DAG looks wide. Most agent stalls audited in
  this repo were a full disk, not a design problem.
- **Leave the lane clean.** `scripts/reap-lanes.sh` only reclaims finished
  (merged/closed) lanes; a dirty one pins its target-dir forever. Check
  `git worktree list` before reading paths in sibling worktrees.
- **Batch GitHub queries.** Use `gh-graph` or a single `gh issue list --json`
  query instead of dozens of per-issue MCP calls.

Tooling is tiered — **Required** gates, **Recommended** conventions, **Optional**
personal tooling (the reaper, the disk check, agent definitions). No required
workflow may depend on optional tooling.
