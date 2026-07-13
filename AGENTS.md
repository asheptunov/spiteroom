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
- **Commit-worthy checkpoints:** `scripts/ci-local.sh --fast` — the quick CI
  jobs (lint, gate, deny, transcripts, test), skipping the minutes-long fixture
  jobs (parity, bench).
- **Before opening or updating a PR:** the full `scripts/ci-local.sh` (no args).
  It mirrors every `.github/workflows/{ci,pr-gate}.yml` job, so a green run here
  is a green hosted CI — run it *before* pushing, not after.
- **Targeted re-runs:** `scripts/ci-local.sh <job> ...` runs just the named jobs
  in order; `scripts/ci-local.sh --list` prints the job names.

`scripts/ci-local.sh` is bash (use Git Bash on Windows) and needs an
authenticated `gh` for the fixture jobs (test/parity/bench) plus python3 ≥ 3.8
for the gate. `CONTRIBUTING.md` and `docs/TESTING.md` document the modes in
full — this is the agent-facing summary, don't duplicate it there.

**On Windows the full run can't go fully green** — hosted CI is Linux-only, so
the `transcripts` job trips on the `rpe[EXE]` binary suffix, and `test`/`deny`
skip-as-fail unless `cargo-llvm-cov`/`cargo-deny` are installed. There, the
practical pre-PR gate is `scripts/ci-local.sh --fast` plus any targeted jobs
your change touches; a truly-green *full* run means Linux (a Linux box, WSL, or
letting hosted CI run it once billing is restored). These are tracked
concessions — see `docs/local-ci-concessions.md`.

Render/color changes have extra parity expectations. See `docs/TESTING.md` for
the Lightroom parity gate and `crates/rpe-core/tests/parity_baseline.json`.

## Opening PRs

CI has two independent jobs; both must be green before merging.

**Hosted-CI outage (billing).** If PR checks fail within seconds and the run
annotations say a job *"was not started"* because of failed account payments or
a spending limit (`gh run view <id>` to read them), hosted CI is down, not your
PR. Don't retry-thrash the checks. A green **full** `scripts/ci-local.sh` run
stands in as the merge gate — run it locally and state the result in the PR
body, e.g. `local-ci: full run green; hosted Actions blocked on billing`. On
Windows, where a full run can't go fully green (see Verification above), run
`--fast` plus the jobs your change touches and say so, e.g.
`local-ci: --fast + <jobs> green on Windows; transcripts/test/deny are Linux-only`.
This rule only triggers on the billing annotation, so it's harmless once hosted
CI is funded again.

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
4. **Changelog for user-facing PRs** — a `feat`/`fix`/`perf` title touching
   `crates/` must update `CHANGELOG.md` (succinct bullet under `Unreleased`)
   or include `no-changelog: <reason>` in the body.
5. **`CLAUDE.md` stays a stub** — it must import this file (`@AGENTS.md`) and
   carry no `##` guidance of its own. Add shared rules *here*, not there, so
   Claude and other agents never drift.

The gate re-runs on every push, so fixing the description after the fact works —
just `gh pr edit <N> --body "..."`.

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

### Create a lane

Create the worktree under `.claude/worktrees/<name>`, then **immediately** write
a worktree-local cargo config so it doesn't share the main target-dir:

```powershell
$lane = "issue-NN"   # short slug, e.g. issue-39-slider-calibration
git worktree add ".claude/worktrees/$lane" -b "feat/$lane"
New-Item -ItemType Directory -Force ".claude/worktrees/$lane/.cargo"
Set-Content ".claude/worktrees/$lane/.cargo/config.toml" `
  "[build]`ntarget-dir = `"C:/Users/andri/.cache/rpe-target-$lane`""
```

Use the repo's `feat/issue-NN-…` / `fix/issue-NN-…` branch convention. (Claude
Code sessions can use the `EnterWorktree` tool, which creates the worktree on a
`worktree-<name>` branch; rename it with `git branch -m worktree-$lane
feat/$lane` afterward.)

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
