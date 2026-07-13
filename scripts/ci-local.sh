#!/usr/bin/env bash
#
# Run the GitHub Actions CI checks locally.
#
# Mirrors the jobs in .github/workflows/{ci,pr-gate}.yml so a full CI pass can
# be reproduced without spending Actions minutes. Each "job" below matches a
# named CI job; keep them in sync when the workflows change.
#
# Usage:
#   scripts/ci-local.sh [--fast] [--list] [--base REF]
#                       [--pr-body-file PATH] [--pr-title TITLE] [JOB ...]
#
#   (no args)   run every job (full CI parity)
#   --fast      run local-only checkpoint jobs: lint quick-test transcripts deny gate
#   --list      print the job names and exit
#   --base REF  compare branch/ref for changed files and diff coverage [default: main]
#   JOB ...     run only the named jobs, in the given order
#
# PR metadata for the gate:
#   --pr-body-file PATH  validate this proposed PR body (required before a PR exists)
#   --pr-title TITLE     title paired with --pr-body-file; defaults to last commit subject
#
# Jobs: lint quick-test test parity bench transcripts deny gate
#
# Exit codes:
#   0 = all selected checks executed and passed
#   1 = at least one project check failed
#   2 = invalid CLI usage
#   3 = selected checks were blocked by missing prerequisites or metadata
set -uo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

source "$repo_root/scripts/ci/tool-versions.env"

export CARGO_TERM_COLOR=always
export RUSTFLAGS="-D warnings"

ALL_JOBS=(lint quick-test test parity bench transcripts deny gate)
FAST_JOBS=(lint quick-test transcripts deny gate)

base_ref="main"
pr_body_file=""
pr_title=""
jobs=()
failures=()
blockers=()

usage() {
	sed -n '2,/^set /p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//; s/^#$//'
}

section() { printf '\n\033[1;34m=== %s ===\033[0m\n' "$1"; }

record_failure() {
	local job="$1"
	shift
	failures+=("$job")
	printf '\033[1;31m[%s] FAILED: %s\033[0m\n' "$job" "$*" >&2
}

record_blocker() {
	local job="$1"
	shift
	blockers+=("$job")
	printf '\033[1;33m[%s] BLOCKED: %s\033[0m\n' "$job" "$*" >&2
}

run() {
	local job="$1"
	shift
	"$@"
	local status=$?
	if [[ $status -ne 0 ]]; then
		record_failure "$job" "$*"
		return "$status"
	fi
	return 0
}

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

PY=""
python_for() {
	if [[ -n "$PY" ]]; then
		return 0
	fi
	PY="$(resolve_python)" || return 1
}

tool_version() {
	local kind="$1" name="$2"
	case "$kind" in
	cargo) cargo "$name" --version 2>/dev/null | awk '{print $2}' ;;
	diff-cover)
		python_for || return 1
		"$PY" - <<'PY'
import importlib.metadata
try:
    print(importlib.metadata.version("diff-cover"))
except importlib.metadata.PackageNotFoundError:
    raise SystemExit(1)
PY
		;;
	esac
}

need_cmd() {
	local job="$1" cmd="$2" guidance="$3"
	if ! command -v "$cmd" >/dev/null 2>&1; then
		record_blocker "$job" "missing prerequisite '$cmd' ($guidance)"
		return 1
	fi
}

need_python() {
	local job="$1"
	if ! python_for; then
		record_blocker "$job" "no python3 >= 3.8 found; install Python"
		return 1
	fi
}

need_cargo_tool() {
	local job="$1" subcommand="$2" package="$3" expected="$4"
	local got
	got="$(tool_version cargo "$subcommand" || true)"
	if [[ "$got" != "$expected" ]]; then
		record_blocker "$job" "need $package $expected, found '${got:-missing}' (run: bash scripts/ci/bootstrap-tools.sh)"
		return 1
	fi
}

need_diff_cover() {
	local job="$1"
	local got
	need_python "$job" || return 1
	got="$(tool_version diff-cover diff-cover || true)"
	if [[ "$got" != "$DIFF_COVER_VERSION" ]]; then
		record_blocker "$job" "need diff-cover $DIFF_COVER_VERSION, found '${got:-missing}' (run: bash scripts/ci/bootstrap-tools.sh)"
		return 1
	fi
}

