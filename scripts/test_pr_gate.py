#!/usr/bin/env python3
"""Unit tests for the PR gate (scripts/pr_gate.py).

Runs the gate's pure helpers directly (no GitHub, no env). Kept dependency-free
(no pytest) so CI can invoke it with a bare `python3 scripts/test_pr_gate.py`.
"""
from __future__ import annotations

import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import pr_gate  # noqa: E402
import release_metadata  # noqa: E402

FAILS: list[str] = []


def check(name: str, cond: bool) -> None:
    if not cond:
        FAILS.append(name)


VERIFY = "## How to verify\nrun it\n"


# --- Rule 2: per-crate tests-or-justify ------------------------------------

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

# --- Rule 4: explicit release impact ---------------------------------------

check(
    "release note declaration",
    pr_gate.release_impact("release-impact: note") == ("note", ""),
)
check(
    "release none declaration",
    pr_gate.release_impact("release-impact: none - internal test refactor")
    == ("none", "internal test refactor"),
)
check(
    "CRLF body still declares release impact",
    pr_gate.release_impact("## Summary\r\nrelease-impact: note\r\n")
    == ("note", ""),
)
check(
    "CRLF body still declares platform impact",
    pr_gate.platform_impact("## Summary\r\nplatform-impact: all\r\n")
    == ("all", ""),
)
check(
    "duplicate release declarations rejected",
    pr_gate.release_impact("release-impact: note\nrelease-impact: none - no") is None,
)
check(
    "all-platform declaration",
    pr_gate.platform_impact("platform-impact: all") == ("all", ""),
)
check(
    "scoped platform declaration",
    pr_gate.platform_impact("platform-impact: windows - MSI packaging only")
    == ("windows", "MSI packaging only"),
)
check(
    "duplicate platform declarations rejected",
    pr_gate.platform_impact("platform-impact: all\nplatform-impact: none - docs")
    is None,
)



# --- test_hits parsing -----------------------------------------------------

check(
    "parse_test_hits",
    pr_gate.parse_test_hits("crates/rpe-core=3\ncrates/rpe-gui=0\ngarbage\n")
    == {"crates/rpe-core": 3, "crates/rpe-gui": 0},
)


# --- Rule 3: unwired ignored suites through shared jobs --------------------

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

# --- Section parsing --------------------------------------------------------

m = pr_gate.VERIFY_HEADER_RE.search("## How to verify\n\n")
check("empty verify section detected", m is not None and not pr_gate.section_body("## How to verify\n\n", m))
m = pr_gate.VERIFY_HEADER_RE.search(VERIFY)
check("non-empty verify section", m is not None and pr_gate.section_body(VERIFY, m) == "run it")

# `## How tested` is the heading some contributors' local `gh` PR-body policy
# requires; it satisfies this rule the same way, so neither policy needs a bypass.
TESTED = "## How tested\nrun it\n"
m = pr_gate.VERIFY_HEADER_RE.search(TESTED)
check("'How tested' satisfies the verify rule", m is not None and pr_gate.section_body(TESTED, m) == "run it")
m = pr_gate.VERIFY_HEADER_RE.search("## How tested\n\n")
check(
    "empty 'How tested' section detected",
    m is not None and not pr_gate.section_body("## How tested\n\n", m),
)
check(
    "unrelated 'how' heading is not a verify section",
    pr_gate.VERIFY_HEADER_RE.search("## How it works\nprose\n") is None,
)

# The machine-read declarations must survive being written as list items, for
# the same all-bullets PR template.
check(
    "bulleted release-impact is found",
    pr_gate.RELEASE_IMPACT_RE.search("- release-impact: note\n") is not None,
)
check(
    "bulleted platform-impact is found",
    pr_gate.PLATFORM_IMPACT_RE.search("- platform-impact: all\n") is not None,
)
check(
    "bulleted no-e2e is found",
    pr_gate.JUSTIFY_RE.search("* no-e2e: pure refactor\n") is not None,
)
check(
    "prose mentioning release-impact mid-line is still not a declaration",
    pr_gate.RELEASE_IMPACT_RE.search("we set release-impact: note later\n") is None,
)


if FAILS:
    print("FAILED:")
    for f in FAILS:
        print(f"  - {f}")
    sys.exit(1)
print("all pr_gate tests passed")
