#!/usr/bin/env bash
set -uo pipefail

# Minimal Windows bash shells (e.g. non-login Git Bash / busybox invocations)
# can omit /usr/bin from PATH, breaking external coreutils like `dirname`.
if ! command -v dirname >/dev/null 2>&1; then
	for _rpe_bin in /usr/bin /bin; do
		[[ -d "$_rpe_bin" ]] && PATH="$PATH:$_rpe_bin"
	done
	export PATH
fi

_rpe_lib_src="${BASH_SOURCE[0]}"
_rpe_lib_dir="${_rpe_lib_src%/*}"
[[ "$_rpe_lib_dir" == "$_rpe_lib_src" ]] && _rpe_lib_dir="."
RPE_CI_LIB_DIR="$(cd "$_rpe_lib_dir" && pwd)"
RPE_REPO_ROOT="$(cd "$RPE_CI_LIB_DIR/../.." && pwd)"
source "$RPE_REPO_ROOT/scripts/ci/tool-versions.env"
source "$RPE_REPO_ROOT/scripts/ci/python.sh"

export CARGO_TERM_COLOR=always
# Warnings are errors, but not through RUSTFLAGS: cargo keys every build on it,
# dependencies included, so a run after a plain `cargo clippy` or `cargo test`
# rebuilt everything. lint.sh passes -D warnings to clippy instead, which reaches
# only this workspace's crates. Hosted CI sets RUSTFLAGS in its workflow file.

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

	# Priority only. Parallelism is set by rpe_cpu_claim(), called right after
	# this from ci-local.sh: it derives a slice from the host's CPU count and
	# how many other runs are live, which a constant here cannot do. Setting
	# CARGO_BUILD_JOBS here would also be silently authoritative for the rest
	# of the run, since the claim deliberately does not override a value the
	# user exported in their own shell.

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
			# the cap above, so best-effort lower it too. Only our own priority
			# decides the exit code: finding no sccache is not a failure.
			if powershell -NoProfile -Command \
				"try { (Get-Process -Id $winpid -ErrorAction Stop).PriorityClass = 'BelowNormal' } catch { exit 1 }; Get-Process sccache -ErrorAction SilentlyContinue | ForEach-Object { \$_.PriorityClass = 'BelowNormal' }; exit 0" \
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

# --- Global CPU semaphore -----------------------------------------------
#
# rpe_throttle() above caps CARGO_BUILD_JOBS, which governs *compilation*
# only: `cargo test` then runs libtest at available_parallelism(), i.e. every
# logical CPU, regardless of that cap. Observed on a 20-thread machine: a lane
# pinned to `jobs = 6` ran a decode test harness with 25 threads. Capping
# RUST_TEST_THREADS too is the part that actually keeps cores free.
#
# The cap must also be *global*. Each run is its own process tree with no idea
# how many other lanes are building, so a per-run constant is wrong in both
# directions: N concurrent lanes take N x the constant, while a solo run on an
# idle machine is throttled for no reason. These functions coordinate through a
# claim directory shared by every worktree and clone on the machine.
#
# Sizing is derived from the host, never hardcoded: the budget is the machine's
# CPU count minus a reserve held back for the user's interactive work, so the
# same code behaves sensibly on a laptop and a workstation.
#
# Best-effort, like rpe_require_free_space(): anything undeterminable warns and
# falls through unthrottled rather than blocking a build. RPE_CPU_SEM=0 opts out.
RPE_CPU_USER_RESERVE="${RPE_CPU_USER_RESERVE:-4}"
RPE_CPU_MIN_SLICE="${RPE_CPU_MIN_SLICE:-2}"
# Ceiling for a run that is alone, independent of how idle the machine looks.
# Runs that overlap split it between them (down to RPE_CPU_MIN_SLICE each), so
# the total compile load stays near one lone run's instead of multiplying.
#
# The reserve alone is not enough. It bounds the total, so a lone run legitimately
# claims the entire budget — on a 20-thread box that is 16 cores of compilation
# and 16 test threads, which reads as a pegged machine even though 4 cores are
# held back and everything runs at BelowNormal. The reserve protects
# responsiveness; this protects visible headroom.
#
# The slice is a count of *processes*, not threads, and that distinction sets the
# default. Measured on the live workspace: each rustc carries ~7 threads of its
# own (a fixed internal pool — capping -Ccodegen-units was tried and changed
# nothing), and cargo runs `slice` of them at once, plus linkers. So the real
# load is at least 7x the slice:
#
#   slice 16 -> ~112 threads on 20 CPUs   (every core pegged; freezes)
#   slice  8 ->  ~56 threads              (high utilization, still heavy)
#
# Hence 4, chosen from timed runs of `gate arch lint parity` with no other build
# running (docs/parallel-lanes.md has the table). It halves a cold run compared
# with 2 and averages 25% CPU; 6 saves only 2 more minutes for more load. Two
# overlapping runs still get 2 each. Use --solo for a machine you are not using.
RPE_CPU_MAX_SLICE="${RPE_CPU_MAX_SLICE:-4}"
RPE_CPU_SEM_DIR="${RPE_CPU_SEM_DIR:-$HOME/.cache/rpe-cpu-sem}"
# Stale-claim age (seconds). A claim older than this whose PID is gone is
# reaped. Generous: a legitimate full run can exceed an hour.
RPE_CPU_CLAIM_TTL="${RPE_CPU_CLAIM_TTL:-14400}"