fetch_fixtures() {
	local job="$1"
	need_cmd "$job" gh "run 'gh auth login'" || return 3
	if [[ -z "${GH_TOKEN:-}" ]]; then
		GH_TOKEN="$(gh auth token 2>/dev/null || true)"
		export GH_TOKEN
	fi
	if [[ -z "${GH_TOKEN:-}" ]]; then
		record_blocker "$job" "fixture jobs need GH_TOKEN or an authenticated gh"
		return 3
	fi
	GITHUB_REPOSITORY="${GITHUB_REPOSITORY:-asheptunov/raw-photo-editor}" \
		bash scripts/fetch-sample.sh
}

run_fetch_fixtures() {
	local job="$1" status
	fetch_fixtures "$job"
	status=$?
	if [[ $status -eq 0 ]]; then
		return 0
	elif [[ $status -eq 3 ]]; then
		return 3
	fi
	record_failure "$job" "fetch_fixtures"
	return "$status"
}

merge_base() {
	git merge-base HEAD "$base_ref" 2>/dev/null || {
		record_blocker "$1" "cannot resolve comparison base '$base_ref'; fetch full history or pass --base"
		return 1
	}
}

python_path() {
	if command -v cygpath >/dev/null 2>&1; then
		cygpath -m "$1"
	else
		printf '%s\n' "$1"
	fi
}

job_lint() {
	section "lint (fmt + clippy)"
	run lint cargo fmt --all --check
	run lint cargo clippy --workspace --all-targets
}

job_quick_test() {
	section "quick-test (workspace tests without fixtures or coverage)"
	run quick-test cargo test --workspace
}

job_test() {
	section "test + coverage"
	need_cargo_tool test llvm-cov cargo-llvm-cov "$CARGO_LLVM_COV_VERSION" || return
	need_diff_cover test || return
	local artifact_dir base cobertura_path diff_cover_path
	artifact_dir="${RPE_CI_ARTIFACT_DIR:-$repo_root}"
	mkdir -p "$artifact_dir"
	run_fetch_fixtures test || return
	RPE_REQUIRE_SAMPLES=1 run test cargo llvm-cov --workspace \
		--ignore-filename-regex 'crates/rpe-(cli|gui)/' \
		--cobertura --output-path "$artifact_dir/cobertura.xml" || return
	base="$(merge_base test)" || return
	cobertura_path="$(python_path "$artifact_dir/cobertura.xml")"
	diff_cover_path="$(python_path "$artifact_dir/diff-cover.md")"
	run test "$PY" -m diff_cover.diff_cover_tool "$cobertura_path" \
		--compare-branch "$base" --fail-under 80 --format "markdown:$diff_cover_path"
}

job_parity() {
	section "parity vs Lightroom reference"
	run_fetch_fixtures parity || return
	RPE_REQUIRE_SAMPLES=1 run parity cargo test -p rpe-core --release \
		--test parity_samples -- --ignored --nocapture
	RPE_REQUIRE_SAMPLES=1 run parity cargo test -p rpe-core --release \
		--test micro_samples -- --ignored --nocapture
}

job_bench() {
	section "bench (decode + render timings)"
	local artifact_dir="${RPE_CI_ARTIFACT_DIR:-$repo_root}"
	mkdir -p "$artifact_dir"
	run_fetch_fixtures bench || return
	RPE_REQUIRE_SAMPLES=1 cargo bench -p rpe-core --bench pipeline -- \
		--warm-up-time 1 --measurement-time 3 --sample-size 10 --save-baseline ci \
		| tee "$artifact_dir/bench.log"
	local status=${PIPESTATUS[0]}
	if [[ $status -ne 0 ]]; then
		record_failure bench "cargo bench -p rpe-core --bench pipeline"
		return "$status"
	fi
}

job_transcripts() {
	section "CLI transcripts up to date"
	run transcripts cargo test -p rpe-cli --test cli_trycmd
}

job_deny() {
	section "cargo-deny (supply chain)"
	need_cargo_tool deny deny cargo-deny "$CARGO_DENY_VERSION" || return
	run deny cargo deny check bans licenses sources
	cargo deny check advisories || echo "advisories reported issues (informational, non-gating)" >&2
}

