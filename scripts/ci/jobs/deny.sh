#!/usr/bin/env bash
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
ci_section "cargo-deny (supply chain)"
require_cargo_tool deny deny cargo-deny "$CARGO_DENY_VERSION"
ci_step deny "workspace bans/licenses/sources" cargo deny check bans licenses sources
t0="$SECONDS"
cargo deny check advisories || echo "advisories reported issues (informational, non-gating)" >&2
ci_record_timing step deny "workspace advisories (info)" "$((SECONDS - t0))" "PASS"

# tools/arch-budget is deliberately excluded from the product workspace, which
# also puts its dependency tree outside the check above. It is still code this
# repo builds and pins, so it gets the same policy against the same deny.toml.
ci_step deny "arch-budget bans/licenses/sources" cargo deny --manifest-path tools/arch-budget/Cargo.toml check bans licenses sources
t0="$SECONDS"
cargo deny --manifest-path tools/arch-budget/Cargo.toml check advisories ||
	echo "advisories reported issues for tools/arch-budget (informational, non-gating)" >&2
ci_record_timing step deny "arch-budget advisories (info)" "$((SECONDS - t0))" "PASS"