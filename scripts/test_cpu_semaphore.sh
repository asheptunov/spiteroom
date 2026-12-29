#!/usr/bin/env bash
# Hermetic tests for the global CPU semaphore in scripts/ci/lib.sh.
#
# Every test points RPE_CPU_SEM_DIR at a throwaway directory, so a run here
# never touches the real semaphore under ~/.cache and never perturbs a build
# happening on the same machine.
set -uo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
lib="$repo_root/scripts/ci/lib.sh"
tmp="$(mktemp -d "${RPE_TEST_TMPDIR:-/tmp}/rpe-cpusem-tests.XXXXXX")" || exit 1
failures=0
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

fail() { printf 'FAIL: %s\n' "$*" >&2; failures=$((failures + 1)); }
expect_eq() { [[ "$2" == "$3" ]] || fail "$1: expected '$3', got '$2'"; }
expect_contains() { case "$2" in *"$3"*) ;; *) fail "$1: missing '$3' in '$2'" ;; esac; }

# Run a snippet in a subshell with the library sourced and a fresh claim dir.
# Keeps each case independent: no claim, env var, or exported slice leaks.
in_sem() {
	local semdir="$1" snippet="$2"
	(
		export RPE_CPU_SEM_DIR="$semdir"
		unset CARGO_BUILD_JOBS RUST_TEST_THREADS RPE_CPU_SLICE RPE_CPU_SLICE_OWNER
		# shellcheck disable=SC1090
		source "$lib" 2>/dev/null
		eval "$snippet"
	)
}

# --- priority on Windows --------------------------------------------------
# Windows can leave low-priority programs waiting for full efficiency cores
# while fast ones are idle, so a run there must keep its normal priority. The
# stubs make this check the Windows branch on every platform.
got="$(in_sem "$tmp/prio" 'unset CI RPE_CI_THROTTLED; RPE_CI_THROTTLE=1
	uname() { echo MINGW64_NT-10.0; }
	powershell() { echo "$*" >"$tmp/priority-change"; }
	rpe_throttle 2>&1')"
expect_eq "windows: throttle is silent" "$got" ""
[[ ! -e "$tmp/priority-change" ]] || fail "windows: run lowered its priority: $(cat "$tmp/priority-change")"

# --- budget derivation ---------------------------------------------------
# The budget must come from the host's CPU count, never a constant, so the
# same code is sensible on a 4-core laptop and a 64-core workstation.

got="$(in_sem "$tmp/b1" 'RPE_CPU_USER_RESERVE=4 RPE_CPU_MIN_SLICE=2; nproc() { echo 20; }; rpe_cpu_budget')"
expect_eq "budget: 20 cpus minus reserve 4" "$got" "16"

got="$(in_sem "$tmp/b2" 'RPE_CPU_USER_RESERVE=4 RPE_CPU_MIN_SLICE=2; nproc() { echo 8; }; rpe_cpu_budget')"
expect_eq "budget: scales to a smaller host" "$got" "4"

# A tiny machine must not end up with a zero or negative budget.
got="$(in_sem "$tmp/b3" 'RPE_CPU_USER_RESERVE=4 RPE_CPU_MIN_SLICE=2; nproc() { echo 2; }; rpe_cpu_budget')"
expect_eq "budget: floored at MIN_SLICE when reserve exceeds cpus" "$got" "2"

# --- liveness oracle -----------------------------------------------------
# The reaper is built on this. If it reports live processes as dead, every
# claim is reaped and every run takes the whole budget — the failure that
# `tasklist` (wrong PID space under MSYS) originally caused.

in_sem "$tmp/l1" 'rpe_pid_alive "$RPE_SELF_PID"' || fail "pid_alive: own pid reported dead"
in_sem "$tmp/l2" '! rpe_pid_alive 999999' || fail "pid_alive: bogus pid reported alive"
in_sem "$tmp/l3" '! rpe_pid_alive ""' || fail "pid_alive: empty pid accepted"
in_sem "$tmp/l4" '! rpe_pid_alive abc' || fail "pid_alive: non-numeric pid accepted"

