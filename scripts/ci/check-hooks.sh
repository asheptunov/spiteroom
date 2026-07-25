#!/usr/bin/env bash
# Verify (or install) the repository's git hook wiring.
#
# git treats core.hooksPath as gospel: point it at a directory that does not
# exist and git runs *no* hooks at all — not the missing ones, and not the
# default .git/hooks either, because hooksPath overrides it. It prints no
# warning for this. That failure mode is why the pre-push PR gate silently did
# nothing for three weeks: the config outlived the branch that provided the
# directory.
#
# So the wiring is checked explicitly, and a broken pointer is loud.
#
#   check-hooks.sh            verify; non-zero and a diagnosis when broken
#   check-hooks.sh --install  point core.hooksPath at scripts/hooks
#
# Install is best-effort by design: it runs from bootstrap-tools.sh, and failing
# a tool installation because hooks could not be wired would be the tail wagging
# the dog. Verify is the mode that reports problems.
set -uo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"

mode="verify"
case "${1:-}" in
"") ;;
--install) mode="install" ;;
*)
	echo "unknown argument for check-hooks.sh: $1" >&2
	echo "usage: check-hooks.sh [--install]" >&2
	exit 2
	;;
esac
if [ "$#" -gt 1 ]; then
	echo "check-hooks.sh takes at most one argument" >&2
	exit 2
fi

# core.hooksPath is stored once per clone and shared by every worktree, so it
# must name the *main* checkout — never the lane this happens to run from. A
# lane's path disappears when the lane is torn down, which would leave the
# config pointing at nothing and recreate exactly the silent failure this
# script exists to catch. The common git dir is the same for every worktree,
# and its parent is the main checkout.
common_dir="$(cd "$repo_root" && git rev-parse --git-common-dir 2>/dev/null)"
if [ -z "$common_dir" ]; then
	echo "hooks: not a git repository: $repo_root" >&2
	[ "$mode" = "install" ] && exit 0
	exit 1
fi
main_root="$(cd "$repo_root" && cd "$common_dir/.." && pwd -P)"
expected="$main_root/scripts/hooks"

# Compare canonical paths: the two spellings routinely differ (a symlinked
# checkout, or git-for-Windows rewriting an MSYS path into native form), and
# deciding they are different directories is what produces a false "custom
# hooks directory" verdict.
same_dir() {
	[ -d "$1" ] && [ -d "$2" ] && [ "$(cd "$1" && pwd -P)" = "$(cd "$2" && pwd -P)" ]
}

# Terminal: every failure exits here, so the remediation hint is never dropped.
fail() {
	echo "hooks: $1" >&2
	if [ "$mode" = "install" ]; then
		# Nothing to repair by re-running the repairer.
		echo "hooks: skipping hook installation." >&2
		exit 0
	fi
	echo "hooks: run scripts/ci/bootstrap-tools.sh (or scripts/ci/check-hooks.sh --install) to repair." >&2
	exit 1
}

[ -d "$expected" ] || fail "expected hook directory is missing: $expected"
[ -f "$expected/pre-push" ] || fail "pre-push hook is missing from $expected"

# --local only. The merged value includes a global core.hooksPath — husky,
# pre-commit and dotfile setups all set one — and treating that as a deliberate
# per-repo opt-out would silently skip installation for those developers.
current="$(git -C "$main_root" config --local --get core.hooksPath || true)"

if [ "$mode" = "install" ]; then
	if [ -n "$current" ] && [ -d "$current" ] && ! same_dir "$current" "$expected"; then
		# A deliberate custom hooks directory is the developer's call; say so
		# rather than silently stealing it.
		echo "hooks: core.hooksPath points at a different existing directory: $current" >&2
		echo "hooks: leaving it alone; the PR gate will not run on push." >&2
		exit 0
	fi
	git -C "$main_root" config core.hooksPath "$expected"
	echo "hooks: core.hooksPath -> $expected"
	exit 0
fi

[ -n "$current" ] || fail "core.hooksPath is unset, so the pre-push PR gate will not run."
[ -d "$current" ] || fail "core.hooksPath points at a directory that does not exist: $current
       git runs NO hooks in this state — including the defaults in .git/hooks — and says nothing."
same_dir "$current" "$expected" ||
	fail "core.hooksPath is a custom directory: $current
       the repository's pre-push PR gate in $expected is not installed."

echo "hooks: core.hooksPath ok ($current)"
exit 0
