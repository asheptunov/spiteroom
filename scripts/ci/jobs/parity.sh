#!/usr/bin/env bash
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
ci_section "parity vs Lightroom reference"
ci_step parity "fetch fixtures" fetch_fixtures parity
RPE_REQUIRE_SAMPLES=1 ci_step parity "parity_samples + micro_samples" \
	cargo test -p rpe-core --profile ci-release \
	--test parity_samples --test micro_samples -- --ignored --nocapture