#!/usr/bin/env python3
"""Dependency-free tests for the release-note compiler and review protocol."""
from __future__ import annotations

import copy
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import release_metadata  # noqa: E402
import release_notes  # noqa: E402


ROOT = Path(__file__).resolve().parent.parent
FAILURES: list[str] = []


def check(name: str, condition: bool) -> None:
    if not condition:
        FAILURES.append(name)


config = release_notes.load_config(ROOT)

# The checked-in release is the passing end state of the original draft.
current = release_notes.parse_changelog(ROOT / "CHANGELOG.md")
current_entries = current.for_version("0.1.0")
check(
    "curated 0.1.0 passes objective audit",
    release_notes.audit_entries(current_entries, current, config) == [],
)
check(
    "curated 0.1.0 semantic review passes",
    release_notes.validate_version_review(ROOT, current, "0.1.0", config) == [],
)

# The regression fixture preserves representative excessive original notes.
draft = release_notes.parse_changelog(ROOT / "release-notes/fixtures/excessive-draft.md")
draft_entries = draft.for_version("9.9.9")
draft_findings = release_notes.audit_entries(draft_entries, draft, config)
codes = {finding.code for finding in draft_findings}
for expected in {
    "AREA",
    "DEVELOPER_JARGON",
    "IMPLEMENTATION_DETAIL",
    "LENGTH",
    "PLANNED_WORK",
    "PLATFORM_ASSUMPTION",
    "SECTION",
}:
    check(f"draft reports {expected}", expected in codes)

draft_review = release_notes.load_json(
    ROOT / "release-notes/fixtures/excessive-draft.review.json"
)
check(
    "revise review is current and actionable",
    release_notes.verify_review(
        draft_review,
        subject_kind="changelog",
        subject_id="9.9.9",
        digest=release_notes.subject_digest(draft_entries),
        entry_ids=[entry.entry_id for entry in draft_entries],
        rubric_version=config["rubric_version"],
        require_pass=False,
    )
    == [],
)

# Every proposed replacement must itself satisfy the objective prose rules.
entry_by_id = {entry.entry_id: entry for entry in draft_entries}
for finding in draft_review["findings"]:
    if finding["disposition"] == "omit":
        continue
    original = entry_by_id[finding["entry_id"]]
    candidate = release_notes.Entry(
        "9.9.9",
        finding.get("target_section", original.section),
        original.ordinal,
        finding["proposal"],
        original.line,
    )
    candidate_changelog = release_notes.Changelog(
        (candidate,), {(candidate.version, candidate.section): (candidate.line,)},
    )
    check(
        f"proposal passes objective rules: {finding['entry_id']}",
        release_notes.audit_entries([candidate], candidate_changelog, config) == [],
    )

# Reviews are content-addressed and go stale after a prose change.
stale = copy.deepcopy(draft_review)
stale["subject"]["sha256"] = "0" * 64
check(
    "stale semantic review rejected",
    any(
        "stale" in error
        for error in release_notes.verify_review(
            stale,
            subject_kind="changelog",
            subject_id="9.9.9",
            digest=release_notes.subject_digest(draft_entries),
            entry_ids=[entry.entry_id for entry in draft_entries],
            rubric_version=config["rubric_version"],
            require_pass=False,
        )
    ),
)

fragments, fragment_errors = release_notes.load_fragments(ROOT, config)
check("fragment schema passes", fragment_errors == [])
check("fragment semantic reviews pass", release_notes.validate_fragment_reviews(ROOT, fragments, config) == [])
check(
    "Unreleased is rendered from fragments",
    release_notes.unreleased_section((ROOT / "CHANGELOG.md").read_text(encoding="utf-8"))
    == release_notes.render_unreleased(fragments, config),
)
packet = release_notes.fragment_review_packet(fragments[0], config, fragments)
check(
    "fragment packet includes full Unreleased context",
    packet["release_context"]
    == [
        {
            "id": "159",
            "section": "Changed",
            "text": "Performance: The app remains responsive while importing large photo collections.",
        },
        {
            "id": "161",
            "section": "Fixed",
            "text": "Develop: Before/after comparisons now keep the same crop and orientation on both sides.",
        },
        {
            "id": "166",
            "section": "Fixed",
            "text": "Library: Deleting multiple photos from disk no longer stalls the app on macOS.",
        },
        {
            "id": "181",
            "section": "Added",
            "text": "Updates: Automatically check for updates in the background and show a dismissible notice when a new version is available.",
        },
        {
            "id": "183",
            "section": "Added",
            "text": "Updates: Install updates from the app on Windows while preserving your library, settings, and shortcuts.",
        },
        {
            "id": "191",
            "section": "Changed",
            "text": "Library: Single-click a grid photo to select it; double-click to open it in Develop.",
        },
        {
            "id": "216",
            "section": "Fixed",
            "text": "Updates: Checking for and downloading updates now succeeds instead of failing every time.",
        },
    ],
)
check("fragment packet binds release context", bool(packet["review_schema"]["subject"]["context_sha256"]))
body = release_metadata.changelog_section(ROOT, "0.1.0")
published = release_metadata.format_release_notes("0.1.0", body)
check("Windows installer warning is published once", published.count("unknown-publisher") == 1)

check(
    "changed fragment context review passes",
    release_notes.validate_changed_fragment_context(
        ROOT, ["release-notes/fragments/191.json"]
    )
    == [],
)

fragment_review = release_notes.load_json(
    ROOT / "release-notes/reviews/fragments/191.json"
)
stale_context_review = copy.deepcopy(fragment_review)
stale_context_review["subject"]["context_sha256"] = "0" * 64
check(
    "stale fragment release context rejected",
    any(
        "release context" in error
        for error in release_notes.verify_review(
            stale_context_review,
            subject_kind="fragment",
            subject_id="191",
            digest=release_notes.fragment_digest(fragments[0].raw),
            entry_ids=["191"],
            rubric_version=config["rubric_version"],
            require_pass=True,
            context_digest=release_notes.fragment_context_digest(fragments, "191"),
        )
    ),
)
with tempfile.TemporaryDirectory() as directory:
    empty_root = Path(directory)
    empty_fragments, empty_errors = release_notes.load_fragments(empty_root, config)
    check("empty post-release fragment set is valid", empty_fragments == [] and empty_errors == [])

    review_directory = empty_root / release_notes.FRAGMENT_REVIEW_DIR
    review_directory.mkdir(parents=True)
    (review_directory / "orphan.json").write_text("{}", encoding="utf-8")
    check(
        "orphan fragment review rejected",
        any(
            "orphan semantic review" in error
            for error in release_notes.validate_fragment_reviews(
                empty_root, [], config
            )
        ),
    )

check("complete repository check passes", release_notes.validate_repository(ROOT) == [])

if FAILURES:
    print("FAILED:")
    for failure in FAILURES:
        print(f"  - {failure}")
    sys.exit(1)
print("all release_notes tests passed")
