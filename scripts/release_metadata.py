#!/usr/bin/env python3
"""Validate release metadata and optionally write GitHub release notes."""
from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

import brand
import release_notes


VERSION_RE = re.compile(r"^\d+\.\d+\.\d+$")
WORKSPACE_VERSION_RE = re.compile(
    r'(?ms)^\[workspace\.package\].*?^version\s*=\s*"(?P<version>[^"]+)"'
)


def workspace_version(root: Path) -> str:
    cargo_toml = (root / "Cargo.toml").read_text(encoding="utf-8")
    match = WORKSPACE_VERSION_RE.search(cargo_toml)
    if not match:
        raise ValueError("Could not find workspace.package version in Cargo.toml")
    return match.group("version")


def changelog_section(root: Path, version: str) -> str:
    if not VERSION_RE.match(version):
        raise ValueError(f"Release version must be X.Y.Z; got {version}")

    changelog = (root / "CHANGELOG.md").read_text(encoding="utf-8")
    pattern = re.compile(
        rf"(?ms)^## {re.escape(version)}(?:\s+-[^\r\n]*)?\r?\n(?P<body>.*?)(?=^##\s|\Z)"
    )
    match = pattern.search(changelog)
    if not match:
        raise ValueError(f"CHANGELOG.md has no section for {version}")

    body = match.group("body").strip()
    if not body:
        raise ValueError(f"CHANGELOG.md section for {version} is empty")
    return body


def validate(root: Path, version: str | None) -> tuple[str, str]:
    workspace = workspace_version(root)
    release_version = version or workspace
    if workspace != release_version:
        raise ValueError(
            f"Cargo.toml workspace version {workspace} does not match release version {release_version}"
        )
    body = changelog_section(root, release_version)
    if (root / release_notes.CONFIG_PATH).exists():
        config = release_notes.load_config(root)
        changelog = release_notes.parse_changelog(root / release_notes.CHANGELOG_PATH)
        findings = release_notes.audit_entries(
            changelog.for_version(release_version), changelog, config
        )
        if findings:
            first = findings[0]
            raise ValueError(
                f"release-note audit failed at CHANGELOG.md:{first.line or 1}: "
                f"{first.code}: {first.message}"
            )
        review_errors = release_notes.validate_version_review(
            root, changelog, release_version, config
        )
        if review_errors:
            raise ValueError("semantic release-note review failed: " + "; ".join(review_errors))
    return release_version, body


def format_release_notes(version: str, body: str) -> str:
    display_name = brand.get(brand.load(), "app.display_name")
    return f"{display_name} {version}\n\n{body}\n"


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--version", help="SemVer release version without leading v")
    parser.add_argument("--notes-out", type=Path, help="Path to write release notes")
    args = parser.parse_args()

    try:
        version, body = validate(Path.cwd(), args.version)
    except ValueError as exc:
        print(str(exc), file=sys.stderr)
        return 1

    if args.notes_out:
        notes = format_release_notes(version, body)
        args.notes_out.parent.mkdir(parents=True, exist_ok=True)
        args.notes_out.write_text(notes, encoding="utf-8")

    print(f"release metadata ok: {version}")
    return 0


if __name__ == "__main__":
    sys.exit(main())