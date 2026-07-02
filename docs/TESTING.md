# Testing strategy

The goal: confidence that features work and stay working, **without** the owner
hand-reviewing every line or manually UI-testing every PR. The engine/UI split
makes this achievable — every core feature is exercisable headlessly.

## Layers

| Layer | What it covers | Where | Needs UI |
|---|---|---|---|
| Unit | pure logic (edit model, serde, query/sort/group, histogram, levels) | `#[test]` in each crate | no |
| Integration / E2E (engine) | full flows: import → cull → develop → query; decode | `crates/*/tests/*.rs` | no |
| CLI golden transcripts | black-box the whole stack via the `rpe` binary; human-readable command/output | `crates/rpe-cli/tests/` (`trycmd`) | no |
| Render snapshots | developed pixels vs. a committed reference within tolerance | `crates/rpe-core` / `rpe-render` tests + CI artifacts | no |
| UI smoke | construct app state, drive transitions headlessly, assert no panic | `crates/rpe-gui` `#[cfg(test)]` | headless |

The **CLI golden transcripts** are the owner-facing E2E regression suite: they're
plain text, runnable with `cargo test`, and reviewable without reading Rust.

## Enforcement (CI gates, required by branch protection)

- **`fmt` + `clippy -D warnings`** — style/lint.
- **`cargo test --workspace`** — all layers run (via `cargo-llvm-cov`).
- **Diff coverage ≥ 80%** — changed lines must be covered (`diff-cover` against
  the base branch). **Scope: the engine crates** (`rpe-core`, `rpe-catalog`);
  the binary/UI crates (`rpe-cli`, `rpe-gui`) are excluded from line coverage and
  instead verified by E2E tests, the headless GUI smoke test, `egui_kittest`
  (planned), and the enforced manual repro. Forces tests to exist for new engine
  code.
- **PR gate** — required "How to verify / reproduce" section; and source changes
  must come with test changes or an explicit `no-e2e: <reason>` (see
  `scripts/pr_gate.py`).
- **Parity non-regression** — the default render is scored against a Lightroom
  reference export (CIELAB, split into tone/color; see
  `documentation/render-pipeline.md`) and **ratcheted** against
  `crates/rpe-core/tests/parity_baseline.json`: any metric drifting above its
  committed baseline (+ small tolerance) fails. Improvements pass; intentional
  trade-offs update the baseline in the same PR, so the regression is a
  reviewable diff.

## Test fixtures

Decode/render tests need a real RAW, and the parity gate needs its Lightroom
reference render. Both fixtures — the 54 MB Sony A1 II sample and its 22 MB
Lightroom-defaults JPEG — are **not** in git (large, not redistributable). They
live as assets on a **private GitHub Release** (`test-fixtures` tag) and are
fetched by `scripts/fetch-sample.sh`:

- **CI** uses the built-in `GITHUB_TOKEN` (repo-scoped, no extra secrets).
- **Locally** an authenticated `gh` fetches them.
- Tests that need them are **gated on their presence** via
  `rpe_core::test_support::fixtures_or_skip`, so they skip cleanly if
  unavailable rather than failing spuriously. CI jobs that fetch fixtures set
  `RPE_REQUIRE_SAMPLES=1` to invert that: there, a missing fixture is a
  failure, so a broken fetch can't silently pass.

## Platforms

CI currently runs on **Linux only** (mirrors the dev environment, unblocks us).
The macOS/Windows matrix is tracked as a separate issue, important because the
release targets are macOS/Windows.

## Planned

- `trycmd` CLI transcript suite (the readable regression surface).
- `egui_kittest` headless interaction + visual snapshot tests (tracked issue).
- Render reference-image snapshots once the real pipeline exists.
- `criterion` benchmarks + perf-regression tracking (performance is a goal).
