"""Synthetic signed color comparisons and split isolation. No photo fixtures."""
import csv
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import numpy as np
from PIL import Image

from score_camera_looks import lab
from score_vibrance import CASES, main, measure, response
from tone_registration import Unsupported, stage


class Vibrance(unittest.TestCase):
    def test_channel_endpoints_and_hue_support(self):
        base = np.array([[[0, 128, 90], [0, 128, 90], [100, 100, 100], [60, 50, 170]]], np.uint8)
        edited = base.copy()
        edited[0, 0, 2] = 255
        edited[0, 3] = 75
        _, _, angle, eligible, clipped = response(edited, base, lab(base))
        self.assertEqual(angle[0, 1], 0.)
        self.assertEqual(eligible.tolist(), [[True, True, False, False]])
        self.assertEqual(clipped.tolist(), [[True, False, False, False]])

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        (self.root / "manifest.csv").write_text(
            "id,camera,iso,split,scene,nr\n"
            "SR001,chart,100,train,chart,yes\n"
            "SR002,other,800,holdout,chart,no\n", encoding="utf-8")
        self.engine = self.root / "engine"
        gray = np.random.default_rng(496).integers(45, 192, (80, 112), dtype=np.uint8)
        self.gray = np.repeat(gray.repeat(6, 0).repeat(6, 1)[:, :, None], 3, axis=2)
        for folder in (self.root / "Exports", self.engine):
            for case in ("default", *CASES):
                (folder / case).mkdir(parents=True)

    def save(self, folder, base, cases=CASES):
        for case, diff in zip(("default", *cases), (0, -1, 1)):
            (folder / case).mkdir(exist_ok=True)
            rgb = (base.astype(np.int16) + diff * np.array([12, 4, -12])).astype(np.uint8)
            Image.fromarray(rgb).save(folder / case / "SR001.png")

    def test_responses_use_fixed_groups_and_keep_signs_separate(self):
        warm = self.gray + np.array([30, 15, 0], dtype=np.uint8)
        self.save(self.root / "Exports", warm)
        self.save(self.engine, warm)
        rows = list(measure(self.root, self.engine, "train"))
        left, right = (r for r in rows if r["group"] == "all")
        self.assertEqual([left["case"], right["case"]], list(CASES))
        self.assertLess(left["lr_dC"], 0)
        self.assertGreater(right["lr_dC"], 0)
        self.assertLess(left["lr_dL"], 0)
        self.assertGreater(right["lr_dL"], 0)
        for row in (left, right):
            self.assertEqual(row["lightness_rms"], 0.)
            self.assertEqual(row["chroma_rms"], 0.)
            self.assertEqual(row["pixels"], self.gray.shape[0] * self.gray.shape[1])
        self.assertGreater(right["hue_pixels"], 0)
        self.assertEqual(right["hue_mae_deg"], 0)
        skin = [row["pixels"] for row in rows if row["group"] == "skin_like"]
        self.assertTrue(skin[0] and skin[0] == skin[1])
        for row in rows:
            if row["group"] == "neutral":
                self.assertIsNone(row["engine_dL"])
                self.assertIsNone(row["hue_mae_deg"])

    def test_vibrance_endpoints_require_explicit_amount(self):
        cases = ("vibrance-100", "vibrance+100")
        warm = self.gray + np.array([30, 15, 0], dtype=np.uint8)
        for folder in (self.root / "Exports", self.engine):
            self.save(folder, warm, cases)
        argv = ["score_vibrance.py", str(self.root), "--engine", str(self.engine),
                "--amount", "100"]
        with patch("sys.argv", argv), patch("score_vibrance.report") as report:
            main()
        left, right = (r for r in report.call_args.args[0] if r["group"] == "all")
        self.assertEqual((left["case"], right["case"]), cases)
        self.assertLess(left["lr_dC"], 0)
        self.assertGreater(right["lr_dC"], 0)
        self.assertEqual((left["chroma_rms"], right["chroma_rms"]), (0., 0.))
        with self.assertRaisesRegex(ValueError, "vibrance-50: missing SR001"):
            list(measure(self.root, self.engine, "train"))
        sat_cases = ("saturation-100", "saturation+100")
        for folder in (self.root / "Exports", self.engine):
            self.save(folder, warm, sat_cases)
        sat_rows = [r for r in measure(self.root, self.engine, "train", slider="saturation", amount=100)
                    if r["group"] == "all"]
        self.assertEqual((sat_rows[0]["case"], sat_rows[1]["case"]), sat_cases)
        self.assertEqual((sat_rows[0]["chroma_rms"], sat_rows[1]["chroma_rms"]), (0., 0.))
        with self.assertRaisesRegex(ValueError, "use --amount 50 or 100"):
            list(measure(self.root, self.engine, "train", amount=25))

    def test_saturation_cli_uses_only_requested_pair(self):
        cases = ("saturation-50", "saturation+50")
        warm = self.gray + np.array([30, 15, 0], dtype=np.uint8)
        for folder in (self.root / "Exports", self.engine):
            self.save(folder, warm, cases)
        argv = ["score_vibrance.py", str(self.root), "--engine", str(self.engine),
                "--slider", "saturation", "--dng-geometry", "--id", "SR001"]
        with patch("sys.argv", argv), patch("score_vibrance.report") as report:
            main()
        left, right = (r for r in report.call_args.args[0] if r["group"] == "all")
        self.assertEqual((left["case"], right["case"]), cases)
        self.assertLess(left["lr_dC"], 0)
        self.assertGreater(right["lr_dC"], 0)
        self.assertEqual(left["chroma_rms"], 0.)
        self.assertEqual(right["lightness_rms"], 0.)
        with self.assertRaisesRegex(ValueError, "vibrance-50: missing SR001"):
            list(measure(self.root, self.engine, "train"))
        with self.assertRaisesRegex(ValueError, "requested split"):
            list(measure(self.root, self.engine, "train", ["SR002"], slider="saturation"))
        (self.engine / cases[0] / "SR001.png").unlink()
        with self.assertRaisesRegex(ValueError, "saturation-50: missing SR001"):
            list(measure(self.root, self.engine, "train", slider="saturation"))

    def test_dng_retry_is_opt_in_and_only_for_selected_defaults(self):
        raw = self.root / "RAW"
        raw.mkdir()
        original = raw / "sr001.dNg"
        original.write_bytes(b"invalid")
        (raw / "SR002.DNG").write_bytes(b"holdout")
        for folder in (self.root / "Exports", self.engine):
            self.save(folder, self.gray)
        with patch("score_vibrance.stage", wraps=stage) as opened:
            baseline = list(measure(self.root, self.engine, "train"))
            self.assertTrue(all(c.kwargs.get("dng") is None for c in opened.call_args_list))
            opened.reset_mock()
            rows = list(measure(self.root, self.engine, "train", dng_geometry=True))
            retries = [(c.args[0], c.kwargs["dng"]) for c in opened.call_args_list
                       if c.kwargs.get("dng")]
            self.assertEqual(retries, [(self.engine / "default/SR001.png", original)])
        self.assertEqual(rows, baseline)
        shifted = np.roll(self.gray, 5, axis=1)
        Image.fromarray(shifted).save(self.engine / CASES[0] / "SR001.png")
        with self.assertRaisesRegex(Unsupported, "framing changed"):
            list(measure(self.root, self.engine, "train", dng_geometry=True))
        self.save(self.engine, self.gray[:, ::-1])
        with self.assertRaises(Unsupported):
            list(measure(self.root, self.engine, "train", dng_geometry=True))

    def test_profile_offset_does_not_count_as_a_slider_change(self):
        for folder, base in [(self.root / "Exports", self.gray), (self.engine, self.gray + 25)]:
            for case in ("default", *CASES):
                Image.fromarray(base).save(folder / case / "SR001.png")
        right = next(r for r in measure(self.root, self.engine, "train")
                     if r["group"] == "all" and r["case"] == CASES[1])
        self.assertEqual(right["lightness_rms"], 0.)
        self.assertEqual(right["chroma_rms"], 0.)
        self.assertIsNone(right["hue_mae_deg"])

    def test_optional_landmark_retry_survives_mixed_csv(self):
        for folder in (self.root / "Exports", self.engine):
            self.save(folder, self.gray)
        rows = list(measure(self.root, self.engine, "train"))
        marked = dict(model="shift", dx=0, dy=0, landmark_retry="warped")
        with patch("tone_registration.register", return_value=marked):
            rows.extend(measure(self.root, self.engine, "train"))
        dest = self.root / "mixed.csv"
        argv = ["scorer", str(self.root), "--engine", str(self.engine), "--csv", str(dest)]
        with patch("score_vibrance.measure", return_value=rows), patch("score_vibrance.report"), \
                patch("sys.argv", argv):
            main()
        with dest.open(encoding="utf-8", newline="") as stream:
            self.assertEqual({r["landmark_retry"] for r in csv.DictReader(stream)}, {"", "warped"})

    def test_missing_case_or_unselected_split_fails(self):
        self.save(self.root / "Exports", self.gray)
        self.save(self.engine, self.gray)
        with self.assertRaisesRegex(ValueError, "requested split"):
            list(measure(self.root, self.engine, "train", ["SR002"]))
        with self.assertRaisesRegex(ValueError, "missing SR002"):
            list(measure(self.root, self.engine, "holdout"))


if __name__ == "__main__":
    unittest.main()
