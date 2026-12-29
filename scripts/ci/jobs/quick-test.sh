#!/usr/bin/env bash
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
ci_section "quick-test (workspace tests without fixtures or coverage)"
trap 'ci_cleanup_shell_tests' EXIT HUP INT TERM
ci_start_shell_tests quick-test \
	scripts/test_reap_lanes.sh \
	scripts/test_check_hooks.sh \
	scripts/test_make_macos_bundle.sh \
	scripts/test_cpu_semaphore.sh \
	scripts/test_toolchain_warning.sh \
	scripts/test_setup_sccache.sh \
	scripts/test_setup.sh
# One failure must not hide the results of the crates tested after it.
ci_step quick-test "cargo test --workspace" cargo test --workspace --no-fail-fast
ci_wait_shell_tests