sleep 30 &
live_pid=$!
in_sem "$tmp/l5" "rpe_pid_alive $live_pid" || fail "pid_alive: live child reported dead"
kill "$live_pid" 2>/dev/null
wait "$live_pid" 2>/dev/null
in_sem "$tmp/l6" "! rpe_pid_alive $live_pid" || fail "pid_alive: reaped child reported alive"

# --- slice division ------------------------------------------------------

semdir="$tmp/s1"
mkdir -p "$semdir/claims"
got="$(in_sem "$semdir" 'nproc() { echo 20; }; RPE_CPU_USER_RESERVE=4 RPE_CPU_MIN_SLICE=2 RPE_CPU_MAX_SLICE=99; rpe_cpu_claim solo >/dev/null 2>&1; echo "$CARGO_BUILD_JOBS"')"
expect_eq "slice: solo run takes the whole budget when uncapped" "$got" "16"

# RUST_TEST_THREADS is the export that actually bounds the test phase;
# CARGO_BUILD_JOBS alone leaves libtest at available_parallelism().
got="$(in_sem "$semdir" 'nproc() { echo 20; }; RPE_CPU_USER_RESERVE=4 RPE_CPU_MIN_SLICE=2 RPE_CPU_MAX_SLICE=99; rpe_cpu_claim solo >/dev/null 2>&1; echo "$RUST_TEST_THREADS"')"
expect_eq "slice: caps test threads too, not just build jobs" "$got" "16"

# rayon's global pool is a third, independent dimension: RUST_TEST_THREADS caps
# how many tests run at once, not threads spawned inside one. rpe-core uses
# rayon in denoise/geometry/render with no pool config, so it would otherwise
# size itself from available_parallelism() -- one test measured at 1781% CPU.
got="$(in_sem "$semdir" 'nproc() { echo 20; }; RPE_CPU_USER_RESERVE=4 RPE_CPU_MIN_SLICE=2 RPE_CPU_MAX_SLICE=99; rpe_cpu_claim solo >/dev/null 2>&1; echo "$RAYON_NUM_THREADS"')"
expect_eq "slice: caps rayon's global pool too" "$got" "16"

# Three live foreign claims: the budget is split four ways.
semdir="$tmp/s2"
mkdir -p "$semdir/claims"
held=""
for _ in 1 2 3; do
	sleep 30 &
	held="$held $!"
done
for p in $held; do
	printf 'pid=%s slice=4 tag=fake started=%s\n' "$p" "$(date +%s)" >"$semdir/claims/$p.claim"
done
got="$(in_sem "$semdir" 'nproc() { echo 20; }; RPE_CPU_USER_RESERVE=4 RPE_CPU_MIN_SLICE=2 RPE_CPU_MAX_SLICE=99; rpe_cpu_claim shared >/dev/null 2>&1; echo "$CARGO_BUILD_JOBS"')"
expect_eq "slice: budget split across 4 live runs" "$got" "4"

# Saturation proceeds at the floor rather than queueing or returning 0.
# Its own claim dir: the division must be driven by the claims staged here,
# not by whatever an earlier case happened to leave behind.
satdir="$tmp/s3"
mkdir -p "$satdir/claims"
sat_held=""
for _ in $(seq 9); do
	sleep 30 &
	sat_held="$sat_held $!"
done
for p in $sat_held; do
	printf 'pid=%s slice=2 tag=fake started=%s\n' "$p" "$(date +%s)" >"$satdir/claims/$p.claim"
done
# 16 CPUs over 10 runs divides to 1, below the floor.
got="$(in_sem "$satdir" 'nproc() { echo 20; }; RPE_CPU_USER_RESERVE=4 RPE_CPU_MIN_SLICE=2 RPE_CPU_MAX_SLICE=99; rpe_cpu_claim saturated >/dev/null 2>&1; echo "$CARGO_BUILD_JOBS"')"
expect_eq "slice: floored at MIN_SLICE under saturation" "$got" "2"
for p in $sat_held; do
	kill "$p" 2>/dev/null
	wait "$p" 2>/dev/null
