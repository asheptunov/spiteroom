#!/usr/bin/env bash
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
ci_section "cargo-deny (supply chain)"
require_cargo_tool deny deny cargo-deny "$CARGO_DENY_VERSION"
run_or_fail deny cargo deny check bans licenses sources
cargo deny check advisories || echo "advisories reported issues (informational, non-gating)" >&2