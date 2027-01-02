# Agent Guidance

Single source of truth for agent workflow in this repo. `CLAUDE.md` imports this
file via `@AGENTS.md`; keep `CLAUDE.md` a stub with no `##` sections (`pr_gate.py`
enforces it).

Multiple agents may work this repo concurrently. Treat the repo as shared: check
`git status` first, preserve unrelated local changes, and do all work on a
dedicated branch in its own worktree — never in the main checkout. Follow the
user's global rules for commits, pushes, merges, and releases.

Entry points: `CONTRIBUTING.md` (setup & commands), `docs/TESTING.md` (CI,
parity, scorers, stress), `documentation/README.md` (architecture & render
pipeline).

## Project shape

Rust workspace: `rpe-core` (RAW decode, metadata, develop model, render/color),
`rpe-catalog` (SQLite catalog, import, culling, query/session state), `rpe-cli`
(thin E2E surface over both), `rpe-gui` (egui, view-only over engine/catalog
state), plus `rpe-update` and `rpe-ai`. Keep domain logic out of the GUI so
engine behavior stays headlessly testable.

## Non-obvious rules & traps

- **Never run shallow git fetches** (`--depth`, `--shallow-since`) in any
  checkout or worktree. All worktrees share one `.git`, so a shallow fetch
  truncates history for every lane and breaks merge-base checks (`git fetch
  --unshallow` recovers).
- **Test isolation:** never mutate process-global env or cwd in-process
  (`std::env::set_var`, `remove_var`, `set_current_dir` — clippy forbids them).
  Inject values/paths or configure a child `Command`. Same for panic hooks and
  global singletons.
- **Saved edits keep their look:** any change that alters rendered output for
  already-saved edits requires a new V2 minor version (`docs/V2_VERSIONS.md`),
  even bug fixes. Never add a single-change flag, and never edit a `v2_0` module
  or regenerate its reference renders.
- **GUI input bindings:** add semantic actions and defaults in
  `crates/rpe-gui/src/keymap.rs` rather than ad-hoc view handlers. **Never bind
  `Cmd/Ctrl+V`, `+C`, or `+X` (with any modifiers)** — `egui-winit` swallows
  them into `Event::Paste`/`Copy`/`Cut` (ignoring Shift), so `key_pressed` never
  fires.
- **MCP coverage:** new photographer capabilities, even mouse-only, need a
  shipped MCP path with a test, or an explicit reason why MCP access is
  inappropriate. Add `"mcp": {"tool": "<tool name>", "test": "<Rust path>::<test_name>"}`
  to their Added release-note fragment (or `"mcp": {"reason": "<reason>"}`).
  The PR gate verifies the named tool and test. Classify new `Action` and
  `MouseGesture` variants in `crates/rpe-gui/src/keymap_mcp_tests.rs`.
- **GUI slider tooltips:** every develop/masking slider through `slider` /
  `slider_with_response` needs a `slider_description` entry
  (`"<Name> — <what it does>"`), verified by `smoke::slider_description_is_complete`.
- **GUI Lightroom parity:** Epic #45 targets fine-grained ergonomics, not just
  headline features. Keep live per-gesture undo inside modal edit modes (e.g.
  crop; Esc-to-revert is undoable), and paint custom glyphs with
  `CursorIcon::None` where Lightroom uses distinctive per-zone cursors (e.g.
  rotate arc-with-arrows).
- **Architecture budgets:** enforced by `scripts/ci-local.sh arch --base
  origin/main` (limits: 20 methods / 400 `impl` lines / 15 fields per type, 400
  prod / 600 total lines per `.rs` file, 200 inline test lines, 1,000 sibling
  test lines, 50 lines in `src/main.rs`, 8 direct crate deps, strict layering).
  `arch-budget.toml` may only shrink (delete resolved entries or run
  `cargo run --manifest-path tools/arch-budget/Cargo.toml -- --fix --issue <N>`);
  moving an oversized file changes its `id` and creates an unwaivable violation
  — split it instead. Move >200-line inline tests to
  `#[cfg(test)] #[path = "<stem>_<mod>.rs"] mod <mod>;` or `crates/<crate>/tests/`.
  See `docs/architecture-budgets.md`.
- **Ship to `main` early, as a preview if needed:** avoid extended work on
  feature branches and cherry-picking. Merge small, working pieces. Mark a
  feature that isn't ready with the Preview badge: add it to `Feature` and
  `PREVIEWS` in `crates/rpe-gui/src/v2_preview.rs` and draw its control through
  that module. When it is ready, remove it from `PREVIEWS`.
