"""Run with python scripts/test_slider_charts.py."""
from pathlib import Path
import sys
import tempfile
import unittest

import numpy as np
from PIL.TiffImagePlugin import ImageFileDirectory_v2

sys.path.insert(0, str(Path(__file__).parent))
from render_lightroom_cases import embed  # noqa: E402
from slider_charts import CHARTS, EDGES, HEIGHT, REGIONS, WIDTH, write_dng  # noqa: E402


class ChartTests(unittest.TestCase):
    def test_geometry(self):
        self.assertEqual(CHARTS.keys(), REGIONS.keys())
        self.assertEqual(CHARTS.keys(), EDGES.keys())
        for name, make in CHARTS.items():
            with self.subTest(name=name):
                rgb = make()
                self.assertEqual(rgb.shape, (HEIGHT, WIDTH, 3))
                self.assertEqual(rgb.dtype, np.uint8)
                np.testing.assert_array_equal(rgb, make())
                for x0, y0, x1, y1 in REGIONS[name].values():
                    self.assertTrue(0 <= x0 < x1 <= WIDTH and 0 <= y0 < y1 <= HEIGHT)
                    if name != "detail":
                        self.assertTrue(np.all(rgb[y0:y1, x0:x1] == rgb[y0, x0]))
                for x, y0, y1 in EDGES[name].values():
                    self.assertTrue(np.all(rgb[y0:y1, x - 128:x] == rgb[y0, x - 1]))
                    self.assertTrue(np.all(rgb[y0:y1, x:x + 128] == rgb[y0, x]))
                    self.assertFalse(np.array_equal(rgb[y0, x - 1], rgb[y0, x]))

    def test_field_is_the_only_difference_at_fixed_luminance(self):
        sky, gray = CHARTS["sky"](), CHARTS["gray"]()
        field = np.any(gray != sky, axis=-1)
        self.assertGreater(field.mean(), .5)
        for image in (sky, gray):
            self.assertTrue(np.all(image[field] == image[0, 0]))
        self.assertGreater(sky[0, 0, 2], sky[0, 0, 0])
        self.assertEqual(np.ptp(gray[0, 0]), 0)
        linear = ((np.stack([sky[0, 0], gray[0, 0]]) / 255 + .055) / 1.055) ** 2.4
        self.assertLess(np.ptp(linear @ [.2126, .7152, .0722]), .00002)

    def test_mask_samples_span_centerline_without_gaps(self):
        rgb = CHARTS["mask"]()
        self.assertTrue(np.all(rgb == rgb[:1]))
        self.assertGreater(rgb[0, 0, 0], rgb[0, WIDTH // 2, 0])
        rows = []
        for label, (x0, y0, x1, y1) in REGIONS["mask"].items():
            self.assertEqual(x0 + x1, WIDTH)
            self.assertEqual(int(label[1:]), (y0 + y1) / 2)
            rows.extend(range(y0, y1))
        self.assertEqual(rows, list(range(HEIGHT)))

    def test_mosaic_survives_xmp_embedding(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "target.dng"
            rgb = np.full((32, 64, 3), [255, 128, 0], dtype=np.uint8)
            write_dng(path, rgb)
            embed(path, "<test/>")
            with path.open("rb") as stream:
                tags = ImageFileDirectory_v2(stream.read(8))
                tags.load(stream)
                self.assertIn(b"<test/>", tags[700])
                self.assertEqual(tags[33422], bytes([0, 1, 1, 2]))
                self.assertEqual(tags[50720], (64, 32))
                self.assertEqual(tags[50778], 21)
                xyz_to_camera = np.array(tags[50721], dtype=float).reshape(3, 3)
                np.testing.assert_allclose(xyz_to_camera @ [.95047, 1., 1.08883], 1., atol=.00001)
                stream.seek(tags[273][0])
                data = np.frombuffer(stream.read(tags[279][0]), dtype="<u2").reshape(32, 64)
                np.testing.assert_array_equal(data, np.tile([[65535, 14146], [14146, 0]], (16, 32)))


if __name__ == "__main__":
    unittest.main()
