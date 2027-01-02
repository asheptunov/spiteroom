#!/usr/bin/env python3
"""Dependency-free tests for the release-note compiler and review protocol."""
from __future__ import annotations

import copy
import json
import subprocess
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
# Scope native iPad vocabulary in the shared release changelog.
with tempfile.TemporaryDirectory() as folder:
    root = Path(folder)
    directory = root / release_notes.FRAGMENT_DIR
    directory.mkdir(parents=True)
    fragment = {
        "schema_version": 1, "id": "1", "section": "Changed",
        "area": "Import", "surface": "app", "platforms": ["ios"],
        "summary": "On iPad, open photos from the Files app.",
    }
    path = directory / "1.json"
    for platforms, summary, accepted in [
        (["ios"], fragment["summary"], True),
        (["windows"], fragment["summary"], False),
        (["all"], "Open photos from the Files app.", False),
        (["ios", "ios"], fragment["summary"], False),
        (["macos", "ios"], "Open photos through the Files app.", False),
        (["macos", "ios"], "Update through TestFlight on iPad and the system updater on macOS.", True),
        (["all"], "Open photos through the Files app on iPad and the system file browser on desktop.", True),
        (["ios"], "Open photos from the Files app.", False),
        (["windows", "macos", "ios"], "Open photos from the system file browser.", True),
        (["all", "ios"], "Open photos from the system file browser.", False),
    ]:
        path.write_text(json.dumps(dict(fragment, platforms=platforms, summary=summary)))
        loaded, errors = release_notes.load_fragments(root, config)
        check(f"platform scope: {platforms}, {summary}", bool(loaded) == accepted and bool(errors) != accepted)

# The packet, context-binding, and per-fragment freshness protocol run against a
# self-contained fixture set in a tempdir — never the live
# release-notes/fragments/ tree. A real note landing there shifts every sibling's
# context digest (context = all fragments except self), so asserting on the live
# set made this regression suite red on every legitimate fragment PR.
with tempfile.TemporaryDirectory() as fixture_dir:
    fixture_root = Path(fixture_dir)
    (fixture_root / release_notes.CONFIG_PATH).parent.mkdir(parents=True, exist_ok=True)
    (fixture_root / release_notes.CONFIG_PATH).write_text(
        (ROOT / release_notes.CONFIG_PATH).read_text(encoding="utf-8"), encoding="utf-8"
    )
    fragment_dir = fixture_root / release_notes.FRAGMENT_DIR
    fixture_review_dir = fixture_root / release_notes.FRAGMENT_REVIEW_DIR
    fragment_dir.mkdir(parents=True)
    fixture_review_dir.mkdir(parents=True)
    fixture_fragments = [
        {
            "schema_version": 1,
            "id": "0001",
            "section": "Added",
            "area": "Develop",
            "surface": "app",
            "platforms": ["all"],
            "summary": "Crop a photo to a chosen aspect ratio while keeping it centered.",
            "mcp": {"reason": "Fixture exercise for fragment metadata."},
        },
        {
            "schema_version": 1,
            "id": "0002",
            "section": "Fixed",
            "area": "Library",
            "surface": "app",
            "platforms": ["all"],
            "summary": "Selecting a folder now shows its photos without a manual refresh.",
        },
    ]
    for fixture_fragment in fixture_fragments:
        (fragment_dir / f"{fixture_fragment['id']}.json").write_text(
            json.dumps(fixture_fragment, indent=2), encoding="utf-8"
        )
    fixture_config = release_notes.load_config(fixture_root)
    fixtures, fixture_errors = release_notes.load_fragments(fixture_root, fixture_config)
    check("fixture fragments load clean", fixture_errors == [])

    packet = release_notes.fragment_review_packet(fixtures[0], fixture_config, fixtures)
    check(
        "fragment packet includes full Unreleased context",
        [entry["id"] for entry in packet["release_context"]] == ["0001", "0002"],
    )
    check(
        "fragment packet binds release context",
        bool(packet["review_schema"]["subject"]["context_sha256"]),
    )

    check(
        "MCP metadata survives in review packet",
        packet["fragment"]["mcp"] == fixture_fragments[0]["mcp"],
    )
    check(
        "MCP metadata does not leak into rendered prose",
        "Fixture exercise" not in release_notes.render_unreleased(fixtures, fixture_config),
    )
    without_mcp = dict(fixtures[0].raw)
    without_mcp.pop("mcp")
    check(
        "MCP metadata is bound to semantic review digest",
        release_notes.fragment_digest(fixtures[0].raw)
        != release_notes.fragment_digest(without_mcp),
    )

    target = fixtures[0]
    review_path = fixture_review_dir / f"{target.fragment_id}.json"
    changed_files = [f"{release_notes.FRAGMENT_DIR.as_posix()}/{target.fragment_id}.json"]

    def write_fixture_review(context_sha: str) -> None:
        review_path.write_text(
            json.dumps(
                {
                    "schema_version": 1,
                    "rubric_version": fixture_config["rubric_version"],
                    "subject": {
                        "kind": "fragment",
                        "id": target.fragment_id,
                        "sha256": release_notes.fragment_digest(target.raw),
                        "context_sha256": context_sha,
                    },
                    "reviewed_entries": [target.fragment_id],
                    "verdict": "pass",
                    "findings": [],
                },
                indent=2,
            ),
            encoding="utf-8",
        )

    write_fixture_review(release_notes.fragment_context_digest(fixtures, target.fragment_id))
    check(
        "changed fragment context review passes",
        release_notes.validate_changed_fragment_context(fixture_root, changed_files) == [],
    )
    write_fixture_review("0" * 64)
    check(
        "stale fragment release context rejected",
        any(
            "release context" in error
            for error in release_notes.validate_changed_fragment_context(
                fixture_root, changed_files
            )
        ),
    )
