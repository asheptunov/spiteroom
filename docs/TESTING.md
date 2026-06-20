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

## Test fixtures

Decode/render tests need a real RAW. The 54 MB Sony A1 II sample is **not** in
git (large, not redistributable). It lives as an asset on a **private GitHub
Release** (`test-fixtures` tag) and is fetched by `scripts/fetch-sample.sh`:

- **CI** uses the built-in `GITHUB_TOKEN` (repo-scoped, no extra secrets).
- **Locally** an authenticated `gh` fetches it.
- Tests that need it are **gated on its presence** (`decode_real_sample_if_present`
  style), so they skip cleanly if it's unavailable rather than failing spuriously.

## Platforms

CI currently runs on **Linux only** (mirrors the dev environment, unblocks us).
The macOS/Windows matrix is tracked as a separate issue, important because the
release targets are macOS/Windows.

## Planned

- `trycmd` CLI transcript suite (the readable regression surface).
- `egui_kittest` headless interaction + visual snapshot tests (tracked issue).
- Render reference-image snapshots once the real pipeline exists.
- `criterion` benchmarks + perf-regression tracking (performance is a goal).
