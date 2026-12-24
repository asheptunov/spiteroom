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
ci_section "PR gate (description + tests-or-justify)"
require_python gate
ci_step gate "test_pr_gate.py" "$PY" scripts/test_pr_gate.py
branch="$(git rev-parse --abbrev-ref HEAD)"
base="$(merge_base gate "$base_ref")"
ci_step gate "test_release_notes.py" "$PY" scripts/test_release_notes.py
ci_step gate "test_check_git_sha.py" "$PY" scripts/test_check_git_sha.py
ci_step gate "test_run_cov_tests.py" "$PY" scripts/test_run_cov_tests.py
if [[ -n "$pr_body_file" ]]; then
	body_path="$pr_body_file"
	if [[ "$body_path" == .git/* && ! -d .git ]]; then
		body_path="$(git rev-parse --git-path "${body_path#.git/}")"
	fi
	body="$(read_required_file "$body_path")"
	body_status=$?
	if [[ $body_status -eq 1 ]]; then
		echo "explicit --pr-body-file is missing or unreadable: $pr_body_file" >&2
		exit 2
	elif [[ $body_status -eq 2 ]]; then
		echo "explicit --pr-body-file is empty: $pr_body_file" >&2
		exit 2
	fi
	title="${pr_title:-$(git log -1 --pretty=%s)}"
elif [[ -n "${PR_BODY:-}" || -n "${PR_TITLE:-}" ]]; then
	title="${PR_TITLE:-$(git log -1 --pretty=%s)}"
	body="${PR_BODY:-}"
else
	pr_json="$(gh pr view "$branch" --json title,body,baseRefName 2>/dev/null || true)"
	if [[ -n "$pr_json" ]]; then
		title="$(printf '%s' "$pr_json" | "$PY" -c 'import json,sys; print(json.load(sys.stdin)["title"])')"
		body="$(printf '%s' "$pr_json" | "$PY" -c 'import json,sys; print(json.load(sys.stdin)["body"] or "")')"
	else
		ci_block gate "no open PR for '$branch'; copy .github/pull_request_template.md to .git/pr-body.md and rerun with --pr-body-file .git/pr-body.md"
	fi
fi
changed="$(git diff --name-only "$base"...HEAD)"
test_hits=""
for d in crates/*/; do
	hits="$(git diff "$base"...HEAD -- "$d" | grep -cE '^\+.*#\[(test|cfg\(test\))' || true)"
	test_hits+="${d%/}=$hits"$'\n'
done
PR_TITLE="$title" PR_BODY="$body" CHANGED_FILES="$changed" TEST_DIFF_HITS="$test_hits" \
	ci_step gate "pr_gate.py" "$PY" scripts/pr_gate.py
