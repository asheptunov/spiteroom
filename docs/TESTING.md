# Testing

Every core feature is decoupled from the UI and testable headlessly. Test
changes at the outermost surface they affect: integration/E2E in
`crates/*/tests/` for engine flows, CLI E2E in `crates/rpe-cli/tests/cli.rs`
for CLI behavior, and unit tests for pure internal logic.

## Layers

| Layer | Covers | Location |
| --- | --- | --- |
| Unit | Pure logic (edit model, serde, queries, histogram) | `#[test]` in each crate |
| Engine E2E | Full flows (import → cull → develop → render; decode) | `crates/*/tests/*.rs` |
| CLI E2E | Black-box `rpe` binary (`assert_cmd` + `trycmd`) | `crates/rpe-cli/tests/` |
| Render parity | Developed pixels vs Lightroom references | `crates/rpe-core/tests/{parity,micro}_samples.rs` |
| UI smoke | Headless app state & kittest transitions | `crates/rpe-gui/src/*_smoke.rs` |

Catalog schema compatibility has a per-version SQL fixture suite under
`crates/rpe-catalog/tests/fixtures/`; see [`CATALOG-COMPAT.md`](CATALOG-COMPAT.md).

## Running CI locally

`scripts/ci-local.sh` mirrors `.github/workflows/{ci,pr-gate}.yml` via shared
job scripts in `scripts/ci/jobs/`. Run `scripts/setup.sh tools` (or
`scripts/setup.sh`) once to install pinned local CI tools; missing prerequisites
report `BLOCKED` (exit 3).

```bash
scripts/ci-local.sh gate arch fmt --base origin/main  # fast pre-push (recommended)
scripts/ci-local.sh --base origin/main                # full CI parity (fail-fast)
scripts/ci-local.sh --keep-going --base origin/main   # continue after failures
scripts/ci-local.sh --solo                            # higher CPU cap on an idle PC
scripts/ci-local.sh --coverage --base origin/main     # opt-in llvm-cov + diff-cover (>= 80%)
scripts/ci-local.sh --fast                            # local preset without fixture fetch
scripts/ci-local.sh --list                            # list job names
```

- Pass `PR_BODY="no-e2e: <reason>"` (or `--pr-body-file`) when testing a `no-e2e`
  exception before a PR exists.
- Hosted CI runs on **Linux** (with manual/pre-release `clippy` on macOS). Run
  `scripts/ci-local.sh` locally on macOS/Windows to verify platform-specific
  code.
- Hosted `test` is split across two runners (`RPE_TEST_PARTITION=1/2` and `2/2`);
  local runs execute all tests unless `RPE_TEST_PARTITION` is set.
- `test` runs uninstrumented by default; pass `--coverage` or
  `RPE_FORCE_COVERAGE=1` for `cargo-llvm-cov` + `diff-cover`.
- Genuine local-only CI gaps go in [`local-ci-concessions.md`](local-ci-concessions.md).

## Parity & micro-detail gates

- **Parity (`parity_samples`):** scores default full-res render and single-slider
  Lightroom sweeps (CIELAB tone/color) against
  `crates/rpe-core/tests/parity_baseline.json` using fixtures fetched into
  `samples/` by `scripts/fetch-sample.sh`. Regressions above tolerance fail.
- **Micro-detail (`micro_samples`):** scores 1:1 512px crops against full-res
  Lightroom exports in `samples/` plus `chroma_noise`, `false_color`, and
  lower-bounded `luma_acutance` against
  `crates/rpe-core/tests/micro_baseline.json`.

Both suites are `#[ignore]` by default and run via `scripts/ci-local.sh parity`
(which fetches `samples/` automatically). To update a baseline for an
intentional trade-off (commit in the same PR):

```bash
RPE_UPDATE_BASELINE=1 cargo test -p rpe-core --release --test parity_samples -- --ignored
RPE_UPDATE_BASELINE=1 cargo test -p rpe-core --release --test micro_samples -- --ignored
```

