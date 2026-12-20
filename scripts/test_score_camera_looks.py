"""Synthetic sRGB references and camera-look variants. No corpus is needed."""
import csv
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import numpy as np
from PIL import Image

from score_camera_looks import GROUPS, METRICS, lab, measure


class CameraLooks(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        (self.root / "manifest.csv").write_text(
            "id,camera,iso,split,scene,nr\n"
            "SR001,A,100,train,chart,no\n"
            "SR002,B,100,holdout,chart,no\n", encoding="utf-8")
        self.engines = [self.root / name for name in ("baseline", "new")]
        self.reference = self.root / "Exports"
        for folder in (self.reference, *self.engines):
            (folder / "default").mkdir(parents=True)
        palette = np.array([[12, 12, 12], [110, 110, 110], [232, 232, 232],
                            [189, 124, 85], [56, 150, 52], [235, 60, 30]], dtype=np.uint8)
        cells = np.random.default_rng(494).integers(0, len(palette), size=(80, 112))
        self.keys = cells.repeat(6, 0).repeat(6, 1)
        self.ref = palette[self.keys]
        self.save(self.reference, self.ref)
        self.save(self.engines[0], self.ref)

    def save(self, folder, pixels, key="SR001"):
        Image.fromarray(pixels).save(folder / "default" / f"{key}.png")

    def rows(self):
        return list(measure(self.root, self.engines, ["SR001"]))

    def test_profile_reference_keeps_engine_defaults_and_never_falls_back(self):
        self.save(self.engines[1], self.ref)
        folder = self.reference / "adobe-standard"
        folder.mkdir()

        def selected():
            return list(measure(self.root, self.engines, ["SR001"], "adobe-standard"))

        self.assertTrue(all("missing adobe-standard" in r["reason"] for r in selected()))
        Image.fromarray(self.ref + 4).save(folder / "SR001.png")
        rows = selected()
        self.assertEqual(len(rows), 2 * len(GROUPS))
        self.assertTrue(all(r["reference"] == "adobe-standard" for r in rows))
        self.assertTrue(all(r["de76"] > 0 for r in rows if r["group"] == "all"))
        self.assertTrue(all(r["de76"] == 0 for r in self.rows() if r["group"] == "all"))

    def test_lab_primary_and_achromatic_endpoints(self):
        light, a, b, _ = lab(np.array([[0, 0, 0], [255, 255, 255], [255, 0, 0]], np.uint8))
        np.testing.assert_allclose([light, a, b], [[0, 100, 53.241], [0, 0, 80.092],
                                                   [0, 0, 67.203]], atol=.001)

    def test_reference_groups_distinguish_tint_lightness_hue_and_clipping(self):
        variant = self.ref.copy()
        variant[self.keys == 0] += 20
        variant[self.keys == 1, 1] += 20
        variant[self.keys == 3] = [188, 122, 133]
        variant[self.keys == 4] = [105, 135, 102]
        variant[self.keys == 5, 0] = 255
        self.save(self.engines[1], variant)
        rows = self.rows()
        scores = {r["group"]: r for r in rows if r["engine"] == "new"}
        self.assertEqual(len(rows), 2 * len(GROUPS))
        for row in rows:
            self.assertEqual(row["status"], "ok", row)
            self.assertEqual(row["pixels"], scores[row["group"]]["pixels"])
            if row["engine"] == "baseline":
                self.assertTrue(all(row[name] == 0 for name in METRICS))
        self.assertGreater(scores["shadows"]["lightness_bias"], 6)
        self.assertAlmostEqual(scores["shadows"]["chroma_mae"], 0, places=4)
        self.assertLess(scores["neutral"]["a_bias"], -2)
        self.assertEqual(scores["highlights"]["de76"], 0)
        self.assertGreater(scores["skin_like"]["hue_component_mae"], 20)
        self.assertLess(scores["foliage_like"]["chroma_bias"], -30)
        expected = np.mean(self.keys[self.keys >= 4] == 5) * 100
        self.assertAlmostEqual(scores["saturated"]["extra_clip_pct"], expected)
        self.assertEqual(scores["skin_like"]["extra_clip_pct"], 0)

    def test_same_native_pixels_despite_different_borders(self):
        self.save(self.engines[0], self.ref[4:, :-10])
        self.save(self.engines[1], self.ref[:-8, 12:])
        for row in self.rows():
            self.assertEqual(row["status"], "ok", row)
            self.assertEqual(row["de76"], 0)
            if row["group"] == "all":
                self.assertEqual(row["pixels"], (480 - 12) * (672 - 22))

    def test_unsupported_framing_rejects_every_variant(self):
        for bad in (self.ref[:, ::-1], self.ref[50:]):
            self.save(self.engines[1], bad)
            rows = self.rows()
            self.assertEqual(len(rows), 2)
            self.assertTrue(all(r["status"] == "rejected" and "new" in r["reason"]
                                and "de76" not in r for r in rows))
        # Individually valid pairs can still have too little common footprint.
        self.save(self.engines[0], self.ref[18:, 24:])
        self.save(self.engines[1], self.ref[:-18, :-24])
        self.assertTrue(all("90%" in r["reason"] for r in self.rows()))

    def test_reject_unpaired_or_ambiguous_inputs(self):
        with self.assertRaisesRegex(ValueError, "two distinctly"):
            list(measure(self.root, self.engines[:1]))
        with self.assertRaisesRegex(ValueError, "two distinctly"):
            list(measure(self.root, self.engines[:1] * 2))
        with self.assertRaisesRegex(ValueError, "unknown manifest"):
            list(measure(self.root, self.engines, ["SR999"]))
        Image.fromarray(self.ref).save(self.engines[0] / "default" / "SR001.jpg")
        with self.assertRaisesRegex(ValueError, "duplicate"):
            self.rows()

    def test_cli_splits_and_missing_files_never_bias_summary(self):
        gray = np.repeat(self.ref[:, :, 1:2], 3, axis=2)
        for folder in (self.reference, *self.engines):
            self.save(folder, gray, "SR002")
        out = self.root / "scores.csv"
        args = [sys.executable, Path(__file__).with_name("score_camera_looks.py"), self.root,
                "--engine", self.engines[0], "--engine", self.engines[1], "--csv", out]
        result = subprocess.run(args, capture_output=True, text=True)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("SR001 new missing", result.stderr)
        self.assertIn("train A baseline all 0/0/1 n/a", result.stdout)
        self.assertIn("holdout B new all 1/1/1 0.000", result.stdout)
        self.assertIn("holdout B new saturated 0/1/1 n/a", result.stdout)
        with out.open(encoding="utf-8", newline="") as stream:
            rows = list(csv.DictReader(stream))
        self.assertEqual(len(rows), 2 + 2 * len(GROUPS))
        self.assertTrue(all(r["de76"] == "" for r in rows if r["status"] != "ok"))


if __name__ == "__main__":
    unittest.main()
