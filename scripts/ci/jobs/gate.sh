#!/usr/bin/env bash
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
base_ref="$(default_base_ref)"
pr_body_file=""
pr_title=""
while [[ $# -gt 0 ]]; do
	case "$1" in
	--base) [[ $# -ge 2 && -n "$2" ]] || { echo "--base requires a ref" >&2; exit 2; }; base_ref="$2"; shift 2 ;;
	--pr-body-file) [[ $# -ge 2 && -n "$2" ]] || { echo "--pr-body-file requires a path" >&2; exit 2; }; pr_body_file="$2"; shift 2 ;;
	--pr-title) [[ $# -ge 2 && -n "$2" ]] || { echo "--pr-title requires a title" >&2; exit 2; }; pr_title="$2"; shift 2 ;;
	*) echo "unknown argument for gate: $1" >&2; exit 2 ;;
	esac
done
ci_section "PR gate"
require_python gate
ci_step gate "test_pr_gate.py" "$PY" scripts/test_pr_gate.py
base="$(merge_base gate "$base_ref")"
ci_step gate "test_release_notes.py" "$PY" scripts/test_release_notes.py
ci_step gate "test_check_git_sha.py" "$PY" scripts/test_check_git_sha.py
ci_step gate "test_run_cov_tests.py" "$PY" scripts/test_run_cov_tests.py
ci_step gate "test_run_parity.py" "$PY" scripts/ios/test_run_parity.py
ci_step gate "test_run_app_acceptance.py" "$PY" scripts/ios/test_run_app_acceptance.py
ci_step gate "test_check_parity.py" "$PY" scripts/ios/test_check_parity.py
ci_step gate "check_parity.py" "$PY" scripts/ios/check_parity.py
[[ -n "$base" ]] || exit 3
changed="$(git diff --name-only "$base"...HEAD)" || exit 1
body="${PR_BODY:-}"
if [[ -n "$pr_body_file" ]]; then
	body_path="$pr_body_file"
	if [[ "$body_path" == .git/* && ! -d .git ]]; then
		body_path="$(git rev-parse --git-path "${body_path#.git/}")"
	fi
	if ! body="$(cat "$body_path")"; then
		echo "explicit --pr-body-file is missing or unreadable: $pr_body_file" >&2
		exit 2
	fi
elif [[ -z "${PR_BODY+x}" && "$changed" =~ crates/[^/]+/src/.*\.rs ]]; then
	# Only Rust source changes can need a no-e2e exception.
	branch="${GITHUB_REF_NAME:-$(git rev-parse --abbrev-ref HEAD)}"
	body="$(gh pr view "$branch" --json body --jq '.body // ""' 2>/dev/null || true)"
fi
test_hits=""
for d in crates/*/; do
	hits="$(git diff "$base"...HEAD -- "$d" | grep -cE '^\+.*#\[(test|cfg\(test\))' || true)"
	test_hits+="${d%/}=$hits"$'\n'
done
PR_TITLE="$pr_title" PR_BODY="$body" CHANGED_FILES="$changed" TEST_DIFF_HITS="$test_hits" \
	ci_step gate "pr_gate.py" "$PY" scripts/pr_gate.py
