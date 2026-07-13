#!/usr/bin/env bash
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
ci_section "parity vs Lightroom reference"
fetch_fixtures parity
RPE_REQUIRE_SAMPLES=1 run_or_fail parity cargo test -p rpe-core --release \
	--test parity_samples -- --ignored --nocapture
RPE_REQUIRE_SAMPLES=1 run_or_fail parity cargo test -p rpe-core --release \
	--test micro_samples -- --ignored --nocapture