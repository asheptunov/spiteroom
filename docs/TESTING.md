# Testing strategy

The goal: confidence that features work and stay working, **without** the owner
hand-reviewing every line or manually UI-testing every PR. The engine/UI split
makes this achievable — every core feature is exercisable headlessly.

## Layers

| Layer | What it covers | Where | Needs UI |
|---|---|---|---|
| Unit | pure logic (edit model, serde, query/sort/group, histogram, levels) | `#[test]` in each crate | no |
| Integration / E2E (engine) | full flows: import → cull → develop → query; decode | `crates/*/tests/*.rs` | no |
| CLI E2E | black-box the whole stack via the `rpe` binary; human-readable command/output | `crates/rpe-cli/tests/cli.rs` (`assert_cmd`; `trycmd` transcripts planned) | no |
| Render snapshots | developed pixels vs. a committed reference within tolerance | `crates/rpe-core` / `rpe-render` tests + CI artifacts | no |
| UI smoke | construct app state, drive transitions headlessly, assert no panic | `crates/rpe-gui` `#[cfg(test)]` | headless |

The **CLI E2E suite** is the owner-facing regression surface: it runs the real
binary the way a user would, and its assertions read like a session transcript.

The catalog has its own layer of "does old data still work" coverage: a
per-schema-version SQL fixture corpus in `crates/rpe-catalog/tests/fixtures/`
that every historical version regression-tests against on every run. See
[`CATALOG-COMPAT.md`](CATALOG-COMPAT.md) for the versioning/backup/recovery
policy and the checklist for adding a fixture when the schema changes.

## The E2E rule

**Test a change at the outermost layer it affects** — unit tests alone are only
acceptable for pure internal logic with no observable flow change:

- new/changed engine behavior gets an integration/E2E test in `crates/*/tests/`
  exercising the whole flow it participates in (import → cull → develop →
  render), not just the new function;
- new/changed user-visible behavior (command, flag, output line, exit code)
  additionally gets a CLI E2E in `crates/rpe-cli/tests/cli.rs`;
- decode-dependent E2Es gate on `rpe_core::test_support::fixtures_or_skip` and
  ship their fixture in the same PR (`test-fixtures` release entry +
  `scripts/fetch-sample.sh` + `samples/SOURCES.md` provenance). **No
  soft-skipped suites:** CI sets `RPE_REQUIRE_SAMPLES=1`, so a test whose
  fixture is missing fails there rather than silently skipping.

When an E2E genuinely doesn't fit, the PR body must say so: `no-e2e: <reason>`
(enforced by the PR gate).

## Enforcement (CI gates, required by branch protection)

- **`fmt` + `clippy -D warnings`** — style/lint.
- **`cargo test --workspace`** — all layers run (via `cargo-llvm-cov`).
- **Diff coverage ≥ 80%** — changed lines must be covered (`diff-cover` against
  the base branch). **Scope: the engine crates** (`rpe-core`, `rpe-catalog`);
  the binary/UI crates (`rpe-cli`, `rpe-gui`) are excluded from line coverage and
  instead verified by E2E tests, the headless GUI smoke test, the `egui_kittest`
  interaction tests (in-tree, run with the workspace tests), and the enforced
  manual repro. Forces tests to exist for new engine code.
- **PR gate** (`scripts/pr_gate.py`) —
  - required "How to verify / reproduce" section;
  - source changes in a crate must come with test changes **in that same
    crate** or an explicit `no-e2e: <reason>` (a GUI PR can't satisfy the rule
    with an engine test);
  - every `#[ignore]`-gated suite under `crates/*/tests/` must be invoked by
    name in some `.github/workflows/*.yml` — ignored suites only run when a
    workflow asks, so a harness without CI wiring is a gate that never gates.
    **Ship the harness and its CI wiring in the same PR.**
  - every PR declares its release impact; noted changes add a structured
    fragment and an independent, content-addressed semantic review;
  - the release-note compiler checks the generated changelog, objective prose
    rules, platform language, planned work, duplicates, and review freshness.
