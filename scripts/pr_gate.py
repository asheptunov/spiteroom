#!/usr/bin/env python3
"""PR quality gate.

Runs in two places, using the *same* rule logic (`evaluate`) so local == CI:

  * CI (workflow `pr-gate.yml`): inputs come from environment variables
    (PR_BODY / CHANGED_FILES / TEST_DIFF_HITS) — the default mode.
  * Locally (`--local`, e.g. from the `pre-push` hook or before `gh pr create`):
    inputs are gathered from git + `gh pr view` for the current branch.

Enforces two things we agreed must hold for every PR:

1. The PR body contains a non-empty "How to verify / reproduce" section, so a
   reviewer (or the owner) can exercise the feature without reading the code.
2. If engine/source code changed, the PR must either change tests too OR carry
   an explicit justification line `no-e2e: <reason>`. This makes skipping tests
   a logged, deliberate choice rather than a silent omission.

Exit code is non-zero (failing the check) if any rule is violated.
"""
from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys

SRC_RE = re.compile(r"^crates/[^/]+/src/.+\.rs$")
TESTFILE_RE = re.compile(r"(^|/)(tests?/|.+_test\.rs$|.+\.trycmd$)")
VERIFY_HEADER_RE = re.compile(
    r"^#{1,6}\s*how to (verify|reproduce).*$", re.IGNORECASE | re.MULTILINE
)
JUSTIFY_RE = re.compile(r"^\s*no-e2e:\s*\S+", re.IGNORECASE | re.MULTILINE)
TEST_MARKER_RE = re.compile(r"^\+.*#\[(test|cfg\(test\))")


def section_body(body: str, header_match: re.Match) -> str:
    """Text between this header and the next markdown header (or end)."""
    start = header_match.end()
    nxt = re.search(r"^#{1,6}\s", body[start:], re.MULTILINE)
    end = start + nxt.start() if nxt else len(body)
    return body[start:end].strip()


def evaluate(body: str, changed: list[str], test_diff_hits: int) -> list[str]:
    """Apply the gate rules. Returns a list of human-readable failures (empty = pass)."""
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

    return failures


def _run(cmd: list[str]) -> subprocess.CompletedProcess:
    return subprocess.run(cmd, capture_output=True, text=True)


def _base_ref() -> str:
    for ref in ("origin/main", "main"):
        if _run(["git", "rev-parse", "--verify", "--quiet", ref]).returncode == 0:
            return ref
    return "HEAD~1"


def _local_inputs(body_file: str | None) -> tuple[str | None, list[str], int]:
    """Gather (body, changed_files, test_diff_hits) from the local repo.

    body is None when no PR body is available yet (no PR exists and no --body-file),
    which the caller treats as "nothing to gate — first push".
    """
    base = _base_ref()
    rng = f"{base}...HEAD"

    changed = [
        f.strip()
        for f in _run(["git", "diff", "--name-only", rng]).stdout.splitlines()
        if f.strip()
    ]

    rs_diff = _run(["git", "diff", rng, "--", "*.rs"]).stdout
    test_hits = sum(1 for line in rs_diff.splitlines() if TEST_MARKER_RE.match(line))

    if body_file:
        with open(body_file, encoding="utf-8") as fh:
            body = fh.read()
    else:
        pr = _run(["gh", "pr", "view", "--json", "body", "-q", ".body"])
        body = pr.stdout if pr.returncode == 0 else None

    return body, changed, test_hits


def _report(failures: list[str]) -> int:
    if failures:
        print("PR gate FAILED:\n")
        for f in failures:
            print(f"  - {f}")
        print("\nSee CONTRIBUTING.md for the PR requirements.")
        return 1
    print("PR gate passed.")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--local",
        action="store_true",
        help="Gather inputs from git + `gh pr view` instead of CI env vars.",
    )
    parser.add_argument(
        "--body-file",
        help="Read the PR body from this file instead of the live PR (implies --local).",
    )
    args = parser.parse_args()

    if args.local or args.body_file:
        body, changed, test_hits = _local_inputs(args.body_file)
        if body is None:
            # No PR exists yet and no body supplied: nothing to gate on this push.
            print(
                "PR gate: no PR found for the current branch — skipping body check.\n"
                "  Reminder: your PR body must contain a '## How to verify / reproduce'\n"
                "  section with concrete steps, or the CI gate will reject it.\n"
                "  Check a draft body before opening the PR:\n"
                "      python3 scripts/pr_gate.py --body-file <file>"
            )
            return 0
        return _report(evaluate(body, changed, test_hits))

    # CI mode: inputs from the workflow environment.
    body = os.environ.get("PR_BODY", "") or ""
    changed = [f.strip() for f in os.environ.get("CHANGED_FILES", "").splitlines() if f.strip()]
    test_hits = int(os.environ.get("TEST_DIFF_HITS", "0") or "0")
    return _report(evaluate(body, changed, test_hits))


if __name__ == "__main__":
    sys.exit(main())
