#!/usr/bin/env python3
"""Unit tests for brand.toml and scripts/brand.py."""

from __future__ import annotations

import plistlib
import tempfile
import unittest
from pathlib import Path

import brand


class BrandTests(unittest.TestCase):
    def test_manifest_has_all_expected_keys(self) -> None:
        data = brand.load()
        values = brand.env_values(data)
        self.assertTrue(values["BRAND_DISPLAY_NAME"])
        self.assertTrue(values["BRAND_EXECUTABLE_NAME"])
        self.assertNotIn("rpe-gui", values["BRAND_EXECUTABLE_NAME"].lower())
        self.assertTrue(values["BRAND_BUNDLE_NAME"].endswith(".app"))
        self.assertIn("/", values["BRAND_GITHUB_SLUG"])
        self.assertIsInstance(brand.get(data, "storage.legacy_app_dirs"), list)
        self.assertIsInstance(brand.get(data, "storage.legacy_unix_app_dirs"), list)

    def test_render_plist_substitutes_all_placeholders(self) -> None:
        data = brand.load()
        values = brand.env_values(data)
        template = brand.ROOT / "macos" / "Info.plist"
        rendered = brand.render_plist(template, "1.2.3", data)
        parsed = plistlib.loads(rendered.encode("utf-8"))
        self.assertEqual(parsed["CFBundleIdentifier"], values["BRAND_MACOS_BUNDLE_ID"])
        self.assertEqual(parsed["CFBundleName"], values["BRAND_DISPLAY_NAME"])
        self.assertEqual(parsed["CFBundleDisplayName"], values["BRAND_DISPLAY_NAME"])
        self.assertEqual(parsed["CFBundleExecutable"], values["BRAND_EXECUTABLE_NAME"])
        self.assertEqual(parsed["CFBundleIconFile"], values["BRAND_MACOS_ICON_STEM"])
        self.assertEqual(parsed["CFBundleShortVersionString"], "1.2.3")
        self.assertEqual(parsed["CFBundleVersion"], "1.2.3")

    def test_render_plist_rejects_unknown_placeholder(self) -> None:
        data = brand.load()
        with tempfile.TemporaryDirectory() as tmp:
            bad = Path(tmp) / "Info.plist"
            bad.write_text("<string>__UNKNOWN_TOKEN__</string>", encoding="utf-8")
            with self.assertRaises(ValueError):
                brand.render_plist(bad, "1.0.0", data)

    def test_fallback_parser_matches_loaded_manifest(self) -> None:
        raw = brand.DEFAULT_MANIFEST.read_text(encoding="utf-8")
        self.assertEqual(brand._fallback_parse(raw), brand.load())


if __name__ == "__main__":
    unittest.main()
