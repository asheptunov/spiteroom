#!/usr/bin/env bash
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
base_ref="$(default_base_ref)"
while [[ $# -gt 0 ]]; do
	case "$1" in
	--base) [[ $# -ge 2 && -n "$2" ]] || { echo "--base requires a ref" >&2; exit 2; }; base_ref="$2"; shift 2 ;;
	--coverage) export RPE_FORCE_COVERAGE=1; shift ;;
	*) echo "unknown argument for test: $1" >&2; exit 2 ;;
	esac
done
ci_section "test + coverage"

# RPE_TEST_PARTITION=INDEX/COUNT runs one part of the tests, so hosted CI can
# spread them over several machines. Unset (the default, and local runs) runs all.
partition="${RPE_TEST_PARTITION:-1/1}"
if ! [[ "$partition" =~ ^[1-9][0-9]*/[1-9][0-9]*$ ]]; then
	echo "RPE_TEST_PARTITION must look like 1/2, got: $partition" >&2
	exit 2
fi

run_coverage=0
skip_coverage_reason="opt-in only (pass --coverage or RPE_FORCE_COVERAGE=1)"
skip_coverage_tag="opt-in"
base=""
if [[ "${RPE_FORCE_COVERAGE:-0}" == 1 ]]; then
	run_coverage=1
elif [[ "${RPE_DIFF_COVERAGE_REQUIRED:-0}" == 1 ]]; then
	base="$(merge_base test "$base_ref")"
	if ci_diff_needs_coverage "$base"; then
		run_coverage=1
	else
		skip_coverage_reason="no covered crate .rs changes vs $base_ref"
		skip_coverage_tag="no covered changes"
	fi
fi

if [[ "${partition#*/}" != 1 ]] && [[ "$run_coverage" == 1 || "${RPE_COV_PARALLEL:-1}" == 0 ]]; then
	echo "RPE_TEST_PARTITION does not work with coverage or RPE_COV_PARALLEL=0" >&2
	exit 2
fi

if [[ "$run_coverage" == 1 ]]; then
	require_cargo_tool test llvm-cov cargo-llvm-cov "$CARGO_LLVM_COV_VERSION"
	if [[ "${RPE_DIFF_COVERAGE_REQUIRED:-1}" != 0 ]]; then
		require_diff_cover test
	fi
fi
artifact_dir="${RPE_CI_ARTIFACT_DIR:-$RPE_REPO_ROOT}"
mkdir -p "$artifact_dir"
ci_step test "fetch fixtures" fetch_fixtures test

# Run hermetic shell script suites in parallel alongside the Rust build & tests
# so their process-spawn latency overlaps with compilation rather than adding
# 2-3 minutes of serial wall time on Windows. With several parts, only the first
# runs them.
if [[ "${partition%/*}" == 1 ]]; then
	trap 'ci_cleanup_shell_tests' EXIT HUP INT TERM
	ci_start_shell_tests test \
		scripts/test_reap_lanes.sh \
		scripts/test_check_hooks.sh \
		scripts/test_make_macos_bundle.sh \
		scripts/test_cpu_semaphore.sh \
		scripts/test_toolchain_warning.sh \
		scripts/test_setup_sccache.sh \
		scripts/test_setup.sh
fi

# Always execute the real pinned model, rather than the optional-test skip.
# A configured directory supports offline reruns; otherwise use lane-local storage.
export RPE_DENOISE_MODELS_DIR="${RPE_DENOISE_MODELS_DIR:-$(python_path "$RPE_REPO_ROOT/.cargo/denoise-model")}"
if ci_verify_denoise_model "$RPE_DENOISE_MODELS_DIR"; then
	ci_record_timing step test "verify denoise model (cached)" 0 PASS
else
	ci_step test "install denoise model" \
		cargo run -p rpe-ai --example install_denoise_model -- "$RPE_DENOISE_MODELS_DIR"
fi
export RPE_DENOISE_REQUIRE_MODEL=1

if [[ "$run_coverage" == 1 ]]; then
	# Match both path separators: cargo-llvm-cov emits backslash paths on native
	# Windows (`crates\rpe-gui\...`), so a `/`-only regex would fail to exclude the
	# binary crates there and diff-cover would (wrongly) score their changed lines.
	# By default, run instrumented binaries across parallel 1-thread OS processes
	# (scripts/ci/run_cov_tests.py) to eliminate cross-core cache-line contention on
	# rustc's atomic `lock incq` coverage counters (set RPE_COV_PARALLEL=0 to fall
	# back to plain `cargo llvm-cov --workspace`).
	if [[ "${RPE_COV_PARALLEL:-1}" != 0 ]]; then
		require_python test
		cov_timing_args=()
		if [[ -n "${RPE_CI_TIMING_FILE:-}" ]]; then
			cov_timing_args+=(--timing-file "$(python_path "$RPE_CI_TIMING_FILE")")
		fi
		RPE_REQUIRE_SAMPLES=1 run_or_fail test "$PY" "$RPE_REPO_ROOT/scripts/ci/run_cov_tests.py" \
			--repo-root "$(python_path "$RPE_REPO_ROOT")" \
			--cobertura-out "$(python_path "$artifact_dir/cobertura.xml")" \
			--ignore-filename-regex 'crates[/\\]rpe-(cli|gui)[/\\]' \
			${cov_timing_args[@]+"${cov_timing_args[@]}"}
	else
		RPE_REQUIRE_SAMPLES=1 ci_step test "cargo llvm-cov --workspace" \
			cargo llvm-cov --workspace --no-fail-fast \
			--ignore-filename-regex 'crates[/\\]rpe-(cli|gui)[/\\]' \
			--cobertura --output-path "$artifact_dir/cobertura.xml"
	fi

	# Preserve doc-test execution in full runs without needing quick-test. When no
	# crate source contains doc-test blocks, skip the redundant uninstrumented
	# compile pass (`RPE_FORCE_DOCTESTS=1` overrides).
	if ci_has_doctests; then
		RPE_REQUIRE_SAMPLES=1 ci_step test "cargo test --workspace --doc" \
			cargo test --workspace --doc
	else
		printf '[test] no doc-test blocks in crates/*/src; skipping cargo test --doc (0 doc tests)\n'
		ci_record_timing step test "doc tests (none in src)" 0 PASS
	fi
	if [[ "${RPE_DIFF_COVERAGE_REQUIRED:-1}" != 0 ]]; then
		[[ -n "$base" ]] || base="$(merge_base test "$base_ref")"
		cobertura_path="$(python_path "$artifact_dir/cobertura.xml")"
		diff_cover_path="$(python_path "$artifact_dir/diff-cover.md")"
		ci_step test "diff-cover (>= 80%)" \
			"$PY" -m diff_cover.diff_cover_tool "$cobertura_path" \
			--compare-branch "$base" --fail-under 80 --format "markdown:$diff_cover_path"
	fi
else
	rm -f "$artifact_dir/cobertura.xml" "$artifact_dir/diff-cover.md"
	printf '[test] skipping LLVM coverage (%s); running uninstrumented workspace tests (pass --coverage or RPE_FORCE_COVERAGE=1 to force)\n' \
		"$skip_coverage_reason"
	if [[ "${RPE_COV_PARALLEL:-1}" != 0 ]]; then
		require_python test
		cov_timing_args=()
		if [[ -n "${RPE_CI_TIMING_FILE:-}" ]]; then
			cov_timing_args+=(--timing-file "$(python_path "$RPE_CI_TIMING_FILE")")
		fi
		RPE_REQUIRE_SAMPLES=1 run_or_fail test "$PY" "$RPE_REPO_ROOT/scripts/ci/run_cov_tests.py" \
			--no-coverage \
			--partition "$partition" \
			--repo-root "$(python_path "$RPE_REPO_ROOT")" \
			${cov_timing_args[@]+"${cov_timing_args[@]}"}
		if ci_has_doctests; then
			RPE_REQUIRE_SAMPLES=1 ci_step test "cargo test --workspace --doc" \
				cargo test --workspace --doc
		else
			printf '[test] no doc-test blocks in crates/*/src; skipping cargo test --doc (0 doc tests)\n'
			ci_record_timing step test "doc tests (none in src)" 0 PASS
		fi
	else
		RPE_REQUIRE_SAMPLES=1 ci_step test "cargo test --workspace (no coverage)" \
			cargo test --workspace --no-fail-fast
	fi
	ci_record_timing step test "coverage (skipped: $skip_coverage_tag)" 0 PASS
fi
if [[ "${partition%/*}" == 1 ]]; then
	ci_wait_shell_tests
fi
