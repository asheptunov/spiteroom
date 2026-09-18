#!/usr/bin/env python3
"""PR quality gate (runs in CI on pull_request).

Enforces what we agreed must hold for every PR:

1. The PR body contains a non-empty "How to verify / reproduce" section, so a
   reviewer (or the owner) can exercise the feature without reading the code.
2. If a crate's source changed, the PR must change tests *in that same crate*
   OR carry an explicit justification line `no-e2e: <reason>`. Per-crate
   matching stops a GUI PR from satisfying the rule with an engine test (or
   vice versa); the justification keeps skipping tests a logged, deliberate
   choice rather than a silent omission.
3. Every `#[ignore]`-gated integration suite under `crates/*/tests/` must be
   invoked by name in a checked-in shared job script that is itself invoked by
   a workflow. Ignored suites only run when a workflow asks for shared wiring -
   a harness merged without executable CI wiring is a gate that never gates.
4. Every PR declares `release-impact: note` or `release-impact: none - reason`.
   A note declaration must add a structured fragment; `none` makes omissions
   explicit and reviewable regardless of commit-title or path heuristics.
5. Every PR declares whether its platform impact is all, Windows, macOS, or
   none; platform-specific and no-impact claims require a reason.
6. `CLAUDE.md` stays a stub that imports `AGENTS.md` and holds no guidance of
   its own. Agent guidance is unified in `AGENTS.md` (the cross-agent standard)
   so Claude and other agents read one source and don't drift.
7. The workspace package version has a matching non-empty `CHANGELOG.md`
   release section. The release workflow extracts notes from `## X.Y.Z`, so
   this catches release-prep drift before a tag/manual release run.
8. Structured fragments, generated prose, objective lint, and semantic-review
   content hashes all agree.

Inputs come from the environment (set by the workflow):
  PR_BODY        - the pull request description
  CHANGED_FILES  - newline-separated list of changed file paths
  TEST_DIFF_HITS - per-crate counts of added test-marker lines, one
                   `crates/<name>=<count>` per line

Rules 3, 6, 7, and 8 additionally read the checked-out tree.

Exit code is non-zero (failing the check) if any rule is violated.
"""
from __future__ import annotations

import os
import re
import sys
from pathlib import Path

import release_metadata
import release_notes

SRC_RE = re.compile(r"^(crates/[^/]+)/src/.+\.rs$")
# `_tests.rs` / `_smoke.rs` cover the `#[path]` test siblings that live next to
# the module they test (see docs/architecture-budgets.md P4). Those sit under
# `src/`, so without them a PR that only edits GUI tests reads as "changed source,
# no tests" and demands a spurious `no-e2e:`.
TESTFILE_RE = re.compile(r"(^|/)(tests?/|.+_tests?\.rs$|.+_smoke\.rs$|.+\.trycmd$)")
# `How tested` is accepted alongside `How to verify` / `How to reproduce`: some
# contributors' local `gh` wrappers enforce their own PR template, which allows
# only `## What changed` / `## Why` / `## How tested`. This rule's intent is a
# non-empty section of concrete verification steps, and that heading satisfies
# it, so the two policies no longer have to be resolved by bypassing one.
VERIFY_HEADER_RE = re.compile(
    r"^#{1,6}\s*how (to (verify|reproduce)|tested).*$", re.IGNORECASE | re.MULTILINE
)
# `BULLET` lets the machine-read declarations below sit as list items. A PR body
# that is all bullets (some contributors' local `gh` template requires exactly
# that) would otherwise be read as declaring nothing at all, because these
# patterns anchor to the start of the line.
BULLET = r"^[ \t]*(?:[-*+][ \t]+)?"
JUSTIFY_RE = re.compile(BULLET + r"no-e2e:\s*\S+", re.IGNORECASE | re.MULTILINE)
RELEASE_IMPACT_RE = re.compile(
    BULLET + r"release-impact:\s*(note|none)"
    r"(?:\s*[-—]\s*(\S.*))?$",
    re.IGNORECASE | re.MULTILINE,
)

PLATFORM_IMPACT_RE = re.compile(
    BULLET + r"platform-impact:\s*(all|windows|macos|none)"
    r"(?:\s*[-—]\s*(\S.*))?$",
    re.IGNORECASE | re.MULTILINE,
)


def section_body(body: str, header_match: re.Match) -> str:
    """Text between this header and the next markdown header (or end)."""
    start = header_match.end()
    nxt = re.search(r"^#{1,6}\s", body[start:], re.MULTILINE)
    end = start + nxt.start() if nxt else len(body)
    return body[start:end].strip()


def parse_test_hits(raw: str) -> dict[str, int]:
    """`crates/<name>=<count>` lines → {crate: count}. Tolerates junk lines."""
    hits: dict[str, int] = {}
    for line in raw.splitlines():
        crate, sep, count = line.strip().partition("=")
        if sep and count.isdigit():
            hits[crate] = int(count)
    return hits


