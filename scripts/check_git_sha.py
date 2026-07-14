#!/usr/bin/env python3
"""Verify a release binary embeds a real `RPE_GIT_SHA` (issue #196).

Scans the binary for the `rpe-git-sha:` marker emitted by
`crates/rpe-gui/build.rs` / `GIT_SHA_MARKER` in `main.rs`. Passes iff at least
one occurrence is followed by 7-40 lowercase hex characters -- a
`rpe-git-sha:unknown` occurrence captures zero hex chars and can never pass. A
macOS universal binary legitimately contains one occurrence per arch slice,
hence "at least one" rather than "exactly one".
"""
from __future__ import annotations

import sys
from pathlib import Path

PREFIX = b"rpe-git-sha:"
HEX_DIGITS = b"0123456789abcdef"


def find_shas(data: bytes) -> list[str]:
    shas = []
    start = 0
    while True:
        idx = data.find(PREFIX, start)
        if idx == -1:
            break
        hex_start = idx + len(PREFIX)
        hex_end = hex_start
        while hex_end < len(data) and data[hex_end] in HEX_DIGITS:
            hex_end += 1
        shas.append(data[hex_start:hex_end].decode("ascii"))
        start = hex_end
    return shas


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {sys.argv[0]} <binary-path>", file=sys.stderr)
        return 1

    binary_path = Path(sys.argv[1])
    data = binary_path.read_bytes()
    shas = find_shas(data)

    if not shas:
        print(f"FAIL: no 'rpe-git-sha:' marker found in {binary_path}", file=sys.stderr)
        return 1

    valid = [sha for sha in shas if 7 <= len(sha) <= 40]
    if not valid:
        print(
            f"FAIL: found {len(shas)} 'rpe-git-sha:' marker(s) in {binary_path}, "
            f"but none captured 7-40 hex chars: {shas!r}",
            file=sys.stderr,
        )
        return 1

    print(f"PASS: {binary_path} embeds git sha(s): {', '.join(valid)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
