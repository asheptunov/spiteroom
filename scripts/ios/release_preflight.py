#!/usr/bin/env python3
"""Print the workspace release version or inspect a locally built iPad archive."""
from __future__ import annotations

import argparse
import hashlib
import plistlib
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from release_metadata import workspace_version

ROOT = Path(__file__).resolve().parents[2]


def verify_archive(archive: Path, version: str, build: str, bundle_id: str) -> list[str]:
    errors = []
    app = archive / "Products/Applications/Spiteroom.app"
    try:
        info = plistlib.loads((app / "Info.plist").read_bytes())
        if not isinstance(info, dict):
            raise ValueError("Info.plist must contain a dictionary")
    except (OSError, ValueError, plistlib.InvalidFileException) as exc:
        return [f"Cannot read archived app Info.plist: {exc}"]
    expected = {
        "CFBundleIdentifier": bundle_id,
        "CFBundleShortVersionString": version,
        "CFBundleVersion": build,
        "CFBundleSupportedPlatforms": ["iPhoneOS"],
        "UIDeviceFamily": [2],
        "CFBundlePackageType": "APPL",
        "CFBundleExecutable": "Spiteroom",
    }
    for key, value in expected.items():
        if info.get(key) != value:
            errors.append(f"{key} expected {value!r}, found {info.get(key)!r}")
    if not info.get("NSPhotoLibraryAddUsageDescription"):
        errors.append("Missing photo-library add permission text")
    for key in ("NSPhotoLibraryUsageDescription", "NSUserTrackingUsageDescription",
                "UIFileSharingEnabled", "LSSupportsOpeningDocumentsInPlace"):
        if info.get(key):
            errors.append(f"Unexpected permission or Debug setting: {key}")
    if not info.get("CFBundleIcons~ipad") or not (app / "Assets.car").is_file():
        errors.append("Missing packaged iPad app icon assets")
    executable = app / "Spiteroom"
    imports = set()
    if not executable.is_file():
        errors.append("Missing app executable")
    else:
        result = subprocess.run(["xcrun", "lipo", "-archs", str(executable)],
                                capture_output=True, text=True)
        if result.returncode or result.stdout.strip() != "arm64":
            errors.append("Expected an arm64 executable")
        result = subprocess.run(["xcrun", "nm", "-u", str(executable)],
                                capture_output=True, text=True)
        if result.returncode:
            errors.append("Cannot inspect linked API imports")
        else:
            imports = set(result.stdout.split())
            if {"_statfs", "_fstatfs"} & imports:
                errors.append("Unresolved filesystem-type/SQLite disk API usage (#1010)")
    fixture_checksums = [line.split(maxsplit=1) for line in
                         (ROOT / "scripts/fixture-checksums.sha256").read_text().splitlines()
                         if line.strip()]
    fixture_hashes = {digest for digest, _ in fixture_checksums}
    fixture_names = {name.strip() for _, name in fixture_checksums}
    for resource in app.rglob("*"):
        if resource.is_symlink():
            errors.append(f"Unexpected symlink: {resource.relative_to(app)}")
        elif resource.is_file() and resource != executable:
            with resource.open("rb") as stream:
                digest = hashlib.file_digest(stream, "sha256").hexdigest()
            if (resource.name in fixture_names or resource.suffix.lower() in
                    {".arw", ".cr2", ".cr3", ".nef", ".dng", ".raf", ".rpedb"}
                    or digest in fixture_hashes):
                errors.append(f"Unexpected private fixture: {resource.relative_to(app)}")
    manifest = app / "PrivacyInfo.xcprivacy"
    try:
        privacy = plistlib.loads(manifest.read_bytes())
        if not isinstance(privacy, dict):
            raise ValueError("manifest must contain a dictionary")
        if privacy.get("NSPrivacyTracking") is not False or privacy.get("NSPrivacyTrackingDomains"):
            errors.append("Privacy manifest must explicitly declare no tracking")
        accessed = privacy.get("NSPrivacyAccessedAPITypes")
        if not isinstance(accessed, list) or not all(
            isinstance(entry, dict) and isinstance(entry.get("NSPrivacyAccessedAPIType"), str)
            and isinstance(entry.get("NSPrivacyAccessedAPITypeReasons"), list)
            and all(isinstance(reason, str) for reason in entry["NSPrivacyAccessedAPITypeReasons"])
            for entry in accessed
        ):
            errors.append("Privacy manifest lacks valid required-reason API declarations")
        else:
            reasons = {entry["NSPrivacyAccessedAPIType"]: set(entry["NSPrivacyAccessedAPITypeReasons"])
                       for entry in accessed}
            if not {"C617.1", "3B52.1"} <= reasons.get("NSPrivacyAccessedAPICategoryFileTimestamp", set()):
                errors.append("Missing reviewed app-container and user-granted file metadata reasons")
            if "35F9.1" not in reasons.get("NSPrivacyAccessedAPICategorySystemBootTime", set()):
                errors.append("Missing reviewed elapsed-time reason")
            if {"_statvfs", "_fstatvfs"} & imports and "E174.1" not in reasons.get("NSPrivacyAccessedAPICategoryDiskSpace", set()):
                errors.append("Missing disk-space reason for export write-capacity check")
        if not isinstance(privacy.get("NSPrivacyCollectedDataTypes"), list):
            errors.append("Privacy manifest lacks collected-data declarations")
    except (OSError, ValueError, plistlib.InvalidFileException) as exc:
        errors.append(f"Privacy manifest missing or unreadable: {exc}")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("version", help="print workspace marketing version")
    verify = sub.add_parser("verify", help="inspect an existing xcarchive without signing or uploading")
    verify.add_argument("archive", type=Path)
    verify.add_argument("--build", required=True, help="expected positive integer build number")
    verify.add_argument("--bundle-id", default="dev.spiteroom.ios")
    args = parser.parse_args()
    version = workspace_version(ROOT)
    if args.command == "version":
        print(version)
        return 0
    if not re.fullmatch(r"[1-9][0-9]*", args.build):
        parser.error("--build must be a positive integer")
    errors = verify_archive(args.archive, version, args.build, args.bundle_id)
    for error in errors:
        print(f"[ios] BLOCKED: {error}", file=sys.stderr)
    if errors:
        return 1
    print(f"[ios] Archive packaging checks passed: {version} ({args.build})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
