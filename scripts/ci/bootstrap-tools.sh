#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
source "$repo_root/scripts/ci/tool-versions.env"
source "$repo_root/scripts/ci/python.sh"

have_cargo_tool() {
	local subcommand="$1" expected="$2"
	cargo "$subcommand" --version 2>/dev/null | grep -Eq "(^| )${expected}($| )"
}

have_diff_cover() {
	local py="$1"
	"$py" - "$DIFF_COVER_VERSION" <<'PY'
import importlib.metadata
import sys

want = sys.argv[1]
try:
    got = importlib.metadata.version("diff-cover")
except importlib.metadata.PackageNotFoundError:
    sys.exit(1)
sys.exit(0 if got == want else 1)
PY
}

PY="$(resolve_python 3 10)" || {
	echo "no python3 >= 3.10 found; install Python before bootstrapping diff-cover" >&2
	exit 1
}

rustup component add rustfmt clippy llvm-tools-preview

if have_cargo_tool llvm-cov "$CARGO_LLVM_COV_VERSION"; then
	echo "cargo-llvm-cov $CARGO_LLVM_COV_VERSION already installed"
else
	cargo install cargo-llvm-cov --version "$CARGO_LLVM_COV_VERSION" --locked
fi

if have_cargo_tool deny "$CARGO_DENY_VERSION"; then
	echo "cargo-deny $CARGO_DENY_VERSION already installed"
else
	cargo install cargo-deny --version "$CARGO_DENY_VERSION" --locked
fi

if have_diff_cover "$PY"; then
	echo "diff-cover $DIFF_COVER_VERSION already installed"
else
	"$PY" -m pip install --user "diff-cover==$DIFF_COVER_VERSION"
fi

# Point core.hooksPath at scripts/hooks so the pre-push PR gate actually runs.
# Bootstrapping is the one place guaranteed to run on a fresh clone, and a
# hooksPath left dangling disables every hook without a word from git.
"$repo_root/scripts/ci/check-hooks.sh" --install
