#!/usr/bin/env bash
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
ci_section "lint (fmt + clippy)"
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
ci_step lint "dev profile entries" dev_profiles_complete
ci_step lint "cargo fmt" cargo fmt --all --check
ci_step lint "cargo clippy" cargo clippy --workspace --all-targets -- -D warnings