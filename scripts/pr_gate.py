#!/usr/bin/env python3
"""Check per-crate tests, ignored suites, agent guidance and release metadata.

CHANGED_FILES lists paths, TEST_DIFF_HITS lists crate=count pairs, one per
line. PR_BODY is optional and only used for a no-e2e test exception.
"""
from __future__ import annotations

import os
import re
import sys
from pathlib import Path

import mcp_coverage
import release_metadata
import release_notes

SRC_RE = re.compile(r"^(crates/[^/]+)/src/.+\.rs$")
# `_tests.rs` / `_smoke.rs` cover the `#[path]` test siblings that live next to
# the module they test (see docs/architecture-budgets.md P4). Those sit under
# `src/`, so without them a PR that only edits GUI tests reads as "changed source,
# no tests" and demands a spurious `no-e2e:`.
TESTFILE_RE = re.compile(r"(^|/)(tests?/|.+_tests?\.rs$|.+_smoke\.rs$|.+\.trycmd$)")
JUSTIFY_RE = re.compile(r"^[ \t]*(?:[-*+][ \t]+)?no-e2e:[ \t]*\S+", re.IGNORECASE | re.MULTILINE)


def parse_test_hits(raw: str) -> dict[str, int]:
    """`crates/<name>=<count>` lines → {crate: count}. Tolerates junk lines."""
    hits: dict[str, int] = {}
    for line in raw.splitlines():
        crate, sep, count = line.strip().partition("=")
        if sep and count.isdigit():
            hits[crate] = int(count)
    return hits


def crates_missing_tests(changed: list[str], test_hits: dict[str, int]) -> list[str]:
    """Crates with src changes but no test changes in the same crate."""
    src_crates = {m.group(1) for f in changed if (m := SRC_RE.match(f))}
    return sorted(
        crate
        for crate in src_crates
        if not any(
            f.startswith(crate + "/") and TESTFILE_RE.search(f) for f in changed
        )
        and test_hits.get(crate, 0) == 0
    )


def workflow_invoked_job_scripts(root: Path) -> list[Path]:
    """Shared job scripts referenced by checked-in workflow YAML."""
    workflow_text = "\n".join(
        p.read_text(encoding="utf-8")
        for p in sorted((root / ".github" / "workflows").glob("*.yml"))
    )
    names = sorted(set(re.findall(r"scripts/ci/jobs/([A-Za-z0-9_.-]+\.sh)", workflow_text)))
    return [root / "scripts" / "ci" / "jobs" / name for name in names]


def uncommented_script_text(path: Path) -> str:
    """Script text with whole-line and trailing shell comments removed."""
    lines: list[str] = []
    for line in path.read_text(encoding="utf-8").splitlines():
        stripped = line.lstrip()
        if stripped.startswith("#"):
            continue
        lines.append(re.sub(r"\s+#.*$", "", line))
    return "\n".join(lines)


def wired_ignored_suite_names(root: Path) -> set[str]:
    """Ignored suite stems named by workflow-invoked shared job scripts."""
    wired: set[str] = set()
    for script in workflow_invoked_job_scripts(root):
        if script.exists():
            wired.update(re.findall(r"\b([A-Za-z0-9_]+)\b", uncommented_script_text(script)))
    return wired


def unwired_ignored_suites(root: Path) -> list[str]:
    """`#[ignore]` suites under crates/*/tests/ not wired through shared jobs."""
    wired = wired_ignored_suite_names(root)
    return [
        t.as_posix()
        for t in sorted(root.glob("crates/*/tests/*.rs"))
        if "#[ignore" in t.read_text(encoding="utf-8") and t.stem not in wired
    ]


def claude_md_not_a_stub(root: Path) -> str | None:
    """Reason `CLAUDE.md` is no longer a pure stub, or None if it is fine.

    A stub imports `AGENTS.md` (`@AGENTS.md`) and carries no `##` guidance
    sections of its own — all shared guidance lives in `AGENTS.md`.
    """
    path = root / "CLAUDE.md"
    if not path.exists():
        return None  # no CLAUDE.md at all is fine; nothing to drift
    text = path.read_text(encoding="utf-8")
    if not re.search(r"^\s*@AGENTS\.md\s*$", text, re.MULTILINE):
        return "CLAUDE.md must import AGENTS.md with an '@AGENTS.md' line."
    if re.search(r"^#{2,6}\s", text, re.MULTILINE):
        return (
            "CLAUDE.md has a '##' section — put shared agent guidance in AGENTS.md "
            "instead and keep CLAUDE.md a stub that imports it."
        )
    return None


def main() -> int:
    body = os.environ.get("PR_BODY", "")
    changed = [f.strip() for f in os.environ.get("CHANGED_FILES", "").splitlines() if f.strip()]
    test_hits = parse_test_hits(os.environ.get("TEST_DIFF_HITS", ""))

    failures: list[str] = []

    missing = crates_missing_tests(changed, test_hits)
    if missing and not JUSTIFY_RE.search(body):
        failures.append(
            f"Source changed in {', '.join(missing)} but no tests changed in the same crate(s).\n"
            "    Add unit/E2E tests where the change lives, or justify with a line in the PR body:\n"
            "      no-e2e: <reason, e.g. 'pure refactor, covered by existing X'>"
        )

    # every #[ignore] integration suite must be wired into a workflow.
    unwired = unwired_ignored_suites(Path.cwd())
    if unwired:
        failures.append(
            "Ignored integration suite(s) not invoked by any workflow-invoked shared job script:\n"
            + "".join(f"      {t}\n" for t in unwired)
            + "    Ignored tests only run when a workflow invokes a shared script that names them.\n"
            "    Wire the suite into CI in this same PR — a gate CI never runs protects nothing."
        )

    drift = claude_md_not_a_stub(Path.cwd())
    if drift:
        failures.append(
            drift
            + "\n    Shared agent guidance is unified in AGENTS.md so Claude and other "
            "agents read one source.\n"
            "    CLAUDE.md should be just a heading, an intro line, and '@AGENTS.md'."
        )

    # current workspace version must be releasable.
    try:
        release_metadata.validate(Path.cwd(), None)
    except ValueError as exc:
        failures.append(
            f"Release metadata is incomplete: {exc}\n"
            "    Keep Cargo.toml [workspace.package].version aligned with a non-empty "
            "CHANGELOG.md '## X.Y.Z' section. The release workflow uses that section "
            "as the GitHub Release notes source."
        )
    # fragments, generated Unreleased, objective prose rules, and
    # content-addressed semantic reviews must all agree.
    note_errors = release_notes.validate_repository(Path.cwd())
    note_errors.extend(
        release_notes.validate_changed_fragment_context(Path.cwd(), changed)
    )
    if note_errors:
        failures.append(
            "Release-note pipeline failed:\n"
            + "".join(f"      {error}\n" for error in note_errors)
        )

    coverage_errors = mcp_coverage.validate(Path.cwd(), changed)
    if coverage_errors:
        failures.append(
            "MCP coverage failed:\n"
            + "".join(f"      {error}\n" for error in coverage_errors)
        )

    if failures:
        print("PR gate FAILED:\n")
        for failure in failures:
            print(f"  - {failure}")
        print("\nSee CONTRIBUTING.md for the PR requirements.")
        return 1

    print("PR gate passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
