#!/usr/bin/env bash
#
# Run the GitHub Actions CI checks locally.
#
# Mirrors the jobs in .github/workflows/{ci,pr-gate}.yml so a full CI pass can
# be reproduced without spending Actions minutes. Each "job" below matches a
# named CI job; keep them in sync when the workflows change.
#
# Usage:
#   scripts/ci-local.sh [--fast] [--list] [JOB ...]
#
#   (no args)   run every job (full CI parity)
#   --fast      run only the quick jobs: lint gate deny transcripts test
#               (skips the minutes-long fixture jobs: parity, bench)
#   --list      print the job names and exit
#   JOB ...     run only the named jobs, in the given order
#
# Jobs: lint test parity bench transcripts deny gate
#
# Fixture jobs (test/parity/bench) fetch the private RAW test fixtures via an
# authenticated `gh`; run `gh auth login` first if you haven't.
set -uo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

export CARGO_TERM_COLOR=always
export RUSTFLAGS="-D warnings"

# The gate scripts need Python >= 3.8 (walrus operator). macOS may ship an older
# python3 first on PATH (e.g. a 3.7 in /usr/local/bin), and Windows resolves
# `python3` to a non-functional Microsoft Store shim while the real interpreter
# is plain `python` — so resolve an adequate interpreter explicitly instead of
# trusting `python3`. Plain `python` is listed last so it's only a fallback, and
# the `-c` version probe below also rejects the Store shim, which exits non-zero
# rather than running.
resolve_python() {
	local candidate
	for candidate in python3 /usr/bin/python3 python3.13 python3.12 python3.11 python3.10 python3.9 python3.8 python; do
		if command -v "$candidate" >/dev/null 2>&1 &&
			"$candidate" -c 'import sys; sys.exit(0 if sys.version_info >= (3, 8) else 1)' 2>/dev/null; then
			command -v "$candidate"
			return 0
		fi
	done
	return 1
}
PY="$(resolve_python)" || {
	echo "no python3 >= 3.8 found; the PR-gate scripts require it" >&2
	exit 1
}

ALL_JOBS=(lint test parity bench transcripts deny gate)
FAST_JOBS=(lint gate deny transcripts test)

usage() {
	sed -n '2,/^set /p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//; s/^#$//'
}

# --- job selection -----------------------------------------------------------
jobs=()
while [[ $# -gt 0 ]]; do
	case "$1" in
	--fast)
		jobs+=("${FAST_JOBS[@]}")
		shift
		;;
	--list)
		printf '%s\n' "${ALL_JOBS[@]}"
		exit 0
		;;
	-h | --help)
		usage
		exit 0
		;;
	lint | test | parity | bench | transcripts | deny | gate)
		jobs+=("$1")
		shift
		;;
	*)
		echo "unknown argument: $1" >&2
		echo "run '$0 --list' for job names, '$0 --help' for usage" >&2
		exit 2
		;;
	esac
