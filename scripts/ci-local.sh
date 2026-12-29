#!/usr/bin/env bash
#
# Run the GitHub Actions CI checks locally.
#
# Usage:
#   scripts/ci-local.sh [--fast] [--solo] [--coverage] [--keep-going] [--list]
#                       [--base REF] [--pr-body-file PATH] [--pr-title TITLE] [JOB ...]
#
#   (no args)     run the full CI parity jobs: gate arch lint deny test parity bench transcripts
#   --fast        run local-only checkpoint jobs: gate arch lint deny quick-test transcripts
#   --solo        raise per-run CPU cap (RPE_CPU_MAX_SLICE=8) for faster runs on an idle PC
#   --coverage    collect LLVM coverage + diff-cover (>= 80%) in the test job (off by default)
#   --keep-going  continue running remaining jobs after a job fails (fail-fast is the default)
#                 (before a push, "gate arch fmt" is enough while hosted CI is on)
#   --list        print all selectable job names and exit
#   --base REF    compare branch/ref for changed files and diff coverage [default: main]
#   JOB ...       run only the named jobs, in the given order
#
# Exit codes:
#   0 = all selected checks executed and passed
#   1 = at least one project check failed
#   2 = invalid CLI usage
#   3 = selected checks were blocked by missing prerequisites or metadata
set -uo pipefail

# On Windows, restart once so that the whole run shares one hidden console.
# Agent tools start Git Bash without any console. Every subprocess then makes a
# hidden one of its own, through a helper program that has 10 seconds to answer.
# On a busy machine some miss that, and Git Bash opens a visible, empty terminal
# window instead. The exec makes one console, which everything after it inherits.
case "${OSTYPE:-}" in
msys* | cygwin*)
	if [[ -z "${RPE_SHARED_CONSOLE:-}" ]]; then
		export RPE_SHARED_CONSOLE=1
		exec "$BASH" "$0" "$@"
	fi
	;;
esac

_rpe_script_src="${BASH_SOURCE[0]}"
_rpe_script_dir="${_rpe_script_src%/*}"
[[ "$_rpe_script_dir" == "$_rpe_script_src" ]] && _rpe_script_dir="."
repo_root="$(cd "$_rpe_script_dir/.." && pwd)"
cd "$repo_root"

source "$repo_root/scripts/ci/lib.sh"
orig_args=("$@")

ALL_JOBS=(gate arch fmt lint deny quick-test test parity bench transcripts)
FULL_JOBS=(gate arch lint deny test parity bench transcripts)
FAST_JOBS=(gate arch lint deny quick-test transcripts)
base_ref="$(default_base_ref)"
pr_body_file=""
pr_title=""
keep_going=0
jobs=()
failures=()
blockers=()
run_t0="$SECONDS"

usage() {
	sed -n '2,/^set /p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//; s/^#$//'
}

section() { printf '\n\033[1;34m=== %s ===\033[0m\n' "$1"; }

