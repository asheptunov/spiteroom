#!/usr/bin/env bash
set -uo pipefail

RPE_CI_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
RPE_REPO_ROOT="$(cd "$RPE_CI_LIB_DIR/../.." && pwd)"
source "$RPE_REPO_ROOT/scripts/ci/tool-versions.env"
source "$RPE_REPO_ROOT/scripts/ci/python.sh"

export CARGO_TERM_COLOR=always
export RUSTFLAGS="-D warnings"

ci_section() { printf '\n\033[1;34m=== %s ===\033[0m\n' "$1"; }
ci_fail() { printf '\033[1;31m[%s] FAILED: %s\033[0m\n' "$1" "$2" >&2; exit 1; }
ci_block() { printf '\033[1;33m[%s] BLOCKED: %s\033[0m\n' "$1" "$2" >&2; exit 3; }
ci_warn_tag() { printf '\033[1;33m[%s] %s\033[0m\n' "$1" "$2" >&2; }
ci_warn() { ci_warn_tag throttle "$1"; }

# rpe_throttle: drop this process tree to background priority and cap cargo's
# parallelism, so a local CI/build run doesn't saturate the machine. Call once
# from ci-local.sh after argument parsing, only on paths that actually run
# jobs (not --list/--help/bad-arg). No-op under CI=true unless
# RPE_CI_THROTTLE=1 forces it (for a self-hosted runner, once one is wired
# in via ci-local.sh — no hosted or self-hosted workflow calls ci-local.sh
# today, so this override is currently unused in practice). Local runs can
# opt out with RPE_CI_THROTTLE=0. Never fails the run: any platform mechanism
# that's unavailable prints a warning and falls through unthrottled.
rpe_throttle() {
	if [[ "${RPE_CI_THROTTLE:-}" != 1 ]]; then
		if [[ -n "${CI:-}" ]]; then
			return 0
		fi
		[[ "${RPE_CI_THROTTLE:-}" != 0 ]] || return 0
	fi

	if [[ -z "${CARGO_BUILD_JOBS:-}" ]]; then
		export CARGO_BUILD_JOBS=6
	fi

	# Guard against re-exec loops: on Darwin/Linux this function replaces the
	# process via `exec ... bash "$self" "$@"`, which re-runs ci-local.sh from
	# the top and would call rpe_throttle again. RPE_CI_THROTTLED, exported
	# just before each exec below, makes that second call a no-op.
	[[ "${RPE_CI_THROTTLED:-}" != 1 ]] || return 0

	# Re-exec through the absolute repo-root path, not "$0": by the time this
	# runs, ci-local.sh has already cd'd to $repo_root, so a relative "$0"
	# (e.g. invoked as ../ci-local.sh) would no longer resolve post-cd.
	local self="$RPE_REPO_ROOT/scripts/ci-local.sh"

	local uname_s
	uname_s="$(uname -s)"
	case "$uname_s" in
	Darwin)
		if command -v taskpolicy >/dev/null 2>&1; then
			export RPE_CI_THROTTLED=1
			exec taskpolicy -b bash "$self" "$@"
		elif command -v nice >/dev/null 2>&1; then
			export RPE_CI_THROTTLED=1
			exec nice -n 10 bash "$self" "$@"
		else
			ci_warn "no taskpolicy or nice found; continuing unthrottled"
		fi
		;;
	Linux)
		if command -v nice >/dev/null 2>&1; then
			export RPE_CI_THROTTLED=1
			if command -v ionice >/dev/null 2>&1; then
				exec ionice -c3 nice -n 10 bash "$self" "$@"
			else
				exec nice -n 10 bash "$self" "$@"
			fi
		else
			ci_warn "no nice found; continuing unthrottled"
		fi
		;;
	MINGW* | MSYS* | CYGWIN*)
		local winpid
		winpid="$(ps -p $$ 2>/dev/null | awk 'NR==2 {print $4}')"
		if [[ -n "$winpid" ]] && command -v powershell >/dev/null 2>&1; then
			# One PowerShell invocation for both: our own priority, and any
			# already-running sccache server's. sccache runs as a long-lived
			# server the first client spawns; later clients (including our
			# throttled cargo) just dispatch to it over IPC, so rustc
			# invocations it compiles inherit *its* priority, not ours. A
			# persistent Normal-priority sccache server predating this run is
			# the main way rustc can still show up at Normal priority despite
			# the cap above, so best-effort lower it too.
			if powershell -NoProfile -Command \
				"(Get-Process -Id $winpid).PriorityClass = 'BelowNormal'; Get-Process sccache -ErrorAction SilentlyContinue | ForEach-Object { \$_.PriorityClass = 'BelowNormal' }" \
				>/dev/null 2>&1; then
				export RPE_CI_THROTTLED=1
			else
				ci_warn "failed to set Windows process priority; continuing unthrottled"
			fi
		else
			ci_warn "could not resolve Windows PID (via 'ps -p \$\$') or powershell missing; continuing unthrottled"
		fi
		;;
	*)
		ci_warn "unrecognized platform '$uname_s'; continuing unthrottled"
		;;
	esac
}

