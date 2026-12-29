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
- **`cargo test --workspace`** — all layers run (uninstrumented by default;
  on-demand `cargo-llvm-cov` + `diff-cover` is available via `--coverage` or
  `RPE_FORCE_COVERAGE=1`). Per-crate test additions are enforced by `pr_gate.py`.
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
when hosted CI is unavailable, or to catch platform-specific failures that
hosted CI can't (see **Platforms** below). It mirrors the jobs in
`.github/workflows/{ci,pr-gate}.yml`; keep it in sync when those change.

```bash
scripts/ci/bootstrap-tools.sh                         # install pinned local CI tools
scripts/ci-local.sh gate arch fmt --base origin/main --pr-body-file .git/pr-body.md   # fast pre-push check (recommended when hosted CI is enabled)
scripts/ci-local.sh --base origin/main --pr-body-file .git/pr-body.md                 # every job (full CI parity, fail-fast)
scripts/ci-local.sh --keep-going --base origin/main --pr-body-file .git/pr-body.md    # run all jobs even after a failure
scripts/ci-local.sh --solo --pr-body-file .git/pr-body.md                             # faster solo run on an idle PC (cap 8)
scripts/ci-local.sh --coverage --pr-body-file .git/pr-body.md                         # opt-in LLVM coverage + diff-cover (>= 80%)
scripts/ci-local.sh --fast --pr-body-file .git/pr-body.md
scripts/ci-local.sh --list
```

Copy `.github/pull_request_template.md` to `.git/pr-body.md`, fill it in, and pass that same file to `--pr-body-file` before a PR exists. With a body file but no title, the gate uses the last commit subject; without a body file and without an open PR, the gate is BLOCKED.

When hosted CI is **ENABLED** (see `docs/ci-status.md`), iterate with targeted `cargo test -p <crate>`, run `scripts/ci-local.sh gate arch fmt --base origin/main --pr-body-file .git/pr-body.md` (plus `parity` for render/color changes, and `lint` for code that only compiles on Windows or macOS) before pushing, and let GitHub Actions run the full suite in parallel. `fmt` is the part of `lint` that compiles nothing; `lint` adds clippy. Full mode (no job args) runs cheap gates first (`gate`, `arch`, `lint`, `deny`, `test`, `parity`, `bench`, `transcripts`), **fails fast** on the first failing job (pass `--keep-going` to run remaining jobs), skips the redundant `quick-test` job because `test` already executes the full workspace test suite, doc tests, and hermetic shell tests, and finishes with a per-job and per-step timing summary table. `ci-local.sh` verifies the RAW fixtures once per run for all selected fixture jobs (`test`, `parity`, `bench`) and skips repeating `cli_trycmd` in `transcripts` when `test` or `quick-test` already passed it in the same invocation. The fast preset is local-only: `gate`, `arch`, `lint`, `deny`, `quick-test`, and `transcripts`. `arch` enforces `arch-budget.toml` (see `docs/architecture-budgets.md`). `quick-test` runs ordinary `cargo test --workspace` without fixture fetching, `RPE_REQUIRE_SAMPLES`, or coverage. The fixture jobs (`test`, `parity`, `bench`) fetch the RAW fixtures via `gh`.

