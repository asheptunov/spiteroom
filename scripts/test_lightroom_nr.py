"""Synthetic 1:1 patch tests. Run with python scripts/test_lightroom_nr.py."""
from pathlib import Path
import tempfile
import unittest

import numpy as np
from PIL import Image

from score_lightroom_nr import COUNT, SIZE, measure, score, select


def scene():
    """Each row contains one patch per class, with the final column clipped."""
    y, x = np.indices((SIZE * 3, SIZE * 4))
    data = np.full_like(x, 100)
    data[:, SIZE:2 * SIZE] += (x[:, SIZE:2 * SIZE] > 1.5 * SIZE) * 120
    data[:, 2 * SIZE:3 * SIZE] += ((x[:, 2 * SIZE:3 * SIZE] // 8) % 2) * 20
    data[:, 3 * SIZE:] = 255
    return Image.fromarray(data.astype(np.uint8)).convert("RGB")


class PatchTests(unittest.TestCase):
    def test_nonoverlapping_selection(self):
        image = scene()
        patches = select(image)
        self.assertEqual(select(image), patches)
        self.assertEqual(len({(x, y) for kind, x, y in patches}), COUNT * 3)
        for kind, x, y in patches:
            self.assertEqual({"flat": 0, "edge": SIZE, "texture": 2 * SIZE}[kind], x)

    def test_reject_bad_input(self):
        with self.assertRaisesRegex(ValueError, "too small"):
            select(Image.new("RGB", (64, 64)))
        with self.assertRaisesRegex(ValueError, "clipped"):
            select(Image.new("RGB", (SIZE * 3, SIZE * 3)))

    def test_high_frequency_metrics(self):
        rng = np.random.default_rng(487)
        gray = rng.integers(80, 180, (SIZE, SIZE), dtype=np.uint8)
        noisy = score(Image.fromarray(gray).convert("RGB"))
        self.assertGreater(noisy["luma"], 20)
        self.assertLess(noisy["chroma"], 0.001)
        blue = np.full((SIZE, SIZE, 3), 128, dtype=np.uint8)
        blue[:, :, 2] = gray
        self.assertGreater(score(Image.fromarray(blue))["chroma"], 10)
        self.assertLess(score(Image.fromarray(gray // 2).convert("RGB"))["detail"],
                        0.55 * noisy["detail"])


class PairTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        (self.root / "manifest.csv").write_text(
            "id,camera,iso,split,scene,nr\n"
            "SR001,sample,800,train,chart,yes\n"
            "SR002,sample,200,holdout,chart,no\n", encoding="utf-8")
        self.engine = self.root / "engine"
        for folder, suffix in [(self.root / "Exports", ".JPG"), (self.engine, ".png")]:
            for case in ("nr-0", "nr-25"):
                (folder / case).mkdir(parents=True)
                image = scene()
                if folder == self.engine:
                    image = image.point(lambda p: p // (2 if case == "nr-0" else 4))
                image.save(folder / case / ("SR001" + suffix), quality=100)

    def test_own_baseline_same_coordinates_and_zero_denominator(self):
        rows = measure(self.root, self.engine, ["nr-25"])
        self.assertEqual(len(rows), 4 * 3 * COUNT)
        self.assertEqual(len({(r["x"], r["y"]) for r in rows}), 3 * COUNT)
        for row in rows:
            if row["kind"] == "texture":
                expected = 0.5 if row["source"] == "engine" and row["case"] == "nr-25" else 1
                self.assertAlmostEqual(row["detail_ratio"], expected, places=4)
            if row["kind"] == "flat":
                self.assertIsNone(row["luma_ratio"])

    def test_reject_missing_and_resized(self):
        with self.assertRaisesRegex(ValueError, "missing folder nr-50"):
            measure(self.root, cases=["nr-50"])
        scene().resize((64, 64)).save(self.engine / "nr-25" / "SR001.png")
        with self.assertRaisesRegex(ValueError, "dimensions"):
            measure(self.root, self.engine, ["nr-25"])


if __name__ == "__main__":
    unittest.main()
