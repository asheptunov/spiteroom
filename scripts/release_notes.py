#!/usr/bin/env python3
"""Compile and validate Spiteroom release notes.

The deterministic half of the release-note pipeline owns structure, fragments,
rendering, objective prose limits, and freshness of semantic reviews. The
semantic judgment itself is performed by an independent LLM/editor using the
packet emitted by ``review-packet``; this script verifies that the resulting
review covers the exact bytes being published.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Any


CONFIG_PATH = Path("release-notes/config.json")
FRAGMENT_DIR = Path("release-notes/fragments")
FRAGMENT_REVIEW_DIR = Path("release-notes/reviews/fragments")
VERSION_REVIEW_DIR = Path("release-notes/reviews/versions")
CHANGELOG_PATH = Path("CHANGELOG.md")

VERSION_HEADER_RE = re.compile(r"^## (?P<version>Unreleased|\d+\.\d+\.\d+)(?:\s+-.*)?$")
SECTION_HEADER_RE = re.compile(r"^### (?P<section>.+?)\s*$")
BULLET_RE = re.compile(r"^- (?P<text>.+)$")
FUTURE_WORK_RE = re.compile(r"\b(planned|follow[- ]?up|coming soon|later work|to be added)\b", re.I)
IMPLEMENTATION_PATTERNS = (
    re.compile(r"\bSQLite\b", re.I),
    re.compile(r"\b(?:keymap|namespace|schema version|GUI subsystem|git SHA)\b", re.I),
    re.compile(r"\b(?:xmp|crs|tiff):[A-Za-z]", re.I),
    re.compile(r"\b[A-Za-z_][A-Za-z0-9_]*::[A-Za-z_]"),
    re.compile(r"(?:^|\s)--[a-z][a-z0-9-]*"),
    re.compile(r"\brpe\s+(?:import|list|groups|catalog|imports)\b", re.I),
    re.compile(r"\b(?:re-?render|in-memory behavior|app-data dir)\b", re.I),
)


@dataclass(frozen=True)
class Entry:
    version: str
    section: str
    ordinal: int
    text: str
    line: int

    @property
    def entry_id(self) -> str:
        section = re.sub(r"[^a-z0-9]+", "-", self.section.lower()).strip("-")
        return f"{self.version}/{section}/{self.ordinal}"


@dataclass(frozen=True)
class Changelog:
    entries: tuple[Entry, ...]
    section_occurrences: dict[tuple[str, str], tuple[int, ...]]

    def for_version(self, version: str) -> list[Entry]:
        return [entry for entry in self.entries if entry.version == version]


@dataclass(frozen=True)
class Finding:
    code: str
    message: str
    entry_id: str | None = None
    line: int | None = None
    suggestion: str | None = None

    def as_dict(self) -> dict[str, Any]:
        return {
            key: value
            for key, value in {
                "code": self.code,
                "entry_id": self.entry_id,
                "line": self.line,
                "message": self.message,
                "suggestion": self.suggestion,
            }.items()
            if value is not None
        }


@dataclass(frozen=True)
class Fragment:
    fragment_id: str
    section: str
    area: str
    surface: str
    platforms: tuple[str, ...]
    summary: str
    path: Path
    raw: dict[str, Any]

    @property
    def rendered_text(self) -> str:
        return f"{self.area}: {self.summary}"


def load_json(path: Path) -> dict[str, Any]:
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        raise ValueError(f"{path.as_posix()}: cannot read JSON: {exc}") from exc
    if not isinstance(value, dict):
        raise ValueError(f"{path.as_posix()}: top-level JSON value must be an object")
    return value


def load_config(root: Path) -> dict[str, Any]:
    config = load_json(root / CONFIG_PATH)
    required = {"schema_version", "rubric_version", "max_words", "sections", "areas", "surfaces", "platforms"}
    missing = sorted(required - config.keys())
    if missing:
        raise ValueError(f"{CONFIG_PATH.as_posix()}: missing {', '.join(missing)}")
    return config


def parse_changelog_text(text: str) -> Changelog:
    entries: list[Entry] = []
    occurrences: dict[tuple[str, str], list[int]] = {}
    version: str | None = None
    section: str | None = None
    ordinal = 0
    pending: list[str] = []
    pending_line = 0

    def flush() -> None:
        nonlocal pending, pending_line
        if pending and version and section:
            entries.append(Entry(version, section, ordinal, " ".join(pending), pending_line))
        pending = []
        pending_line = 0

    for line_number, line in enumerate(text.splitlines(), 1):
        version_match = VERSION_HEADER_RE.match(line)
        if version_match:
            flush()
            version = version_match.group("version")
            section = None
            ordinal = 0
            continue
        section_match = SECTION_HEADER_RE.match(line)
        if section_match and version:
            flush()
            section = section_match.group("section")
            occurrences.setdefault((version, section), []).append(line_number)
            ordinal = 0
            continue
        bullet_match = BULLET_RE.match(line)
        if bullet_match and version and section:
            flush()
            ordinal += 1
            pending = [bullet_match.group("text").strip()]
            pending_line = line_number
            continue
        if pending and line.strip() and not line.lstrip().startswith("#"):
            pending.append(line.strip())
        elif pending and not line.strip():
            flush()
    flush()
    return Changelog(tuple(entries), {key: tuple(value) for key, value in occurrences.items()})


def parse_changelog(path: Path) -> Changelog:
    return parse_changelog_text(path.read_text(encoding="utf-8"))


def word_count(text: str) -> int:
    return len(re.findall(r"\b[\w][\w'/-]*\b", text, flags=re.UNICODE))


def sentence_count(text: str) -> int:
    # Count sentence-ending punctuation only when followed by another sentence;
    # the final punctuation contributes the last sentence. This tolerates XMP,
    # file extensions, abbreviations, shortcuts, and list punctuation.
    boundaries = len(re.findall(r"[.!?][\"')\]]*\s+(?=[A-Z0-9])", text))
    return boundaries + 1


def subject_digest(entries: list[Entry]) -> str:
    payload = [
        {"id": entry.entry_id, "section": entry.section, "text": entry.text}
        for entry in entries
    ]
    encoded = json.dumps(payload, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    return hashlib.sha256(encoded).hexdigest()


def fragment_digest(raw: dict[str, Any]) -> str:
    encoded = json.dumps(raw, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return hashlib.sha256(encoded).hexdigest()


def fragment_context_digest(fragments: list[Fragment], exclude_id: str) -> str:
    payload = [
        {"id": fragment.fragment_id, "sha256": fragment_digest(fragment.raw)}
        for fragment in sorted(fragments, key=lambda item: item.fragment_id)
        if fragment.fragment_id != exclude_id
    ]
    encoded = json.dumps(payload, separators=(",", ":")).encode("utf-8")
    return hashlib.sha256(encoded).hexdigest()


def audit_entries(entries: list[Entry], changelog: Changelog, config: dict[str, Any]) -> list[Finding]:
    findings: list[Finding] = []
    sections = config["sections"]
    areas = set(config["areas"])
    max_words = int(config["max_words"])

    versions = {entry.version for entry in entries}
    for (version, section), lines in changelog.section_occurrences.items():
        if version in versions and len(lines) > 1:
            findings.append(Finding(
                "DUPLICATE_SECTION",
                f"{version} contains {len(lines)} '{section}' sections; merge them into one.",
                line=lines[1],
            ))

    section_positions = {name: index for index, name in enumerate(sections)}
    last_position = -1
    seen_sections: set[str] = set()
    for entry in entries:
        if entry.section not in section_positions:
            findings.append(Finding(
                "SECTION",
                f"'{entry.section}' is not an allowed release-note section.",
                entry.entry_id,
                entry.line,
                "Move the user-visible outcome to Added, Changed, Fixed, Removed, or Known limitations.",
            ))
        elif entry.section not in seen_sections:
            position = section_positions[entry.section]
            if position < last_position:
                findings.append(Finding(
                    "SECTION_ORDER",
                    f"'{entry.section}' appears out of canonical order.",
                    entry.entry_id,
                    entry.line,
                ))
            last_position = max(last_position, position)
            seen_sections.add(entry.section)

        count = word_count(entry.text)
        if count > max_words:
            findings.append(Finding(
                "LENGTH",
                f"Entry has {count} words; the limit is {max_words}.",
                entry.entry_id,
                entry.line,
                "Keep only the user-visible capability or outcome in one sentence.",
            ))
        if sentence_count(entry.text) > 1:
            findings.append(Finding(
                "ONE_SENTENCE",
                "Entry contains more than one sentence.",
                entry.entry_id,
                entry.line,
                "Collapse it to one user-facing sentence or split genuinely separate changes.",
            ))
        if FUTURE_WORK_RE.search(entry.text):
            findings.append(Finding(
                "PLANNED_WORK",
                "Release notes describe future or planned work.",
                entry.entry_id,
                entry.line,
                "Remove roadmap information; document only behavior present in this release.",
            ))

        prefix_match = re.match(r"^(?P<area>[A-Za-z][A-Za-z ]+):\s+", entry.text)
        if not prefix_match:
            findings.append(Finding(
                "AREA",
                "Entry does not begin with a canonical user-facing area.",
                entry.entry_id,
                entry.line,
                f"Begin with one of: {', '.join(config['areas'])}.",
            ))
        elif prefix_match.group("area") not in areas:
            findings.append(Finding(
                "AREA",
                f"'{prefix_match.group('area')}' is not a canonical user-facing area.",
                entry.entry_id,
                entry.line,
                f"Use the application workflow, such as Library or Develop, rather than an implementation layer.",
            ))

        if any(pattern.search(entry.text) for pattern in IMPLEMENTATION_PATTERNS):
            findings.append(Finding(
                "IMPLEMENTATION_DETAIL",
                "Entry contains implementation or developer-interface details.",
                entry.entry_id,
                entry.line,
                "Describe what becomes possible, faster, safer, or more reliable for the user.",
            ))
        if re.search(r"\bTrash\b", entry.text) and "Recycle Bin" not in entry.text and not entry.text.startswith("Installation: macOS"):
            findings.append(Finding(
                "PLATFORM_ASSUMPTION",
                "'Trash' assumes macOS terminology for a cross-platform behavior.",
                entry.entry_id,
                entry.line,
                "Use 'Trash/Recycle Bin' or describe the behavior as platform-specific.",
            ))
        if re.search(r"\b(?:Finder|Quick Look)\b", entry.text) and not entry.text.startswith("Installation: macOS"):
            findings.append(Finding(
                "PLATFORM_ASSUMPTION",
                "Entry names macOS viewers for behavior that is not scoped to macOS.",
                entry.entry_id,
                entry.line,
                "Use 'the system file browser and compatible photo apps'.",
            ))
        if re.search(r"\bquarantine attribute\b", entry.text, re.I):
            findings.append(Finding(
                "DEVELOPER_JARGON",
                "'quarantine attribute' is implementation-oriented installation jargon.",
                entry.entry_id,
                entry.line,
                "Give the normal first-launch action instead.",
            ))

    normalized: dict[str, Entry] = {}
    for entry in entries:
        key = re.sub(r"\W+", " ", entry.text.lower()).strip()
        if key in normalized:
            findings.append(Finding(
                "DUPLICATE",
                f"Entry duplicates {normalized[key].entry_id}.",
                entry.entry_id,
                entry.line,
                "Keep a single source for the release fact or caveat.",
            ))
        else:
            normalized[key] = entry
    return findings


MCP_DECLARATION_HINT = (
    'Declare "mcp": {"tool": "<tool name>", "test": "<path>::<test_name>"} '
    'or "mcp": {"reason": "<specific reason MCP access is inappropriate>"} '
    "in the release-note fragment."
)


def valid_mcp_declaration(coverage: object) -> bool:
    """Optional fragment metadata uses one of two mutually exclusive forms."""
    return (
        isinstance(coverage, dict)
        and set(coverage) in ({"tool", "test"}, {"reason"})
        and all(isinstance(value, str) and value.strip() for value in coverage.values())
    )


def load_fragments(root: Path, config: dict[str, Any]) -> tuple[list[Fragment], list[str]]:
    fragments: list[Fragment] = []
    errors: list[str] = []
    directory = root / FRAGMENT_DIR
    if not directory.exists():
        return fragments, []
    for path in sorted(directory.glob("*.json")):
        try:
            raw = load_json(path)
            required = {"schema_version", "id", "section", "area", "surface", "platforms", "summary"}
            unknown = sorted(raw.keys() - required - {"mcp"})
            missing = sorted(required - raw.keys())
            if missing or unknown:
                pieces = []
                if missing:
                    pieces.append(f"missing {', '.join(missing)}")
                if unknown:
                    pieces.append(f"unknown {', '.join(unknown)}")
                raise ValueError("; ".join(pieces))
            if "mcp" in raw and not valid_mcp_declaration(raw["mcp"]):
                raise ValueError(MCP_DECLARATION_HINT)
            fragment_id = str(raw["id"])
            if path.stem != fragment_id:
                raise ValueError(f"id '{fragment_id}' must match filename '{path.stem}.json'")
            if raw["schema_version"] != config["schema_version"]:
                raise ValueError("schema_version does not match release-notes/config.json")
            if raw["section"] not in config["sections"]:
                raise ValueError(f"invalid section '{raw['section']}'")
            if raw["area"] not in config["areas"]:
                raise ValueError(f"invalid area '{raw['area']}'")
            if raw["surface"] not in config["surfaces"]:
                raise ValueError(f"invalid surface '{raw['surface']}'")
            platforms = raw["platforms"]
            if not isinstance(platforms, list) or not platforms or not all(isinstance(item, str) for item in platforms):
                raise ValueError("platforms must be a non-empty string array")
            if any(item not in config["platforms"] for item in platforms):
                raise ValueError("platforms contains an unsupported value")
            if len(platforms) != len(set(platforms)):
                raise ValueError("platforms cannot contain duplicate values")
            if "all" in platforms and len(platforms) != 1:
                raise ValueError("platform 'all' cannot be combined with another platform")
            summary = raw["summary"]
            if not isinstance(summary, str) or not summary.strip():
                raise ValueError("summary must be a non-empty string")
            names_ipad = re.search(r"\biPad(?:OS)?\b", summary)
            if re.search(r"\b(?:Files app|TestFlight)\b", summary) and (
                not names_ipad or not ({"ios", "all"} & set(platforms))
            ):
                raise ValueError("PLATFORM_ASSUMPTION: scope Files app and TestFlight terminology to iPad")
            if platforms == ["ios"] and not names_ipad:
                raise ValueError("PLATFORM_ASSUMPTION: identify iPad or iPadOS in an iPad-only summary")
            fragment = Fragment(fragment_id, raw["section"], raw["area"], raw["surface"], tuple(platforms), summary.strip(), path, raw)
            synthetic = Entry("Unreleased", fragment.section, 1, fragment.rendered_text, 1)
            objective = audit_entries([synthetic], Changelog((synthetic,), {("Unreleased", fragment.section): (1,)}), config)
            if objective:
                raise ValueError("; ".join(f"{finding.code}: {finding.message}" for finding in objective))
            fragments.append(fragment)
        except ValueError as exc:
            errors.append(f"{path.relative_to(root).as_posix()}: {exc}")
    ids = [fragment.fragment_id for fragment in fragments]
    if len(ids) != len(set(ids)):
        errors.append("fragment ids must be unique")
    return fragments, errors


def verify_review(
    review: dict[str, Any],
    *,
    subject_kind: str,
    subject_id: str,
    digest: str,
    entry_ids: list[str],
    rubric_version: int,
    require_pass: bool,
    context_digest: str | None = None,
) -> list[str]:
    errors: list[str] = []
    if review.get("schema_version") != 1:
        errors.append("review schema_version must be 1")
    if review.get("rubric_version") != rubric_version:
        errors.append("review rubric_version is stale")
    subject = review.get("subject")
    if not isinstance(subject, dict):
        errors.append("review subject must be an object")
    else:
        if subject.get("kind") != subject_kind or str(subject.get("id")) != subject_id:
            errors.append("review subject does not match")
        if subject.get("sha256") != digest:
            errors.append("review is stale: subject sha256 does not match")
        if context_digest is not None and subject.get("context_sha256") != context_digest:
            errors.append("review is stale: release context sha256 does not match")

    reviewed = review.get("reviewed_entries")
    if reviewed != entry_ids:
        errors.append("reviewed_entries must list every subject entry once, in packet order")
    verdict = review.get("verdict")
    if verdict not in {"pass", "revise"}:
        errors.append("review verdict must be 'pass' or 'revise'")
    if require_pass and verdict != "pass":
        errors.append("semantic review has not passed")
    findings = review.get("findings")
    if not isinstance(findings, list):
        errors.append("review findings must be an array")
        findings = []
    valid_ids = set(entry_ids)
    for index, finding in enumerate(findings):
        label = f"finding {index + 1}"
        if not isinstance(finding, dict):
            errors.append(f"{label} must be an object")
            continue
        if finding.get("entry_id") not in valid_ids:
            errors.append(f"{label} references an unknown entry_id")
        codes = finding.get("codes")
        if not isinstance(codes, list) or not codes or not all(isinstance(code, str) and code for code in codes):
            errors.append(f"{label} codes must be a non-empty string array")
        disposition = finding.get("disposition")
        if disposition not in {"rewrite", "merge", "omit"}:
            errors.append(f"{label} disposition must be rewrite, merge, or omit")
        if disposition in {"rewrite", "merge"} and not str(finding.get("proposal", "")).strip():
            errors.append(f"{label} requires a proposed replacement")
        if disposition == "omit" and not str(finding.get("reason", "")).strip():
            errors.append(f"{label} requires an omission reason")
    if verdict == "pass" and findings:
        errors.append("a passing review cannot contain unresolved findings")
    if verdict == "revise" and not findings:
        errors.append("a revise verdict must contain actionable findings")
    return errors


def render_unreleased(fragments: list[Fragment], config: dict[str, Any]) -> str:
    lines = ["## Unreleased"]
    for section in config["sections"]:
        selected = sorted(
            (fragment for fragment in fragments if fragment.section == section),
            key=lambda fragment: (fragment.area, fragment.fragment_id),
        )
        if not selected:
            continue
        lines.extend(["", f"### {section}", ""])
        lines.extend(f"- {fragment.rendered_text}" for fragment in selected)
    if len(lines) == 1:
        lines.extend(["", "No user-facing changes yet."])
    return "\n".join(lines) + "\n"


UNRELEASED_SECTION_RE = re.compile(
    r"(?ms)^## Unreleased\s*\n.*?(?=^## \d+\.\d+\.\d+(?:\s+-.*)?$|\Z)"
)


def unreleased_section(text: str) -> str:
    match = UNRELEASED_SECTION_RE.search(text)
    if not match:
        raise ValueError("CHANGELOG.md has no Unreleased section")
    return match.group(0).rstrip() + "\n"


def replace_unreleased_section(text: str, rendered: str) -> str:
    match = UNRELEASED_SECTION_RE.search(text)
    if not match:
        raise ValueError("CHANGELOG.md has no Unreleased section")
    newline = "\r\n" if "\r\n" in text else "\n"
    replacement = rendered.rstrip("\r\n") + newline
    tail = text[match.end() :]
    if tail:
        replacement += newline
    if newline == "\r\n":
        replacement = replacement.replace("\r\n", "\n").replace("\n", "\r\n")
    return text[: match.start()] + replacement + tail


def version_review_path(root: Path, version: str) -> Path:
    return root / VERSION_REVIEW_DIR / f"{version}.json"


def validate_version_review(root: Path, changelog: Changelog, version: str, config: dict[str, Any], require_pass: bool = True) -> list[str]:
    entries = changelog.for_version(version)
    if not entries:
        return [f"CHANGELOG.md has no entries for {version}"]
    path = version_review_path(root, version)
    if not path.exists():
        return [f"missing semantic review: {path.relative_to(root).as_posix()}"]
    try:
        review = load_json(path)
    except ValueError as exc:
        return [str(exc)]
    return verify_review(
        review,
        subject_kind="changelog",
        subject_id=version,
        digest=subject_digest(entries),
        entry_ids=[entry.entry_id for entry in entries],
        rubric_version=config["rubric_version"],
        require_pass=require_pass,
    )


def validate_fragment_reviews(root: Path, fragments: list[Fragment], config: dict[str, Any]) -> list[str]:
    errors: list[str] = []
    review_directory = root / FRAGMENT_REVIEW_DIR
    fragment_ids = {fragment.fragment_id for fragment in fragments}
    if review_directory.exists():
        for review_path in sorted(review_directory.glob("*.json")):
            if review_path.stem not in fragment_ids:
                errors.append(
                    f"orphan semantic review without fragment: "
                    f"{review_path.relative_to(root).as_posix()}"
                )
    for fragment in fragments:
        path = review_directory / f"{fragment.fragment_id}.json"
        if not path.exists():
            errors.append(f"missing semantic review: {path.relative_to(root).as_posix()}")
            continue
        try:
            review = load_json(path)
        except ValueError as exc:
            errors.append(str(exc))
            continue
        errors.extend(
            f"{path.relative_to(root).as_posix()}: {error}"
            for error in verify_review(
                review,
                subject_kind="fragment",
                subject_id=fragment.fragment_id,
                digest=fragment_digest(fragment.raw),
                entry_ids=[fragment.fragment_id],
                rubric_version=config["rubric_version"],
                require_pass=True,
            )
        )
    return errors


def workspace_version(root: Path) -> str:
    text = (root / "Cargo.toml").read_text(encoding="utf-8")
    match = re.search(r'(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"', text)
    if not match:
        raise ValueError("could not find workspace.package version")
    return match.group(1)


def validate_repository(root: Path) -> list[str]:
    if not (root / CONFIG_PATH).exists():
        return []
    errors: list[str] = []
    try:
        config = load_config(root)
        changelog = parse_changelog(root / CHANGELOG_PATH)
    except (OSError, ValueError) as exc:
        return [str(exc)]

    fragments, fragment_errors = load_fragments(root, config)
    errors.extend(fragment_errors)
    errors.extend(validate_fragment_reviews(root, fragments, config))

    actual = unreleased_section((root / CHANGELOG_PATH).read_text(encoding="utf-8"))
    expected = render_unreleased(fragments, config)
    if actual != expected:
        errors.append(
            "CHANGELOG.md Unreleased section is not generated from release-note fragments; "
            "run 'python scripts/release_notes.py render-unreleased --write'"
        )

    versions = ["Unreleased", workspace_version(root)]
    for version in versions:
        entries = changelog.for_version(version)
        errors.extend(
            f"CHANGELOG.md:{finding.line or 1}: {finding.code}: {finding.message}"
            for finding in audit_entries(entries, changelog, config)
        )
    errors.extend(validate_version_review(root, changelog, versions[1], config))
    return errors
def validate_changed_fragment_context(
    root: Path, changed_files: list[str]
) -> list[str]:
    changed_ids = {
        Path(path).stem
        for path in changed_files
        if path.startswith(FRAGMENT_DIR.as_posix() + "/") and path.endswith(".json")
    }
    if not changed_ids:
        return []
    config = load_config(root)
    fragments, errors = load_fragments(root, config)
    by_id = {fragment.fragment_id: fragment for fragment in fragments}
    for fragment_id in sorted(changed_ids):
        fragment = by_id.get(fragment_id)
        if fragment is None:
            continue  # release prep may move a consumed fragment into the archive
        review_path = root / FRAGMENT_REVIEW_DIR / f"{fragment_id}.json"
        if not review_path.exists():
            continue  # validate_fragment_reviews reports the clearer missing-review error
        try:
            review = load_json(review_path)
        except ValueError:
            continue  # validate_fragment_reviews reports the parse error
        errors.extend(
            f"{review_path.relative_to(root).as_posix()}: {error}"
            for error in verify_review(
                review,
                subject_kind="fragment",
                subject_id=fragment_id,
                digest=fragment_digest(fragment.raw),
                entry_ids=[fragment_id],
                rubric_version=config["rubric_version"],
                require_pass=True,
                context_digest=fragment_context_digest(fragments, fragment_id),
            )
        )
    return errors




def review_packet(entries: list[Entry], subject_id: str, config: dict[str, Any]) -> dict[str, Any]:
    return {
        "instructions": (
            "Act as an independent release-note editor. Review every entry against "
            "docs/RELEASE_NOTES.md and return a semantic-review JSON object. Focus on "
            "user outcomes, notability, section fit, redundancy across the whole set, "
            "platform-neutral language, and unsupported or planned claims. Every rewrite "
            "or merge finding needs exact replacement prose; every omission needs a reason."
        ),
        "review_schema": {
            "schema_version": 1,
            "rubric_version": config["rubric_version"],
            "subject": {"kind": "changelog", "id": subject_id, "sha256": subject_digest(entries)},
            "reviewed_entries": [entry.entry_id for entry in entries],
            "verdict": "pass | revise",
            "findings": [
                {
                    "entry_id": "entry id",
                    "codes": ["semantic violation code"],
                    "disposition": "rewrite | merge | omit",
                    "proposal": "required for rewrite/merge",
                    "reason": "required for omit",
                }
            ],
        },
        "entries": [
            {"entry_id": entry.entry_id, "section": entry.section, "text": entry.text}
            for entry in entries
        ],
    }


def fragment_review_packet(
    fragment: Fragment, config: dict[str, Any], fragments: list[Fragment]
) -> dict[str, Any]:
    return {
        "instructions": (
            "Act as an independent release-note editor. Review this fragment against "
            "docs/RELEASE_NOTES.md and the other Unreleased entries supplied by the "
            "author. Return the semantic-review JSON object below. Require a direct "
            "user outcome, appropriate notability and section, platform-neutral wording, "
            "and no implementation detail or planned work. A rewrite needs exact prose; "
            "an omission needs a concrete reason. When MCP metadata is present, check "
            "whether its cited test exercises the capability or its exclusion reason is appropriate."
        ),
        "review_schema": {
            "schema_version": 1,
            "rubric_version": config["rubric_version"],
            "subject": {
                "kind": "fragment",
                "id": fragment.fragment_id,
                "sha256": fragment_digest(fragment.raw),
                "context_sha256": fragment_context_digest(
                    fragments, fragment.fragment_id
                ),
            },
            "reviewed_entries": [fragment.fragment_id],
            "verdict": "pass | revise",
            "findings": [
                {
                    "entry_id": fragment.fragment_id,
                    "codes": ["semantic violation code"],
                    "disposition": "rewrite | merge | omit",
                    "proposal": "required for rewrite/merge",
                    "reason": "required for omit",
                }
            ],
        },
        "fragment": fragment.raw,
        "release_context": [
            {
                "id": item.fragment_id,
                "section": item.section,
                "text": item.rendered_text,
            }
            for item in fragments
        ],
    }


def print_findings(findings: list[Finding], as_json: bool) -> None:
    if as_json:
        print(json.dumps([finding.as_dict() for finding in findings], indent=2, ensure_ascii=False))
        return
    if not findings:
        print("release-note audit passed")
        return
    for finding in findings:
        location = f"line {finding.line}: " if finding.line else ""
        entry = f" [{finding.entry_id}]" if finding.entry_id else ""
        print(f"{location}{finding.code}{entry}: {finding.message}")
        if finding.suggestion:
            print(f"  suggestion: {finding.suggestion}")

def print_semantic_review(review: dict[str, Any]) -> None:
    if review["verdict"] == "pass":
        print("semantic review passed")
        return
    print("semantic review requires revision:")
    for finding in review["findings"]:
        codes = ", ".join(finding["codes"])
        print(f"- {finding['entry_id']} [{codes}]: {finding['disposition']}")
        if finding["disposition"] in {"rewrite", "merge"}:
            if finding.get("target_section"):
                print(f"  target section: {finding['target_section']}")
            print(f"  proposal: {finding['proposal']}")
        else:
            print(f"  reason: {finding['reason']}")



def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path.cwd())
    subparsers = parser.add_subparsers(dest="command", required=True)
    parser.add_argument("--changelog", type=Path, default=CHANGELOG_PATH)

    subparsers.add_parser("check", help="validate the complete repository release-note state")

    audit_parser = subparsers.add_parser("audit", help="audit one changelog version")
    audit_parser.add_argument("--version", required=True)
    audit_parser.add_argument("--json", action="store_true")

    packet_parser = subparsers.add_parser("review-packet", help="emit a self-contained semantic-review packet")
    packet_subject = packet_parser.add_mutually_exclusive_group(required=True)
    packet_subject.add_argument("--version")
    packet_subject.add_argument("--fragment")

    verify_parser = subparsers.add_parser("verify-review", help="verify a semantic review")
    verify_subject = verify_parser.add_mutually_exclusive_group(required=True)
    verify_subject.add_argument("--version")
    verify_subject.add_argument("--fragment")
    verify_parser.add_argument("--review", type=Path, required=True)
    verify_parser.add_argument("--allow-revise", action="store_true")

    render_parser = subparsers.add_parser("render-unreleased", help="render Unreleased from fragments")
    render_mode = render_parser.add_mutually_exclusive_group()
    render_mode.add_argument("--check", action="store_true", help="exit non-zero if CHANGELOG.md Unreleased is stale")
    render_mode.add_argument("--write", action="store_true", help="update CHANGELOG.md Unreleased section in place")

    args = parser.parse_args()
    root = args.root.resolve()
    try:
        config = load_config(root)
        if args.command == "check":
            errors = validate_repository(root)
            if errors:
                print("release-note check FAILED:", file=sys.stderr)
                for error in errors:
                    print(f"  - {error}", file=sys.stderr)
                return 1
            print("release-note check passed")
            return 0

        changelog_path = args.changelog if args.changelog.is_absolute() else root / args.changelog
        changelog = parse_changelog(changelog_path)
        if args.command == "audit":
            entries = changelog.for_version(args.version)
            if not entries:
                print(f"no changelog entries found for {args.version}", file=sys.stderr)
                return 2
            findings = audit_entries(entries, changelog, config)
            print_findings(findings, args.json)
            return 1 if findings else 0

        if args.command == "review-packet":
            if args.version:
                entries = changelog.for_version(args.version)
                if not entries:
                    print(f"no changelog entries found for {args.version}", file=sys.stderr)
                    return 2
                packet = review_packet(entries, args.version, config)
            else:
                fragments, fragment_errors = load_fragments(root, config)
                if fragment_errors:
                    for error in fragment_errors:
                        print(error, file=sys.stderr)
                    return 1
                fragment = next(
                    (item for item in fragments if item.fragment_id == args.fragment),
                    None,
                )
                if fragment is None:
                    print(f"no fragment found for {args.fragment}", file=sys.stderr)
                    return 2
                packet = fragment_review_packet(fragment, config, fragments)
            print(json.dumps(packet, indent=2, ensure_ascii=False))
            return 0

        if args.command == "verify-review":
            review = load_json(args.review)
            if args.version:
                entries = changelog.for_version(args.version)
                errors = verify_review(
                    review,
                    subject_kind="changelog",
                    subject_id=args.version,
                    digest=subject_digest(entries),
                    entry_ids=[entry.entry_id for entry in entries],
                    rubric_version=config["rubric_version"],
                    require_pass=not args.allow_revise,
                )
            else:
                fragments, fragment_errors = load_fragments(root, config)
                if fragment_errors:
                    for error in fragment_errors:
                        print(error, file=sys.stderr)
                    return 1
                fragment = next(
                    (item for item in fragments if item.fragment_id == args.fragment),
                    None,
                )
                if fragment is None:
                    print(f"no fragment found for {args.fragment}", file=sys.stderr)
                    return 2
                errors = verify_review(
                    review,
                    subject_kind="fragment",
                    subject_id=fragment.fragment_id,
                    digest=fragment_digest(fragment.raw),
                    entry_ids=[fragment.fragment_id],
                    rubric_version=config["rubric_version"],
                    require_pass=not args.allow_revise,
                    context_digest=fragment_context_digest(
                        fragments, fragment.fragment_id
                    ),
                )
            if errors:
                for error in errors:
                    print(error, file=sys.stderr)
                return 1
            print_semantic_review(review)
            return 0

        if args.command == "render-unreleased":
            fragments, errors = load_fragments(root, config)
            if errors:
                for error in errors:
                    print(error, file=sys.stderr)
                return 1
            rendered = render_unreleased(fragments, config)
            target_changelog = changelog_path
            if args.check:
                actual = unreleased_section(target_changelog.read_text(encoding="utf-8"))
                if actual != rendered:
                    print("CHANGELOG.md Unreleased section is stale", file=sys.stderr)
                    return 1
                print("Unreleased section is current")
            elif args.write:
                existing = target_changelog.read_text(encoding="utf-8")
                updated = replace_unreleased_section(existing, rendered)
                if updated != existing:
                    target_changelog.write_text(updated, encoding="utf-8", newline="")
                    print(f"Updated Unreleased section in {target_changelog.name}")
                else:
                    print("Unreleased section is already current")
            else:
                print(rendered, end="")
            return 0
    except (OSError, ValueError) as exc:
        print(str(exc), file=sys.stderr)
        return 2
    return 2


if __name__ == "__main__":
    sys.exit(main())