done

# --- per-run ceiling ------------------------------------------------------
# The reserve bounds the *total*, so without a ceiling a lone run claims the
# entire budget and saturates the machine -- the reserve only keeps it
# responsive, not idle. RPE_CPU_MAX_SLICE bounds a single run regardless.

capdir="$tmp/m1"
mkdir -p "$capdir/claims"
got="$(in_sem "$capdir" 'nproc() { echo 20; }; RPE_CPU_USER_RESERVE=4 RPE_CPU_MIN_SLICE=2 RPE_CPU_MAX_SLICE=8; rpe_cpu_claim capped >/dev/null 2>&1; echo "$CARGO_BUILD_JOBS"')"
expect_eq "cap: a solo run is held to MAX_SLICE, not the whole budget" "$got" "8"

# The ceiling must bound the test phase too -- that is the half that saturated
# the machine in the first place.
got="$(in_sem "$capdir" 'nproc() { echo 20; }; RPE_CPU_USER_RESERVE=4 RPE_CPU_MIN_SLICE=2 RPE_CPU_MAX_SLICE=8; rpe_cpu_claim capped >/dev/null 2>&1; echo "$RUST_TEST_THREADS"')"
expect_eq "cap: ceiling applies to test threads too" "$got" "8"

# Runs that overlap split the ceiling, not just the budget. Budget 16 over 4 runs
# would still allow 4 each, twice the total that one capped run is held to.
capdir="$tmp/m2"
mkdir -p "$capdir/claims"
cap_held=""
for _ in 1 2 3; do
	sleep 30 &
	cap_held="$cap_held $!"
done
for p in $cap_held; do
	printf 'pid=%s slice=4 tag=fake started=%s\n' "$p" "$(date +%s)" >"$capdir/claims/$p.claim"
done
got="$(in_sem "$capdir" 'nproc() { echo 20; }; RPE_CPU_USER_RESERVE=4 RPE_CPU_MIN_SLICE=2 RPE_CPU_MAX_SLICE=8; rpe_cpu_claim capped-shared >/dev/null 2>&1; echo "$CARGO_BUILD_JOBS"')"
expect_eq "cap: four runs split the ceiling of one" "$got" "2"
for p in $cap_held; do
	kill "$p" 2>/dev/null
	wait "$p" 2>/dev/null
done

# The shipped defaults, on the 20-thread machine they were measured on.
defdir="$tmp/m4"
mkdir -p "$defdir/claims"
defaults='unset RPE_CPU_MAX_SLICE RPE_CPU_MIN_SLICE RPE_CPU_USER_RESERVE; source "$lib"; nproc() { echo 20; }; rpe_cpu_claim d >/dev/null 2>&1; echo "$CARGO_BUILD_JOBS"'
expect_eq "defaults: a lone run" "$(in_sem "$defdir" "$defaults")" "4"
sleep 30 &
other=$!
mkdir -p "$defdir/claims" # the case above removes $tmp on exit, through our inherited trap
printf 'pid=%s slice=2 tag=fake started=%s\n' "$other" "$(date +%s)" >"$defdir/claims/$other.claim"
expect_eq "defaults: two runs split the ceiling of one" "$(in_sem "$defdir" "$defaults")" "2"
kill "$other" 2>/dev/null
wait "$other" 2>/dev/null

# The floor outranks the ceiling: a MAX below MIN must not starve a run.
capdir="$tmp/m3"
mkdir -p "$capdir/claims"
got="$(in_sem "$capdir" 'nproc() { echo 20; }; RPE_CPU_USER_RESERVE=4 RPE_CPU_MIN_SLICE=2 RPE_CPU_MAX_SLICE=1; rpe_cpu_claim tiny >/dev/null 2>&1; echo "$CARGO_BUILD_JOBS"')"
expect_eq "cap: MIN_SLICE wins when MAX is set below it" "$got" "2"