# rpe_cpu_count: print this machine's logical CPU count, or nothing if it
# can't be determined.
rpe_cpu_count() {
	local n=""
	if command -v nproc >/dev/null 2>&1; then
		n="$(nproc 2>/dev/null)"
	elif [[ -n "${NUMBER_OF_PROCESSORS:-}" ]]; then
		n="$NUMBER_OF_PROCESSORS"
	elif command -v sysctl >/dev/null 2>&1; then
		n="$(sysctl -n hw.logicalcpu 2>/dev/null)"
	fi
	[[ "$n" =~ ^[0-9]+$ ]] || return 1
	printf '%s' "$n"
}

# rpe_cpu_budget: print the number of CPUs claimable by builds — the host's
# count minus the user's reserve, floored at RPE_CPU_MIN_SLICE so a small
# machine still gets a usable (if unpolite) budget rather than zero.
rpe_cpu_budget() {
	local total
	total="$(rpe_cpu_count)" || return 1
	local budget=$((total - RPE_CPU_USER_RESERVE))
	((budget >= RPE_CPU_MIN_SLICE)) || budget="$RPE_CPU_MIN_SLICE"
	printf '%s' "$budget"
}

# RPE_SELF_PID: this shell's own PID, used for claim ownership and locking.
#
# Deliberately not `$$`: in a subshell bash keeps `$$` as the *parent's* PID, so
# two concurrent `( … )` claimers under one shell would write the same claim
# file and overwrite each other — undercounting the herd and handing both an
# oversized slice. BASHPID is per-subshell and is what we want.
#
# It must be a plain expansion, never a function returning it: `$(rpe_self_pid)`
# forks a command-substitution subshell, and BASHPID would be *that* fork's PID
# — a fresh, already-dead value on every call. Claim and release would then use
# different filenames and every claim would leak.
#
# BASHPID arrived in bash 4; macOS still ships bash 3.2, where it is unset, so
# fall back to `$$`. That is correct for the one-shell-per-run case this is
# actually used in, and only degrades for concurrent subshells of one shell.
#
# Assigned at source time, so a subshell that re-sources the library picks up
# its own PID while one that merely inherits the variable keeps the parent's —
# which is what the RPE_CPU_SLICE_OWNER check wants.
RPE_SELF_PID="${BASHPID:-$$}"

# rpe_pid_alive PID: true if a process with PID currently exists.
#
# PIDs here are always MSYS-space `$$` values, not Windows PIDs. Under Git Bash
# those are different numbers for the same process (`ps` reports both: PID and
# WINPID), and `tasklist` — which only knows the Windows side — cannot see an
# MSYS bash process at all. Verified: `tasklist /FI "PID eq <winpid>"` returns
# nothing for a live Git Bash. Using it as the oracle made every live claim
# look dead, so the reaper deleted them all and every run took the full budget.
#
# `ps -p` is the correct oracle on MSYS and works in the same PID space as `$$`.
# Keeping one PID space everywhere also means a claim file written on any
# platform is interpretable by any other reader of the same semaphore dir.
rpe_pid_alive() {
	local pid="$1"
	[[ "$pid" =~ ^[0-9]+$ ]] || return 1
	case "$(uname -s)" in
	MINGW* | MSYS* | CYGWIN*)
		# `ps -p` exits non-zero and prints only a header when PID is gone.
		ps -p "$pid" 2>/dev/null | awk -v p="$pid" 'NR>1 && $1==p {f=1} END{exit !f}'
		;;
	*)
		kill -0 "$pid" 2>/dev/null
		;;
	esac
}

