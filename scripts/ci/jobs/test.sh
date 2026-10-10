#!/usr/bin/env bash
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
base_ref="$(default_base_ref)"
while [[ $# -gt 0 ]]; do
	case "$1" in
	--base) [[ $# -ge 2 && -n "$2" ]] || { echo "--base requires a ref" >&2; exit 2; }; base_ref="$2"; shift 2 ;;
	*) echo "unknown argument for test: $1" >&2; exit 2 ;;
	esac
done
ci_section "test + coverage"
run_or_fail test bash scripts/test_reap_lanes.sh
run_or_fail test bash scripts/test_check_hooks.sh
run_or_fail test bash scripts/test_make_macos_bundle.sh
run_or_fail test bash scripts/test_cpu_semaphore.sh
require_cargo_tool test llvm-cov cargo-llvm-cov "$CARGO_LLVM_COV_VERSION"
if [[ "${RPE_DIFF_COVERAGE_REQUIRED:-1}" != 0 ]]; then
	require_diff_cover test
fi
artifact_dir="${RPE_CI_ARTIFACT_DIR:-$RPE_REPO_ROOT}"
mkdir -p "$artifact_dir"
fetch_fixtures test
# Coverage must execute the real pinned model, rather than the optional-test skip.
# A configured directory supports offline reruns; otherwise use lane-local storage.
export RPE_DENOISE_MODELS_DIR="${RPE_DENOISE_MODELS_DIR:-$(python_path "$RPE_REPO_ROOT/.cargo/denoise-model")}"
run_or_fail test cargo run -p rpe-ai --example install_denoise_model -- "$RPE_DENOISE_MODELS_DIR"
export RPE_DENOISE_REQUIRE_MODEL=1
# Match both path separators: cargo-llvm-cov emits backslash paths on native
# Windows (`crates\rpe-gui\...`), so a `/`-only regex would fail to exclude the
# binary crates there and diff-cover would (wrongly) score their changed lines.
RPE_REQUIRE_SAMPLES=1 run_or_fail test cargo llvm-cov --workspace \
	--ignore-filename-regex 'crates[/\\]rpe-(cli|gui)[/\\]' \
	--cobertura --output-path "$artifact_dir/cobertura.xml"
if [[ "${RPE_DIFF_COVERAGE_REQUIRED:-1}" != 0 ]]; then
	base="$(merge_base test "$base_ref")"
	cobertura_path="$(python_path "$artifact_dir/cobertura.xml")"
	diff_cover_path="$(python_path "$artifact_dir/diff-cover.md")"
	run_or_fail test "$PY" -m diff_cover.diff_cover_tool "$cobertura_path" \
		--compare-branch "$base" --fail-under 80 --format "markdown:$diff_cover_path"
fi
