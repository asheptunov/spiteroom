"""Synthetic signed color comparisons and split isolation. No photo fixtures."""
from pathlib import Path
import tempfile
import unittest

import numpy as np
from PIL import Image

from score_camera_looks import lab
from score_vibrance import CASES, measure, response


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

    def save(self, folder, base):
        for case, diff in zip(("default", *CASES), (0, -1, 1)):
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

    def test_profile_offset_does_not_count_as_a_slider_change(self):
        for folder, base in [(self.root / "Exports", self.gray), (self.engine, self.gray + 25)]:
            for case in ("default", *CASES):
                Image.fromarray(base).save(folder / case / "SR001.png")
        right = next(r for r in measure(self.root, self.engine, "train")
                     if r["group"] == "all" and r["case"] == CASES[1])
        self.assertEqual(right["lightness_rms"], 0.)
        self.assertEqual(right["chroma_rms"], 0.)
        self.assertIsNone(right["hue_mae_deg"])

    def test_missing_case_or_unselected_split_fails(self):
        self.save(self.root / "Exports", self.gray)
        self.save(self.engine, self.gray)
        with self.assertRaisesRegex(ValueError, "requested split"):
            list(measure(self.root, self.engine, "train", ["SR002"]))
        with self.assertRaisesRegex(ValueError, "missing SR002"):
            list(measure(self.root, self.engine, "holdout"))


if __name__ == "__main__":
    unittest.main()