for p in $held; do
	kill "$p" 2>/dev/null
	wait "$p" 2>/dev/null
done

# Stale claims must not shrink everyone's slice forever. Staged in a dedicated
# dir with PIDs that were never alive, so the assertion depends on the reaper
# and nothing else: without it the three files are counted and the slice is 4.
reapdir="$tmp/s4"
mkdir -p "$reapdir/claims"
for p in 900001 900002 900003; do
	printf 'pid=%s slice=4 tag=fake started=%s\n' "$p" "$(date +%s)" >"$reapdir/claims/$p.claim"
done
got="$(in_sem "$reapdir" 'nproc() { echo 20; }; RPE_CPU_USER_RESERVE=4 RPE_CPU_MIN_SLICE=2 RPE_CPU_MAX_SLICE=99; rpe_cpu_claim after-reap >/dev/null 2>&1; echo "$CARGO_BUILD_JOBS"')"
expect_eq "reap: dead claims release their share" "$got" "16"
got="$(ls "$reapdir/claims" 2>/dev/null | wc -l | tr -d ' ')"
expect_eq "reap: stale claim files are deleted" "$got" "0"

# --- claim lifecycle -----------------------------------------------------

semdir="$tmp/c1"
# `: ` as the final command is load-bearing: bash elides the fork for a
# subshell whose last command is a builtin, exec'ing it in place so the EXIT
# trap never fires. Ending on a no-op keeps the subshell exiting normally, which
# is what the self-arming cleanup below is meant to cover.
in_sem "$semdir" 'nproc() { echo 20; }; rpe_cpu_claim lifecycle >/dev/null 2>&1; [[ -f "$RPE_CPU_SEM_DIR/claims/$RPE_SELF_PID.claim" ]] || exit 1; :' \
	|| fail "lifecycle: claim file not created"
got="$(ls "$semdir/claims" 2>/dev/null | wc -l | tr -d ' ')"
expect_eq "lifecycle: claim self-released on subshell exit" "$got" "0"

semdir="$tmp/c2"
in_sem "$semdir" 'nproc() { echo 20; }; rpe_cpu_claim rel >/dev/null 2>&1; rpe_cpu_release; [[ ! -f "$RPE_CPU_SEM_DIR/claims/$RPE_SELF_PID.claim" ]]' \
	|| fail "lifecycle: release did not remove the claim"

# Releasing without a claim, or with the feature off, must be harmless.
in_sem "$tmp/c3" 'rpe_cpu_release' || fail "lifecycle: release without a claim failed"

# A caller with its own EXIT trap must still get its claim released. Subshells
# inherit the parent's EXIT trap, so "an EXIT trap exists" never implied "this
# caller releases our claim" — an earlier guard keyed on that and leaked every
# claim under any script with an unrelated cleanup trap (this suite included).
semdir="$tmp/c4"
mkdir -p "$semdir/claims"
(
	export RPE_CPU_SEM_DIR="$semdir"
	unset CARGO_BUILD_JOBS RUST_TEST_THREADS RPE_CPU_SLICE RPE_CPU_SLICE_OWNER
	marker="$semdir/caller-trap-ran"
	# shellcheck disable=SC2064 # expand marker now
	trap "touch '$marker'" EXIT
	# shellcheck disable=SC1090
	source "$lib" 2>/dev/null
	nproc() { echo 20; }
	rpe_cpu_claim with-caller-trap >/dev/null 2>&1
	:
)
got="$(ls "$semdir/claims" 2>/dev/null | wc -l | tr -d ' ')"
expect_eq "lifecycle: claim released despite a caller EXIT trap" "$got" "0"
[[ -f "$semdir/caller-trap-ran" ]] || fail "lifecycle: caller's own EXIT trap was clobbered"

