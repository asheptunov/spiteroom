#!/usr/bin/env bash
set -uo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/lib.sh"
cd "$RPE_REPO_ROOT"
ci_section "cargo-deny (supply chain)"
require_cargo_tool deny deny cargo-deny "$CARGO_DENY_VERSION"
run_or_fail deny cargo deny check bans licenses sources
cargo deny check advisories || echo "advisories reported issues (informational, non-gating)" >&2

# tools/arch-budget is deliberately excluded from the product workspace, which
# also puts its dependency tree outside the check above. It is still code this
# repo builds and pins, so it gets the same policy against the same deny.toml.
run_or_fail deny cargo deny --manifest-path tools/arch-budget/Cargo.toml check bans licenses sources
cargo deny --manifest-path tools/arch-budget/Cargo.toml check advisories ||
	echo "advisories reported issues for tools/arch-budget (informational, non-gating)" >&2