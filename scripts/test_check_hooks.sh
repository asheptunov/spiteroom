#!/usr/bin/env bash
# Hermetic black-box tests for scripts/ci/check-hooks.sh.
#
# Every case runs in a throwaway git repo so the real clone's core.hooksPath is
# never touched. The behavior under test is the one that actually bit us: a
# hooksPath aimed at a directory that no longer exists must be reported loudly,
# because git itself reports it not at all.
set -uo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
checker="$repo_root/scripts/ci/check-hooks.sh"
tmp="$(mktemp -d "${RPE_TEST_TMPDIR:-/tmp}/rpe-check-hooks-tests.XXXXXX")" || exit 1
failures=0
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

fail() { printf 'FAIL: %s\n' "$*" >&2; failures=$((failures + 1)); }
expect_status() { [[ "$LAST_STATUS" -eq "$2" ]] || fail "$1: expected status $2, got $LAST_STATUS ($LAST_OUTPUT)"; }
expect_contains() { case "$2" in *"$3"*) ;; *) fail "$1: missing '$3' in '$2'" ;; esac; }

run_checker() {
	local dir="$1"; shift
	# Invoke the *copy* inside the fixture. The script locates the repository
	# from its own BASH_SOURCE, so running the original would aim every
	# assertion at the real clone.
	#
	# The config env vars keep this hermetic: check-hooks.sh reads
	# core.hooksPath, and a developer with a global one (husky, pre-commit,
	# dotfiles) would otherwise see failures that reproduce nowhere else — in a
	# suite that CI runs.
	LAST_OUTPUT="$(cd "$dir" && GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null GIT_CONFIG_NOSYSTEM=1 \
		"$dir/scripts/ci/check-hooks.sh" "$@" 2>&1)"
	LAST_STATUS=$?
}

fixture_git() {
	local dir="$1"; shift
	GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null GIT_CONFIG_NOSYSTEM=1 git -C "$dir" "$@"
}

# A minimal clone carrying the same layout check-hooks.sh expects to find.
make_repo() {
	local dir="$1"
	mkdir -p "$dir/scripts/ci" "$dir/scripts/hooks"
	cp "$checker" "$dir/scripts/ci/check-hooks.sh"
	printf '#!/usr/bin/env bash\nexit 0\n' >"$dir/scripts/hooks/pre-push"
	chmod +x "$dir/scripts/ci/check-hooks.sh" "$dir/scripts/hooks/pre-push"
	fixture_git "$dir" init -q
	fixture_git "$dir" config user.email test@example.com
	fixture_git "$dir" config user.name test
}

# --- unset hooksPath is a failure, not a pass ------------------------------
r="$tmp/unset"; make_repo "$r"
run_checker "$r"
expect_status "unset hooksPath fails verification" 1
expect_contains "unset hooksPath explains itself" "$LAST_OUTPUT" "core.hooksPath is unset"

# --- install then verify ---------------------------------------------------
run_checker "$r" --install
expect_status "install succeeds" 0
run_checker "$r"
expect_status "verify passes after install" 0
expect_contains "verify reports ok" "$LAST_OUTPUT" "core.hooksPath ok"

# --- the regression: hooksPath pointing at a directory that does not exist --
r2="$tmp/dangling"; make_repo "$r2"
fixture_git "$r2" config core.hooksPath "$r2/scripts/hooks-that-vanished"
run_checker "$r2"
expect_status "dangling hooksPath fails verification" 1
expect_contains "dangling hooksPath names the path" "$LAST_OUTPUT" "hooks-that-vanished"
expect_contains "dangling hooksPath states the consequence" "$LAST_OUTPUT" "NO hooks"

# --install must repair a dangling pointer rather than leave it.
run_checker "$r2" --install
expect_status "install repairs a dangling pointer" 0
run_checker "$r2"
expect_status "verify passes after repair" 0

# --- a deliberate custom hooks directory is left alone ---------------------
r3="$tmp/custom"; make_repo "$r3"
mkdir -p "$r3/my-own-hooks"
fixture_git "$r3" config core.hooksPath "$r3/my-own-hooks"
run_checker "$r3" --install
expect_status "install leaves a custom directory alone" 0
expect_contains "install says why" "$LAST_OUTPUT" "different existing directory"
# Compare resolved directories, not raw strings: git-for-Windows rewrites a
# stored MSYS path (/tmp/...) into its native form (C:/Users/.../Temp/...).
kept="$(cd "$(fixture_git "$r3" config --get core.hooksPath)" && pwd)"
[[ "$kept" == "$(cd "$r3/my-own-hooks" && pwd)" ]] ||
	fail "install must not clobber a custom hooks directory (got $kept)"

# --- verify (not just install) reports a custom directory ------------------
run_checker "$r3"
expect_status "verify fails against a custom directory" 1
expect_contains "verify names the custom directory" "$LAST_OUTPUT" "custom directory"
expect_contains "verify keeps the remediation hint" "$LAST_OUTPUT" "to repair"

# --- a missing pre-push in an otherwise correct directory is caught --------
r4="$tmp/nohook"; make_repo "$r4"
rm "$r4/scripts/hooks/pre-push"
run_checker "$r4"
expect_status "missing pre-push fails verification" 1
expect_contains "missing pre-push names the hook" "$LAST_OUTPUT" "pre-push hook is missing"

# --- a missing hook directory entirely -------------------------------------
r5="$tmp/nodir"; make_repo "$r5"
rm -rf "$r5/scripts/hooks"
run_checker "$r5"
expect_status "missing hook directory fails verification" 1
expect_contains "missing hook directory names it" "$LAST_OUTPUT" "expected hook directory is missing"
# Install is best-effort: it must not fail bootstrap over this.
run_checker "$r5" --install
expect_status "install does not hard-fail on a missing hook directory" 0

# --- unknown arguments are rejected, not silently treated as verify --------
run_checker "$r" --instal
expect_status "typo'd flag is rejected" 2
expect_contains "typo'd flag explains itself" "$LAST_OUTPUT" "unknown argument"

# --- hooksPath must name the MAIN checkout, never a lane worktree ----------
# This is the script's entire reason for existing: a lane's path disappears when
# the lane is torn down, which is how the pointer went stale in the first place.
r6="$tmp/worktrees"; make_repo "$r6"
(cd "$r6" && fixture_git "$r6" add -A >/dev/null 2>&1 && fixture_git "$r6" commit -qm init >/dev/null 2>&1)
if fixture_git "$r6" worktree add "$r6/lane" -b lane -q >/dev/null 2>&1; then
	mkdir -p "$r6/lane/scripts/ci"
	cp "$checker" "$r6/lane/scripts/ci/check-hooks.sh"
	chmod +x "$r6/lane/scripts/ci/check-hooks.sh"
	run_checker "$r6/lane" --install
	expect_status "install from a lane succeeds" 0
	installed="$(cd "$(fixture_git "$r6" config --local --get core.hooksPath)" && pwd -P)"
	[[ "$installed" == "$(cd "$r6/scripts/hooks" && pwd -P)" ]] ||
		fail "install from a lane must point at the main checkout, got $installed"
else
	echo "skip: git worktree unavailable for the lane fixture" >&2
fi

if [[ "$failures" -eq 0 ]]; then
	echo "all check_hooks tests passed"
	exit 0
fi
printf '%d check_hooks test(s) failed\n' "$failures" >&2
exit 1
