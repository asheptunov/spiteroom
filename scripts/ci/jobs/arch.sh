#!/usr/bin/env bash
#
# Architecture budgets (docs/architecture-budgets.md), P1-P6.
#
# Usage: arch.sh [--base REF]
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"

base_ref="$(default_base_ref)"
while [[ $# -gt 0 ]]; do
	case "$1" in
	--base) [[ $# -ge 2 && -n "$2" ]] || { echo "--base requires a ref" >&2; exit 2; }; base_ref="$2"; shift 2 ;;
	*) echo "unknown argument for arch: $1" >&2; exit 2 ;;
	esac
done

ci_section "architecture budgets"

manifest="tools/arch-budget/Cargo.toml"

# merge_base calls ci_block on failure, which exits 3 -- but inside $(...) that
# only kills the subshell, so the empty result has to be caught here.
base="$(merge_base arch "$base_ref")"
[[ -n "$base" ]] || exit 3

# The tool is excluded from the workspace, so `lint` never sees it and
# `cargo test --workspace` never runs its tests. Lint and test it here, or it
# becomes the one unchecked thing in the repo -- but only when it changed.
# Re-proving that untouched source is still rustfmt- and clippy-clean is ~19s
# of every `--fast` checkpoint, and it can only stop being true when these
# files do. Untracked files count: a brand-new module is exactly the case that
# most needs linting.
if ! git diff --quiet "$base"...HEAD -- tools/arch-budget ||
	[[ -n "$(git status --porcelain -- tools/arch-budget)" ]]; then
	ci_step arch "arch-budget fmt" cargo fmt --manifest-path "$manifest" --all --check
	ci_step arch "arch-budget clippy" cargo clippy --locked --manifest-path "$manifest" --all-targets -- -D warnings
	ci_step arch "arch-budget test" cargo test --locked --manifest-path "$manifest" --quiet
else
	printf '[arch] tools/arch-budget unchanged since %s; skipping its fmt/clippy/test\n' "$base_ref"
fi

# The ratchet's append-forbidden check needs the debt list as of the merge
# base. On the commit that first introduces arch-budget.toml there is no such
# file, so the check is skipped rather than failed -- there is nothing to
# append to yet.
args=()
baseline="$(mktemp -t arch-budget-baseline.XXXXXX)"
trap 'rm -f "$baseline"' EXIT
if git show "$base:arch-budget.toml" >"$baseline" 2>/dev/null; then
	args+=(--baseline "$(python_path "$baseline")")
else
	ci_warn_tag arch "no arch-budget.toml at $base_ref; skipping the append-forbidden check"
fi

# Paths are converted for the same reason test.sh converts them: this is a
# native binary, and an MSYS-style /c/... path does not resolve for it.
ci_step arch "arch-budget check" cargo run --locked --quiet --manifest-path "$manifest" -- \
	--root "$(python_path "$RPE_REPO_ROOT")" \
	--manifest "$(python_path "$RPE_REPO_ROOT/arch-budget.toml")" \
	${args[@]+"${args[@]}"}