# rpe_require_free_space: check free space on the volume holding the
# worktrees and cargo caches, and report whether a given requirement (in GiB)
# is satisfiable. Follows the rpe_throttle() idiom above: branch on `uname -s`,
# best-effort, never hard-fail on an unrecognized platform — an admission
# check that can't determine free space must not itself become a blocker.
#
# Measured 2026-07-25: reserve 8G headroom for the OS/other apps, budget 6G
# per lane, worst-observed single lane 13G. All three are overridable by env
# var so a contributor with a large disk can raise or disable them.
RPE_DISK_RESERVE_GB="${RPE_DISK_RESERVE_GB:-8}"
RPE_DISK_LANE_BUDGET_GB="${RPE_DISK_LANE_BUDGET_GB:-6}"
RPE_DISK_WORST_LANE_GB="${RPE_DISK_WORST_LANE_GB:-13}"

# rpe_free_space_gb PATH: print free space in whole GiB on the filesystem
# containing PATH, or nothing (empty stdout) if it can't be determined.
rpe_free_space_gb() {
	local path="${1:-.}"
	local uname_s
	uname_s="$(uname -s)"
	case "$uname_s" in
	Darwin | Linux | MINGW* | MSYS* | CYGWIN*)
		df -Pk "$path" 2>/dev/null | awk 'NR==2 { printf "%d", $4 / 1048576 }'
		;;
	*)
		return 1
		;;
	esac
}

# rpe_require_free_space JOB REQUIRED_GB [PATH]: block with ci_block (exit 3)
# unless free space on PATH's filesystem (default: repo root) is at least
# REQUIRED_GB. Disable entirely with RPE_DISK_CHECK=0 (for a contributor with
# a large disk). If free space can't be determined on this platform, warn and
# continue rather than blocking on an unknown.
rpe_require_free_space() {
	local job="$1" required_gb="$2" path="${3:-$RPE_REPO_ROOT}"
	[[ "${RPE_DISK_CHECK:-1}" != 0 ]] || return 0

	local free_gb
	free_gb="$(rpe_free_space_gb "$path")"
	if [[ -z "$free_gb" ]]; then
		ci_warn "could not determine free space on '$path'; skipping disk admission check"
		return 0
	fi

	if ((free_gb < required_gb)); then
		ci_block "$job" "not enough free disk: ${free_gb}G free, need ${required_gb}G on '$path'. Levers: cap the compiler cache, clean an idle lane's rebuildable target dir, or run scripts/reap-lanes.sh for genuinely finished work."
	fi

	# Admission passed, but warn if the worst-observed single lane could still
	# exhaust the disk on top of what's already committed (reserve). This does
	# not block: it's a heads-up for a lane that might be larger than the
	# common case, not a hard requirement.
	if ((free_gb < RPE_DISK_RESERVE_GB + RPE_DISK_WORST_LANE_GB)); then
		ci_warn "free disk (${free_gb}G) is below reserve + worst-observed lane size (${RPE_DISK_RESERVE_GB}G + ${RPE_DISK_WORST_LANE_GB}G); a larger-than-typical lane could exhaust the disk"
	fi
}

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

require_python() {
	local job="$1"
	require_python_floor "$job" 3 8
}

require_python_floor() {
	local job="$1" min_major="$2" min_minor="$3"
	if [[ -n "${PY:-}" ]]; then
		python_satisfies "$PY" "$min_major" "$min_minor" ||
			ci_block "$job" "PY must point to python >= ${min_major}.${min_minor}, found '$PY'"
	else
		PY="$(resolve_python "$min_major" "$min_minor")" ||
			ci_block "$job" "no python3 >= ${min_major}.${min_minor} found; install Python"
	fi
	export PY
}

tool_version() {
	local kind="$1" name="$2"
	case "$kind" in
	cargo) cargo "$name" --version 2>/dev/null | awk '{print $2}' ;;
	diff-cover)
		require_python_floor "$3" 3 10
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
	require_python_floor "$job" 3 10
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

# The comparison base every local job should start from. Local `main` drifts
# behind without saying so, and a stale base changes which files count as
# "changed in this PR" — diff coverage and the release-note review context then
# judge commits that landed weeks ago. The remote-tracking ref is what the PR
# will actually merge into, and hosted CI already passes --base origin/<ref>.
default_base_ref() {
	if git show-ref --verify --quiet refs/remotes/origin/main; then
		echo "origin/main"
	else
		echo "main"
	fi
}

warn_if_stale_base() {
	local job="$1" base_ref="$2"
	# Only local branches rot. A remote-tracking ref or a raw SHA is whatever it
	# is, and complaining about those is noise.
	git show-ref --verify --quiet "refs/heads/$base_ref" || return 0
	local upstream behind
	upstream="$(git rev-parse --abbrev-ref --symbolic-full-name "$base_ref@{upstream}" 2>/dev/null)" || return 0
	[[ -n "$upstream" ]] || return 0
	behind="$(git rev-list --count "$base_ref..$upstream" 2>/dev/null)" || return 0
	[[ "$behind" -gt 0 ]] || return 0
	# A stale base silently changes which files count as "changed in this PR",
	# so checks scoped to the diff (the release-note context gate, diff
	# coverage) start judging commits that landed on main weeks ago.
	ci_warn_tag "$job" "comparison base '$base_ref' is $behind commit(s) behind '$upstream'; results are computed against a stale base — pass --base $upstream or update '$base_ref'"
}

merge_base() {
	local job="$1" base_ref="$2"
	warn_if_stale_base "$job" "$base_ref"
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