def normalize_newlines(body: str) -> str:
    r"""Collapse CRLF/CR line endings to LF before matching.

    Every declaration regex here is `re.MULTILINE` and `$`-anchored, and `$`
    matches before "\n" but not before "\r\n". A PR body fetched by
    `gh pr view` on Windows therefore failed the release-impact and
    platform-impact checks even though the lines were present and correct,
    while the same body read from a file passed — which made a gate bug
    look like a bad PR description.
    """
    return body.replace("\r\n", "\n").replace("\r", "\n")


def release_impact(body: str) -> tuple[str, str] | None:
    matches = list(RELEASE_IMPACT_RE.finditer(normalize_newlines(body)))
    if len(matches) != 1:
        return None
    match = matches[0]
    return match.group(1).lower(), (match.group(2) or "").strip()


def platform_impact(body: str) -> tuple[str, str] | None:
    matches = list(PLATFORM_IMPACT_RE.finditer(normalize_newlines(body)))
    if len(matches) != 1:
        return None
    match = matches[0]
    return match.group(1).lower(), (match.group(2) or "").strip()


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
    # Normalize CRLF before any matching. Every declaration regex below is
    # `re.MULTILINE` and `$`-anchored, and `$` matches before "\n" but not
    # before "\r\n" — so a body fetched by `gh pr view` on Windows failed the
    # release-impact and platform-impact checks even though the lines were
    # present and correct. Bodies read from a file were fine, which is what
    # made this look like a bad PR description rather than a gate bug.
    body = (os.environ.get("PR_BODY", "") or "").replace("\r\n", "\n").replace("\r", "\n")
    changed = [f.strip() for f in os.environ.get("CHANGED_FILES", "").splitlines() if f.strip()]
    test_hits = parse_test_hits(os.environ.get("TEST_DIFF_HITS", ""))

    failures: list[str] = []

    # Rule 1: "How to verify / reproduce" present and non-empty.
    m = VERIFY_HEADER_RE.search(body)
    if not m:
        failures.append(
            "Missing a '## How to verify' (or '## How to reproduce') section in the PR body."
        )
    elif not section_body(body, m):
        failures.append("The 'How to verify / reproduce' section is empty — add concrete steps/commands.")

    # Rule 2: per-crate — source changed => tests changed in the same crate,
    # OR explicit justification.
    missing = crates_missing_tests(changed, test_hits)
    if missing and not JUSTIFY_RE.search(body):
        failures.append(
            f"Source changed in {', '.join(missing)} but no tests changed in the same crate(s).\n"
            "    Add unit/E2E tests where the change lives, or justify with a line in the PR body:\n"
            "      no-e2e: <reason, e.g. 'pure refactor, covered by existing X'>"
        )

    # Rule 3: every #[ignore] integration suite must be wired into a workflow.
    unwired = unwired_ignored_suites(Path.cwd())
    if unwired:
        failures.append(
            "Ignored integration suite(s) not invoked by any workflow-invoked shared job script:\n"
            + "".join(f"      {t}\n" for t in unwired)
            + "    Ignored tests only run when a workflow invokes a shared script that names them.\n"
            "    Wire the suite into CI in this same PR — a gate CI never runs protects nothing."
        )

    # Rule 4: every PR makes its release impact explicit. Title/path inference
    # misses installer/docs changes and over-includes internal feat/fix work.
    impact = release_impact(body)
    if impact is None:
        failures.append(
            "Missing release-impact declaration.\n"
            "    Add exactly one line to the PR body:\n"
            "      release-impact: note\n"
            "    or: release-impact: none - <why users will not observe this>"
        )
    elif impact[0] == "none" and not impact[1]:
        failures.append("release-impact: none requires a concrete reason after ' - '.")
    elif impact[0] == "note" and not any(
        f.startswith("release-notes/fragments/") and f.endswith(".json") for f in changed
    ):
        failures.append("release-impact: note requires a changed release-notes/fragments/*.json file.")

    # Rule 5: CLAUDE.md stays a stub that imports the unified AGENTS.md.
    drift = claude_md_not_a_stub(Path.cwd())
    platform = platform_impact(body)
    if platform is None:
        failures.append(
            "Missing or ambiguous platform-impact declaration.\n"
            "    Add exactly one line: platform-impact: all, or a scoped declaration "
            "such as platform-impact: windows - <why this is Windows-only>."
        )
    elif platform[0] in {"windows", "macos", "none"} and not platform[1]:
        failures.append(
            f"platform-impact: {platform[0]} requires a concrete scope reason after ' - '."
        )

    if drift:
        failures.append(
            drift
            + "\n    Shared agent guidance is unified in AGENTS.md so Claude and other "
            "agents read one source.\n"
            "    CLAUDE.md should be just a heading, an intro line, and '@AGENTS.md'."
        )

    # Rule 6: current workspace version must be releasable.
    try:
        release_metadata.validate(Path.cwd(), None)
    except ValueError as exc:
        failures.append(
            f"Release metadata is incomplete: {exc}\n"
            "    Keep Cargo.toml [workspace.package].version aligned with a non-empty "
            "CHANGELOG.md '## X.Y.Z' section. The release workflow uses that section "
            "as the GitHub Release notes source."
        )
    # Rule 8: fragments, generated Unreleased, objective prose rules, and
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