Run `scripts/ci/bootstrap-tools.sh` once to install Rust components plus the exact auxiliary versions in `scripts/ci/tool-versions.env`. Missing or wrong selected prerequisites are reported as BLOCKED with exit 3. By default, `test` runs the full **uninstrumented** workspace test suite via `scripts/ci/run_cov_tests.py --no-coverage` (or plain `cargo test --workspace --no-fail-fast` when `RPE_COV_PARALLEL=0`) with `RPE_REQUIRE_SAMPLES=1`, `RPE_DENOISE_REQUIRE_MODEL=1`, and the parallel shell suites. Pass `--coverage` (or set `RPE_FORCE_COVERAGE=1`) to opt into `cargo-llvm-cov` + `diff-cover` (≥ 80% on non-CLI/GUI crates), or set `RPE_DIFF_COVERAGE_REQUIRED=1` to run coverage only when covered crate `.rs` files changed against `--base`. When coverage runs, `test` writes reports to `${RPE_CI_ARTIFACT_DIR:-$repo_root}` and runs instrumented test binaries via `scripts/ci/run_cov_tests.py` across parallel single-threaded worker processes (eliminating cross-core contention on Rust's atomic coverage counters; set `RPE_COV_PARALLEL=0` to fall back to sequential `cargo llvm-cov --workspace`), while the four hermetic shell test suites run in parallel. It verifies cached SCUNet denoise model hashes before falling back to compiling `install_denoise_model`, and runs `cargo test --workspace --doc` whenever doc-test blocks exist in `crates/*/src` (or `RPE_FORCE_DOCTESTS=1`). `parity` compiles and runs both `parity_samples` and `micro_samples` in a single invocation using the `ci-release` Cargo profile (`opt-level = 3`, `lto = false`, `codegen-units = 16`), and `[profile.bench]` uses the same fast-linking settings while shipped `[profile.release]` binaries keep thin LTO and `codegen-units = 1`.

Shared project commands live in `scripts/ci/jobs/` and common helpers live in `scripts/ci/lib.sh`. `scripts/ci-local.sh` owns job selection, PR metadata resolution, and aggregate summaries; GitHub workflows own runner provisioning, caches, fixture setup, event metadata, summaries, and artifact upload before invoking the same shared job scripts.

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
- **Locally** an authenticated `gh` fetches them. Files that another worktree of
  the same clone already has are copied from there instead. The copy is checked
  against the manifest, and `RPE_FIXTURE_REUSE=0` turns this off.
- Downloads run eight at a time. A download that receives nothing for 20 seconds
  is stopped, and each file gets three attempts. The header of
  `scripts/fetch-sample.sh` lists the variables that change these limits.
- Tests that need them are **gated on their presence** via
  `rpe_core::test_support::fixtures_or_skip`, so they skip cleanly if
  unavailable rather than failing spuriously. CI jobs that fetch fixtures set
  `RPE_REQUIRE_SAMPLES=1` to invert that: there, a missing fixture is a
  failure, so a broken fetch can't silently pass.
- Every fixture is checksummed against `scripts/fixture-checksums.sha256`,
  whether it was just downloaded or was already cached from a previous run —
  a corrupt or partial file doesn't sit unnoticed. A mismatch is deleted and
  re-fetched once; if it still doesn't verify, the script hard-errors. A
  plain missing fixture is a soft warning, unless `RPE_REQUIRE_SAMPLES` is set.
  `ci-local.sh` and the hosted jobs set it for the fetch as well, so a file that
  cannot be fetched fails the job before anything is compiled. Updating
  the `test-fixtures` release's assets requires regenerating the manifest in
  the **same PR** with `scripts/fetch-sample.sh --write-manifest` — see
  `samples/SOURCES.md`.

## Platforms

Hosted CI runs every job on **Linux**. `clippy` on macOS runs only when the
workflow is started by hand, which a release requires before its tag, so a pull
request does not show lint errors in `#[cfg(target_os = "macos")]` code. Tests
don't run on macOS or Windows there, although those are the release targets. Run
`scripts/ci-local.sh` on a Mac or a Windows machine to catch failures that only
happen when the code runs on that platform.

The hosted `test` job is split over two machines, shown as `test part 1/2` and
`test part 2/2`. The required `test` check passes only if both do. To run one
part yourself, set `RPE_TEST_PARTITION=1/2`; without it, every test runs.

## Offline Lightroom corpus scorers

Private-corpus calibration and parity checks live in `scripts/` (each paired
with a `scripts/test_*.py` suite; keep photos, profiles, and CSV outputs outside
the repo):

| Script | Purpose | Guide |
| --- | --- | --- |
| `scripts/lightroom_corpus.py` | Validate private RAW/export corpus manifests and XMP settings | [`lightroom-corpus.md`](lightroom-corpus.md) |
| `scripts/score_lightroom_tone.py` | Score resized tone batches via `rpe parity` | [`lightroom-corpus.md`](lightroom-corpus.md) |
| `scripts/score_scene_tone.py`, `scripts/compare_scene_tone.py` | Native-resolution and preview Highlights/Shadows response, clipping, texture | [`scene-tone.md`](scene-tone.md) |
| `scripts/score_persistent_halos.py` | Detect persistent edge overshoot on registered native flanks | [`scene-tone.md`](scene-tone.md) |
| `scripts/score_lightroom_nr.py` | Measure 1:1 manual Luminance and Color NR against Lightroom exports | [`lightroom-nr.md`](lightroom-nr.md) |
| `scripts/score_camera_looks.py` | Compare camera profiles/looks by color and lightness group against Lightroom | [`camera-looks.md`](camera-looks.md) |
| `scripts/render_lightroom_cases.py` | Render Lightroom references for every slider with Photoshop (tests: `scripts/test_lightroom_cases.py`) | [`lightroom-corpus.md`](lightroom-corpus.md) |
| `scripts/score_lightroom_cases.py` | Render V2 at the same settings and measure how closely each slider follows Lightroom | [`lightroom-corpus.md`](lightroom-corpus.md) |
| `scripts/score_lr_asks.py` | Score every open Lightroom review ask on its private 1:1 crops (tests: `scripts/test_score_lr_asks.py`) | [`lightroom-corpus.md`](lightroom-corpus.md) |
| `scripts/sensor_color.py` | Compare the color of a spot with the RAW samples, where Lightroom may be wrong too (tests: `scripts/test_sensor_color.py`) | [`lightroom-corpus.md`](lightroom-corpus.md) |
| `scripts/locate_screenshot.py` | Find where a review screenshot and its marked spots lie in a full-size export | [`lightroom-corpus.md`](lightroom-corpus.md) |
| `scripts/score_vibrance.py` | Measure signed Vibrance and Saturation response per color group | [`lightroom-corpus.md`](lightroom-corpus.md) |

## Stress and endurance runs

The standard suite proves the bounds with counts and controlled completions:
`thumbs_stress_tests.rs` and `develop_preview_stress_tests.rs` in `rpe-gui`.
The harness below runs the real app and is never part of CI. Run it on an
otherwise idle machine; other builds distort every number it records.

```
# 1. A fixed 10,000-photo catalog (hard links to fixtures; a few minutes).
cargo run --release -p rpe-catalog --example stress_catalog -- <dir> samples

# 2. The app with the scripted workload compiled in. Release builds never
#    enable this feature.
cargo build --release -p rpe-gui --features stress-harness

# 3. Drive it and judge the result.
python scripts/stress/run.py --catalog <dir> --binary target/release/rpe-gui --mode smoke
```

| Mode | Duration | Cycles |
| --- | --- | --- |
| `smoke` | 2 minutes | 2. Proves the harness works; too short to judge growth. |
| `15min` | 15 minutes | 5 |
| `soak` | 8 hours | 16, each 20 active and 10 idle minutes |

Each cycle holds Right in Library, wheels far across the grid, alternates two
edited RAWs, paints mask strokes, browses during an import and then idles.
`--ui classic|v2` picks the interface. `--gpu low|high` picks the integrated or
discrete adapter for `v2`; classic uses OpenGL, so choose its adapter in the
operating system's graphics settings. The adapter actually used is recorded.

The first run saves the catalog as `stress-start.rpedb` beside it. Later runs
start from that copy, so earlier edits and imports do not skew them.

Results are `samples.csv`, `app.csv`, `app.log` and `verdict.txt`. `app.csv`
holds every row the app wrote; `samples.csv` adds the process and PC figures but
misses rows when the PC is busy. The run fails on a
crash, a hang, queues or CPU that stay busy while idle, a phase that was never
sampled, a window that barely painted (keep the screen unlocked and the window
visible), a window that froze for about two seconds or more, or memory that
grows across cycles. Growth needs at least four cycles
to judge, so `smoke` does not check it. `input_p95_ms` is the time from synthetic
input to the next frame starting, and `first_thumb_ms` from a wheel jump to the
next newly decoded thumbnail. On macOS the GPU columns describe the whole
device. Compare a run with a recorded one from the same machine by hand.

A freeze fails the run whatever caused it. To help find the cause, the `pc_`
columns record the whole PC: `pc_stall_s` is how late a thread that only sleeps
woke up, so a value of a second or more means programs other than Spiteroom were
held up too. CPU, free memory and graphics memory for the whole PC are recorded
on Windows only. Repeat a failed run with nothing else running.

A locked session does not paint normally. `run.py` then reports
`not measured: screen locked` and exits with 2: at the start it launches
nothing, and if the screen locks during a run the frame rate, latency and
first-thumbnail figures are dropped while crashes, hangs, idle work and memory
growth are still judged.

`denoise_memory.py` measures commit and GPU memory before, during and five
minutes after an AI Denoise preview, then with an export queued. A person does
the steps it prints (about 15 minutes, quiet and unlocked machine):

```
cargo build --release -p rpe-gui
python scripts/stress/denoise_memory.py --catalog <dir> --binary target/release/rpe-gui --models <model-dir>
```

## Planned

- `trycmd` CLI transcript suite (the readable regression surface) — #17.
- `egui_kittest` **visual snapshot** tests — #16 (the *interaction* half
  shipped: see the kittest harnesses in `crates/rpe-gui/src/main_smoke.rs` and
  `tasks.rs`).
- Gating perf-regression alerts on top of the `bench` CI job's criterion
  baselines (#19 shipped the job; it is deliberately non-gating so far).
- Windows release validation beyond MSI build (the macOS/Windows CI matrix,
  #15).
