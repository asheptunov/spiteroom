#!/usr/bin/env python3
"""Verify a release binary embeds a real `RPE_GIT_SHA` (issue #196).

Scans the binary for the `rpe-git-sha:` marker emitted by
`crates/rpe-gui/build.rs` / `GIT_SHA_MARKER` in `widgets_misc.rs`. Passes iff at
least one occurrence *starts with* a full 40-char lowercase hex SHA -- a
`rpe-git-sha:unknown` occurrence captures zero hex chars and can never pass. A
macOS universal binary legitimately contains one occurrence per arch slice,
hence "at least one" rather than "exactly one".

The marker is a bare `concat!` with no terminator, so the bytes after the SHA
are whatever the linker placed there. Matching a *prefix* rather than the whole
greedy hex run is what makes this reliable: when the following byte happens to
be a hex digit, the scan captures 41+ chars, and an upper-bound check would
reject a perfectly good binary. That made this gate fail ~1 build in 4 at
random -- see #448, where macOS captured 41 chars and Windows captured 40 for
the very same commit.

`build.rs` resolves the SHA with `git rev-parse HEAD`, which always yields a
full 40-char SHA (or the literal `unknown`), so requiring exactly 40 is correct
here -- abbreviated SHAs never reach this path.
"""
from __future__ import annotations

import sys
from pathlib import Path

PREFIX = b"rpe-git-sha:"
HEX_DIGITS = b"0123456789abcdef"
# `git rev-parse HEAD` always yields a full-length SHA; see the module docstring.
SHA_LEN = 40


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


def valid_shas(shas: list[str]) -> list[str]:
    """The accept rule: a capture counts iff it *starts with* a full SHA.

    `find_shas` only ever collects hex bytes, so a capture of at least SHA_LEN
    is hex for its whole prefix; no separate character check is needed.
    """
    return [sha[:SHA_LEN] for sha in shas if len(sha) >= SHA_LEN]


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

    valid = valid_shas(shas)
    if not valid:
        print(
            f"FAIL: found {len(shas)} 'rpe-git-sha:' marker(s) in {binary_path}, "
            f"but none started with {SHA_LEN} hex chars: {shas!r}",
            file=sys.stderr,
        )
        return 1

    print(f"PASS: {binary_path} embeds git sha(s): {', '.join(valid)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