- **Release notes:** photographer-visible changes to the app, installer, or
  updater need `release-notes/fragments/<PR>.json` (**keyed by PR number, not
  issue number**), regenerated via `python scripts/release_notes.py
  render-unreleased --write` (never hand-edit `CHANGELOG.md` `Unreleased`).
  Every fragment needs an **independent** review (`review-packet --fragment <id>`
  -> `release-notes/reviews/fragments/<id>.json`; authoring agent must not
  approve its own prose). Verify Windows *and* macOS explicitly for OS-sensitive
  behavior, and verify iPadOS where a change touches shared paths, document
  pickers, permissions or storage. See `docs/RELEASE_NOTES.md`.
- **iPad parity:** review the [capability inventory](docs/ios/parity.md) when
  changing a photographer-visible feature on either platform. Update the
  affected capability, evidence, acceptance, action record and scope decision
  in the same PR. Regenerate the spreadsheet when its CSV sources change. The
  PR gate checks the source records and workbook and detects missing desktop
  carryover IDs or semantic actions.

## Verification & PRs

Hosted GitHub Actions (`CI` and `PR gate`) is **ENABLED** on Linux for every PR
and push to `main`.

- **Inner loop:** `cargo test -p <crate>` and `cargo fmt --all --check`.
- **Pre-push (default):**
  ```bash
  scripts/ci-local.sh gate arch fmt --base origin/main
  ```
  Always pass `--base origin/main` (default `main` can lag). Add `parity` for
  render/color changes, and `lint` for Windows/macOS-only `#[cfg]` code (hosted
  lint runs on Linux). Skip full `scripts/ci-local.sh` locally unless debugging
  Windows/macOS or hosted CI is unavailable; push and watch hosted checks with
  `gh pr checks <N> --watch`.
- **Re-check after rebasing/merging `main`:** a green run only covers the commit
  it tested; re-run at least `gate` after integrating `main`.
- **Zero checks on a PR:** usually means `mergeStateStatus == CONFLICTING` (not
  a CI outage) — check `gh pr view <N> --json mergeStateStatus` (re-query if
  `UNKNOWN`), rebase onto `origin/main`, and push. If a run fails in seconds
  citing billing/spending limits, fall back to full `scripts/ci-local.sh --base
  origin/main`.
- **PR body:** optional unless claiming `no-e2e: <reason>` for a crate with
  `src` changes and no test changes (pass via `PR_BODY` or `--pr-body-file`
  locally).
- **Stacked PRs:** merge bottom-up and confirm the next PR's base flipped to
  `main` before merging.

## Parallel work lanes (git worktrees)

One lane = one worktree = one branch = one issue. Do not read or build inside
sibling worktrees (`scripts/fetch-sample.sh` handles fixture reuse safely).

1. **Check free disk first:**
   ```bash
   source scripts/ci/lib.sh
   rpe_require_free_space "lane-create" "$((RPE_DISK_RESERVE_GB + RPE_DISK_LANE_BUDGET_GB))"
   ```
   If blocked, free space or queue the lane — never widen parallelism on a full
   disk.
2. **Create the worktree and its gitignored `.cargo/config.toml`:**
   ```bash
   lane="issue-NN"
   git worktree add ".claude/worktrees/$lane" -b "feat/$lane" origin/main
   mkdir -p ".claude/worktrees/$lane/.cargo"
   cat > ".claude/worktrees/$lane/.cargo/config.toml" <<EOF
   [build]
   target-dir = "$HOME/.cache/rpe-target-$lane"
   jobs = 6
   EOF
   ```
   Keep the `~/.cache/rpe-target-<lane>` naming so `scripts/reap-lanes.sh` can
   reclaim it, and use a config file (not `CARGO_TARGET_DIR`) so non-persistent
   agent shells don't lose it. `sccache` is inherited from the main checkout's
   `.cargo/config.toml` (written by `scripts/setup.sh`).
3. **Keep one Rust toolchain and default `RUSTFLAGS` per lane** so `cargo` and
   `ci-local.sh` share artifacts. `ci-local.sh` coordinates CPU across lanes via
   `~/.cache/rpe-cpu-sem/` (override with `--solo` or `RPE_CPU_MAX_SLICE`).
4. **Leave lanes clean and reap promptly:** dirty lanes pin their target dir
   indefinitely. After merge, remove the worktree, local branch, and
   `~/.cache/rpe-target-<lane>` (or let `scripts/reap-lanes.sh` reclaim them).
5. **Batch GitHub queries:** prefer `gh-graph` or a single `gh issue list
   --json` call over per-issue loops.
