#!/usr/bin/env bash
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
ci_section "CLI transcripts up to date"
run_or_fail transcripts cargo test -p rpe-cli --test cli_trycmd