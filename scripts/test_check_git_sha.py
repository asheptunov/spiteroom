#!/usr/bin/env python3
"""Unit tests for the release git-sha gate (scripts/check_git_sha.py).

Runs the scanner directly on synthetic byte strings (no binaries, no git). Kept
dependency-free (no pytest) so CI can invoke it with a bare
`python3 scripts/test_check_git_sha.py`.

The regression these lock down is #448: the marker has no terminator, so the
bytes after the SHA are whatever the linker placed there. The scanner consumes
hex greedily, and an upper-bound length check therefore rejected a valid binary
whenever the following byte happened to be a hex digit -- about 1 build in 4, at
random. macOS and Windows disagreed on the very same commit.
"""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_git_sha  # noqa: E402

FAILS: list[str] = []


def check(name: str, cond: bool) -> None:
    if not cond:
        FAILS.append(name)


SHA = "4c57116a0b6ed402514bf2df112b6f03afa02f46"  # the real sha from run 34847713693
check("fixture sha is 40 chars", len(SHA) == 40)


def scan(marker_tail: str) -> list[str]:
    """Scan a binary-ish blob holding one marker surrounded by noise."""
    data = b"\x00\x01ELF-ish padding" + b"rpe-git-sha:" + marker_tail.encode() + b"\x00tail"
    return check_git_sha.find_shas(data)


def accepts(shas: list[str]) -> bool:
    """Call the real accept rule -- never reimplement it here, or these tests
    would pass against buggy code (they silently did, while being written)."""
    return bool(check_git_sha.valid_shas(shas))


# --- The #448 regression ----------------------------------------------------

# Next byte is NOT hex: the scan stops cleanly at 40. This is the case that
# happened to pass before the fix, which is why the bug looked intermittent.
shas = scan(SHA + "Z")
check("benign next byte captures exactly the sha", shas == [SHA])
check("benign next byte accepted", accepts(shas))

# Next byte IS hex: the scan overruns to 41. Pre-fix this FAILED; it must pass.
shas = scan(SHA + "e")
check("hex next byte overruns the capture", shas == [SHA + "e"])
check("hex next byte still accepted (#448)", accepts(shas))
check("accepted value is truncated to the real sha", [s[:40] for s in shas] == [SHA])

# A long hex run after the sha must not defeat it either.
check("many trailing hex bytes accepted", accepts(scan(SHA + "deadbeef")))

# --- What must still be rejected --------------------------------------------

# The whole point of the gate (#196): an unresolved sha must never ship.
shas = scan("unknown")
check("unknown captures zero hex chars", shas == [""])
check("unknown rejected", not accepts(shas))

# A truncated/garbage run is not a sha.
check("short hex run rejected", not accepts(scan("abc")))
check("39 chars rejected", not accepts(scan(SHA[:39] + "Z")))

# No marker at all.
check("absent marker yields nothing", check_git_sha.find_shas(b"no marker here") == [])

# --- Multiple slices (macOS universal binaries) -----------------------------

other = "0123456789abcdef0123456789abcdef01234567"
data = b"pad" + b"rpe-git-sha:" + SHA.encode() + b"\x00mid" + b"rpe-git-sha:" + other.encode() + b"\x00"
shas = check_git_sha.find_shas(data)
check("both slices found", shas == [SHA, other])
check("multi-slice accepted", accepts(shas))

# One bad slice must not sink a good one ("at least one" semantics).
data = b"rpe-git-sha:unknown\x00" + b"rpe-git-sha:" + SHA.encode() + b"\x00"
check("good slice rescues an unknown one", accepts(check_git_sha.find_shas(data)))


if FAILS:
    print("FAILED:")
    for f in FAILS:
        print(f"  - {f}")
    sys.exit(1)
print("all check_git_sha tests passed")
