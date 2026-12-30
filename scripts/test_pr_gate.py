#!/usr/bin/env python3
"""Unit tests for the PR gate (scripts/pr_gate.py).

Run with python3 scripts/test_pr_gate.py.
"""
from __future__ import annotations

import json
import sys
import tempfile
from contextlib import redirect_stdout
from io import StringIO
from unittest.mock import patch
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import mcp_coverage  # noqa: E402
import pr_gate  # noqa: E402
import release_metadata  # noqa: E402

FAILS: list[str] = []


def check(name: str, cond: bool) -> None:
    if not cond:
        FAILS.append(name)


def gate_result(files: str, body: str = "") -> int:
    env = {"CHANGED_FILES": files, "PR_BODY": body, "TEST_DIFF_HITS": ""}
    with patch.dict("os.environ", env), redirect_stdout(StringIO()):
        return pr_gate.main()


check("empty description for dependency update", gate_result("Cargo.lock") == 0)
check("bot description", gate_result("Cargo.lock", "Bumps a dependency.") == 0)
source = "crates/rpe-core/src/render.rs"
check("tested source needs no description", gate_result(source + "\ncrates/rpe-core/tests/a.rs") == 0)
check("untested source still fails", gate_result(source) == 1)
check("empty justification fails", gate_result(source, "no-e2e: \n## Summary") == 1)
check("justification alone works", gate_result(source, "- no-e2e: covered by smoke tests\r\n") == 0)

# A GUI src change is NOT satisfied by an engine test (the old loophole).
check(
    "gui src change unsatisfied by core test",
    pr_gate.crates_missing_tests(
        ["crates/rpe-gui/src/main.rs"], {"crates/rpe-core": 3}
    )
    == ["crates/rpe-gui"],
)
# Same-crate test change satisfies it.
check(
    "same-crate test satisfies",
    pr_gate.crates_missing_tests(
        ["crates/rpe-gui/src/main.rs", "crates/rpe-gui/tests/x.rs"], {}
    )
    == [],
)
# Same-crate added #[test] marker satisfies it.
check(
    "same-crate marker satisfies",
    pr_gate.crates_missing_tests(
        ["crates/rpe-core/src/render.rs"], {"crates/rpe-core": 1}
    )
    == [],
)
# Two crates changed, only one tested -> the other is reported.
check(
    "two crates one tested",
    pr_gate.crates_missing_tests(
        [
            "crates/rpe-core/src/a.rs",
            "crates/rpe-core/tests/a.rs",
            "crates/rpe-catalog/src/b.rs",
        ],
        {},
    )
    == ["crates/rpe-catalog"],
)
# Non-src changes never demand tests.
check(
    "docs-only demands nothing",
    pr_gate.crates_missing_tests(["README.md", "docs/TESTING.md"], {}) == [],
)

# --- MCP coverage across new capabilities ---------------------------------

with tempfile.TemporaryDirectory() as d:
    root = Path(d)
    for source, content in (
        (mcp_coverage.LISTING, 'tool("edit_photos", ...); tool("listed_only", ...); tool("use_v2", ...);'),
        (mcp_coverage.DISPATCH, '    "edit_photos" => run(),\n    "dispatch_only" => run(),\n    "use_v2" => run(),'),
        (mcp_coverage.ACTIONS, 'Action::FineAdjust => Covered("edit_photos"),'),
        (Path("crates/rpe-agent/src/tools_tests.rs"), '#[test]\nfn edits() {}\nfn helper() {}\n'),
    ):
        path = root / source
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")

    fragment_path = Path("release-notes/fragments/123.json")
    path = root / fragment_path
    path.parent.mkdir(parents=True)
    fragment = {"section": "Added"}
    path.write_text(json.dumps(fragment), encoding="utf-8")
    changed = [fragment_path.as_posix()]
    check("existing fragments are grandfathered", mcp_coverage.validate(root, []) == [])
    check("new Added capability requires MCP declaration", bool(mcp_coverage.validate(root, changed)))

    for name, declaration, valid in (
        ("named tool and test", {"tool": "edit_photos", "test": "crates/rpe-agent/src/tools_tests.rs::edits"}, True),
        ("numbered tool", {"tool": "use_v2", "test": "crates/rpe-agent/src/tools_tests.rs::edits"}, True),
        ("explicit exclusion", {"reason": "Transient pointer feedback."}, True),
        ("empty exclusion", {"reason": "  "}, False),
        ("mixed forms", {"tool": "edit_photos", "reason": "Reason."}, False),
        ("advertised only", {"tool": "listed_only", "test": "crates/rpe-agent/src/tools_tests.rs::edits"}, False),
        ("dispatched only", {"tool": "dispatch_only", "test": "crates/rpe-agent/src/tools_tests.rs::edits"}, False),
        ("non-test helper", {"tool": "edit_photos", "test": "crates/rpe-agent/src/tools_tests.rs::helper"}, False),
        ("missing test", {"tool": "edit_photos", "test": "crates/rpe-agent/src/tools_tests.rs::missing"}, False),
        ("outside repository", {"tool": "edit_photos", "test": "../outside.rs::test"}, False),
    ):
        fragment["mcp"] = declaration
        path.write_text(json.dumps(fragment), encoding="utf-8")
        check(f"MCP declaration: {name}", (mcp_coverage.validate(root, changed) == []) == valid)

    path.write_text('{"section": "Fixed"}', encoding="utf-8")
    check("ordinary fix needs no declaration", mcp_coverage.validate(root, changed) == [])
    path.unlink()
    check("archived or removed note needs no declaration", mcp_coverage.validate(root, changed) == [])
    (root / mcp_coverage.ACTIONS).write_text('Action::FineAdjust => Covered("bogus-tool"),')
    check("action mapping requires a real tool name", bool(mcp_coverage.validate(root, [])))