# --- signal handling -----------------------------------------------------
# The claim arms traps on HUP/INT/TERM as well as EXIT. A signal handler that
# releases and *returns* leaves the caller running: ci-local.sh's job loop
# marched through every remaining job after a Ctrl-C, having already given up
# its claim, so other runs sized their slices as if it were gone.

semdir="$tmp/sig1"
mkdir -p "$semdir/claims"
cat >"$tmp/sigrunner.sh" <<'RUNNER'
#!/usr/bin/env bash
set -uo pipefail
source "$1/scripts/ci/lib.sh" 2>/dev/null
nproc() { echo 20; }
rpe_cpu_claim sig >/dev/null 2>&1
for j in a b c; do
	echo "job $j"
	[[ "$j" != a ]] || { kill -INT $$; sleep 0.3; }
done
echo "SURVIVED"
RUNNER
out="$(RPE_CPU_SEM_DIR="$semdir" bash "$tmp/sigrunner.sh" "$repo_root" 2>&1; echo "rc=$?")"
case "$out" in
*SURVIVED*) fail "signals: SIGINT did not stop the script (job loop continued)" ;;
esac
case "$out" in
*"rc=130"*) ;;
*) fail "signals: expected exit 130 (128+SIGINT), got '$out'" ;;
esac
got="$(ls "$semdir/claims" 2>/dev/null | wc -l | tr -d ' ')"
expect_eq "signals: claim released on SIGINT" "$got" "0"

# A caller may install a *different* handler per signal. Capturing only EXIT and
# writing one combined trap across all four would silently discard the others.
semdir="$tmp/sig2"
mkdir -p "$semdir/claims"
cat >"$tmp/multisig.sh" <<'RUNNER'
#!/usr/bin/env bash
set -uo pipefail
trap 'echo CALLER_EXIT' EXIT
trap 'echo CALLER_INT' INT
source "$1/scripts/ci/lib.sh" 2>/dev/null
nproc() { echo 20; }
rpe_cpu_claim m >/dev/null 2>&1
kill -INT $$
sleep 0.3
RUNNER
out="$(RPE_CPU_SEM_DIR="$semdir" bash "$tmp/multisig.sh" "$repo_root" 2>&1 || true)"
expect_contains "signals: caller's own INT handler survives" "$out" "CALLER_INT"
expect_contains "signals: caller's own EXIT handler survives" "$out" "CALLER_EXIT"

# --- lock ownership ------------------------------------------------------
# The breaker means another run can take the lock while we hold it. Removing
# it blindly would delete *their* lock and admit a third run alongside them.

semdir="$tmp/lock1"
mkdir -p "$semdir/claims" "$semdir/lock.d"
echo "999999" >"$semdir/lock.d/owner"
in_sem "$semdir" 'rpe_cpu_sem_unlock' || fail "lock: unlock returned non-zero"
[[ -d "$semdir/lock.d" ]] || fail "lock: unlock deleted a lock owned by another run"

# The wait for a live owner is bounded by time, not attempts. Here every attempt
# is slow, as on an overloaded machine: 50 of them would take over 50 seconds.
slowdir="$tmp/slow-lock"
mkdir -p "$slowdir/lock.d"
sleep 60 &
holder=$!
printf '%s' "$holder" >"$slowdir/lock.d/owner"
t0="$SECONDS"
in_sem "$slowdir" 'RPE_CPU_LOCK_WAIT=2; sleep() { command sleep 1; }; rpe_cpu_sem_lock' || fail "lock: gave up instead of taking over"
took=$((SECONDS - t0))
[[ $took -lt 30 ]] || fail "lock: waited ${took}s with a limit of 2s"
kill "$holder" 2>/dev/null
wait "$holder" 2>/dev/null

# --- overrides and opt-out -----------------------------------------------