- **Parity non-regression** — the default render (full-res) **and every
  Lightroom single-slider sweep** (preview-res; exposure, contrast,
  highlights/shadows, whites/blacks, vibrance/saturation, temp/tint) are
  scored against their Lightroom reference exports (CIELAB, split into
  tone/color; see `documentation/render-pipeline.md`) and **ratcheted**
  against `crates/rpe-core/tests/parity_baseline.json`: any metric drifting
  above its committed baseline (+ small tolerance) fails. Improvements pass;
  intentional trade-offs regenerate the baseline in the same PR
  (`RPE_UPDATE_BASELINE=1 cargo test -p rpe-core --release --test
  parity_samples -- --ignored`), so the regression is a reviewable diff. The
  sweep-to-settings table lives in `rpe_core::test_support::lr_sweep_cases`;
  the render constants those cases pin are fit offline by
  `crates/rpe-core/examples/calibrate.rs` (see its module docs).
- **Micro-detail non-regression** — the parity metric resizes to ~512px, which
  deliberately absorbs the artifacts noise-control work (#89) targets. The
  companion gate (`crates/rpe-core/tests/micro_samples.rs`) scores
  full-resolution 512px crops (`rpe_core::test_support::MICRO_CROPS`, rendered
  via `RenderParams::region` in milliseconds) with `rpe_core::micro`: a 1:1
  crop ΔE against the full-res Lightroom export plus no-reference
  `chroma_noise` / `false_color` / `luma_acutance` scores, ratcheted against
  `crates/rpe-core/tests/micro_baseline.json` under the same
  `RPE_UPDATE_BASELINE=1` regeneration policy (`luma_acutance` ratchets as a
  lower bound — denoising can't pay for its wins by blurring luma).

## Running CI locally

`scripts/ci-local.sh` reproduces the GitHub Actions jobs on your machine — for
when Actions minutes are exhausted, or to catch platform-specific failures the
Linux runner can't (see **Platforms** below). It mirrors the jobs in
`.github/workflows/{ci,pr-gate}.yml`; keep it in sync when those change.

```bash
scripts/ci/bootstrap-tools.sh                         # install pinned local CI tools
scripts/ci-local.sh --pr-body-file .git/pr-body.md    # every job (full CI parity)
scripts/ci-local.sh --fast --pr-body-file .git/pr-body.md
scripts/ci-local.sh lint gate --pr-body-file .git/pr-body.md
scripts/ci-local.sh --list
```

Copy `.github/pull_request_template.md` to `.git/pr-body.md`, fill it in, and pass that same file to `--pr-body-file` before a PR exists. With a body file but no title, the gate uses the last commit subject; without a body file and without an open PR, the gate is BLOCKED.

Iterate with `--fast` (or a single named job), then run the full set before pushing. The fast preset is local-only: `lint`, `quick-test`, `transcripts`, `deny`, and `gate`. `quick-test` runs ordinary `cargo test --workspace` without fixture fetching, `RPE_REQUIRE_SAMPLES`, or coverage. The fixture jobs (`test`, `parity`, `bench`) fetch the private RAW fixtures via an authenticated `gh`.

Run `scripts/ci/bootstrap-tools.sh` once to install Rust components plus the exact auxiliary versions in `scripts/ci/tool-versions.env`. Missing or wrong selected prerequisites are reported as BLOCKED with exit 3. Full mode never silently skips required coverage: `test` requires `cargo-llvm-cov` and `diff-cover`, writes reports to `${RPE_CI_ARTIFACT_DIR:-$repo_root}`, and enforces the 80% diff coverage gate against `--base` (default `main`).

Shared project commands live in `scripts/ci/jobs/` and common helpers live in `scripts/ci/lib.sh`. `scripts/ci-local.sh` owns job selection, PR metadata resolution, and aggregate summaries; GitHub workflows own runner provisioning, caches, fixture setup, event metadata, summaries, and artifact upload before invoking the same shared job scripts.

### Dockerized Linux parity on Windows

`scripts/ci-docker.ps1` is the supported Windows entry point for a local Linux-parity run without WSL. It requires Docker Desktop running Linux containers. The script never installs Docker, never uses privileged mode, and never mounts the Docker socket, your home directory, SSH config, or GitHub config.

The Docker wrapper is intentionally stricter than native local CI: it refuses dirty worktrees, mounts the common Git directory read-only, clones exact `HEAD` inside the container with `git clone --no-local`, restores the GitHub `origin`, and runs the shared `scripts/ci-local.sh` there. Use native `scripts/ci-local.sh --fast` for dirty iteration; use Docker after committing the state you want to test.

```powershell
.\scripts\ci-docker.ps1 --rebuild --list
.\scripts\ci-docker.ps1 --fast --pr-body-file .git\pr-body.md
.\scripts\ci-docker.ps1 --pr-body-file .git\pr-body.md
```

Reports are exported to `.ci-artifacts/<short-sha>/`. Cargo registry/git caches, the Linux target directory, and fetched samples live in repository-scoped Docker named volumes. Fixture jobs need `GH_TOKEN` or an authenticated host `gh`; the token is forwarded as an environment variable and is not baked into the image or mounted from host config.

Docker proves Linux CI parity only. It does not validate MSVC, Win32 or Cocoa dialogs, native Windows/macOS path behavior, MSI/DMG packaging, or native GUI behavior. The image is built from `docker/ci/Dockerfile` on Ubuntu 24.04 with the same pinned auxiliary tools in `scripts/ci/tool-versions.env`; that makes it suitable as a future GitLab Docker executor image, but this repository still uses GitHub Actions and the GitHub `test-fixtures` release for fixtures.

## Test fixtures

Decode/render tests need a real RAW, and the parity gate needs its Lightroom
reference renders. The fixtures — the 54 MB Sony A1 II sample, its 22 MB
Lightroom-defaults JPEG, the high-ISO pair for the micro-detail gate
(`DSC08132.ARW` + its full-res defaults export), and the compact per-slider
sweep references
(`DSC00121-lr-*.png`, ~1 MB each, downscaled from the full Lightroom exports
by `crates/rpe-core/examples/prep_reference.rs` using the parity metric's own
linear-light resize) — are **not** in git (large, not redistributable). They
live as assets on a **private GitHub Release** (`test-fixtures` tag) and are
fetched by `scripts/fetch-sample.sh`:

- **CI** uses the built-in `GITHUB_TOKEN` (repo-scoped, no extra secrets).
- **Locally** an authenticated `gh` fetches them.
- Tests that need them are **gated on their presence** via
  `rpe_core::test_support::fixtures_or_skip`, so they skip cleanly if
  unavailable rather than failing spuriously. CI jobs that fetch fixtures set
  `RPE_REQUIRE_SAMPLES=1` to invert that: there, a missing fixture is a
  failure, so a broken fetch can't silently pass.
- Every fixture is checksummed against `scripts/fixture-checksums.sha256`,
  whether it was just downloaded or was already cached from a previous run —
  a corrupt or partial file doesn't sit unnoticed. A mismatch is deleted and
  re-fetched once; if it still doesn't verify, the script hard-errors (a
  plain missing fixture stays a soft warning, unchanged from above). Updating
  the `test-fixtures` release's assets requires regenerating the manifest in
  the **same PR** with `scripts/fetch-sample.sh --write-manifest` — see
  `samples/SOURCES.md`.

## Platforms

CI currently runs on **Linux only** (mirrors the dev environment, unblocks us).
The macOS/Windows matrix is tracked as a separate issue, important because the
release targets are macOS/Windows. Until then, `scripts/ci-local.sh` on a Mac is
the way to catch macOS-only failures (e.g. a `clippy` lint in a
`#[cfg(target_os = "macos")]` branch the Linux runner never compiles).

## Planned

- `trycmd` CLI transcript suite (the readable regression surface) — #17.
- `egui_kittest` **visual snapshot** tests — #16 (the *interaction* half
  shipped: see the kittest harnesses in `crates/rpe-gui/src/main.rs` and
  `tasks.rs`).
- Gating perf-regression alerts on top of the `bench` CI job's criterion
  baselines (#19 shipped the job; it is deliberately non-gating so far).
- Windows release validation beyond MSI build (the macOS/Windows CI matrix,
  #15).
