#!/usr/bin/env bash
# local-ci.sh — run the CI gates on your machine.
#
# GitHub Actions is the source of truth, but when it's unavailable (e.g. the
# Actions billing outage) this reproduces every gate in .github/workflows/ci.yml
# plus the PR-description gate, so a change can still be verified — and merged on
# local green — without the cloud.
#
# Each gate runs independently and reports PASS / FAIL / SKIP; the script prints a
# summary and exits non-zero if any *required* gate failed. Optional gates
# degrade to a SKIP with a note when a tool is missing, rather than failing.
#
# Usage:
#   scripts/local-ci.sh                 # all gates
#   scripts/local-ci.sh --fast          # skip the slow release parity + bench gates
#   scripts/local-ci.sh fmt clippy test # run only the named gates
#   scripts/local-ci.sh --list          # list gate names
#
# Gate names: fmt clippy test parity bench transcripts deny prgate
#
# Notes
#   * Fixture-gated jobs (test/parity/bench) need the sample RAWs. The script
#     runs scripts/fetch-sample.sh once (needs an authenticated `gh`); gates skip
#     cleanly if fixtures are absent, matching CI's presence-gating.
#   * On macOS, clippy currently also flags a `needless_return` in the
#     `#[cfg(target_os = "macos")]` block of app_paths.rs that Linux CI compiles
#     out (fixed by #133). Until that lands, the clippy gate may FAIL locally on
#     macOS for that one line only — cross-check against the reported location.
set -uo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

# CI runs with warnings-as-errors (see the workflow's RUSTFLAGS).
export RUSTFLAGS="${RUSTFLAGS:--D warnings}"
export CARGO_TERM_COLOR=always

ALL_GATES=(fmt clippy test parity bench transcripts deny prgate)
FAST_SKIP=(parity bench)

# --- arg parsing -------------------------------------------------------------
FAST=0
SELECTED=()
for arg in "$@"; do
  case "$arg" in
    --fast) FAST=1 ;;
    --list) printf '%s\n' "${ALL_GATES[@]}"; exit 0 ;;
    -h|--help) sed -n '2,30p' "$0"; exit 0 ;;
    -*) echo "unknown flag: $arg" >&2; exit 2 ;;
    *) SELECTED+=("$arg") ;;
  esac