done
if [[ ${#jobs[@]} -eq 0 ]]; then
	jobs=("${ALL_JOBS[@]}")
fi

# --- shared helpers ----------------------------------------------------------
failures=()

section() { printf '\n\033[1;34m=== %s ===\033[0m\n' "$1"; }

# Run a step; on failure, record the job so we can report a summary at the end
# instead of aborting the whole run (CI shows every job's status, so we do too).
run() {
	local job="$1"
	shift
	if ! "$@"; then
		failures+=("$job")
		printf '\033[1;31m[%s] FAILED: %s\033[0m\n' "$job" "$*" >&2
		return 1
	fi
}

need() {
	if ! command -v "$1" >/dev/null 2>&1 && ! cargo "$2" --version >/dev/null 2>&1; then
		echo "missing tool for this job: $1 (install: $3)" >&2
		return 1
	fi
}

fetch_fixtures() {
	# Best-effort, mirrors CI. RPE_REQUIRE_SAMPLES is set by the caller so a
	# broken fetch fails the fixture-gated tests rather than skipping silently.
	if [[ -z "${GH_TOKEN:-}" ]]; then
		GH_TOKEN="$(gh auth token 2>/dev/null || true)"
		export GH_TOKEN
	fi
	GITHUB_REPOSITORY="${GITHUB_REPOSITORY:-asheptunov/raw-photo-editor}" \
		bash scripts/fetch-sample.sh
}

# --- jobs (one function per CI job) ------------------------------------------
job_lint() {
	section "lint (fmt + clippy)"
	run lint cargo fmt --all --check
	run lint cargo clippy --workspace --all-targets
}

job_test() {
	section "test + coverage"
	need cargo-llvm-cov llvm-cov "cargo install cargo-llvm-cov" || {
		failures+=(test)
		return
	}
	run test fetch_fixtures || return
	RPE_REQUIRE_SAMPLES=1 run test cargo llvm-cov --workspace \
		--ignore-filename-regex 'crates/rpe-(cli|gui)/' \
		--cobertura --output-path cobertura.xml || return
	# Diff coverage gate (PR-only in CI). Compare against the merge base with
	# main so it matches origin/main on the PR.
	if command -v diff-cover >/dev/null 2>&1 || "$PY" -c 'import diff_cover' 2>/dev/null; then
		local base
		base="$(git merge-base HEAD main 2>/dev/null || echo main)"
		run test "$PY" -m diff_cover.diff_cover_tool cobertura.xml \
			--compare-branch "$base" --fail-under 80 --format markdown:diff-cover.md
	else
		echo "diff-cover not installed; skipping diff-coverage gate (install: pip install diff-cover)" >&2
	fi
}

job_parity() {
	section "parity vs Lightroom reference"
	run parity fetch_fixtures || return
	RPE_REQUIRE_SAMPLES=1 run parity cargo test -p rpe-core --release \
		--test parity_samples -- --ignored --nocapture
	RPE_REQUIRE_SAMPLES=1 run parity cargo test -p rpe-core --release \
		--test micro_samples -- --ignored --nocapture
}

job_bench() {
	section "bench (decode + render timings)"
	run bench fetch_fixtures || return
	# Non-gating in CI, but we still run it so a broken bench is visible.
	RPE_REQUIRE_SAMPLES=1 run bench cargo bench -p rpe-core --bench pipeline -- \
		--warm-up-time 1 --measurement-time 3 --sample-size 10 --save-baseline ci
}

job_transcripts() {
	section "CLI transcripts up to date"
	TRYCMD=overwrite run transcripts cargo test -p rpe-cli --test cli_trycmd || return
	# `TRYCMD=overwrite` rewrites the fixtures in place; diff them against HEAD to
	# detect drift, then restore so the check never leaves the tree dirty (an
	# agent running this before a PR must not accidentally stage the rewrite —
	# and on Windows trycmd always rewrites `rpe` -> `rpe[EXE]`, a Linux-only
	# fixture mismatch that must not be committed). See docs/TESTING.md Platforms.
	if ! git diff --exit-code crates/rpe-cli/tests/cmd/; then
		echo "::error:: CLI command shapes changed but tests/cmd/*.trycmd weren't updated." >&2
		echo "Run 'TRYCMD=overwrite cargo test -p rpe-cli --test cli_trycmd' and commit the result." >&2
		failures+=(transcripts)
	fi
	git checkout --quiet -- crates/rpe-cli/tests/cmd/
}

job_deny() {
	section "cargo-deny (supply chain)"
	need cargo-deny deny "cargo install cargo-deny" || {
		failures+=(deny)
		return
	}
	run deny cargo deny check bans licenses sources
	# Advisories are informational in CI (continue-on-error); surface but don't fail.
	cargo deny check advisories || echo "advisories reported issues (informational, non-gating)" >&2
}

job_gate() {
	section "PR gate (description + tests-or-justify)"
	run gate "$PY" scripts/test_pr_gate.py || return
	# Reproduce the CI inputs from the open PR for this branch. If there's no
	# PR yet, fall back to the local title/body via the last commit + branch diff.
	local branch pr_json base title body
	branch="$(git rev-parse --abbrev-ref HEAD)"
	base="$(git merge-base HEAD main 2>/dev/null || echo main)"

	pr_json="$(gh pr view "$branch" --json title,body,baseRefName 2>/dev/null || true)"
	if [[ -n "$pr_json" ]]; then
		title="$(printf '%s' "$pr_json" | "$PY" -c 'import json,sys; print(json.load(sys.stdin)["title"])')"
		body="$(printf '%s' "$pr_json" | "$PY" -c 'import json,sys; print(json.load(sys.stdin)["body"])')"
	else
		echo "no open PR for '$branch'; using last commit subject as title, empty body" >&2
		title="$(git log -1 --pretty=%s)"
		body=""
	fi

	local changed test_hits d hits
	changed="$(git diff --name-only "$base"...HEAD)"
	test_hits=""
	for d in crates/*/; do
		hits="$(git diff "$base"...HEAD -- "$d" | grep -cE '^\+.*#\[(test|cfg\(test\))' || true)"
		test_hits+="${d%/}=$hits"$'\n'
	done

	PR_TITLE="$title" PR_BODY="$body" CHANGED_FILES="$changed" TEST_DIFF_HITS="$test_hits" \
		run gate "$PY" scripts/pr_gate.py
}

# --- run selected jobs -------------------------------------------------------
for job in "${jobs[@]}"; do
	"job_${job}"
done

section "summary"
if [[ ${#failures[@]} -eq 0 ]]; then
	printf '\033[1;32mall selected jobs passed: %s\033[0m\n' "${jobs[*]}"
	exit 0
fi
# Dedup failing job names for the summary.
uniq_failures="$(printf '%s\n' "${failures[@]}" | sort -u | tr '\n' ' ')"
printf '\033[1;31mFAILED jobs: %s\033[0m\n' "$uniq_failures" >&2
exit 1
