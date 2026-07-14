#!/usr/bin/env bash
set -uo pipefail

RPE_CI_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
RPE_REPO_ROOT="$(cd "$RPE_CI_LIB_DIR/../.." && pwd)"
source "$RPE_REPO_ROOT/scripts/ci/tool-versions.env"

export CARGO_TERM_COLOR=always
export RUSTFLAGS="-D warnings"

ci_section() { printf '\n\033[1;34m=== %s ===\033[0m\n' "$1"; }
ci_fail() { printf '\033[1;31m[%s] FAILED: %s\033[0m\n' "$1" "$2" >&2; exit 1; }
ci_block() { printf '\033[1;33m[%s] BLOCKED: %s\033[0m\n' "$1" "$2" >&2; exit 3; }

ci_run() {
	local job="$1"
	shift
	"$@"
}

run_or_fail() {
	local job="$1"
	shift
	"$@" || ci_fail "$job" "$*"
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

require_python() {
	local job="$1"
	PY="${PY:-$(resolve_python)}" || ci_block "$job" "no python3 >= 3.8 found; install Python"
	export PY
}

tool_version() {
	local kind="$1" name="$2"
	case "$kind" in
	cargo) cargo "$name" --version 2>/dev/null | awk '{print $2}' ;;
	diff-cover)
		require_python "$3"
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

require_cmd() {
	local job="$1" cmd="$2" guidance="$3"
	command -v "$cmd" >/dev/null 2>&1 || ci_block "$job" "missing prerequisite '$cmd' ($guidance)"
}

require_cargo_tool() {
	local job="$1" subcommand="$2" package="$3" expected="$4" got
	got="$(tool_version cargo "$subcommand" || true)"
	[[ "$got" == "$expected" ]] || ci_block "$job" "need $package $expected, found '${got:-missing}' (run: bash scripts/ci/bootstrap-tools.sh)"
}

require_diff_cover() {
	local job="$1" got
	require_python "$job"
	got="$(tool_version diff-cover diff-cover "$job" || true)"
	[[ "$got" == "$DIFF_COVER_VERSION" ]] || ci_block "$job" "need diff-cover $DIFF_COVER_VERSION, found '${got:-missing}' (run: bash scripts/ci/bootstrap-tools.sh)"
}

fetch_fixtures() {
	local job="$1"
	[[ "${RPE_FIXTURES_READY:-0}" == 1 ]] && return 0
	require_cmd "$job" gh "run 'gh auth login'"
	if [[ -z "${GH_TOKEN:-}" ]]; then
		GH_TOKEN="$(gh auth token 2>/dev/null || true)"
		export GH_TOKEN
	fi
	[[ -n "${GH_TOKEN:-}" ]] || ci_block "$job" "fixture jobs need GH_TOKEN or an authenticated gh"
	GITHUB_REPOSITORY="${GITHUB_REPOSITORY:-asheptunov/raw-photo-editor}" \
		bash "$RPE_REPO_ROOT/scripts/fetch-sample.sh" || ci_fail "$job" "fetch_fixtures"
}

merge_base() {
	local job="$1" base_ref="$2"
	git merge-base HEAD "$base_ref" 2>/dev/null || ci_block "$job" "cannot resolve comparison base '$base_ref'; fetch full history or pass --base"
}

python_path() {
	if command -v cygpath >/dev/null 2>&1; then
		cygpath -m "$1"
	else
		printf '%s\n' "$1"
	fi
}

read_required_file() {
	local path="$1"
	[[ -r "$path" ]] || return 1
	[[ -s "$path" ]] || return 2
	cat "$path"
}