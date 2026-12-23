#!/usr/bin/env bash
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
ci_section "CLI transcripts up to date"
if [[ "${RPE_CLI_TRYCMD_DONE:-0}" == 1 ]]; then
	printf '[transcripts] cli_trycmd already passed in workspace tests; skipping duplicate run\n'
	ci_record_timing step transcripts "cli_trycmd (covered by test)" 0 PASS
else
	ci_step transcripts "cargo test cli_trycmd" cargo test -p rpe-cli --test cli_trycmd
fi

ci_section "fetch-sample.sh fixture verification"
ci_step transcripts "shell: test_fetch_sample.sh" bash scripts/test_fetch_sample.sh