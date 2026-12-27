#!/usr/bin/env bash
# Install the pinned sccache (a compile cache) and turn it on for this checkout
# and every worktree inside it. On Windows it also sets a linker that works.
# Optional, once per machine; safe to run again.
#
# Usage: scripts/setup-sccache.sh
#
# The settings go into the main checkout's .cargo/config.toml, which is not
# committed. Cargo merges config files from parent folders, so lanes under
# .claude/worktrees/ pick them up without any setting of their own.
# To undo it, delete that file or its [build] rustc-wrapper line. Nothing has to
# be rebuilt either way.
set -euo pipefail

version=0.23.0
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
die() { echo "setup-sccache: $*" >&2; exit 1; }

# Checksums of the official release archives.
exe=sccache
case "$(uname -s)-$(uname -m)" in
MINGW*-x86_64 | MSYS*-x86_64) platform=x86_64-pc-windows-msvc sha=46af930d69ee37e5a2153813d726b77597517c77a01d0744c56e2d19a4e7bc9d exe=sccache.exe ;;
Darwin-arm64) platform=aarch64-apple-darwin sha=7fb58b9f629842d2922912ba81ef27b06c41f32e2b5b44db389b4a98da55753b ;;
Darwin-x86_64) platform=x86_64-apple-darwin sha=39bb185430daf7bb3fce6e1ddc5be4d97a1cb6824031818d29a1e10ebd1ebf37 ;;
Linux-x86_64) platform=x86_64-unknown-linux-musl sha=14a7dbbc66390341a5107c442d01e2c79b384d9730eaa5e480c7fbb75133fecb ;;
Linux-aarch64) platform=aarch64-unknown-linux-musl sha=1fbb6f1e11cd2ffff123b448c45d4b436f79f308a7134a9f1bfb3f1138109007 ;;
*) die "no pinned sccache build for $(uname -s) $(uname -m)" ;;
esac

# Forward slashes and a drive letter on Windows, as cargo's TOML needs.
native_path() { if command -v cygpath >/dev/null 2>&1; then cygpath -m "$1"; else printf '%s\n' "$1"; fi; }

cargo_home="${CARGO_HOME:-$HOME/.cargo}"
! command -v cygpath >/dev/null 2>&1 || cargo_home="$(cygpath -u "$cargo_home")"
bin="$cargo_home/bin/$exe"

if [[ "$("$bin" --version 2>/dev/null || true)" == "sccache $version" ]]; then
	echo "sccache $version already installed"
else
	tmp="$(mktemp -d)"
	trap 'rm -rf "$tmp"' EXIT
	name="sccache-v$version-$platform"
	curl -fsSL --retry 3 -o "$tmp/sccache.tar.gz" \
		"https://github.com/mozilla/sccache/releases/download/v$version/$name.tar.gz"
	if command -v sha256sum >/dev/null 2>&1; then
		got="$(sha256sum <"$tmp/sccache.tar.gz")"
	else
		got="$(shasum -a 256 <"$tmp/sccache.tar.gz")"
	fi
	[[ "${got%% *}" == "$sha" ]] || die "checksum mismatch for $name.tar.gz; nothing was installed"
	tar -xzf "$tmp/sccache.tar.gz" -C "$tmp"
	mkdir -p "$cargo_home/bin"
	# A running server keeps the old program open, which blocks replacing it on Windows.
	[[ ! -e "$bin" ]] || "$bin" --stop-server >/dev/null 2>&1 || true
	cp "$tmp/$name/$exe" "$bin"
	chmod +x "$bin"
	echo "installed sccache $version to $bin"
fi

common_dir="$(cd "$repo_root" && cd "$(git rev-parse --git-common-dir)" && pwd)"
main_checkout="$(dirname "$common_dir")"
config="$main_checkout/.cargo/config.toml"

mingw_clang=
case "$platform" in
*-windows-*)
	mingw_clang="$(command -v x86_64-w64-mingw32-clang || true)"
	[[ -n "$mingw_clang" ]] || echo "llvm-mingw is not on PATH, so no linker was set. With the windows-gnu toolchain, many tests will crash. See CONTRIBUTING.md." >&2
	;;
esac

settings() {
	# An absolute path keeps builds working in shells without cargo's bin on PATH.
	# CLIENT_SIDE compiles under cargo's own job limit, not in sccache's server.
	# PROC_MACROS and INCREMENTAL also store macro crates and our own crates.
	# BASEDIRS_GIT_ROOT lets worktrees share results. VERBATIM_ENV_DEPS keeps
	# crates apart when their code contains the path of their own worktree;
	# without it a test could read another worktree's files.
	# sccache counts CARGO_TERM_COLOR as part of a compile. ci-local.sh sets it and
	# a plain cargo command does not, so without one fixed value they share nothing.
	# Only the compiler sees this value; cargo's own output keeps its colors.
	cat <<TOML
[build]
rustc-wrapper = "$(native_path "$bin")"

[env]
SCCACHE_DIR = "$(native_path "$HOME/.cache/sccache")"
SCCACHE_CACHE_SIZE = "20G"
SCCACHE_CLIENT_SIDE = "1"
SCCACHE_CACHE_PROC_MACROS = "1"
SCCACHE_ALLOW_INCREMENTAL = "cache"
SCCACHE_BASEDIRS_GIT_ROOT = "true"
SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS = "CARGO_MANIFEST_DIR,CARGO_MANIFEST_PATH"
CARGO_TERM_COLOR = { value = "auto", force = true }
TOML
	# Rust's windows-gnu toolchain links with its own GNU ld, which leaves some
	# Windows functions out of the import table. Programs then crash when they call
	# one. llvm-mingw's compiler links with LLD instead, which gets it right.
	if [[ -n "$mingw_clang" ]]; then
		cat <<TOML

[target.x86_64-pc-windows-gnu]
linker = "$(native_path "$mingw_clang")"
TOML
	fi
}

if [[ ! -e "$config" ]]; then
	mkdir -p "$(dirname "$config")"
	{
		echo "# Machine-local, not committed. Written by scripts/setup-sccache.sh."
		# The shortcuts CONTRIBUTING.md describes (cargo gui, cargo rpe) need this line.
		[[ ! -e "$main_checkout/.cargo/aliases.toml" ]] || echo 'include = ["aliases.toml"]'
		echo
		settings
	} >"$config"
	echo "sccache is now on for $main_checkout and the worktrees inside it ($config)"
elif grep -q '^[[:space:]]*SCCACHE_BASEDIRS_GIT_ROOT' "$config"; then
	echo "sccache is already set up in $config"
else
	echo "$config already exists, so it was left alone. Merge these settings into it:"
	echo
	settings
fi
