#!/usr/bin/env bash
# Hermetic black-box tests for scripts/make_macos_bundle.sh's DMG naming.
#
# The naming is the part that shipped wrong: the script hardcoded "-universal"
# regardless of the binary, and v0.2.0 was released by renaming the output by
# hand. The suffix must now follow `lipo -archs` (#430).
#
# The macOS-only tools the script shells out to (lipo, codesign, hdiutil) are
# stubbed onto PATH, so these cases run on any platform CI uses. That is the
# point: the naming logic is plain bash and shouldn't need a Mac to regress-test.
# The stubs deliberately do not emulate signing or disk-image creation -- what's
# asserted is the filename the script chooses and the input validation around it.
set -uo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
script="$repo_root/scripts/make_macos_bundle.sh"
eval "$(python3 "$repo_root/scripts/brand.py" --sh)"
tmp="$(mktemp -d "${RPE_TEST_TMPDIR:-/tmp}/rpe-macos-bundle-tests.XXXXXX")" || exit 1
failures=0
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

fail() { printf 'FAIL: %s\n' "$*" >&2; failures=$((failures + 1)); }
expect_status() { [[ "$LAST_STATUS" -eq "$2" ]] || fail "$1: expected status $2, got $LAST_STATUS ($LAST_OUTPUT)"; }
expect_contains() { case "$2" in *"$3"*) ;; *) fail "$1: missing '$3' in '$2'" ;; esac; }

# A PATH shim directory whose `lipo` reports $1 and (if $2 is given) exits $2.
# codesign, tiffutil, and xattr are minimal stubs; hdiutil emulates the UDRW
# create -> attach -> detach -> UDZO convert flow on local directories so the
# whole packaging script (including style_macos_dmg.py) can be exercised on any OS.
make_stubs() {
	local dir="$1" lipo_out="$2" lipo_status="${3:-0}"
	mkdir -p "$dir"
	{
		echo '#!/usr/bin/env bash'
		# Only -archs is stubbed; any other invocation is a test bug, not a
		# silent pass.
		echo '[[ "${1:-}" == "-archs" ]] || { echo "unexpected lipo args: $*" >&2; exit 64; }'
		# Single line, like the real `lipo -archs` (it is `-info` that wraps).
		# The script reads one line, so a multi-line stub would not model it.
		echo "echo '$lipo_out'"
		echo "exit $lipo_status"
	} >"$dir/lipo"
	{
		echo '#!/usr/bin/env bash'
		echo 'exit 0'
	} >"$dir/codesign"
	{
		echo '#!/usr/bin/env bash'
		# tiffutil -cathidpicheck <1x> <2x> -out <dest>
		echo 'out=""'
		echo 'while [[ $# -gt 0 ]]; do if [[ "$1" == "-out" ]]; then out="$2"; shift 2; else shift; fi; done'
		echo '[[ -n "$out" ]] || { echo "tiffutil stub missing -out" >&2; exit 64; }'
		echo 'echo "stub hidpi tiff" >"$out"'
	} >"$dir/tiffutil"
	{
		echo '#!/usr/bin/env bash'
		echo 'exit 0'
	} >"$dir/xattr"
	{
		echo '#!/usr/bin/env bash'
		echo 'set -euo pipefail'
		echo 'sub="${1:-}"; shift || true'
		echo 'case "$sub" in'
		echo 'create)'
		echo '  src=""; last=""'
		echo '  while [[ $# -gt 0 ]]; do'
		echo '    if [[ "$1" == "-srcfolder" ]]; then src="$2"; shift 2; else last="$1"; shift; fi'
		echo '  done'
		echo '  printf "%s\n" "$src" >"$last"'
		echo '  ;;'
		echo 'attach)'
		echo '  rw="$1"; shift; mnt=""'
		echo '  while [[ $# -gt 0 ]]; do'
		echo '    if [[ "$1" == "-mountpoint" ]]; then mnt="$2"; shift 2; else shift; fi'
		echo '  done'
		echo '  src="$(cat "$rw")"'
		echo '  cp -R "$src/." "$mnt/"'
		echo '  ;;'
		echo 'detach)'
		echo '  exit 0'
		echo '  ;;'
		echo 'convert)'
		echo '  out=""'
		echo '  while [[ $# -gt 0 ]]; do'
		echo '    if [[ "$1" == "-o" ]]; then out="$2"; shift 2; else shift; fi'
		echo '  done'
		echo '  echo "stub dmg" >"$out"'
		echo '  ;;'
		echo '*)'
		echo '  echo "unexpected hdiutil subcommand: $sub" >&2; exit 64'
		echo '  ;;'
		echo 'esac'
	} >"$dir/hdiutil"
	# The script's only `ln` is the /Applications drag-target symlink, whose
	# target exists on macOS alone; a plain file stands in for it here.
	{
		echo '#!/usr/bin/env bash'
		echo 'for last; do :; done'
		echo 'echo "stub /Applications symlink" >"$last"'
	} >"$dir/ln"
	chmod +x "$dir/lipo" "$dir/codesign" "$dir/tiffutil" "$dir/xattr" "$dir/hdiutil" "$dir/ln"
}

