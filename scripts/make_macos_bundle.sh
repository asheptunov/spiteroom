#!/usr/bin/env bash
#
# Assemble Spiteroom.app from an rpe-gui binary, ad-hoc sign it, and wrap
# it in a drag-to-/Applications DMG.
#
# Usage:
#   scripts/make_macos_bundle.sh --version X.Y.Z \
#     --binary <path-to-rpe-gui> --out-dir <dir>
#
# rpe-mcp, which AI agents connect to, must be next to rpe-gui.
#
# Produces:
#   <out-dir>/Spiteroom.app          (staged, signed)
#   <out-dir>/Spiteroom-X.Y.Z-<arch>.dmg
#
# The <arch> suffix is derived from the binary via `lipo -archs`: a single-slice
# binary is named for its own arch ("arm64", "x86_64"); a fat binary with more
# than one slice is named "universal". Releases are arm64-only, since `ort`
# (ONNX Runtime) dropped Intel macOS as of 2.0.0-rc.12 and
# `x86_64-apple-darwin` no longer links -- but the suffix follows the input
# rather than assuming that. The suffix is cosmetic to update clients
# (rpe_update's select_asset matches on file extension only); SHA256SUMS is
# keyed by the bare filename, so checksum the path this script prints.
#
# Not CI-specific: does not read $GITHUB_* and can be run on a maintainer Mac
# against a single-arch local build.
set -euo pipefail

version=""
binary=""
out_dir=""
models=""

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
	--models)
		models="${2:-}"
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

agent="$(dirname "$binary")/rpe-mcp"
if [[ ! -f "$agent" ]]; then
	echo "agent connection not found: $agent; build it with -p rpe-agent" >&2
	exit 2
fi

# Name the DMG for the arch the binary actually contains rather than assuming
# one. `lipo -archs` prints the slices space-separated on a single line, so more
# than one word means a fat binary. Resolved up front: a binary lipo cannot read
# is a bad input, and should fail before any signing or hdiutil work.
if ! archs="$(lipo -archs "$binary")"; then
	echo "lipo could not read $binary; not a Mach-O binary?" >&2
	exit 2
fi
read -r -a arch_slices <<<"$archs"
case ${#arch_slices[@]} in
0)
	echo "lipo reported no architectures for $binary" >&2
	exit 2
	;;
1)
	arch_suffix="${arch_slices[0]}"
	;;
*)
	arch_suffix="universal"
	;;
esac

# Resolve the plist template and brand manifest relative to this script so it
# works from any working directory.
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
plist_template="$script_dir/../macos/Info.plist"
if [[ ! -f "$plist_template" ]]; then
	echo "plist template not found: $plist_template" >&2
	exit 2
fi
eval "$(python3 "$script_dir/brand.py" --sh)"

mkdir -p "$out_dir"
# Stage the DMG contents (the .app plus the /Applications symlink) in their own
# directory so hdiutil only picks up the drag-install layout.
stage="$out_dir/dmg-stage"
rm -rf "$stage"
mkdir -p "$stage"

app="$stage/$BRAND_BUNDLE_NAME"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

python3 "$script_dir/brand.py" \
	--render-plist "$plist_template" \
	--version "$version" \
	--out "$app/Contents/Info.plist"

# install preserves the executable bit; a non-executable binary makes the app
# silently fail to launch. Naming the executable for the product sets macOS's
# NSProcessInfo.processName so winit's Application menu reads "About/Hide/Quit
# <display_name>" instead of "rpe-gui".
install -m 0755 "$binary" "$app/Contents/MacOS/$BRAND_EXECUTABLE_NAME"
install -m 0755 "$agent" "$app/Contents/MacOS/rpe-mcp"
if [[ -n "$models" ]]; then
	for file in scunet_color_real_psnr.onnx scunet_color_real_psnr.onnx.data; do
		install -m 0644 "$models/$file" "$app/Contents/Resources/$file"
	done
	for file in SCUNet-Apache-2.0.txt SCUNet-NOTICE.txt; do
		install -m 0644 "$script_dir/../assets/licenses/$file" "$app/Contents/Resources/$file"
	done
