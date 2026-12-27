#!/usr/bin/env bash
# Hermetic tests for rpe_warn_toolchain_mismatch in scripts/ci/lib.sh. cargo and
# rustc are stubs, so nothing here depends on the installed toolchains.
set -uo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
tmp="$(mktemp -d "${RPE_TEST_TMPDIR:-/tmp}/rpe-toolchain-tests.XXXXXX")" || exit 1
failures=0
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

fail() { printf 'FAIL: %s\n' "$*" >&2; failures=$((failures + 1)); }
expect_empty() { [[ -z "$2" ]] || fail "$1: expected no output, got '$2'"; }
expect_contains() { case "$2" in *"$3"*) ;; *) fail "$1: missing '$3' in '$2'" ;; esac; }
expect_not_contains() { case "$2" in *"$3"*) fail "$1: unexpected '$3' in '$2'" ;; esac; }

# built_with DIR RELEASE HOST: write the cache file cargo leaves in a target dir,
# including a second entry, which has no host and must not confuse the parser.
built_with() {
	mkdir -p "$1"
	printf '%s' '{"rustc_fingerprint":1,"outputs":{"1":{"success":true,"status":"","code":0,"stdout":"rustc '"$2"' (31fca3adb 2026-06-26)\nbinary: rustc\ncommit-date: 2026-06-26\nhost: '"$3"'\nrelease: '"$2"'\nLLVM version: 22.1.2\n","stderr":""},"2":{"success":true,"status":"","code":0,"stdout":"___.exe\nlib___.rlib\ntarget_arch=\"x86_64\"\n","stderr":""}},"successes":{}}' >"$1/.rustc_info.json"
}

# warn RELEASE HOST [TARGET_DIR]: run the check as if rustc were RELEASE/HOST.
# Without TARGET_DIR the location comes from the `cargo metadata` stub.
warn() {
	(
		unset CARGO_TARGET_DIR
		[[ -z "${3:-}" ]] || export CARGO_TARGET_DIR="$3"
		# shellcheck disable=SC1091
		source "$repo_root/scripts/ci/lib.sh"
		RPE_REPO_ROOT="$tmp/repo"
		eval "rustc() { printf 'rustc $1\nbinary: rustc\nhost: $2\nrelease: $1\nLLVM version: 22.1.2\n'; }"
		cargo() { printf '%s\n' "$metadata"; }
		rpe_warn_toolchain_mismatch
	) 2>&1
}

gnu=x86_64-pc-windows-gnu
llvm=x86_64-pc-windows-gnullvm
metadata=""

built_with "$tmp/llvm" 1.96.1 "$llvm"
expect_empty "same toolchain" "$(warn 1.96.1 "$llvm" "$tmp/llvm")"
expect_empty "target dir never built" "$(warn 1.96.1 "$gnu" "$tmp/absent")"

got="$(warn 1.96.1 "$gnu" "$tmp/llvm")"
expect_contains "other host names the old toolchain" "$got" "last built with 1.96.1-$llvm"
expect_contains "other host names the new toolchain" "$got" "uses 1.96.1-$gnu,"
expect_contains "other host says how to reuse it" "$got" "RUSTUP_TOOLCHAIN=1.96.1-$llvm"

# After a version bump, going back to the old compiler is not the fix.
got="$(warn 1.97.0 "$llvm" "$tmp/llvm")"
expect_contains "version bump warns" "$got" "everything will be rebuilt"
expect_not_contains "version bump suggests no downgrade" "$got" "RUSTUP_TOOLCHAIN"

# A cache file cargo changed the format of, or truncated, must stay silent.
mkdir -p "$tmp/garbage"
printf '{"outputs":' >"$tmp/garbage/.rustc_info.json"
expect_empty "unreadable cache file" "$(warn 1.96.1 "$gnu" "$tmp/garbage")"

# The lane's configured target dir, as cargo reports it (JSON-escaped on Windows).
built_with "$tmp/lane target" 1.96.1 "$llvm"
escaped="$tmp/lane target"
if command -v cygpath >/dev/null 2>&1; then
	escaped="$(cygpath -w "$escaped")"
	escaped="${escaped//\\/\\\\}"
fi
metadata='{"packages":[],"target_directory":"'"$escaped"'","version":1}'
expect_contains "target dir from cargo metadata" "$(warn 1.96.1 "$gnu")" "last built with 1.96.1-$llvm"

# No answer from cargo: fall back to <repo>/target.
metadata=""
built_with "$tmp/repo/target" 1.96.1 "$llvm"
expect_contains "default target dir" "$(warn 1.96.1 "$gnu")" "last built with 1.96.1-$llvm"

if [[ $failures -gt 0 ]]; then
	printf '%s test(s) failed\n' "$failures" >&2
	exit 1
fi
printf 'all toolchain-warning tests passed\n'
