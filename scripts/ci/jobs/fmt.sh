#!/usr/bin/env bash
# The part of the lint job that compiles nothing: quick enough for every push.
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
ci_section "fmt"
# Cargo.toml says why each of our crates needs its own dev profile entry. Without
# one, a crate compiles at opt-level 3 in every local build and nobody notices.
dev_profiles_complete() {
	local manifest name missing=0
	for manifest in crates/*/Cargo.toml; do
		[[ -e "$manifest" ]] || continue # no crates: the pattern itself
		name="$(basename "$(dirname "$manifest")")"
		grep -q "^\[profile\.dev\.package\.$name\]" Cargo.toml || {
			echo "Cargo.toml: add [profile.dev.package.$name] with opt-level = 1" >&2
			missing=1
		}
	done
	return "$missing"
}
ci_step fmt "dev profile entries" dev_profiles_complete
ci_step fmt "cargo fmt" cargo fmt --all --check