read_file() {
	local path="$1"
	[[ -r "$path" ]] || return 1
	[[ -s "$path" ]] || return 2
	cat "$path"
}

job_gate() {
	section "PR gate (description + tests-or-justify)"
	need_python gate || return
	run gate "$PY" scripts/test_pr_gate.py || return

	local branch pr_json title body base changed test_hits d hits body_status body_path
	branch="$(git rev-parse --abbrev-ref HEAD)"
	base="$(merge_base gate)" || return

	if [[ -n "$pr_body_file" ]]; then
		body_path="$pr_body_file"
		if [[ "$body_path" == .git/* && ! -d .git ]]; then
			body_path="$(git rev-parse --git-path "${body_path#.git/}")"
		fi
		body="$(read_file "$body_path")"
		body_status=$?
		if [[ $body_status -eq 1 ]]; then
			echo "explicit --pr-body-file is missing or unreadable: $pr_body_file" >&2
			exit 2
		elif [[ $body_status -eq 2 ]]; then
			echo "explicit --pr-body-file is empty: $pr_body_file" >&2
			exit 2
		fi
		title="${pr_title:-$(git log -1 --pretty=%s)}"
	else
		pr_json="$(gh pr view "$branch" --json title,body,baseRefName 2>/dev/null || true)"
		if [[ -n "$pr_json" ]]; then
			title="$(printf '%s' "$pr_json" | "$PY" -c 'import json,sys; print(json.load(sys.stdin)["title"])')"
			body="$(printf '%s' "$pr_json" | "$PY" -c 'import json,sys; print(json.load(sys.stdin)["body"] or "")')"
		else
			record_blocker gate "no open PR for '$branch'; copy .github/pull_request_template.md to .git/pr-body.md and rerun with --pr-body-file .git/pr-body.md"
			return
		fi
	fi

	changed="$(git diff --name-only "$base"...HEAD)"
	test_hits=""
	for d in crates/*/; do
		hits="$(git diff "$base"...HEAD -- "$d" | grep -cE '^\+.*#\[(test|cfg\(test\))' || true)"
		test_hits+="${d%/}=$hits"$'\n'
	done

	PR_TITLE="$title" PR_BODY="$body" CHANGED_FILES="$changed" TEST_DIFF_HITS="$test_hits" \
		run gate "$PY" scripts/pr_gate.py
}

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
	--base)
		[[ $# -ge 2 && -n "$2" ]] || { echo "--base requires a ref" >&2; exit 2; }
		base_ref="$2"
		shift 2
		;;
	--pr-body-file)
		[[ $# -ge 2 && -n "$2" ]] || { echo "--pr-body-file requires a path" >&2; exit 2; }
		pr_body_file="$2"
		shift 2
		;;
	--pr-title)
		[[ $# -ge 2 && -n "$2" ]] || { echo "--pr-title requires a title" >&2; exit 2; }
		pr_title="$2"
		shift 2
		;;
	-h | --help)
		usage
		exit 0
		;;
	lint | quick-test | test | parity | bench | transcripts | deny | gate)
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

for job in "${jobs[@]}"; do
	"job_${job//-/_}"
done

section "summary"
if [[ ${#failures[@]} -eq 0 && ${#blockers[@]} -eq 0 ]]; then
	printf '\033[1;32mall selected jobs passed: %s\033[0m\n' "${jobs[*]}"
	exit 0
fi

if [[ ${#failures[@]} -gt 0 ]]; then
	uniq_failures="$(printf '%s\n' "${failures[@]}" | sort -u | tr '\n' ' ')"
	printf '\033[1;31mFAILED jobs: %s\033[0m\n' "$uniq_failures" >&2
fi
if [[ ${#blockers[@]} -gt 0 ]]; then
	uniq_blockers="$(printf '%s\n' "${blockers[@]}" | sort -u | tr '\n' ' ')"
	printf '\033[1;33mBLOCKED jobs: %s\033[0m\n' "$uniq_blockers" >&2
fi

if [[ ${#failures[@]} -gt 0 ]]; then
	exit 1
fi
exit 3