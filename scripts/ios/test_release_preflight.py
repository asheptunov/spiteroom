#!/usr/bin/env python3
"""Exercise the archive checks without requiring Xcode or a real archive."""
import plistlib
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from release_preflight import verify_archive


class ArchiveVerification(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.archive = Path(self.temp.name) / "Spiteroom.xcarchive"
        self.app = self.archive / "Products/Applications/Spiteroom.app"
        self.app.mkdir(parents=True)
        self.info = {
            "CFBundleIdentifier": "dev.spiteroom.ios",
            "CFBundleShortVersionString": "1.2.3",
            "CFBundleVersion": "42",
            "CFBundleSupportedPlatforms": ["iPhoneOS"],
            "UIDeviceFamily": [2],
            "CFBundlePackageType": "APPL",
            "CFBundleExecutable": "Spiteroom",
            "CFBundleIcons~ipad": {"CFBundlePrimaryIcon": {}},
            "NSPhotoLibraryAddUsageDescription": "Save exported photos.",
        }
        self.write_info()
        (self.app / "Spiteroom").touch()
        (self.app / "Assets.car").touch()
        (self.app / "PrivacyInfo.xcprivacy").write_bytes(plistlib.dumps({
            "NSPrivacyTracking": False, "NSPrivacyAccessedAPITypes": [
                {"NSPrivacyAccessedAPIType": "NSPrivacyAccessedAPICategoryFileTimestamp",
                 "NSPrivacyAccessedAPITypeReasons": ["C617.1", "3B52.1"]},
                {"NSPrivacyAccessedAPIType": "NSPrivacyAccessedAPICategorySystemBootTime",
                 "NSPrivacyAccessedAPITypeReasons": ["35F9.1"]},
            ],
            "NSPrivacyCollectedDataTypes": [],
        }))

    def write_info(self):
        (self.app / "Info.plist").write_bytes(plistlib.dumps(self.info))

    def verify(self, imports=""):
        with patch("release_preflight.subprocess.run") as command:
            from subprocess import CompletedProcess
            command.side_effect = [CompletedProcess([], 0, "arm64\n"),
                                   CompletedProcess([], 0, imports)]
            return verify_archive(self.archive, "1.2.3", "42", "dev.spiteroom.ios")

    def test_valid_packaging(self):
        self.assertEqual(self.verify(), [])

    def test_unresolved_filesystem_privacy_blocks_distribution(self):
        self.assertTrue(any("#1010" in error for error in self.verify("_statfs\n_fstatfs")))

    def test_export_capacity_requires_separate_reason(self):
        self.assertTrue(any("export write-capacity" in error for error in self.verify("_statvfs")))

    def test_export_capacity_reason_does_not_waive_sqlite_blocker(self):
        manifest = self.app / "PrivacyInfo.xcprivacy"
        privacy = plistlib.loads(manifest.read_bytes())
        privacy["NSPrivacyAccessedAPITypes"].append({
            "NSPrivacyAccessedAPIType": "NSPrivacyAccessedAPICategoryDiskSpace",
            "NSPrivacyAccessedAPITypeReasons": ["E174.1"],
        })
        manifest.write_bytes(plistlib.dumps(privacy))
        self.assertEqual(self.verify("_statvfs"), [])
        errors = self.verify("_statvfs\n_statfs\n_fstatfs")
        self.assertEqual(len(errors), 1)
        self.assertIn("#1010", errors[0])

    def test_rejects_wrong_identity_debug_and_simulator(self):
        self.info["CFBundleVersion"] = "41"
        self.info["UIFileSharingEnabled"] = True
        self.info["CFBundleSupportedPlatforms"] = ["iPhoneSimulator"]
        self.write_info()
        self.assertEqual(len(self.verify()), 3)

    def test_rejects_missing_privacy_and_private_fixture(self):
        (self.app / "PrivacyInfo.xcprivacy").unlink()
        (self.app / "private.ARW").touch()
        errors = self.verify()
        self.assertTrue(any("Privacy manifest" in error for error in errors))
        self.assertTrue(any("private fixture" in error for error in errors))


if __name__ == "__main__":
    unittest.main()
