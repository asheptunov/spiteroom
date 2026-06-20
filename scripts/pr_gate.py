#!/usr/bin/env python3
"""PR quality gate (runs in CI on pull_request).

Enforces two things we agreed must hold for every PR:

1. The PR body contains a non-empty "How to verify / reproduce" section, so a
   reviewer (or the owner) can exercise the feature without reading the code.
2. If engine/source code changed, the PR must either change tests too OR carry
   an explicit justification line `no-e2e: <reason>`. This makes skipping tests
   a logged, deliberate choice rather than a silent omission.

Inputs come from the environment (set by the workflow):
  PR_BODY        - the pull request description
  CHANGED_FILES  - newline-separated list of changed file paths
  TEST_DIFF_HITS - count of added lines that look like test markers (#[test] etc.)

Exit code is non-zero (failing the check) if any rule is violated.
"""
from __future__ import annotations

import os
import re
import sys

SRC_RE = re.compile(r"^crates/[^/]+/src/.+\.rs$")
TESTFILE_RE = re.compile(r"(^|/)(tests?/|.+_test\.rs$|.+\.trycmd$)")
VERIFY_HEADER_RE = re.compile(
    r"^#{1,6}\s*how to (verify|reproduce).*$", re.IGNORECASE | re.MULTILINE
)
JUSTIFY_RE = re.compile(r"^\s*no-e2e:\s*\S+", re.IGNORECASE | re.MULTILINE)


def section_body(body: str, header_match: re.Match) -> str:
    """Text between this header and the next markdown header (or end)."""
    start = header_match.end()
    nxt = re.search(r"^#{1,6}\s", body[start:], re.MULTILINE)
    end = start + nxt.start() if nxt else len(body)
    return body[start:end].strip()


def main() -> int:
    body = os.environ.get("PR_BODY", "") or ""
    changed = [f.strip() for f in os.environ.get("CHANGED_FILES", "").splitlines() if f.strip()]
    test_diff_hits = int(os.environ.get("TEST_DIFF_HITS", "0") or "0")

    failures: list[str] = []

    # Rule 1: "How to verify / reproduce" present and non-empty.
    m = VERIFY_HEADER_RE.search(body)
    if not m:
        failures.append(
            "Missing a '## How to verify' (or '## How to reproduce') section in the PR body."
        )
    elif not section_body(body, m):
        failures.append("The 'How to verify / reproduce' section is empty — add concrete steps/commands.")

    # Rule 2: source changed => tests changed OR explicit justification.
    src_changed = [f for f in changed if SRC_RE.match(f)]
    tests_changed = any(TESTFILE_RE.search(f) for f in changed) or test_diff_hits > 0
    justified = bool(JUSTIFY_RE.search(body))
    if src_changed and not tests_changed and not justified:
        failures.append(
            "Source changed under crates/*/src but no tests were added/changed.\n"
            "    Add unit/E2E tests, or justify with a line in the PR body:\n"
            "      no-e2e: <reason, e.g. 'pure refactor, covered by existing X'>"
        )

    if failures:
        print("PR gate FAILED:\n")
        for f in failures:
            print(f"  - {f}")
        print("\nSee CONTRIBUTING.md for the PR requirements.")
        return 1

    print("PR gate passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
