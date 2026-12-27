#!/usr/bin/env bash
# Record the pixels a release renders, for crates/rpe-core/tests/v2_reference.rs.
#
#   scripts/render-references.sh <tag> <v2 minor> [--whole]
#   scripts/render-references.sh v0.6.0 2.0
#
# Builds <tag> in a temporary worktree, runs this checkout's copy of the
# reference harness against that release's engine, and writes
# crates/rpe-core/tests/v2_reference/<v2 minor>/. --whole stores every pixel
# instead of a sample, to measure differences; do not commit that output.
#
# RPE_REFERENCE_OUT overrides the output folder. RPE_REFERENCE_TARGET keeps the
# build folder between runs.
set -euo pipefail

[[ $# -ge 2 ]] || { echo "usage: $0 <tag> <v2 minor> [--whole]" >&2; exit 2; }
tag="$1"
minor="$2"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Native Windows tools need C:/ paths, not the /c/ form.
if command -v cygpath >/dev/null 2>&1; then root="$(cygpath -m "$root")"; fi
out="${RPE_REFERENCE_OUT:-$root/crates/rpe-core/tests/v2_reference/$minor}"

work="$(mktemp -d)"
if command -v cygpath >/dev/null 2>&1; then work="$(cygpath -m "$work")"; fi
tree="$work/tree"
cleanup() {
	git -C "$root" worktree remove --force "$tree" 2>/dev/null || true
	rm -rf "$work"
}
trap cleanup EXIT

git -C "$root" worktree add --quiet --detach "$tree" "$tag"
harness=crates/rpe-core/tests/v2_reference
mkdir -p "$tree/$harness" "$tree/crates/rpe-core/examples"
cp "$root/$harness"/*.rs "$tree/$harness/"
cp "$root/crates/rpe-core/examples/v2_reference.rs" "$tree/crates/rpe-core/examples/"

(
	cd "$tree"
	CARGO_TARGET_DIR="${RPE_REFERENCE_TARGET:-$work/target}" \
		cargo run -p rpe-core --profile ci-release --example v2_reference -- "$out" "${@:3}"
)
