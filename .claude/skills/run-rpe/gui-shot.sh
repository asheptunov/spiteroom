#!/bin/bash
# gui-shot.sh — launch the real rpe-gui, wait for its window, screenshot it, close it.
#
# The macOS sibling of gui-shot.ps1. It drives the ACTUAL native app (not a
# kittest harness): starts the built binary against a catalog, waits for the
# window to appear and paint, captures that window to a PNG, then closes it.
#
# Capture uses ScreenCaptureKit (capture.swift) — the window server's composited
# buffer of the specific window, resolved by the launched process's PID. This is
# the macOS analog of the Windows driver's PrintWindow(PW_RENDERFULLCONTENT): the
# GPU/OpenGL (glow) eframe canvas is captured correctly and occlusion/z-order does
# not matter. It is NOT `screencapture -R<rect>` (region by screen coords, which
# would grab whatever overlaps those coordinates), and NOT `screencapture -l`
# (obsoleted on macOS 15 — it returns "could not create image from window").
#
# Usage (from repo root):
#   HOME="$ISO" ./.claude/skills/run-rpe/gui-shot.sh \
#     --bin target/debug/rpe-gui --catalog <path.rpedb> --out <shot.png> [--wait-ms 4000]
#
# Isolation: the app persists window/session state under
# $HOME/Library/Application Support/RawPhotoEditor (see app_paths.rs, macOS
# branch). Set HOME to a fresh dir for the LAUNCH so it opens on the Library grid
# instead of restoring a stale session. Do NOT override HOME for `cargo build`.
#
# Exit codes: 0 ok, 2 binary missing, 3 window never appeared, 4 capture failed.
set -u

here="$(cd "$(dirname "$0")" && pwd)"

bin="target/debug/rpe-gui"
catalog=""
out=""
wait_ms=4000

while [[ $# -gt 0 ]]; do
	case "$1" in
	--bin) bin="${2:-}"; shift 2 ;;
	--catalog) catalog="${2:-}"; shift 2 ;;
	--out) out="${2:-}"; shift 2 ;;
	--wait-ms) wait_ms="${2:-}"; shift 2 ;;
	*) echo "unknown argument: $1" >&2; exit 2 ;;
	esac
done

if [[ -z "$catalog" || -z "$out" ]]; then
	echo "usage: gui-shot.sh --bin <rpe-gui> --catalog <path.rpedb> --out <png> [--wait-ms N]" >&2
	exit 2
fi
if [[ ! -x "$bin" ]]; then
	echo "binary not found: $bin" >&2
	exit 2
fi

# Launch the app with the catalog as argv[1] (same as every platform).
"$bin" "$catalog" &
pid=$!

cleanup() {
	if kill -0 "$pid" 2>/dev/null; then
		kill "$pid" 2>/dev/null
		for _ in 1 2 3 4 5; do
			kill -0 "$pid" 2>/dev/null || break
			sleep 0.2
		done
		kill -9 "$pid" 2>/dev/null || true
	fi
}
trap cleanup EXIT

# Poll until the window is mapped (windowid.swift, CGWindowList enumeration —
# works without Screen Recording permission), up to wait_ms + 8000 ms.
deadline=$(( $(date +%s) * 1000 + wait_ms + 8000 ))
while :; do
	if ! kill -0 "$pid" 2>/dev/null; then
		echo "app exited before its window appeared (crash on launch?)" >&2
		exit 3
	fi
	if swift "$here/windowid.swift" "$pid" >/dev/null 2>&1; then
		break
	fi
	if (( $(date +%s) * 1000 >= deadline )); then
		echo "window never appeared" >&2
		exit 3
	fi
	sleep 0.3
done

# Let it paint real frames (thumbnail/preview decode runs on background threads).
sleep "$(awk "BEGIN{print $wait_ms/1000}")"

# Capture the window (ScreenCaptureKit). capture.swift prints "wrote <path> (WxH)"
# on success and exits 4 (with an actionable message) on failure, including the
# Screen Recording permission gate.
swift "$here/capture.swift" "$pid" "$out"
rc=$?
exit "$rc"
