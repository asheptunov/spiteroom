#!/usr/bin/env bash
#
# Run the GitHub Actions CI checks locally.
#
# Usage:
#   scripts/ci-local.sh [--fast] [--list] [--base REF]
#                       [--pr-body-file PATH] [--pr-title TITLE] [JOB ...]
#
#   (no args)   run every job (full CI parity)
#   --fast      run local-only checkpoint jobs: lint arch quick-test transcripts deny gate
#   --list      print the job names and exit
#   --base REF  compare branch/ref for changed files and diff coverage [default: main]
#   JOB ...     run only the named jobs, in the given order
#
# Exit codes:
#   0 = all selected checks executed and passed
#   1 = at least one project check failed
#   2 = invalid CLI usage
#   3 = selected checks were blocked by missing prerequisites or metadata
set -uo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

source "$repo_root/scripts/ci/lib.sh"
orig_args=("$@")

ALL_JOBS=(lint arch quick-test test parity bench transcripts deny gate)
FAST_JOBS=(lint arch quick-test transcripts deny gate)
base_ref="$(default_base_ref)"
pr_body_file=""
pr_title=""
jobs=()
failures=()
blockers=()

usage() {
	sed -n '2,/^set /p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//; s/^#$//'
}

section() { printf '\n\033[1;34m=== %s ===\033[0m\n' "$1"; }

while [[ $# -gt 0 ]]; do
	case "$1" in
	--fast) jobs+=("${FAST_JOBS[@]}"); shift ;;
	--list) printf '%s\n' "${ALL_JOBS[@]}"; exit 0 ;;
	--base) [[ $# -ge 2 && -n "$2" ]] || { echo "--base requires a ref" >&2; exit 2; }; base_ref="$2"; shift 2 ;;
	--pr-body-file) [[ $# -ge 2 && -n "$2" ]] || { echo "--pr-body-file requires a path" >&2; exit 2; }; pr_body_file="$2"; shift 2 ;;
	--pr-title) [[ $# -ge 2 && -n "$2" ]] || { echo "--pr-title requires a title" >&2; exit 2; }; pr_title="$2"; shift 2 ;;
	-h | --help) usage; exit 0 ;;
	lint | arch | quick-test | test | parity | bench | transcripts | deny | gate) jobs+=("$1"); shift ;;
	*) echo "unknown argument: $1" >&2; echo "run '$0 --list' for job names, '$0 --help' for usage" >&2; exit 2 ;;
	esac
done
[[ ${#jobs[@]} -gt 0 ]] || jobs=("${ALL_JOBS[@]}")

# Only throttle when jobs are actually about to run: --list/--help/bad-arg
# exit above without ever touching priority or CARGO_BUILD_JOBS, so they stay
# fast and side-effect-free. Pass the original argv (before the parsing loop
# above shifted it away) so a Darwin/Linux re-exec replays the same invocation.
rpe_throttle ${orig_args[@]+"${orig_args[@]}"}

# Admission control: refuse to start a build when the disk is already too
# tight for one lane's worth of headroom (reserve + lane budget). See
# rpe_require_free_space() in scripts/ci/lib.sh for the measured thresholds
# and RPE_DISK_CHECK / RPE_DISK_RESERVE_GB / RPE_DISK_LANE_BUDGET_GB to
# override or disable. This is a local convenience gate, not a required CI
# check: it exits 3 (BLOCKED), same code as a missing prerequisite.
rpe_require_free_space "ci-local" "$((RPE_DISK_RESERVE_GB + RPE_DISK_LANE_BUDGET_GB))"

# Claim a share of the machine's CPU budget, coordinated with any other run in
# progress (see rpe_cpu_claim() in scripts/ci/lib.sh). The claim arms its own
# EXIT/INT/TERM cleanup, so a Ctrl-C'd run doesn't leave a phantom claim
# shrinking everyone else's slice until the TTL expires.
rpe_cpu_claim "ci-local"

run_job() {
	local job="$1" status script
	local -a args=()
	script="scripts/ci/jobs/$job.sh"
	case "$job" in
	arch | test) args+=(--base "$base_ref") ;;
	gate)
		args+=(--base "$base_ref")
		[[ -z "$pr_body_file" ]] || args+=(--pr-body-file "$pr_body_file")
		[[ -z "$pr_title" ]] || args+=(--pr-title "$pr_title")
		;;
	esac
	# ${args[@]+…}: macOS ships bash 3.2, where "${args[@]}" on an empty
	# array trips `set -u` (fixed only in bash 4.4). The +-expansion form
	# expands to nothing when the array is empty and is safe everywhere.
	bash "$script" ${args[@]+"${args[@]}"}
	status=$?
	case "$status" in
	0) return 0 ;;
	3) blockers+=("$job"); return 0 ;;
	2) exit 2 ;;
	*) failures+=("$job"); return 0 ;;
	esac
}

for job in "${jobs[@]}"; do
	# Re-divide at each job boundary: runs come and go over a full CI pass, so
	# a slice claimed at startup goes stale. This is coarse by design — within
	# a job we hold whatever we claimed, so the total can briefly exceed the
	# budget when another run starts mid-job. Fixing that exactly would need a
	# jobserver (and would still miss libtest's threads); see issue #441.
	rpe_cpu_claim "ci-local:$job"
	run_job "$job"
done

# Report — never fail on — broken hook wiring. This is the only automated
# caller of the checker: bootstrap runs it once on a fresh clone, but the
# pointer rots later, when the directory it names is torn down. It lives here
# rather than in scripts/ci/jobs/ because hosted CI shares those job scripts and
# has no hooks to verify.
"$repo_root/scripts/ci/check-hooks.sh" >/dev/null || true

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
[[ ${#failures[@]} -eq 0 ]] || exit 1
exit 3
