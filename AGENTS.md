# Agent Guidance

This repository may also be worked on by Claude in parallel. Treat the working
tree as shared: inspect `git status` before editing, preserve unrelated local
changes, and avoid touching files already modified by another agent unless the
task requires that exact area.

All bug fixes and feature work must happen on a dedicated branch in an isolated
worktree, not directly in the main checkout. The expected end state for code,
docs, workflow, and release-system changes is a PR unless the user explicitly
asks for local-only work.

## Start Here

- Read `CLAUDE.md` for repo-specific agent workflow, especially PR gates and
  parallel worktree notes. Before editing, create or enter the dedicated
  worktree/branch for the active issue or feature.
- Read `CONTRIBUTING.md` and `docs/TESTING.md` before changing behavior.
- Use `documentation/README.md` as the entry point for architecture and render
  pipeline docs.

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

## GUI Input Bindings

- Do not add ad-hoc GUI shortcut handling in views. Add a semantic action and
  default binding in `crates/rpe-gui/src/keymap.rs`, then dispatch that action
  from the app.
- If a new mouse or modifier gesture should be user-configurable, extend the
  same input-binding framework rather than hard-coding the gesture at the call
  site. If it is intentionally not configurable, leave a short local rationale.
## Verification

Run the narrowest useful checks first, then broaden when risk warrants:

```bash
cargo test -p <crate>
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --all --check
```

Render/color changes have extra parity expectations. See `docs/TESTING.md` for
the Lightroom parity gate and `crates/rpe-core/tests/parity_baseline.json`.

## PR Notes

PR descriptions must include a concrete `## How to verify` or
`## How to reproduce` section. If engine source changed without tests, include
`no-e2e: <reason>`.