# --- test_hits parsing -----------------------------------------------------

check(
    "parse_test_hits",
    pr_gate.parse_test_hits("crates/rpe-core=3\ncrates/rpe-gui=0\ngarbage\n")
    == {"crates/rpe-core": 3, "crates/rpe-gui": 0},
)


# --- unwired ignored suites through shared jobs --------------------

with tempfile.TemporaryDirectory() as d:
    root = Path(d)
    (root / ".github/workflows").mkdir(parents=True)
    (root / "scripts/ci/jobs").mkdir(parents=True)
    (root / "crates/rpe-core/tests").mkdir(parents=True)
    wired = root / "crates/rpe-core/tests/parity_samples.rs"
    wired.write_text("#[test]\n#[ignore]\nfn parity() {}\n")
    micro = root / "crates/rpe-core/tests/micro_samples.rs"
    micro.write_text("#[test]\n#[ignore]\nfn micro() {}\n")
    orphan = root / "crates/rpe-core/tests/orphan_samples.rs"
    orphan.write_text("#[test]\n#[ignore]\nfn orphan() {}\n")
    plain = root / "crates/rpe-core/tests/unit.rs"
    plain.write_text("#[test]\nfn plain() {}\n")
    (root / ".github/workflows/ci.yml").write_text(
        "run: bash scripts/ci/jobs/parity.sh\n"
    )
    (root / "scripts/ci/jobs/parity.sh").write_text(
        "cargo test -p rpe-core --test parity_samples -- --ignored\n"
        "cargo test -p rpe-core --test micro_samples -- --ignored\n"
    )
    (root / "scripts/ci/jobs/orphan.sh").write_text(
        "cargo test -p rpe-core --test orphan_samples -- --ignored\n"
    )
    check(
        "ignored suites wired only through invoked shared jobs",
        pr_gate.unwired_ignored_suites(root) == [orphan.as_posix()],
    )

with tempfile.TemporaryDirectory() as d:
    root = Path(d)
    (root / ".github/workflows").mkdir(parents=True)
    (root / "scripts/ci/jobs").mkdir(parents=True)
    (root / "crates/rpe-core/tests").mkdir(parents=True)
    commented = root / "crates/rpe-core/tests/commented_samples.rs"
    commented.write_text("#[test]\n#[ignore]\nfn commented() {}\n")
    (root / ".github/workflows/ci.yml").write_text(
        "run: bash scripts/ci/jobs/parity.sh\n"
    )
    (root / "scripts/ci/jobs/parity.sh").write_text(
        "# cargo test -p rpe-core --test commented_samples -- --ignored\n"
    )
    check(
        "comments alone do not wire ignored suites",
        pr_gate.unwired_ignored_suites(root) == [commented.as_posix()],
    )

# --- Rule 5: CLAUDE.md must stay a stub that imports AGENTS.md --------------

with tempfile.TemporaryDirectory() as d:
    root = Path(d)
    stub = "# Project guidance\n\nGuidance lives in AGENTS.md.\n\n@AGENTS.md\n"
    (root / "CLAUDE.md").write_text(stub)
    check("stub CLAUDE.md passes", pr_gate.claude_md_not_a_stub(root) is None)

    # A reintroduced guidance section is rejected.
    (root / "CLAUDE.md").write_text(stub + "\n## Opening PRs\n\ndo X\n")
    check(
        "section in CLAUDE.md rejected",
        pr_gate.claude_md_not_a_stub(root) is not None,
    )

    # Missing the import is rejected even with no sections.
    (root / "CLAUDE.md").write_text("# Project guidance\n\njust prose\n")
    check(
        "missing @AGENTS.md import rejected",
        pr_gate.claude_md_not_a_stub(root) is not None,
    )

with tempfile.TemporaryDirectory() as d:
    # No CLAUDE.md at all is fine (nothing to drift).
    check("absent CLAUDE.md ok", pr_gate.claude_md_not_a_stub(Path(d)) is None)


# --- Rule 6: release metadata must match workspace version ------------------

with tempfile.TemporaryDirectory() as d:
    root = Path(d)
    (root / "Cargo.toml").write_text(
        '[workspace.package]\nversion = "0.1.0"\n',
        encoding="utf-8",
    )
    (root / "CHANGELOG.md").write_text(
        "# Changelog\n\n"
        "## Unreleased\n\n"
        "No user-facing changes yet.\n\n"
        "## 0.1.0 - 2026-07-07\n\n"
        "### Added\n\n"
        "- First release.\n",
        encoding="utf-8",
    )
    check(
        "release metadata valid",
        release_metadata.validate(root, None)[0] == "0.1.0",
    )

    (root / "CHANGELOG.md").write_text(
        "# Changelog\n\n## Unreleased\n\n- First release.\n",
        encoding="utf-8",
    )
    try:
        release_metadata.validate(root, None)
    except ValueError as exc:
        check("release metadata missing version fails", "no section for 0.1.0" in str(exc))
    else:
        check("release metadata missing version fails", False)

    (root / "CHANGELOG.md").write_text(
        "# Changelog\n\n## 0.1.0\n\n",
        encoding="utf-8",
    )
    try:
        release_metadata.validate(root, None)
    except ValueError as exc:
        check("release metadata empty section fails", "section for 0.1.0 is empty" in str(exc))
    else:
        check("release metadata empty section fails", False)

if FAILS:
    print("FAILED:")
    for f in FAILS:
        print(f"  - {f}")
    sys.exit(1)
print("all pr_gate tests passed")