# rpe_file_mtime PATH: print mtime as a unix timestamp, or nothing.
rpe_file_mtime() {
	local f="$1"
	if stat -c %Y "$f" >/dev/null 2>&1; then
		stat -c %Y "$f" 2>/dev/null
	elif stat -f %m "$f" >/dev/null 2>&1; then
		stat -f %m "$f" 2>/dev/null
	else
		return 1
	fi
}

# rpe_cpu_sem_lock / rpe_cpu_sem_unlock: mutual exclusion over the claim dir.
# `mkdir` is atomic on every filesystem we target and, unlike flock(1), is
# actually present in this repo's Git Bash — verified: Git for Windows ships
# no flock. Spins briefly, then breaks a lock whose owner is dead or ancient,
# so one killed run can't wedge every future one. The wait is measured in time,
# not attempts: on an overloaded machine starting `ps` or `sleep` can take
# seconds, and 50 attempts meant as 5 seconds once lasted over 5 minutes.
RPE_CPU_LOCK_WAIT="${RPE_CPU_LOCK_WAIT:-10}"
rpe_cpu_sem_lock() {
	local lock="$RPE_CPU_SEM_DIR/lock.d" deadline=$((SECONDS + RPE_CPU_LOCK_WAIT))
	while ((SECONDS < deadline)); do
		if mkdir "$lock" 2>/dev/null; then
			printf '%s' "$RPE_SELF_PID" >"$lock/owner" 2>/dev/null
			return 0
		fi
		local owner=""
		[[ ! -f "$lock/owner" ]] || owner="$(cat "$lock/owner" 2>/dev/null)"
		if [[ -n "$owner" ]] && ! rpe_pid_alive "$owner"; then
			rm -rf "$lock" 2>/dev/null
			continue
		fi
		sleep 0.1
	done
	# Held all that time by a live owner, or an owner we can't identify:
	# break it rather than stall the build. Worst case is a racy claim count,
	# which self-corrects on the next re-read.
	rm -rf "$lock" 2>/dev/null
	mkdir "$lock" 2>/dev/null || return 1
	printf '%s' "$RPE_SELF_PID" >"$lock/owner" 2>/dev/null
	return 0
}

# Release the lock only if we still own it. The breaker above means another
# run may have taken the lock from us while we held it; removing it blindly
# would delete *their* lock and let a third run in alongside them. An owner file
# we cannot read is treated as not-ours, which only risks leaving a lock the
# breaker will clear.
rpe_cpu_sem_unlock() {
	local lock="$RPE_CPU_SEM_DIR/lock.d" owner=""
	[[ ! -f "$lock/owner" ]] || owner="$(cat "$lock/owner" 2>/dev/null)"
	[[ "$owner" == "$RPE_SELF_PID" ]] || return 0
	rm -rf "$lock" 2>/dev/null
	return 0
}