got="$(in_sem "$tmp/o1" 'nproc() { echo 20; }; export CARGO_BUILD_JOBS=12; rpe_cpu_claim override >/dev/null 2>&1; echo "$CARGO_BUILD_JOBS"')"
expect_eq "override: user CARGO_BUILD_JOBS wins" "$got" "12"

got="$(in_sem "$tmp/o2" 'nproc() { echo 20; }; RPE_CPU_SEM=0 rpe_cpu_claim off >/dev/null 2>&1; echo "${CARGO_BUILD_JOBS:-unset}"')"
expect_eq "opt-out: RPE_CPU_SEM=0 sets nothing" "$got" "unset"

# Opting out mid-run must give back a claim already held, or it stays on disk
# with a live PID -- the reaper skips it and everyone else divides against a
# phantom until the TTL (hours) expires.
semdir="$tmp/o5"
mkdir -p "$semdir/claims"
got="$(in_sem "$semdir" 'nproc() { echo 20; }; rpe_cpu_claim on >/dev/null 2>&1; RPE_CPU_SEM=0 rpe_cpu_claim off >/dev/null 2>&1; ls "$RPE_CPU_SEM_DIR/claims" | wc -l | tr -d " "')"
expect_eq "opt-out: RPE_CPU_SEM=0 releases a claim already held" "$got" "0"

# A run must be able to re-divide its own slice at each job boundary; the
# override guard keys on the owning PID so it doesn't mistake our own export
# for a user's.
got="$(in_sem "$tmp/o3" 'nproc() { echo 20; }; RPE_CPU_USER_RESERVE=4 RPE_CPU_MAX_SLICE=99; rpe_cpu_claim a >/dev/null 2>&1; rpe_cpu_claim b >/dev/null 2>&1; echo "$CARGO_BUILD_JOBS"')"
expect_eq "re-claim: same process re-divides its own slice" "$got" "16"

# An undeterminable CPU count must warn and fall through, never block a build.
got="$(in_sem "$tmp/o4" 'nproc() { return 1; }; unset NUMBER_OF_PROCESSORS; sysctl() { return 1; }; rpe_cpu_claim nocpu >/dev/null 2>&1; echo "${CARGO_BUILD_JOBS:-unset}"')"
expect_eq "degrade: unknown cpu count leaves parallelism alone" "$got" "unset"

# --- concurrency ---------------------------------------------------------
# The mutex must not corrupt state or leak under contention.

semdir="$tmp/r1"
mkdir -p "$semdir/claims"
for _ in $(seq 8); do
	(
		export RPE_CPU_SEM_DIR="$semdir"
		unset CARGO_BUILD_JOBS RUST_TEST_THREADS RPE_CPU_SLICE RPE_CPU_SLICE_OWNER
		# shellcheck disable=SC1090
		source "$lib" 2>/dev/null
		rpe_cpu_claim race >/dev/null 2>&1
		sleep 1
		rpe_cpu_release
	) &
done
wait
got="$(ls "$semdir/claims" 2>/dev/null | wc -l | tr -d ' ')"
expect_eq "concurrency: no claims leaked by 8 racing runs" "$got" "0"
[[ ! -d "$semdir/lock.d" ]] || fail "concurrency: lock directory leaked"

# A lock orphaned by a dead owner must be broken, not wedge every later run.
semdir="$tmp/r2"
mkdir -p "$semdir/claims" "$semdir/lock.d"
echo "999999" >"$semdir/lock.d/owner"
got="$(in_sem "$semdir" 'nproc() { echo 20; }; RPE_CPU_USER_RESERVE=4 RPE_CPU_MAX_SLICE=99; rpe_cpu_claim orphan >/dev/null 2>&1; echo "$CARGO_BUILD_JOBS"')"
expect_eq "lock: stale lock from a dead owner is broken" "$got" "16"

if ((failures > 0)); then
	printf '%d test(s) failed\n' "$failures" >&2
	exit 1
fi
printf 'all cpu semaphore tests passed\n'
