#!/usr/bin/env bash
# Hermetic tests for scripts/setup-sccache.sh. curl and sccache are stubs, so
# nothing is downloaded and the machine's real cargo setup is never touched.
set -uo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
tmp="$(mktemp -d "${RPE_TEST_TMPDIR:-/tmp}/rpe-sccache-tests.XXXXXX")" || exit 1
failures=0
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

fail() { printf 'FAIL: %s\n' "$*" >&2; failures=$((failures + 1)); }
expect_contains() { case "$2" in *"$3"*) ;; *) fail "$1: missing '$3' in '$2'" ;; esac; }

version="$(sed -n 's/^version=//p' "$repo_root/scripts/setup-sccache.sh")"

# new_repo NAME: a main checkout with one lane, both holding the script.
new_repo() {
	local r="$tmp/$1"
	mkdir -p "$r/scripts" "$r/.cargo" "$r-home" "$r-cargo/bin"
	cp "$repo_root/scripts/setup-sccache.sh" "$r/scripts/"
	echo '[alias]' >"$r/.cargo/aliases.toml"
	git -C "$r" init -q
	git -C "$r" add -A
	git -C "$r" -c user.name=t -c user.email=t@example.invalid commit -qm init
	git -C "$r" worktree add -q "$r/.claude/worktrees/lane" -b lane 2>/dev/null
}
# with_sccache NAME: pretend the pinned version is installed already.
with_sccache() {
	local exe=sccache
	! command -v cygpath >/dev/null 2>&1 || exe=sccache.exe
	printf '#!/bin/sh\necho "sccache %s"\n' "$version" >"$tmp/$1-cargo/bin/$exe"
	chmod +x "$tmp/$1-cargo/bin/$exe"
}
run_setup() { HOME="$tmp/$1-home" CARGO_HOME="$tmp/$1-cargo" PATH="$tmp/stubs:$PATH" bash "$2/scripts/setup-sccache.sh" 2>&1; }

mkdir -p "$tmp/stubs"
# curl stub: write a file that cannot match the pinned checksum.
cat >"$tmp/stubs/curl" <<'STUB'
#!/usr/bin/env bash
while (($#)); do [[ "$1" == -o ]] && echo tampered >"$2"; shift; done
STUB
chmod +x "$tmp/stubs/curl"
printf '#!/bin/sh\n' >"$tmp/stubs/x86_64-w64-mingw32-clang"
chmod +x "$tmp/stubs/x86_64-w64-mingw32-clang"

# Run from a lane, the settings must land in the main checkout, where every lane
# inherits them.
new_repo fresh
with_sccache fresh
out="$(run_setup fresh "$tmp/fresh/.claude/worktrees/lane")" || fail "fresh: exited non-zero: $out"
config="$(cat "$tmp/fresh/.cargo/config.toml" 2>/dev/null)"
expect_contains "fresh: turns the wrapper on" "$config" 'rustc-wrapper = "'
expect_contains "fresh: keeps the cargo aliases" "$config" 'include = ["aliases.toml"]'
expect_contains "fresh: shares builds between ci-local and plain cargo" "$config" 'CARGO_TERM_COLOR = { value = "auto", force = true }'
expect_contains "fresh: keeps worktree paths apart" "$config" 'VERBATIM_ENV_DEPS = "CARGO_MANIFEST_DIR,CARGO_MANIFEST_PATH"'
if command -v cygpath >/dev/null 2>&1; then
	expect_contains "fresh: sets a working linker on Windows" "$config" "linker = \"$(cygpath -m "$tmp/stubs/x86_64-w64-mingw32-clang")"
else
	case "$config" in *linker*) fail "fresh: set a linker outside Windows" ;; esac
fi
[[ ! -e "$tmp/fresh/.claude/worktrees/lane/.cargo/config.toml" ]] || fail "fresh: wrote a config into the lane"

# A second run changes nothing.
out="$(run_setup fresh "$tmp/fresh")" || fail "again: exited non-zero: $out"
expect_contains "again: says so" "$out" "already set up"
[[ "$(cat "$tmp/fresh/.cargo/config.toml")" == "$config" ]] || fail "again: rewrote the config"

# Someone's own config is never edited.
new_repo own
with_sccache own
printf '[build]\njobs = 3\n' >"$tmp/own/.cargo/config.toml"
out="$(run_setup own "$tmp/own")" || fail "own config: exited non-zero: $out"
expect_contains "own config: prints the settings" "$out" 'SCCACHE_BASEDIRS_GIT_ROOT = "true"'
[[ "$(cat "$tmp/own/.cargo/config.toml")" == $'[build]\njobs = 3' ]] || fail "own config: was changed"

# A download that does not match the checksum installs nothing.
new_repo bad
if out="$(run_setup bad "$tmp/bad")"; then fail "bad download: succeeded"; fi
expect_contains "bad download: says why" "$out" "checksum mismatch"
[[ -z "$(ls "$tmp/bad-cargo/bin")" ]] || fail "bad download: installed something"
[[ ! -e "$tmp/bad/.cargo/config.toml" ]] || fail "bad download: turned the wrapper on"

if ((failures)); then
	printf '%d test(s) failed\n' "$failures" >&2
	exit 1
fi
echo "all setup-sccache tests passed"