# rpe_cpu_reap: drop claim files whose owning process is gone, or that are
# older than the TTL. Caller must hold the lock.
rpe_cpu_reap() {
	local claims="$RPE_CPU_SEM_DIR/claims" f pid now mtime
	[[ -d "$claims" ]] || return 0
	now="$(date +%s 2>/dev/null)" || return 0
	for f in "$claims"/*; do
		[[ -f "$f" ]] || continue
		pid="$(basename "$f")"
		pid="${pid%%.*}"
		if ! rpe_pid_alive "$pid"; then
			rm -f "$f" 2>/dev/null
			continue
		fi
		# A live PID can still be a recycled one on a long-running machine;
		# the TTL bounds how long a mis-attributed claim can linger.
		mtime="$(rpe_file_mtime "$f")" || continue
		[[ -n "$mtime" ]] || continue
		((now - mtime < RPE_CPU_CLAIM_TTL)) || rm -f "$f" 2>/dev/null
	done
}

# rpe_cpu_claim [TAG]: claim a fair slice of the global CPU budget and export
# it as CARGO_BUILD_JOBS and RUST_TEST_THREADS. Idempotent — call it again at
# each job boundary to re-divide as other runs come and go.
#
# Slice = max(MIN_SLICE, min(budget, MAX_SLICE) / (live claims including ours)).
# The ceiling is divided along with the budget: dividing only the budget would
# let two runs take the full ceiling each, and it is the total that saturates the
# machine. On saturation
# we proceed at the floor rather than queueing: a blocked agent run is worse
# than bounded overshoot, and waiting invites deadlock when a run dies holding
# a claim.
rpe_cpu_claim() {
	local tag="${1:-ci-local}"
	# Opting out mid-run must also give back anything already claimed. Returning
	# without releasing would strand a claim whose PID is still alive, so the
	# reaper leaves it and every other run divides against a phantom until the
	# TTL (hours) expires.
	if [[ "${RPE_CPU_SEM:-1}" == 0 ]]; then
		rpe_cpu_release
		return 0
	fi
	local self="$RPE_SELF_PID"

	# An explicit CARGO_BUILD_JOBS from the user's own shell is a deliberate
	# override and outranks us, matching cargo's own precedence (env beats
	# config.toml). RPE_CPU_SLICE_OWNER records which process exported the
	# accompanying slice: on a re-claim in that same process the value is ours
	# to re-divide, while a value inherited from a parent (or set by the user)
	# is left alone. Comparing the number alone would be ambiguous — a user
	# could export exactly the value we would have picked.
	if [[ -n "${CARGO_BUILD_JOBS:-}" && "${RPE_CPU_SLICE_OWNER:-}" != "$self" ]]; then
		ci_warn_tag cpu "CARGO_BUILD_JOBS=$CARGO_BUILD_JOBS set in the environment; leaving CPU budget to you"
		return 0
	fi

	local budget
	if ! budget="$(rpe_cpu_budget)"; then
		ci_warn "could not determine CPU count; skipping CPU semaphore"
		return 0
	fi

	if ! mkdir -p "$RPE_CPU_SEM_DIR/claims" 2>/dev/null; then
		ci_warn "could not create claim dir '$RPE_CPU_SEM_DIR'; skipping CPU semaphore"
		return 0
	fi

	if ! rpe_cpu_sem_lock; then
		ci_warn "could not acquire CPU semaphore lock; skipping CPU semaphore"
		return 0
	fi

	rpe_cpu_reap

	local claims="$RPE_CPU_SEM_DIR/claims"
	local mine="$claims/$self.claim"

	# Publish a provisional claim *before* sizing, then count. Registering first
	# means that of two claimers racing the lock, whichever takes it second is
	# guaranteed to see the other — closing the window where both size against
	# an empty dir.
	#
	# This does not fix a burst of runs launched together, and cannot: a run
	# that is genuinely first *is* alone, so it correctly takes the whole
	# budget and only learns otherwise when the others arrive. Measured with 8
	# concurrent claimers on a 16-CPU budget, arrivals staggered by process
	# startup, slices were 16/8/5/5/... — each correct when taken. The
	# per-job re-claim in ci-local.sh is what converges them (to ~5 each on the
	# next boundary); this ordering only removes the lock-level race.
	printf 'pid=%s slice=? tag=%s started=%s\n' \
		"$self" "$tag" "$(date +%s 2>/dev/null)" >"$mine" 2>/dev/null

	local others=0 f
	for f in "$claims"/*; do
		[[ -f "$f" ]] || continue
		[[ "$f" != "$mine" ]] || continue
		others=$((others + 1))
	done

	local slice="$budget"
	# Ceiling before floor: MIN_SLICE must win outright under saturation, so a
	# MAX below MIN cannot starve a run below the floor.
	((slice <= RPE_CPU_MAX_SLICE)) || slice="$RPE_CPU_MAX_SLICE"
	slice=$((slice / (others + 1)))
	((slice >= RPE_CPU_MIN_SLICE)) || slice="$RPE_CPU_MIN_SLICE"

	printf 'pid=%s slice=%s tag=%s started=%s\n' \
		"$self" "$slice" "$tag" "$(date +%s 2>/dev/null)" >"$mine" 2>/dev/null

	rpe_cpu_sem_unlock

	# Self-arm cleanup so a caller cannot leak a claim by forgetting to release.
	# A leaked claim is not harmless: it shrinks every other run's slice until
	# the TTL expires.
	#
	# Chain onto any existing EXIT trap rather than skipping when one is present.
	# Subshells *inherit* the parent's EXIT trap, so "a trap exists" does not
	# mean "this caller handles our claim" — a script with an unrelated cleanup
	# trap (a temp-dir reaper, say) would silently never release. Preserving the
	# previous handler also means we never clobber a caller's own cleanup.
	if [[ "${RPE_CPU_TRAP_ARMED:-}" != "$self" ]]; then
		# Preserve any handler already installed (a caller's temp-dir cleanup,
		# typically) by wrapping it in a function we call after releasing.
		#
		# The handler text must be recovered with `eval` on the *whole* line
		# `trap -p` prints, which is quoted exactly so it can be re-executed.
		# Splicing the body into a new string instead — `trap "release; $body"`
		# or `fn() { $body; }` — breaks on the common `trap 'rm -rf "$tmp"'
		# shape, where the surviving quotes make the body parse as a command
		# *name*. Here the re-`trap` runs inside a redefinition of
		# rpe_cpu_release, so the old handler lands in a function body intact.
		# Each signal is captured separately: a caller may have a different
		# handler per signal, and writing one combined trap across all four
		# would silently discard the others.
		local sig prev
		for sig in EXIT HUP INT TERM; do
			eval "rpe_cpu_prev_trap_$sig() { :; }"
			prev="$(trap -p "$sig")"
			if [[ -n "$prev" ]]; then
				# Temporarily shadow `trap` so re-running the printed line
				# captures the handler instead of reinstalling it. "$2" is the
				# body from `trap -- '<body>' <SIG>`.
				trap() { eval "rpe_cpu_prev_trap_${sig}() { $2; }"; }
				eval "$prev" 2>/dev/null
				unset -f trap
			fi
		done

		# EXIT runs on every termination path, so it only cleans up.
		trap 'rpe_cpu_release; rpe_cpu_prev_trap_EXIT' EXIT

		# Signals must *terminate*. Before this, the handler released the claim
		# and returned, so ci-local.sh's `for job in ...` loop carried on into
		# every remaining job after a Ctrl-C — and did so having already given
		# up its claim, so other runs sized their slices as if it were gone.
		# Restore the default disposition and re-raise, which reports the
		# conventional 128+signo status and cannot be silently swallowed.
		for sig in HUP INT TERM; do
			# shellcheck disable=SC2064 # bake $sig in now, not at trap time
			trap "rpe_cpu_release; rpe_cpu_prev_trap_$sig; trap - $sig; kill -$sig \$\$" "$sig"
		done

		RPE_CPU_TRAP_ARMED="$self"
	fi

	export CARGO_BUILD_JOBS="$slice"
	# libtest reads this; without it `cargo test` runs at available_parallelism()
	# — every core — no matter what CARGO_BUILD_JOBS says. This is the export
	# that actually keeps cores free during the test phase.
	export RUST_TEST_THREADS="$slice"

	# rayon's global pool, which neither of the above reaches.
	#
	# RUST_TEST_THREADS caps how many *tests* run concurrently; it says nothing
	# about threads a single test spawns. rpe-core uses rayon in denoise,
	# geometry and render, and rayon sizes its global pool from
	# available_parallelism() — every core. Measured with a slice of 2: the
	# `decode_formats` harness alone drew 1781 % CPU, roughly 17.8 of 20 cores,
	# from one test process. This is the export that bounds it.
	export RAYON_NUM_THREADS="$slice"
	# Exported so a re-claim in this process can tell our own value apart from a
	# user-set override. Children inherit a PID that no longer matches theirs,
	# so they correctly treat the inherited slice as authoritative and leave it.
	export RPE_CPU_SLICE="$slice"
	export RPE_CPU_SLICE_OWNER="$self"

	# Announce only when the allocation changes. rpe_cpu_claim runs once at
	# startup and again at every job boundary, so an unconditional message
	# would repeat the same line a dozen times in one run.
	if [[ "${RPE_CPU_ANNOUNCED:-}" != "$slice:$others" ]]; then
		if ((others > 0)); then
			ci_warn_tag cpu "sharing with $others other run(s): claimed $slice of $budget CPUs (reserving ${RPE_CPU_USER_RESERVE} for you)"
		elif ((slice < budget)); then
			# Say why the slice is under budget, or "8 of 16" reads as a bug.
			ci_warn_tag cpu "claimed $slice of $budget CPUs (per-run cap RPE_CPU_MAX_SLICE=$RPE_CPU_MAX_SLICE; raise it for a faster solo run)"
		else
			ci_warn_tag cpu "claimed $slice of $budget CPUs (reserving ${RPE_CPU_USER_RESERVE} for you)"
		fi
		RPE_CPU_ANNOUNCED="$slice:$others"
	fi
}

# rpe_cpu_release: drop this process's claim. Safe to call when none is held.
rpe_cpu_release() {
	[[ -n "${RPE_CPU_SEM_DIR:-}" ]] || return 0
	rm -f "$RPE_CPU_SEM_DIR/claims/$RPE_SELF_PID.claim" 2>/dev/null
	return 0
}

# rpe_built_toolchain TARGET_DIR: print the toolchain cargo last used in
# TARGET_DIR, in rustup's own form (1.96.1-x86_64-pc-windows-gnu), or nothing.
# Cargo caches `rustc -vV` there, as a JSON string with literal \n escapes.
rpe_built_toolchain() {
	sed -n 's/.*\\nhost: \([A-Za-z0-9_-]*\)\\nrelease: \([A-Za-z0-9.-]*\)\\n.*/\2-\1/p' \
		"$1/.rustc_info.json" 2>/dev/null
}