body = release_metadata.changelog_section(ROOT, "0.1.0")
published = release_metadata.format_release_notes("0.1.0", body)
check("Windows installer warning is published once", published.count("unknown-publisher") == 1)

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

    # render-unreleased --write replaces Unreleased in-place while preserving releases
    write_root = Path(directory) / "write-test"
    (write_root / "release-notes").mkdir(parents=True)
    (write_root / "release-notes/config.json").write_text(
        (ROOT / "release-notes/config.json").read_text(encoding="utf-8"),
        encoding="utf-8",
    )
    (write_root / "CHANGELOG.md").write_text(
        "# Changelog\n\n## Unreleased\n\n### Fixed\n\n- Stale bullet.\n\n## 0.1.0 - 2026-01-01\n\n### Added\n\n- Initial release.\n",
        encoding="utf-8",
    )
    write_run = subprocess.run(
        [sys.executable, str(ROOT / "scripts/release_notes.py"), "--root", str(write_root), "render-unreleased", "--write"],
        capture_output=True,
        text=True,
    )
    check("render-unreleased --write succeeds", write_run.returncode == 0)
    updated_cl = (write_root / "CHANGELOG.md").read_text(encoding="utf-8")
    check("render-unreleased --write updates Unreleased", "No user-facing changes yet." in updated_cl and "Stale bullet." not in updated_cl)
    check("render-unreleased --write preserves released sections", "## 0.1.0 - 2026-01-01\n\n### Added\n\n- Initial release.\n" in updated_cl)
    check_run = subprocess.run(
        [sys.executable, str(ROOT / "scripts/release_notes.py"), "--root", str(write_root), "render-unreleased", "--check"],
        capture_output=True,
        text=True,
    )
    check("render-unreleased --check passes immediately after --write", check_run.returncode == 0)
    conflict_run = subprocess.run(
        [sys.executable, str(ROOT / "scripts/release_notes.py"), "--root", str(write_root), "render-unreleased", "--write", "--check"],
        capture_output=True,
        text=True,
    )
    check("render-unreleased rejects --write with --check", conflict_run.returncode == 2)

check("complete repository check passes", release_notes.validate_repository(ROOT) == [])

if FAILURES:
    print("FAILED:")
    for failure in FAILURES:
        print(f"  - {failure}")
    sys.exit(1)
print("all release_notes tests passed")
