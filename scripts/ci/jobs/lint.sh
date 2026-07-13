#!/usr/bin/env bash
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
ci_section "lint (fmt + clippy)"
run_or_fail lint cargo fmt --all --check
run_or_fail lint cargo clippy --workspace --all-targets