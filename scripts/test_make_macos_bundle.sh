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
tmp="$(mktemp -d "${RPE_TEST_TMPDIR:-/tmp}/rpe-macos-bundle-tests.XXXXXX")" || exit 1
failures=0
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

fail() { printf 'FAIL: %s\n' "$*" >&2; failures=$((failures + 1)); }
expect_status() { [[ "$LAST_STATUS" -eq "$2" ]] || fail "$1: expected status $2, got $LAST_STATUS ($LAST_OUTPUT)"; }
expect_contains() { case "$2" in *"$3"*) ;; *) fail "$1: missing '$3' in '$2'" ;; esac; }

# A PATH shim directory whose `lipo` reports $1 and (if $2 is given) exits $2.
# codesign is a no-op; hdiutil creates the file named by its last argument so
# the "did the script name it right" assertion has something to look at.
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
		# hdiutil create ... <dmg>: the image path is the final argument.
		echo 'for last; do :; done'
		echo 'echo "stub dmg" >"$last"'
	} >"$dir/hdiutil"
	# The script's only `ln` is the /Applications drag-target symlink, whose
	# target exists on macOS alone; a plain file stands in for it here.
	{
		echo '#!/usr/bin/env bash'
		echo 'for last; do :; done'
		echo 'echo "stub /Applications symlink" >"$last"'
	} >"$dir/ln"
	chmod +x "$dir/lipo" "$dir/codesign" "$dir/hdiutil" "$dir/ln"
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
resources="$OUT_DIR/dmg-stage/Spiteroom.app/Contents/Resources"
for file in scunet_color_real_psnr.onnx scunet_color_real_psnr.onnx.data SCUNet-Apache-2.0.txt SCUNet-NOTICE.txt; do
	[[ -s "$resources/$file" ]] || fail "missing model or notice: $file"
done
[[ -f "$OUT_DIR/Spiteroom-9.9.9-arm64.dmg" ]] ||
	fail "arm64 binary must produce -arm64.dmg, got: $(ls "$OUT_DIR" 2>&1)"

run_bundle x86_64 x86_64
expect_status "x86_64 build succeeds" 0
[[ -f "$OUT_DIR/Spiteroom-9.9.9-x86_64.dmg" ]] ||
	fail "x86_64 binary must produce -x86_64.dmg, got: $(ls "$OUT_DIR" 2>&1)"

[[ -f "$OUT_DIR/dmg-stage/Spiteroom.app/Contents/MacOS/rpe-mcp" ]] ||
	fail "the app must include the agent connection"

NO_AGENT=1 run_bundle noagent arm64
expect_status "a missing agent connection is a usage error" 2
expect_contains "a missing agent connection explains itself" "$LAST_OUTPUT" "agent connection not found"

# --- a fat binary keeps the "universal" name -------------------------------
run_bundle fat "x86_64 arm64"
expect_status "fat build succeeds" 0
[[ -f "$OUT_DIR/Spiteroom-9.9.9-universal.dmg" ]] ||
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

if [[ "$failures" -eq 0 ]]; then
	echo "all make_macos_bundle tests passed"
	exit 0
fi
printf '%d make_macos_bundle test(s) failed\n' "$failures" >&2
exit 1
