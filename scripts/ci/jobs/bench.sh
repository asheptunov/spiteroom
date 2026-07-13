#!/usr/bin/env bash
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
ci_section "bench (decode + render timings)"
artifact_dir="${RPE_CI_ARTIFACT_DIR:-$RPE_REPO_ROOT}"
mkdir -p "$artifact_dir"
fetch_fixtures bench
RPE_REQUIRE_SAMPLES=1 cargo bench -p rpe-core --bench pipeline -- \
	--warm-up-time 1 --measurement-time 3 --sample-size 10 --save-baseline ci \
	| tee "$artifact_dir/bench.log"
status=${PIPESTATUS[0]}
[[ $status -eq 0 ]] || ci_fail bench "cargo bench -p rpe-core --bench pipeline"