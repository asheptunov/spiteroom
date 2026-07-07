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
# Two crates changed, only one tested → the other is reported.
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


# --- test_hits parsing -----------------------------------------------------

check(
    "parse_test_hits",
    pr_gate.parse_test_hits("crates/rpe-core=3\ncrates/rpe-gui=0\ngarbage\n")
    == {"crates/rpe-core": 3, "crates/rpe-gui": 0},
)


# --- Rule 3: unwired ignored suites ----------------------------------------

with tempfile.TemporaryDirectory() as d:
    root = Path(d)
    (root / ".github/workflows").mkdir(parents=True)
    (root / "crates/rpe-core/tests").mkdir(parents=True)
    wired = root / "crates/rpe-core/tests/parity_samples.rs"
    wired.write_text("#[test]\n#[ignore]\nfn parity() {}\n")
    unwired = root / "crates/rpe-core/tests/micro_samples.rs"
    unwired.write_text("#[test]\n#[ignore]\nfn micro() {}\n")
    plain = root / "crates/rpe-core/tests/unit.rs"
    plain.write_text("#[test]\nfn plain() {}\n")  # not ignored → never required
    (root / ".github/workflows/ci.yml").write_text(
        "run: cargo test --test parity_samples -- --ignored\n"
    )
    check(
        "unwired ignored suite detected, wired+plain ignored",
        pr_gate.unwired_ignored_suites(root)
        == [unwired.as_posix()],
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


# --- Section parsing --------------------------------------------------------

m = pr_gate.VERIFY_HEADER_RE.search("## How to verify\n\n")
check("empty verify section detected", m is not None and not pr_gate.section_body("## How to verify\n\n", m))
m = pr_gate.VERIFY_HEADER_RE.search(VERIFY)
check("non-empty verify section", m is not None and pr_gate.section_body(VERIFY, m) == "run it")


if FAILS:
    print("FAILED:")
    for f in FAILS:
        print(f"  - {f}")
    sys.exit(1)
print("all pr_gate tests passed")
