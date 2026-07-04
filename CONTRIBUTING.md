# Contributing

This repo follows a lightweight, gated trunk-based workflow. The engine is
decoupled from the UI, so nearly everything is testable headlessly — and CI
enforces that it is.

## Workflow

1. Pick/!create an issue. Work is tracked as **GitHub Issues** on the project
   board; milestones (M1, M2, …) set direction, `priority:P0..P2` orders within.
2. Branch from `main`: `area/short-slug` (e.g. `render/demosaic`, `gui/filmstrip`).
3. Commit using [Conventional Commits](https://www.conventionalcommits.org/)
   (`feat:`, `fix:`, `perf:`, `refactor:`, `docs:`, `test:`, `chore:`). Keep the
   subject to one line.
4. Open a PR into `main`. Fill in the PR template (see **PR requirements**).
5. CI must be green and the PR approved; merge is **squash**.

**Enforcement on `main`:** the repo is private on a free plan, where GitHub's
mechanical branch protection/rulesets aren't available. So enforcement is by
**convention**: CI runs and is visible on every PR (don't merge red), `CODEOWNERS`
auto-requests review, and we always branch → PR → green → review → squash. A
ruleset (`scripts/`-prepared) can be enabled the moment the repo moves to GitHub
Pro to make this mechanical.

## PR requirements (enforced by CI)

The **PR gate** check fails your PR unless:

- The **"How to verify / reproduce"** section is filled with concrete steps
  (CLI commands and/or GUI click-through). This is how features get verified
  without reading the diff.
- Source changed under `crates/*/src` **and** tests changed too — _or_ you add a
  justification line in the PR body: `no-e2e: <reason>`.

The **same** gate runs locally so you catch failures before CI. A `pre-push` hook
(`scripts/hooks/pre-push`, installed via `git config core.hooksPath scripts/hooks`)
hard-blocks a push whose live PR body fails the gate. To check a draft body before
opening the PR: `python3 scripts/pr_gate.py --body-file <file>`.

The **CI** check additionally requires: `cargo fmt --check`, `cargo clippy`
(warnings = errors), all tests passing, and **≥80% diff coverage** on changed
**engine** lines — `rpe-core`/`rpe-catalog` (`cargo-llvm-cov` + `diff-cover`).
The binary/UI crates (`rpe-cli`, `rpe-gui`) are excluded from line coverage and
verified by E2E tests, the GUI smoke test, `egui_kittest` (planned), and the
required manual repro.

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
cargo clippy --workspace --all-targets

# Decode/render E2E need the RAW fixture (private release asset):
scripts/fetch-sample.sh         # requires an authenticated `gh`

# Apps:
cargo run -p rpe-cli -- --catalog /tmp/t.rpedb import ./samples
cargo run -p rpe-gui -- /tmp/t.rpedb
```

## Parallel / agent work

Independent issues (e.g. across `core` vs `gui`) can be developed concurrently,
including by separate agents in isolated git worktrees, each opening its own PR.
The crate boundaries keep conflicts low; coordinate on shared types via the
issue tracker.