# rpe_warn_toolchain_mismatch: say so when this run's Rust toolchain is not the
# one that built the existing target dir. Cargo reuses nothing across
# toolchains, so the run silently becomes a full rebuild. On Windows the same
# version comes as both -gnu and -gnullvm, and which one a shell picks depends
# on its environment. Only a warning: the rebuild is slow, not wrong.
rpe_warn_toolchain_mismatch() {
	local target_dir="${CARGO_TARGET_DIR:-}" built current hint=""
	if [[ -z "$target_dir" ]]; then
		target_dir="$(cargo metadata --no-deps --offline --format-version 1 2>/dev/null |
			sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
		target_dir="${target_dir//\\\\//}" # JSON-escaped Windows separators
		target_dir="${target_dir:-$RPE_REPO_ROOT/target}"
	fi
	built="$(rpe_built_toolchain "$target_dir")"
	[[ -n "$built" ]] || return 0
	current="$(rustc -vV 2>/dev/null | awk '/^host: /{h=$2} /^release: /{r=$2} END{if (h && r) print r "-" h}')"
	[[ -n "$current" && "$current" != "$built" ]] || return 0
	# Same version, other host: the earlier toolchain is still the pinned one, so
	# switching back is safe. After a version bump the rebuild is the point.
	if [[ "${built%%-*}" == "${current%%-*}" ]]; then
		hint=" To reuse it, stop and rerun with RUSTUP_TOOLCHAIN=$built."
	fi
	ci_warn_tag toolchain "$target_dir was last built with $built, but this run uses $current, so everything will be rebuilt.$hint"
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

# Format an integer duration in seconds as `Xs`, `Xm YYs`, or `Xh YYm ZZs`.
ci_format_duration() {
	local secs="${1:-0}"
	if ((secs >= 3600)); then
		printf '%dh %02dm %02ds' $((secs / 3600)) $(((secs % 3600) / 60)) $((secs % 60))
	elif ((secs >= 60)); then
		printf '%dm %02ds' $((secs / 60)) $((secs % 60))
	else
		printf '%ds' "$secs"
	fi
}

# Append a tab-separated timing record when ci-local.sh is collecting timings.
# Format: <kind>\t<job>\t<label>\t<seconds>\t<status>
ci_record_timing() {
	[[ -n "${RPE_CI_TIMING_FILE:-}" ]] || return 0
	printf '%s\t%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "$4" "$5" >>"$RPE_CI_TIMING_FILE"
}

# Run a single named step inside a job, record its wall-clock seconds, and fail
# (or block, on exit 3) if it does not succeed.
ci_step() {
	local job="$1" label="$2"
	shift 2
	local t0="$SECONDS" status=0
	"$@" || status=$?
	local dt=$((SECONDS - t0))
	local outcome="PASS"
	if [[ $status -eq 3 ]]; then
		outcome="BLOCKED"
	elif [[ $status -ne 0 ]]; then
		outcome="FAIL"
	fi
	ci_record_timing step "$job" "$label" "$dt" "$outcome"
	if [[ $status -ne 0 ]]; then
		if [[ $status -eq 3 ]]; then
			exit 3
		fi
		ci_fail "$job" "$label ($*)"
	fi
}

# Print the collected job + step timing table at the end of ci-local.sh.
ci_print_timing_summary() {
	local file="$1" total_secs="$2"
	[[ -f "$file" && -s "$file" ]] || return 0
	printf '\n\033[1;34m=== timing summary ===\033[0m\n'
	printf '%-48s %10s  %s\n' "Job / Step" "Time" "Status"
	printf '%-48s %10s  %s\n' "------------------------------------------------" "----------" "-------"
	local kind job label secs status display
	while IFS=$'\t' read -r kind job label secs status; do
		[[ -n "$kind" ]] || continue
		if [[ "$kind" == "job" ]]; then
			display="$job"
		else
			display="  $label"
		fi
		printf '%-48s %10s  %s\n' "$display" "$(ci_format_duration "$secs")" "$status"
	done <"$file"
	printf '%-48s %10s  %s\n' "------------------------------------------------" "----------" "-------"
	printf '%-48s %10s\n' "Total" "$(ci_format_duration "$total_secs")"
}

# Return 0 if any workspace library source file contains a doc-test candidate
# (fenced code block or #[doc = ...]). Lets test.sh avoid compiling a separate
# uninstrumented copy of the workspace when 0 doc tests exist, while running
# `cargo test --workspace --doc` automatically as soon as any doc test is added
# (or when RPE_FORCE_DOCTESTS=1).
ci_has_doctests() {
	[[ "${RPE_FORCE_DOCTESTS:-0}" == 1 ]] && return 0
	grep -rnE '^[[:space:]]*(///|//!).*```|^[[:space:]]*#\[doc[[:space:]]*=' \
		"$RPE_REPO_ROOT"/crates/*/src >/dev/null 2>&1
}

# Return 0 if the diff against $1 (committed, staged, unstaged, or untracked)
# touches any covered crate's Rust sources or the coverage harness itself.
# Matches test.sh's `--ignore-filename-regex 'crates[/\\]rpe-(cli|gui)[/\\]'`:
# all crates under crates/ except rpe-cli and rpe-gui are covered. Fails safe
# (returns 0) if git cannot inspect the diff.
ci_diff_needs_coverage() {
	local base="$1"
	local changed untracked path
	changed="$(git diff --name-only --no-renames "$base" 2>/dev/null)" || return 0
	untracked="$(git ls-files --others --exclude-standard 2>/dev/null)" || return 0
	while IFS= read -r path; do
		path="${path%$'\r'}"
		[[ -n "$path" ]] || continue
		case "$path" in
		crates/rpe-cli/* | crates/rpe-gui/*)
			;;
		crates/*.rs)
			return 0
			;;
		scripts/ci/jobs/test.sh | scripts/ci/run_cov_tests.py | scripts/ci/tool-versions.env | rust-toolchain.toml)
			return 0
			;;
		esac
	done <<EOF
$changed
$untracked
EOF
	return 1
}

# Verify the pinned SCUNet denoise model files in $1 against the hashes in
# crates/rpe-ai/src/denoise.rs without compiling/running the Rust installer
# example when the model is already cached and intact.
ci_verify_denoise_model() {
	local dir="$1"
	local src="$RPE_REPO_ROOT/crates/rpe-ai/src/denoise.rs"
	[[ -d "$dir" && -f "$src" ]] || return 1
	local files=() expected=()
	local cur_name="" line val
	while IFS= read -r line; do
		case "$line" in
		*'name: "'*'"'*)
			val="${line#*name: \"}"
			cur_name="${val%%\"*}"
			;;
		*'sha256: "'*'"'*)
			if [[ -n "$cur_name" ]]; then
				val="${line#*sha256: \"}"
				val="${val%%\"*}"
				files+=("$dir/$cur_name")
				expected+=("$val")
				cur_name=""
			fi
			;;
		esac
	done <"$src"
	[[ ${#files[@]} -ge 2 ]] || return 1
	local f
	for f in "${files[@]}"; do
		[[ -f "$f" ]] || return 1
	done
	local out
	if command -v sha256sum >/dev/null 2>&1; then
		out="$(sha256sum "${files[@]}" 2>/dev/null)" || return 1
	elif command -v shasum >/dev/null 2>&1; then
		out="$(shasum -a 256 "${files[@]}" 2>/dev/null)" || return 1
	else
		return 1
	fi
	local i=0 actual_hash _rest
	while read -r actual_hash _rest; do
		actual_hash="${actual_hash#\\}"
		[[ "$actual_hash" == "${expected[$i]}" ]] || return 1
		i=$((i + 1))
	done <<EOF
$out
EOF
	[[ $i -eq ${#expected[@]} ]]
}

# Start a set of independent shell test scripts in parallel in the background.
# Stores state under $RPE_BG_SHELL_DIR so ci_wait_shell_tests can collect
# deterministic output, timings, and exit status later in the same job.
#
# POSIX shells set SIGINT to SIG_IGN for non-interactive background jobs (`&`),
# which breaks scripts that test SIGINT traps (such as test_cpu_semaphore.sh).
# When a Python interpreter is available we reset SIGINT back to SIG_DFL inside
# the background launcher; otherwise any script that needs SIGINT runs after
# the background batch in the foreground.
ci_start_shell_tests() {
	local job="$1"
	shift
	RPE_BG_SHELL_JOB="$job"
	RPE_BG_SHELL_DIR="$(mktemp -d)"
	RPE_BG_SHELL_SCRIPTS=()
	RPE_BG_SHELL_PIDS=()
	RPE_FG_SHELL_SCRIPTS=()
	local py_bin="${PY:-}"
	if [[ -z "$py_bin" ]]; then
		py_bin="$(resolve_python 3 8 2>/dev/null || true)"
	fi
	local i=0 script
	for script in "$@"; do
		if [[ "$(basename "$script")" == "test_cpu_semaphore.sh" && -z "$py_bin" ]]; then
			RPE_FG_SHELL_SCRIPTS+=("$script")
			continue
		fi
		RPE_BG_SHELL_SCRIPTS+=("$script")
		(
			local t0="$SECONDS" rc=0
			if [[ "$(basename "$script")" == "test_cpu_semaphore.sh" ]]; then
				"$py_bin" -c 'import signal, subprocess, sys; signal.signal(signal.SIGINT, signal.SIG_DFL); raise SystemExit(subprocess.call(sys.argv[1:]))' \
					bash "$script" >"$RPE_BG_SHELL_DIR/$i.out" 2>&1 || rc=$?
			else
				bash "$script" >"$RPE_BG_SHELL_DIR/$i.out" 2>&1 || rc=$?
			fi
			printf '%s\t%s\n' "$((SECONDS - t0))" "$rc" >"$RPE_BG_SHELL_DIR/$i.meta"
			exit "$rc"
		) &
		RPE_BG_SHELL_PIDS+=("$!")
		i=$((i + 1))
	done
}

ci_cleanup_shell_tests() {
	local pid
	for pid in ${RPE_BG_SHELL_PIDS[@]+"${RPE_BG_SHELL_PIDS[@]}"}; do
		kill "$pid" 2>/dev/null || true
	done
	if [[ -n "${RPE_BG_SHELL_DIR:-}" && -d "$RPE_BG_SHELL_DIR" ]]; then
		rm -rf "$RPE_BG_SHELL_DIR"
	fi
}

ci_wait_shell_tests() {
	local failed=() i=0 script pid dt rc outcome
	for script in ${RPE_FG_SHELL_SCRIPTS[@]+"${RPE_FG_SHELL_SCRIPTS[@]}"}; do
		local t0="$SECONDS"
		rc=0
		bash "$script" || rc=$?
		dt=$((SECONDS - t0))
		outcome="PASS"
		if [[ "$rc" -ne 0 ]]; then
			outcome="FAIL"
			failed+=("$script")
		fi
		ci_record_timing step "$RPE_BG_SHELL_JOB" "shell: $(basename "$script")" "$dt" "$outcome"
	done
	for script in ${RPE_BG_SHELL_SCRIPTS[@]+"${RPE_BG_SHELL_SCRIPTS[@]}"}; do
		pid="${RPE_BG_SHELL_PIDS[$i]}"
		wait "$pid" || true
		dt=0
		rc=1
		if [[ -f "$RPE_BG_SHELL_DIR/$i.meta" ]]; then
			IFS=$'\t' read -r dt rc <"$RPE_BG_SHELL_DIR/$i.meta"
		fi
		if [[ -s "$RPE_BG_SHELL_DIR/$i.out" ]]; then
			cat "$RPE_BG_SHELL_DIR/$i.out"
		fi
		outcome="PASS"
		if [[ "$rc" -ne 0 ]]; then
			outcome="FAIL"
			failed+=("$script")
		fi
		ci_record_timing step "$RPE_BG_SHELL_JOB" "shell: $(basename "$script") (parallel)" "$dt" "$outcome"
		i=$((i + 1))
	done
	rm -rf "$RPE_BG_SHELL_DIR"
	RPE_BG_SHELL_DIR=""
	RPE_BG_SHELL_PIDS=()
	RPE_FG_SHELL_SCRIPTS=()
	if [[ ${#failed[@]} -gt 0 ]]; then
		ci_fail "$RPE_BG_SHELL_JOB" "shell tests failed: ${failed[*]}"
	fi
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
	# Every job that fetches fixtures also requires them, so a file that cannot
	# be fetched must fail here and not after a long release build.
	RPE_REQUIRE_SAMPLES=1 GITHUB_REPOSITORY="${GITHUB_REPOSITORY:-asheptunov/spiteroom}" \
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