# Run the script with stubs ahead of the real PATH. Returns the out-dir so a
# case can inspect what was produced.
run_bundle() {
	local name="$1" lipo_out="$2" lipo_status="${3:-0}"
	local case_dir="$tmp/$name"
	mkdir -p "$case_dir"
	make_stubs "$case_dir/bin" "$lipo_out" "$lipo_status"
	printf 'not a real Mach-O\n' >"$case_dir/rpe-gui"
	[[ -n "${NO_AGENT:-}" ]] || printf 'not a real Mach-O\n' >"$case_dir/rpe-mcp"
	OUT_DIR="$case_dir/out"
	mkdir -p "$case_dir/models"
	printf graph >"$case_dir/models/scunet_color_real_psnr.onnx"
	printf weights >"$case_dir/models/scunet_color_real_psnr.onnx.data"
	LAST_OUTPUT="$(PATH="$case_dir/bin:$PATH" bash "$script" \
		--version 9.9.9 \
		--binary "$case_dir/rpe-gui" \
		--models "$case_dir/models" --out-dir "$OUT_DIR" 2>&1)"
	LAST_STATUS=$?
}

# --- a single-slice binary is named for that slice -------------------------
run_bundle arm64 arm64
expect_status "arm64 build succeeds" 0
bundle="$OUT_DIR/dmg-stage/$BRAND_BUNDLE_NAME"
resources="$bundle/Contents/Resources"
for file in scunet_color_real_psnr.onnx scunet_color_real_psnr.onnx.data SCUNet-Apache-2.0.txt SCUNet-NOTICE.txt; do
	[[ -s "$resources/$file" ]] || fail "missing model or notice: $file"
done
[[ -x "$bundle/Contents/MacOS/$BRAND_EXECUTABLE_NAME" ]] ||
	fail "bundled executable must be named $BRAND_EXECUTABLE_NAME"
[[ ! -e "$bundle/Contents/MacOS/rpe-gui" ]] ||
	fail "internal rpe-gui executable name must not ship inside the .app bundle"
plist="$bundle/Contents/Info.plist"
grep -q "<string>$BRAND_EXECUTABLE_NAME</string>" "$plist" ||
	fail "Info.plist missing CFBundleExecutable $BRAND_EXECUTABLE_NAME"
grep -q "<string>$BRAND_DISPLAY_NAME</string>" "$plist" ||
	fail "Info.plist missing CFBundleName/DisplayName $BRAND_DISPLAY_NAME"
grep -q "<string>$BRAND_MACOS_BUNDLE_ID</string>" "$plist" ||
	fail "Info.plist missing CFBundleIdentifier $BRAND_MACOS_BUNDLE_ID"
! grep -qE '__[A-Z0-9_]+__' "$plist" ||
	fail "Info.plist contains unsubstituted placeholders"
[[ -s "$OUT_DIR/dmg-stage/.background/background.tiff" ]] ||
	fail "missing staged DMG background TIFF"
[[ -s "$OUT_DIR/dmg-stage/.VolumeIcon.icns" ]] ||
	fail "missing staged DMG volume icon"
[[ -f "$OUT_DIR/$BRAND_DISPLAY_NAME-9.9.9-arm64.dmg" ]] ||
	fail "arm64 binary must produce -arm64.dmg, got: $(ls "$OUT_DIR" 2>&1)"

run_bundle x86_64 x86_64
expect_status "x86_64 build succeeds" 0
[[ -f "$OUT_DIR/$BRAND_DISPLAY_NAME-9.9.9-x86_64.dmg" ]] ||
	fail "x86_64 binary must produce -x86_64.dmg, got: $(ls "$OUT_DIR" 2>&1)"

[[ -f "$OUT_DIR/dmg-stage/$BRAND_BUNDLE_NAME/Contents/MacOS/rpe-mcp" ]] ||
	fail "the app must include the agent connection"

NO_AGENT=1 run_bundle noagent arm64
expect_status "a missing agent connection is a usage error" 2
expect_contains "a missing agent connection explains itself" "$LAST_OUTPUT" "agent connection not found"

# --- a fat binary keeps the "universal" name -------------------------------
run_bundle fat "x86_64 arm64"
expect_status "fat build succeeds" 0
[[ -f "$OUT_DIR/$BRAND_DISPLAY_NAME-9.9.9-universal.dmg" ]] ||
	fail "multi-slice binary must produce -universal.dmg, got: $(ls "$OUT_DIR" 2>&1)"

# --- an unreadable binary fails before any bundling work -------------------
run_bundle unreadable "" 1
expect_status "unreadable binary is a usage error" 2
expect_contains "unreadable binary explains itself" "$LAST_OUTPUT" "lipo could not read"
# Arch resolution runs before `mkdir -p "$out_dir"`, so a bad binary must leave
# no out-dir at all. Asserting the absence of dmg-stage alone would pass
# vacuously and stop catching a regression that moved the check later.
[[ ! -e "$OUT_DIR" ]] ||
	fail "must not create the out-dir for a binary lipo cannot read: $(ls -a "$OUT_DIR" 2>&1)"

# lipo exiting 0 with no architectures is not a real lipo, but the guard is
# cheap and an empty suffix would silently ship "Spiteroom-9.9.9-.dmg".
run_bundle noarchs "" 0
expect_status "empty arch list is a usage error" 2
expect_contains "empty arch list explains itself" "$LAST_OUTPUT" "no architectures"

# --- Brand manifest and DMG .DS_Store / Alias v2 unit tests ----------------
if ! python3 "$repo_root/scripts/test_brand.py" >/dev/null 2>&1; then
	python3 "$repo_root/scripts/test_brand.py" >&2 || true
	fail "test_brand.py failed"
fi
if ! python3 "$repo_root/scripts/test_style_macos_dmg.py" >/dev/null 2>&1; then
	python3 "$repo_root/scripts/test_style_macos_dmg.py" >&2 || true
	fail "test_style_macos_dmg.py failed"
fi

if [[ "$failures" -eq 0 ]]; then
	echo "all make_macos_bundle tests passed"
	exit 0
fi
printf '%d make_macos_bundle test(s) failed\n' "$failures" >&2
exit 1
