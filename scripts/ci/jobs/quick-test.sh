#!/usr/bin/env bash
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
ci_section "quick-test (workspace tests without fixtures or coverage)"
run_or_fail quick-test bash scripts/test_reap_lanes.sh
run_or_fail quick-test bash scripts/test_check_hooks.sh
run_or_fail quick-test bash scripts/test_make_macos_bundle.sh
run_or_fail quick-test bash scripts/test_cpu_semaphore.sh
# One failure must not hide the results of the crates tested after it.
run_or_fail quick-test cargo test --workspace --no-fail-fast