while [[ $# -gt 0 ]]; do
	case "$1" in
	--fast) jobs+=("${FAST_JOBS[@]}"); shift ;;
	--solo) export RPE_CPU_MAX_SLICE="${RPE_CPU_SOLO_SLICE:-8}"; shift ;;
	--coverage) export RPE_FORCE_COVERAGE=1; shift ;;
	--keep-going | --no-fail-fast) keep_going=1; shift ;;
	--list) printf '%s\n' "${ALL_JOBS[@]}"; exit 0 ;;
	--base) [[ $# -ge 2 && -n "$2" ]] || { echo "--base requires a ref" >&2; exit 2; }; base_ref="$2"; shift 2 ;;
	--pr-body-file) [[ $# -ge 2 && -n "$2" ]] || { echo "--pr-body-file requires a path" >&2; exit 2; }; pr_body_file="$2"; shift 2 ;;
	--pr-title) [[ $# -ge 2 && -n "$2" ]] || { echo "--pr-title requires a title" >&2; exit 2; }; pr_title="$2"; shift 2 ;;
	-h | --help) usage; exit 0 ;;
	fmt | lint | arch | quick-test | test | parity | bench | transcripts | deny | gate) jobs+=("$1"); shift ;;
	*) echo "unknown argument: $1" >&2; echo "run '$0 --list' for job names, '$0 --help' for usage" >&2; exit 2 ;;
	esac
done
[[ ${#jobs[@]} -gt 0 ]] || jobs=("${FULL_JOBS[@]}")

# Only throttle when jobs are actually about to run: --list/--help/bad-arg
# exit above without ever touching priority or CARGO_BUILD_JOBS, so they stay
# fast and side-effect-free. Pass the original argv (before the parsing loop
# above shifted it away) so a Darwin/Linux re-exec replays the same invocation.
#
# The gate, which the pre-push hook runs on every push, and fmt compile nothing.
# A run of only those skips this, the disk check and the CPU claim: on a busy
# machine the small programs those start took minutes.
builds=0
for job in "${jobs[@]}"; do
	case "$job" in gate | fmt) ;; *) builds=1 ;; esac
done
((builds == 0)) || rpe_throttle ${orig_args[@]+"${orig_args[@]}"}

# Collect per-job and per-step wall-clock durations across child job scripts.
# Created after rpe_throttle so a Darwin/Linux re-exec never leaks a temp file,
# and before rpe_cpu_claim so its EXIT trap chains onto our cleanup.
RPE_CI_TIMING_FILE="$(mktemp)"
export RPE_CI_TIMING_FILE
trap 'rm -f "$RPE_CI_TIMING_FILE"' EXIT

# Admission control: refuse to start a build when the disk is already too
# tight for one lane's worth of headroom (reserve + lane budget). See
# rpe_require_free_space() in scripts/ci/lib.sh for the measured thresholds
# and RPE_DISK_CHECK / RPE_DISK_RESERVE_GB / RPE_DISK_LANE_BUDGET_GB to
# override or disable. This is a local convenience gate, not a required CI
# check: it exits 3 (BLOCKED), same code as a missing prerequisite.
disk_check_path="$RPE_REPO_ROOT"
if [[ -n "${CARGO_TARGET_DIR:-}" && -d "${CARGO_TARGET_DIR}" ]]; then
	disk_check_path="$CARGO_TARGET_DIR"
fi
((builds == 0)) || rpe_require_free_space "ci-local" "$((RPE_DISK_RESERVE_GB + RPE_DISK_LANE_BUDGET_GB))" "$disk_check_path"

# Claim a share of the machine's CPU budget, coordinated with any other run in
# progress (see rpe_cpu_claim() in scripts/ci/lib.sh). The claim arms its own
# EXIT/INT/TERM cleanup, so a Ctrl-C'd run doesn't leave a phantom claim
# shrinking everyone else's slice until the TTL expires.
if ((builds)); then
	rpe_cpu_claim "ci-local"
	rpe_warn_toolchain_mismatch
fi

ensure_fixtures_once() {
	local job="$1"
	[[ "${RPE_FIXTURES_READY:-0}" != 1 ]] || return 0
	local t0="$SECONDS" status=0
	(fetch_fixtures "$job") || status=$?
	local dt=$((SECONDS - t0))
	if [[ $status -eq 0 ]]; then
		ci_record_timing job "fixtures" "fixtures" "$dt" "PASS"
		export RPE_FIXTURES_READY=1
		return 0
	fi
	if [[ $status -eq 3 ]]; then
		ci_record_timing job "fixtures" "fixtures" "$dt" "BLOCKED"
		return 3
	fi
	ci_record_timing job "fixtures" "fixtures" "$dt" "FAIL"
	return "$status"
}

run_job() {
	local job="$1" status script job_t0 job_steps_file
	local -a args=()
	script="scripts/ci/jobs/$job.sh"
	case "$job" in
	test | parity | bench)
		ensure_fixtures_once "$job"
		status=$?
		if [[ $status -eq 3 ]]; then
			blockers+=("$job")
			ci_record_timing job "$job" "$job" "0" "BLOCKED"
			return 0
		elif [[ $status -ne 0 ]]; then
			failures+=("$job")
			ci_record_timing job "$job" "$job" "0" "FAIL"
			return 0
		fi
		;;
	esac
	case "$job" in
	arch | test) args+=(--base "$base_ref") ;;
	gate)
		args+=(--base "$base_ref")
		[[ -z "$pr_body_file" ]] || args+=(--pr-body-file "$pr_body_file")
		[[ -z "$pr_title" ]] || args+=(--pr-title "$pr_title")
		;;
	esac
	# Buffer this job's steps so the summary prints the job header line right
	# above its nested steps.
	job_steps_file="$(mktemp)"
	job_t0="$SECONDS"
	# ${args[@]+…}: macOS ships bash 3.2, where "${args[@]}" on an empty
	# array trips `set -u` (fixed only in bash 4.4). The +-expansion form
	# expands to nothing when the array is empty and is safe everywhere.
	RPE_CI_TIMING_FILE="$job_steps_file" bash "$script" ${args[@]+"${args[@]}"}
	status=$?
	local job_dt=$((SECONDS - job_t0))
	local outcome="PASS"
	case "$status" in
	0)
		if [[ "$job" == "test" || "$job" == "quick-test" ]]; then
			export RPE_CLI_TRYCMD_DONE=1
		fi
		;;
	3) outcome="BLOCKED"; blockers+=("$job") ;;
	2) rm -f "$job_steps_file"; exit 2 ;;
	*) outcome="FAIL"; failures+=("$job") ;;
	esac
	ci_record_timing job "$job" "$job" "$job_dt" "$outcome"
	if [[ -s "$job_steps_file" ]]; then
		cat "$job_steps_file" >>"$RPE_CI_TIMING_FILE"
	fi
	rm -f "$job_steps_file"
	return 0
}

for job in "${jobs[@]}"; do
	# Re-divide at each job boundary: runs come and go over a full CI pass, so
	# a slice claimed at startup goes stale. This is coarse by design — within
	# a job we hold whatever we claimed, so the total can briefly exceed the
	# budget when another run starts mid-job. Fixing that exactly would need a
	# jobserver (and would still miss libtest's threads); see issue #441.
	((builds == 0)) || rpe_cpu_claim "ci-local:$job"
	run_job "$job"
	if [[ "$keep_going" == 0 && ${#failures[@]} -gt 0 ]]; then
		printf '\n\033[1;31m[ci-local] stopping early after %s failed (pass --keep-going to run remaining jobs)\033[0m\n' "$job" >&2
		break
	fi
done

# Report — never fail on — broken hook wiring. This is the only automated
# caller of the checker: bootstrap runs it once on a fresh clone, but the
# pointer rots later, when the directory it names is torn down. It lives here
# rather than in scripts/ci/jobs/ because hosted CI shares those job scripts and
# has no hooks to verify.
"$repo_root/scripts/ci/check-hooks.sh" >/dev/null || true

ci_print_timing_summary "$RPE_CI_TIMING_FILE" "$((SECONDS - run_t0))"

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