## Bounded whole-photo previews

`render::bounded_preview::BoundedPreview` limits the longest working side
and the total working pixel count before camera RGB is reconstructed. Its
four-worker pool bounds simultaneous demosaic scratch independently of the
host's core count. Fine-detail Bayer tiles and other CFA strips reduce
straight into the fit head. Large Color Levels previews filter overlapping
bands, and coarse donor-based highlight recovery retains only the sampled
estimates when its sensor grid would outgrow the preview. The reduced head
used during scrubbing keeps the small-image fast path.

The retained integer RAW still scales with source size. Preview heads,
rendered outputs, caller-side caches, and per-mask coverage have their own
costs. Native 1:1 windows and full-resolution exports use the ordinary render
path. An edit that changes reconstruction requires a fresh fit head.

The `preview_memory` integration binary has an instrumented allocator so
worker allocations are counted without unrelated tests sharing its heap.
It guards decode through fit and tests a smaller target on the same 50 MP
Sony `DSC00121.ARW` fixture. At 2160 × 1440, the total requested live-byte
high-water must stay within 300 MiB, including the decoded RAW, and preview
work must add at most 160 MiB to the retained RAW. At 1080 × 720 the latter
limit is 140 MiB. Run with fixtures required:

```bash
RPE_REQUIRE_SAMPLES=1 cargo test -p rpe-core --release --test preview_memory -- --nocapture
```

Optimized macOS measurements on the 50 MP fixture at 2160 × 1440 with
upgraded V2 defaults (requested live heap bytes, MiB):

| Stage | Before #363 | After #363 |
| --- | ---: | ---: |
| Decode peak | 102.88 | 102.88 |
| Demosaic/fit head peak | 495.65 | 228.04 |
| Develop tail peak | 331.47 | 209.56 |
| Highest allocation | 495.65 | 228.04 |

The ordinary reduced preview and bounded preview use the same rendering
math. `preview_fit::bounded_fit_matches_the_regular_preview_on_bayer_and_xtrans`
requires identical RGBA on the Canon and Fuji fixtures. Additional tests
compare tiled reconstruction, banded Color Levels, and compact donor estimates
bit for bit with their original working grids. Keep the export parity ratchet
independent: reconstructing and averaging the sensor before Detail operations
can change local texture versus developing full resolution first.

To quantify that existing preview/export distinction using V2 defaults plus
Exposure +0.5 and Highlights −45, compare a bounded 1080-side fit with a
full-resolution export resized by a triangle filter:

```bash
RPE_REQUIRE_SAMPLES=1 cargo run --release -p rpe-core --example preview_export_difference
```

| Fixture | Mean absolute RGB difference (8-bit codes) | Maximum |
| --- | ---: | ---: |
| Canon CR2 | 2.016 | 46 |
| Fuji X-T1 RAF | 5.517 | 149 |

The maximum can reflect local detail and edges. The Lightroom export
`parity_baseline.json` is not adjusted for fit-preview differences.
For the device process footprint, see the [iPad decision](ios/frontend-decision.md).

## Test fixtures

RAW samples and Lightroom reference renders live on the `test-fixtures` GitHub
Release and are fetched into `samples/` by `scripts/fetch-sample.sh` (needs
authenticated `gh`; automatically copies matching files from sibling worktrees
unless `RPE_FIXTURE_REUSE=0`).

- Tests requiring fixtures gate on `rpe_core::test_support::fixtures_or_skip`.
  CI sets `RPE_REQUIRE_SAMPLES=1` so missing fixtures fail instead of skipping.
- Every fixture is verified against `scripts/fixture-checksums.sha256`. When
  adding or updating release assets, run `scripts/fetch-sample.sh
  --write-manifest` and update `samples/SOURCES.md` in the same PR.

## Offline Lightroom corpus scorers

Private-corpus calibration scripts live in `scripts/` (paired with
`scripts/test_*.py`; keep photos and CSVs outside the repo; see each script's
linked guide below for directory layout, manifest schema, and CLI options):

