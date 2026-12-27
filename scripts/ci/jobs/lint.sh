#!/usr/bin/env bash
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
ci_section "lint (fmt + clippy)"
ci_step lint "cargo fmt" cargo fmt --all --check
ci_step lint "cargo clippy" cargo clippy --workspace --all-targets -- -D warnings