done
if [[ ${#SELECTED[@]} -eq 0 ]]; then
  SELECTED=("${ALL_GATES[@]}")
fi

want() { # want <gate> — is this gate selected (and not fast-skipped)?
  local g="$1"
  [[ " ${SELECTED[*]} " == *" $g "* ]] || return 1
  if [[ $FAST -eq 1 && " ${FAST_SKIP[*]} " == *" $g "* ]]; then return 1; fi
  return 0
}

# --- reporting ---------------------------------------------------------------
# Colors only on an interactive terminal, so piped/redirected output stays clean.
if [[ -t 1 ]]; then
  bold=$(tput bold 2>/dev/null || true); dim=$(tput dim 2>/dev/null || true)
  red=$(tput setaf 1 2>/dev/null || true); grn=$(tput setaf 2 2>/dev/null || true)
  ylw=$(tput setaf 3 2>/dev/null || true); rst=$(tput sgr0 2>/dev/null || true)
else
  bold=""; dim=""; red=""; grn=""; ylw=""; rst=""
fi

RESULTS=()
FAILED=0
gate_start() { echo; echo "${bold}▶ $1${rst} ${dim}($2)${rst}"; }
pass() { echo "${grn}✔ PASS${rst} $1"; RESULTS+=("PASS  $1"); }
fail() { echo "${red}✘ FAIL${rst} $1"; RESULTS+=("FAIL  $1"); FAILED=1; }
skip() { echo "${ylw}– SKIP${rst} $1 ${dim}($2)${rst}"; RESULTS+=("SKIP  $1 ($2)"); }

# run <label> <cmd...> — run a command, PASS on exit 0 else FAIL.
run() {
  local label="$1"; shift
  if "$@"; then pass "$label"; else fail "$label"; fi
}

# --- fixtures (once) ---------------------------------------------------------
have_fixtures() { compgen -G "samples/*.ARW" >/dev/null 2>&1 || compgen -G "samples/*.arw" >/dev/null 2>&1; }
maybe_fetch_fixtures() {
  if want test || want parity || want bench; then
    if ! have_fixtures; then
      gate_start "fixtures" "scripts/fetch-sample.sh"
      if command -v gh >/dev/null && bash scripts/fetch-sample.sh; then
        echo "fixtures ready"
      else
        echo "${ylw}fixtures not fetched — fixture-gated tests will skip${rst}"
      fi
    fi
  fi
}

# --- gates -------------------------------------------------------------------
gate_fmt() {
  gate_start "fmt" "cargo fmt --all --check"
  run "rustfmt" cargo fmt --all --check
}

gate_clippy() {
  gate_start "clippy" "cargo clippy --workspace --all-targets"
  run "clippy (warnings = errors)" cargo clippy --workspace --all-targets
}

gate_test() {
  local require=""
  have_fixtures && require="1"
  if command -v cargo-llvm-cov >/dev/null; then
    gate_start "test" "cargo llvm-cov --workspace (engine crates), then diff-cover if present"
    if RPE_REQUIRE_SAMPLES="$require" cargo llvm-cov --workspace \
        --ignore-filename-regex 'crates/rpe-(cli|gui)/' \
        --cobertura --output-path cobertura.xml; then
      pass "test + coverage instrumented run"
      if command -v diff-cover >/dev/null; then
        local base="${DIFF_BASE:-origin/main}"
        if git rev-parse --verify -q "$base" >/dev/null; then
          run "diff coverage ≥80% vs $base" diff-cover cobertura.xml \
            --compare-branch "$base" --fail-under 80
        else
          skip "diff coverage" "base ref '$base' not found (set DIFF_BASE)"
        fi
      else
        skip "diff coverage ≥80%" "diff-cover not installed: pip install diff-cover"
      fi
    else
      fail "test + coverage instrumented run"
    fi
  else
    gate_start "test" "cargo test --workspace (cargo-llvm-cov not installed)"
    run "cargo test --workspace" env RPE_REQUIRE_SAMPLES="$require" cargo test --workspace
    skip "coverage" "cargo-llvm-cov not installed: cargo install cargo-llvm-cov"
  fi
}

gate_parity() {
  gate_start "parity" "cargo test -p rpe-core --release --test parity_samples -- --ignored"
  if ! have_fixtures; then skip "parity vs Lightroom" "no fixtures"; return; fi
  run "parity vs Lightroom" env RPE_REQUIRE_SAMPLES=1 \
    cargo test -p rpe-core --release --test parity_samples -- --ignored --nocapture
}

gate_bench() {
  gate_start "bench" "cargo bench -p rpe-core --bench pipeline (non-gating timings)"
  if ! have_fixtures; then skip "bench" "no fixtures"; return; fi
  # Non-gating in CI too — record timings, always report PASS unless it errors.
  if env RPE_REQUIRE_SAMPLES=1 cargo bench -p rpe-core --bench pipeline -- \
      --warm-up-time 1 --measurement-time 3 --sample-size 10 >/dev/null; then
    pass "bench (timings recorded)"
  else
    fail "bench"
  fi
}

gate_transcripts() {
  gate_start "transcripts" "TRYCMD=overwrite regen + git diff of tests/cmd"
  if ! TRYCMD=overwrite cargo test -p rpe-cli --test cli_trycmd >/dev/null 2>&1; then
    fail "CLI transcripts regen"
    return
  fi
  if git diff --exit-code crates/rpe-cli/tests/cmd/ >/dev/null; then
    pass "CLI transcripts up to date"
  else
    fail "CLI transcripts stale — run 'TRYCMD=overwrite cargo test -p rpe-cli --test cli_trycmd' and commit"
    git checkout -- crates/rpe-cli/tests/cmd/ 2>/dev/null || true
  fi
}

gate_deny() {
  gate_start "deny" "cargo deny check bans licenses sources (+ advisories, informational)"
  if ! command -v cargo-deny >/dev/null; then
    skip "cargo-deny" "not installed: cargo install cargo-deny"
    return
  fi
  run "bans / licenses / sources" cargo deny check bans licenses sources
  # Advisories are informational (the RustSec DB drifts) — never fail on them.
  if cargo deny check advisories; then
    pass "advisories (informational)"
  else
    echo "${ylw}advisories reported findings — triage into deny.toml (informational, not a gate)${rst}"
    RESULTS+=("WARN  advisories (informational)")
  fi
}

gate_prgate() {
  gate_start "prgate" "scripts/pr_gate.py against the current branch vs main"
  if ! command -v python3 >/dev/null; then skip "PR gate" "python3 missing"; return; fi
  # First the gate's own unit tests (mirrors the workflow), then the gate itself
  # fed from git: title = branch tip subject, body = latest commit body, changed
  # files + test-diff hits = this branch's diff vs main.
  run "pr_gate self-test" python3 scripts/test_pr_gate.py
  local base="${DIFF_BASE:-origin/main}"
  if ! git rev-parse --verify -q "$base" >/dev/null; then
    skip "PR gate" "base ref '$base' not found (set DIFF_BASE)"
    return
  fi
  local merge_base; merge_base="$(git merge-base HEAD "$base")"
  # The PR body isn't in git. Prefer an explicit file (PR_BODY_FILE or a
  # gitignored .pr-body.md) so this matches the real PR text; else fall back to
  # the latest commit's body.
  local body
  if [[ -n "${PR_BODY_FILE:-}" && -f "${PR_BODY_FILE}" ]]; then
    body="$(cat "$PR_BODY_FILE")"
  elif [[ -f .pr-body.md ]]; then
    body="$(cat .pr-body.md)"
  else
    body="$(git log -1 --format=%b)"
  fi
  PR_TITLE="$(git log -1 --format=%s)" \
  PR_BODY="$body" \
  CHANGED_FILES="$(git diff --name-only "$merge_base"..HEAD)" \
  TEST_DIFF_HITS="$(git diff "$merge_base"..HEAD -- 'crates/**/tests/*' 'crates/**/*.rs' \
      | grep -E '^\+' | grep -cE '#\[test\]|#\[tokio::test\]' || true)" \
    python3 scripts/pr_gate.py
  if [[ $? -eq 0 ]]; then pass "PR description gate"; else fail "PR description gate"; fi
}

# --- run ---------------------------------------------------------------------
echo "${bold}local-ci${rst} — reproducing CI gates ${dim}(RUSTFLAGS=$RUSTFLAGS)${rst}"
maybe_fetch_fixtures
for g in "${ALL_GATES[@]}"; do
  want "$g" && "gate_$g"
done

# --- summary -----------------------------------------------------------------
echo; echo "${bold}── summary ──${rst}"
for r in "${RESULTS[@]}"; do
  case "$r" in
    PASS*) echo "${grn}$r${rst}" ;;
    FAIL*) echo "${red}$r${rst}" ;;
    WARN*) echo "${ylw}$r${rst}" ;;
    *)     echo "${ylw}$r${rst}" ;;
  esac
done
echo
if [[ $FAILED -eq 0 ]]; then
  echo "${grn}${bold}all required gates passed${rst}"
  exit 0
else
  echo "${red}${bold}some gates failed — see above${rst}"
  exit 1
fi
