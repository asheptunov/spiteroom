#!/usr/bin/env bash
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
ci_section "CLI transcripts up to date"
run_or_fail transcripts cargo test -p rpe-cli --test cli_trycmd

ci_section "fetch-sample.sh fixture verification"
run_or_fail transcripts bash scripts/test_fetch_sample.sh