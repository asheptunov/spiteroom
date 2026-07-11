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

User-facing changes should update `CHANGELOG.md` under `Unreleased`, or the PR
should explain why no changelog entry is needed. Releases are cut from SemVer
tags (`vX.Y.Z`) and published through the process in
[`docs/RELEASING.md`](docs/RELEASING.md). The current workspace version must
have a matching non-empty `## X.Y.Z` section in `CHANGELOG.md`; CI validates
this because the release workflow uses that section as GitHub Release notes.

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
- For each crate with changes under `crates/<name>/src`, tests changed **in
  that same crate** too — _or_ you add a justification line in the PR body:
  `no-e2e: <reason>`.
- Every `#[ignore]`-gated suite under `crates/*/tests/` is invoked by name in
  some workflow under `.github/workflows/`. Ignored suites only run when a
  workflow asks for them, so **a test harness and its CI wiring ship in the
  same PR** — otherwise the "gate" never gates.
- A user-facing PR (`feat`/`fix`/`perf` title touching `crates/`) updates
  `CHANGELOG.md` under `Unreleased` — _or_ says why not:
  `no-changelog: <reason>`.
- `CLAUDE.md` stays a stub that imports `AGENTS.md` (`@AGENTS.md`) and adds no
  `##` guidance sections of its own. All shared agent guidance lives in
  `AGENTS.md` so Claude and other agents read one source; putting rules back
  into `CLAUDE.md` is how the two drift.
- The workspace package version has a matching non-empty `CHANGELOG.md`
  `## X.Y.Z` section. User-facing PRs can keep adding bullets to `Unreleased`,
  but a release-prep/backfill PR must promote those notes before the release
  workflow can publish them.

**End-to-end tests are the default, not a bonus** (by convention — the gate
can't judge test *shape*). A behavior change ships with a test at the
**outermost surface it affects**, not only a unit test next to the code:

- engine behavior → an integration/E2E test in `crates/*/tests/` driving the
  full flow (e.g. import → cull → develop → render);
- anything a user sees (new command, flag, output line, exit code) → a CLI E2E
  in `crates/rpe-cli/tests/cli.rs` black-boxing the `rpe` binary
  (`assert_cmd`);
- needs a real RAW → gate on `rpe_core::test_support::fixtures_or_skip` and
  ship the fixture in the same PR (`test-fixtures` release +
  `scripts/fetch-sample.sh` + provenance in `samples/SOURCES.md`). CI sets
  `RPE_REQUIRE_SAMPLES=1`, so a missing fixture **fails** there — no
  soft-skipped suites.

Unit tests alone are enough only for pure internal logic with no observable
flow change; otherwise say why with `no-e2e: <reason>`.

The **CI** check additionally requires: `cargo fmt --check`, `cargo clippy`
(warnings = errors), all tests passing, and **≥80% diff coverage** on changed
**engine** lines — `rpe-core`/`rpe-catalog` (`cargo-llvm-cov` + `diff-cover`).
The binary/UI crates (`rpe-cli`, `rpe-gui`) are excluded from line coverage and
verified by E2E tests, the GUI smoke test, `egui_kittest` (planned), and the
required manual repro.

The **parity** check gates render changes on non-regression vs a Lightroom
reference, ratcheted against `crates/rpe-core/tests/parity_baseline.json` —
see [`docs/TESTING.md`](docs/TESTING.md) for the policy.

## Releases

See [`docs/RELEASING.md`](docs/RELEASING.md). The first app release target is a
Windows MSI attached to a GitHub Release. Installers are unsigned until signing
credentials are added, and updates are manual by installing a newer release.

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

### Reproducing CI locally (`scripts/local-ci.sh`)

GitHub Actions is the source of truth, but when it's unavailable you can run
every gate on your machine:

```bash
scripts/local-ci.sh            # fmt, clippy, test(+coverage), parity, bench,
                               # CLI transcripts, cargo-deny, PR-description gate
scripts/local-ci.sh --fast     # skip the slow release parity + bench gates
scripts/local-ci.sh fmt clippy # run only named gates (see --list)
```

It mirrors `.github/workflows/ci.yml` and the PR gate, reports PASS/FAIL/SKIP per
gate, and exits non-zero if any required gate fails — so **while Actions is down,
a green `local-ci.sh` is the merge signal.** Optional gates SKIP (not fail) when a
tool is missing (`cargo-llvm-cov`, `diff-cover`, `cargo-deny`). The PR gate reads
the PR body from `PR_BODY_FILE`/`.pr-body.md` if present, else the latest commit
body; fixture-gated gates use `scripts/fetch-sample.sh` and skip cleanly without
fixtures.

## Parallel / agent work

Independent issues (e.g. across `core` vs `gui`) can be developed concurrently,
including by separate agents in isolated git worktrees, each opening its own PR.
The crate boundaries keep conflicts low; coordinate on shared types via the
issue tracker.

**Stacked PRs (B based on A, C based on B):** merge bottom-up, and **delete
each head branch as its PR merges** — GitHub only retargets the next PR in the
stack onto `main` when its base branch is deleted. Merging an upper PR while
it still targets an already-merged (undeleted) stack branch marks it "merged"
without its commits ever reaching `main`. (This happened to #95/#96; repo now
has auto-delete-on-merge enabled, but verify the base flipped to `main` before
merging each stacked PR.) After any near-simultaneous merges, check the CI run
on `main` itself — two individually-green PRs can conflict semantically.