| Script | Purpose | Guide |
| --- | --- | --- |
| `scripts/lightroom_corpus.py` | Validate private RAW/export corpus manifests and XMP settings | [`lightroom-corpus.md`](lightroom-corpus.md) |
| `scripts/score_lightroom_tone.py` | Score resized tone batches via `rpe parity` | [`lightroom-corpus.md`](lightroom-corpus.md) |
| `scripts/score_scene_tone.py`, `scripts/compare_scene_tone.py` | Native-resolution and preview Highlights/Shadows response, clipping, texture | [`scene-tone.md`](scene-tone.md) |
| `scripts/score_persistent_halos.py` | Detect persistent edge overshoot on registered native flanks | [`scene-tone.md`](scene-tone.md) |
| `scripts/score_lightroom_nr.py` | Measure 1:1 manual Luminance and Color NR against Lightroom exports | [`lightroom-nr.md`](lightroom-nr.md) |
| `scripts/score_camera_looks.py` | Compare camera profiles/looks by color and lightness group against Lightroom | [`camera-looks.md`](camera-looks.md) |
| `scripts/render_lightroom_cases.py` | Render Lightroom references for every slider with Photoshop | [`lightroom-corpus.md`](lightroom-corpus.md) |
| `scripts/score_lightroom_cases.py` | Render V2 at the same settings and score slider tracking vs Lightroom | [`lightroom-corpus.md`](lightroom-corpus.md) |
| `scripts/score_lr_asks.py` | Score open Lightroom review asks on private 1:1 crops | [`lightroom-corpus.md`](lightroom-corpus.md) |
| `scripts/sensor_color.py` | Compare spot color against RAW samples | [`lightroom-corpus.md`](lightroom-corpus.md) |
| `scripts/locate_screenshot.py` | Map a review screenshot and marked spots onto a full-size export | [`lightroom-corpus.md`](lightroom-corpus.md) |
| `scripts/score_vibrance.py` | Measure signed Vibrance and Saturation response per color group | [`lightroom-corpus.md`](lightroom-corpus.md) |

## Stress & endurance runs

Run on an otherwise idle, unlocked machine (not part of CI):

```bash
# 1. Build a fixed 10,000-photo catalog (hard links to fixtures)
cargo run --release -p rpe-catalog --example stress_catalog -- <dir> samples

# 2. Build GUI with the scripted stress-harness Cargo feature (never enabled in releases)
cargo build --release -p rpe-gui --features stress-harness

# 3. Run and score (modes: smoke=2m/2 cycles, 15min=15m/5 cycles, soak=8h/16 cycles)
python scripts/stress/run.py --catalog <dir> --binary target/release/rpe-gui --mode smoke
```

Flags: `--ui classic|v2`, `--gpu low|high`. Writes `samples.csv`, `app.csv`,
`app.log`, and `verdict.txt` (fails on crash, hang, idle work, ~2s+ freeze, or
memory growth across >=4 cycles; exits 2 with `not measured: screen locked` if
the session locks).

For a Gallery import trace, set `RPE_STRESS_IMPORT_SCROLL=1` for both the
catalog generator and the stress driver above. Use a fresh disposable folder
and New UI. This creates 400 distinct synthetic DNGs instead of hard links
that would be deduplicated, and injects wheel events throughout Import.
The first cycle adds photos. Later cycles scroll the same library after
those paths are already present. Inspect `<dir>/gallery.csv` for the rendered
viewport offset, remaining files, library size and microseconds from input
injection to the next native frame start. The offset can change a frame
after wheel input. This includes render submission but cannot measure
hardware delivery or display scanout. Match the fixture and machine load
between builds, verify the asset count grows and check the worst frames
as well as p95.

AI Denoise memory check (~15 min, interactive):

```bash
cargo build --release -p rpe-gui
python scripts/stress/denoise_memory.py --catalog <dir> --binary target/release/rpe-gui --models <model-dir>
```