fi

# The icon Info.plist's CFBundleIconFile names. Without it the app shows the
# generic blank-document icon in Finder and the Dock.
icon="$script_dir/../assets/brand/$BRAND_MACOS_ICON_STEM.icns"
if [[ ! -f "$icon" ]]; then
	echo "brand icon not found: $icon" >&2
	exit 2
fi
install -m 0644 "$icon" "$app/Contents/Resources/$BRAND_MACOS_ICON_STEM.icns"

# Sign LAST: any modification to the bundle after signing invalidates it. Not
# --deep: sign the inner program first, then the bundle root, which covers
# CFBundleExecutable.
codesign --force --sign - "$app/Contents/MacOS/rpe-mcp"
codesign --force --sign - "$app"
codesign --verify --strict --verbose=2 "$app"

ln -sf /Applications "$stage/Applications"

# Stage hidden Finder styling assets: a combined 1x/2x HiDPI background TIFF
# and a custom volume icon. Both live in dot-prefixed paths so Finder hides
# them while keeping the volume root clean (app bundle + Applications).
dmg_bg_1x="$script_dir/../assets/brand/dmg-background.png"
dmg_bg_2x="$script_dir/../assets/brand/dmg-background@2x.png"
if [[ ! -f "$dmg_bg_1x" || ! -f "$dmg_bg_2x" ]]; then
	echo "DMG background assets not found: $dmg_bg_1x / $dmg_bg_2x" >&2
	exit 2
fi
mkdir -p "$stage/.background"
tiffutil -cathidpicheck "$dmg_bg_1x" "$dmg_bg_2x" -out "$stage/.background/background.tiff" >/dev/null
install -m 0644 "$icon" "$stage/.VolumeIcon.icns"

dmg="$out_dir/$BRAND_DISPLAY_NAME-$version-$arch_suffix.dmg"
rw_dmg="$out_dir/.$BRAND_DISPLAY_NAME-$version-$arch_suffix-rw.dmg"
mount_dir="$(mktemp -d "${TMPDIR:-/tmp}/${BRAND_SLUG}-dmg-mount.XXXXXX")"
mounted=0
cleanup_dmg() {
	if [[ "$mounted" -eq 1 ]]; then
		hdiutil detach "$mount_dir" -quiet >/dev/null 2>&1 ||
			hdiutil detach -force "$mount_dir" -quiet >/dev/null 2>&1 || true
	fi
	rm -rf "$mount_dir" "$rw_dmg"
}
trap cleanup_dmg EXIT HUP INT TERM

rm -f "$dmg" "$rw_dmg"

# Create a read-write HFS+ DMG first so we can write Finder layout metadata
# (.DS_Store with real HFS+ CNIDs for the background alias) without invoking
# Finder/AppleScript, then compress to UDZO.
# hdiutil create intermittently reports "Resource busy" on GitHub runners; retry.
attempt=1
max_attempts=3
until hdiutil create \
	-fs HFS+ \
	-volname "$BRAND_DMG_VOLUME_NAME" \
	-srcfolder "$stage" \
	-ov \
	-format UDRW \
	"$rw_dmg"; do
	if [[ $attempt -ge $max_attempts ]]; then
		echo "hdiutil create failed after $max_attempts attempts" >&2
		exit 1
	fi
	echo "hdiutil create failed (attempt $attempt); retrying..." >&2
	attempt=$((attempt + 1))
	sleep 5
done

hdiutil attach "$rw_dmg" -readwrite -noverify -noautoopen -nobrowse -mountpoint "$mount_dir" >/dev/null
mounted=1

python3 "$script_dir/style_macos_dmg.py" \
	--mount "$mount_dir" \
	--volname "$BRAND_DMG_VOLUME_NAME" \
	--app-name "$BRAND_BUNDLE_NAME" \
	--background ".background/background.tiff"

sync
hdiutil detach "$mount_dir" >/dev/null
mounted=0

hdiutil convert "$rw_dmg" -format UDZO -imagekey zlib-level=9 -ov -o "$dmg" >/dev/null
rm -f "$rw_dmg"

echo "built $dmg"
