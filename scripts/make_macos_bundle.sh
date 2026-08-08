#!/usr/bin/env bash
#
# Assemble RawPhotoEditor.app from a (universal) rpe-gui binary, ad-hoc sign it,
# and wrap it in a drag-to-/Applications DMG.
#
# Usage:
#   scripts/make_macos_bundle.sh --version X.Y.Z \
#     --binary <path-to-rpe-gui> --out-dir <dir>
#
# Produces:
#   <out-dir>/RawPhotoEditor.app          (staged, signed)
#   <out-dir>/RawPhotoEditor-X.Y.Z-universal.dmg
#
# NOTE: the "-universal" suffix is hardcoded and is now a misnomer. `ort` (ONNX
# Runtime) dropped Intel macOS, so releases build arm64-only and the operator
# renames the output to "-arm64.dmg" afterwards (see the "Known divergences"
# section of .claude/skills/release-rpe/SKILL.md). The suffix is cosmetic to
# update clients — rpe_update's select_asset matches on file extension only —
# but SHA256SUMS must be generated from the final filename. If you fix this to
# derive the suffix from `lipo -archs`, update that skill and release.yml too.
# Tracked in #399.
#
# Not CI-specific: does not read $GITHUB_* and can be run on a maintainer Mac
# against a single-arch local build.
set -euo pipefail

version=""
binary=""
out_dir=""

while [[ $# -gt 0 ]]; do
	case "$1" in
	--version)
		version="${2:-}"
		shift 2
		;;
	--binary)
		binary="${2:-}"
		shift 2
		;;
	--out-dir)
		out_dir="${2:-}"
		shift 2
		;;
	*)
		echo "unknown argument: $1" >&2
		exit 2
		;;
	esac
done

if [[ -z "$version" || -z "$binary" || -z "$out_dir" ]]; then
	echo "usage: $0 --version X.Y.Z --binary <path> --out-dir <dir>" >&2
	exit 2
fi

if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
	echo "version must be X.Y.Z; got $version" >&2
	exit 2
fi

if [[ ! -f "$binary" ]]; then
	echo "binary not found: $binary" >&2
	exit 2
fi

# Resolve the plist template relative to this script so the script works from
# any working directory.
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
plist_template="$script_dir/../macos/Info.plist"
if [[ ! -f "$plist_template" ]]; then
	echo "plist template not found: $plist_template" >&2
	exit 2
fi

mkdir -p "$out_dir"
# Stage the DMG contents (the .app plus the /Applications symlink) in their own
# directory so hdiutil only picks up the drag-install layout.
stage="$out_dir/dmg-stage"
rm -rf "$stage"
mkdir -p "$stage"

app="$stage/RawPhotoEditor.app"
mkdir -p "$app/Contents/MacOS"

sed "s/__PRODUCT_VERSION__/$version/g" "$plist_template" >"$app/Contents/Info.plist"

# Fail loudly if any placeholder survived substitution (e.g. template drift).
if grep -q "__PRODUCT_VERSION__" "$app/Contents/Info.plist"; then
	echo "unsubstituted __PRODUCT_VERSION__ remains in Info.plist" >&2
	exit 1
fi

# install preserves the executable bit; a non-executable binary makes the app
# silently fail to launch.
install -m 0755 "$binary" "$app/Contents/MacOS/rpe-gui"

# Sign LAST: any modification to the bundle after signing invalidates it. Not
# --deep: the bundle has exactly one Mach-O, so ad-hoc signing the bundle root
# is sufficient.
codesign --force --sign - "$app"
codesign --verify --strict --verbose=2 "$app"

ln -sf /Applications "$stage/Applications"

dmg="$out_dir/RawPhotoEditor-$version-universal.dmg"
rm -f "$dmg"

# hdiutil create intermittently reports "Resource busy" on GitHub runners; retry.
attempt=1
max_attempts=3
until hdiutil create \
	-volname RawPhotoEditor \
	-srcfolder "$stage" \
	-ov \
	-format UDZO \
	"$dmg"; do
	if [[ $attempt -ge $max_attempts ]]; then
		echo "hdiutil create failed after $max_attempts attempts" >&2
		exit 1
	fi
	echo "hdiutil create failed (attempt $attempt); retrying..." >&2
	attempt=$((attempt + 1))
	sleep 5
done

echo "built $dmg"
