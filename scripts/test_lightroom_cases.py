#!/usr/bin/env python3
"""Tests for the Lightroom slider cases on synthetic files. Run: python scripts/test_lightroom_cases.py"""
from pathlib import Path
import json
import sqlite3
import struct
import sys
import tempfile
import unittest
from unittest import mock
import xml.etree.ElementTree as ET

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).parent))
import lightroom_cases as cases  # noqa: E402
import render_lightroom_cases as lightroom  # noqa: E402
import score_lightroom_cases as score  # noqa: E402

INNER = ("<crs:ToneCurvePV2012><rdf:Seq><rdf:li>0, 0</rdf:li></rdf:Seq></crs:ToneCurvePV2012>"
         "<crs:ToneCurvePV2012Red><rdf:Seq><rdf:li>0, 0</rdf:li></rdf:Seq></crs:ToneCurvePV2012Red>")
PACKET = ('<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">'
          '<rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Temperature="5100" '
          'crs:RawFileName="private.arw" crs:Shadows2012="0">' + INNER + "</rdf:Description></rdf:RDF></x:xmpmeta>")
CRS = "{http://ns.adobe.com/camera-raw-settings/1.0/}"


class Folder(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        for name in ("RAW", "Exports/default", "References/shadows+100", "Exports/shadows+100"):
            (self.root / name).mkdir(parents=True)
        (self.root / "photos.toml").write_text(
            '[photos.A]\nprofile = "a.dcp"\ngroups = ["mixed"]\n'
            '[photos.B]\nprofile = "b.dcp"\nraw = "more/b.dng"\nsettings_from = "A"\n')
        (self.root / "RAW/A.ARW").write_bytes(b"raw")
        (self.root / "RAW/A.xmp").write_text("")
        (self.root / "Exports/default/A.jpg").write_bytes(b"\xff\xd8" + PACKET.encode())
        self.set = cases.PhotoSet(self.root)


class PhotoSets(Folder):
    def test_upper_whites_match_adobe_and_cli(self):
        for amount in (60, 75, 90, 95):
            case = cases.CASES[f"whites+{amount}"]
            self.assertEqual(case.settings, {"Whites2012": f"+{amount}"})
            self.assertEqual(score.options(case), [f"--whites=+{amount}"])

    def test_groups_and_files(self):
        self.assertEqual(self.set.group("all"), ["A", "B"])
        self.assertEqual(self.set.group("mixed"), ["A"])
        self.assertEqual(self.set.raw("A").name, "A.ARW")
        self.assertEqual(self.set.raw("B"), self.root / "more/b.dng")

    def test_lightroom_exports_win_only_for_the_default(self):
        for folder in ("References", "Exports"):
            (self.root / folder / "shadows+100/A.jpg").write_bytes(b"")
        self.assertIn("References", self.set.reference("A", "shadows+100").parts)
        self.assertIn("Exports", self.set.reference("A", "default").parts)
        self.assertIsNone(self.set.reference("B", "shadows+100"))

    def test_borrowed_settings_leave_out_the_white_balance_and_filenames(self):
        self.assertEqual(self.set.settings("A")[0], {"Temperature": "5100", "Shadows2012": "0"})
        self.assertEqual(self.set.settings("B")[0], {"Shadows2012": "0"})

    def test_selection_matches_whole_names(self):
        self.assertEqual(cases.select(self.set, r"shadows\+100"), [("shadows+100", "A"), ("shadows+100", "B")])
        self.assertEqual(cases.select(self.set, r"mask-linear-shadows\+50"), [("mask-linear-shadows+50", "A")])
        with self.assertRaises(SystemExit):
            cases.select(self.set, "default", ["C"])


class Sidecars(Folder):
    def test_every_case_is_valid_xml_with_its_settings(self):
        for name, case in cases.CASES.items():
            if case.curve and case.curve[0] not in ("", "Red"):
                continue
            packet = ET.fromstring(lightroom.sidecar(*self.set.settings("A"), case))
            top = packet[0][0]
            for key, value in case.settings.items():
                self.assertEqual(top.get(CRS + key), str(value), name)
            found = [e for e in packet.iter() if e.get(CRS + "What") == "Correction"]
            self.assertEqual(len(found), bool(case.mask), name)
            for key, value in case.local.items():
                self.assertEqual(float(found[0].get(CRS + key)), value, name)

    def test_a_curve_replaces_only_its_channel(self):
        text = lightroom.sidecar(*self.set.settings("A"), cases.CASES["curve-point-red-up"])
        self.assertEqual(text.count("<rdf:li>128, 155</rdf:li>"), 1)
        self.assertIn("<crs:ToneCurvePV2012><rdf:Seq><rdf:li>0, 0</rdf:li>", text)

    def test_dng_settings_are_replaced_in_place(self):
        path = self.root / "a.dng"
        old = struct.pack("<2sHI", b"II", 42, 8) + struct.pack("<H", 1) + struct.pack("<HHII", 700, 1, 3, 26) + b"\0" * 4
        path.write_bytes(old + b"old")
        lightroom.embed(path, "<new/>")
        data = path.read_bytes()
        _, _, size, offset = struct.unpack_from("<HHII", data, 10)
        self.assertIn(b"<new/>", data[offset:offset + size])
        self.assertEqual(offset + size, len(data))


class Photoshop(unittest.TestCase):
    def test_macos_runs_the_script_file_through_applescript(self):
        with mock.patch.object(lightroom.sys, "platform", "darwin"):
            command = lightroom.photoshop_command(Path("/a b/run.jsx"))
        self.assertEqual(command[0], "osascript")
        self.assertIn('POSIX file "/a b/run.jsx"', " ".join(command))

    def test_other_systems_are_refused(self):
        with mock.patch.object(lightroom.sys, "platform", "linux"), self.assertRaises(SystemExit):
            lightroom.photoshop_command(Path("run.jsx"))


class Scores(Folder):
    def image(self, name, level, size=(400, 200)):
        path = self.root / name
        pixels = np.full((size[1], size[0], 3), level, np.uint8)
        Image.fromarray(pixels).save(path)
        return path

    def test_the_same_change_from_another_default_scores_zero(self):
        a, b = self.image("a.png", 60), self.image("b.png", 90)
        self.assertAlmostEqual(score.slider_error(b, a, b, a)[0], 0, places=5)
        error, change, light = score.slider_error(a, a, b, a)
        self.assertAlmostEqual(error, change, places=5)
        self.assertAlmostEqual(light, -change, places=4)

    def test_smaller_copies_of_a_reference_score_the_same(self):
        a, b = self.image("a.png", 60), self.image("b.png", 90)
        small = self.image("small.png", 90, (100, 50))
        self.assertAlmostEqual(score.slider_error(b, a, small, a)[0], 0, places=3)

    def test_a_different_crop_is_refused(self):
        a, b = self.image("a.png", 60), self.image("b.png", 60, (400, 260))
        with self.assertRaises(ValueError):
            score.slider_error(b, a, a, a)

    def test_options_follow_the_lightroom_settings(self):
        self.assertEqual(score.options(cases.CASES["default"]), [])
        self.assertEqual(score.options(cases.CASES["combo-recovery"]), ["--highlights=-100", "--shadows=+100"])
        self.assertEqual(score.options(cases.CASES["mask-linear-dehaze-50"]), [])
        for name in ("texture+50", "curve-point-s", "temp-4500", "mask-background-tint+50"):
            self.assertIsNone(score.options(cases.CASES[name]), name)

    def test_a_mask_reaches_only_v2_edits(self):
        path = self.root / "test.rpedb"
        connection = sqlite3.connect(path)
        connection.execute("create table develop_versions (current_develop_json text)")
        connection.executemany("insert into develop_versions values (?)",
                               [(json.dumps({"process_version": v}),) for v in ("v1", "v2")])
        connection.commit()
        score.add_mask(path, cases.CASES["mask-background-shadows-50"])
        old, new = (json.loads(row[0]) for row in connection.execute("select * from develop_versions"))
        connection.close()
        self.assertNotIn("masks", old)
        self.assertEqual(new["masks"][0]["adjustments"], {"shadows": -50.0})
        self.assertTrue(new["masks"][0]["invert"])


if __name__ == "__main__":
    unittest.main()
