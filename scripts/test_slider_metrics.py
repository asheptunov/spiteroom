"""Run with python scripts/test_slider_metrics.py."""
from pathlib import Path
import sys
import unittest

import numpy as np

sys.path.insert(0, str(Path(__file__).parent))
import slider_metrics as m  # noqa: E402


def solid(color):
    return np.full((m.HEIGHT, m.WIDTH, 3), color, dtype=np.uint8)


class SliderMetrics(unittest.TestCase):
    def test_difference_of_changes_removes_unrelated_baseline_cast(self):
        ours, ref = solid((140, 50, 20)), solid((20, 50, 130))
        for row in m.measure("sky", ours, ours, ref, ref):
            self.assertEqual(tuple(row), m.FIELDS)
            self.assertEqual(row["response_error"], 0)
            for key in m.DELTAS:
                self.assertEqual(row[key], row["ref_" + key])
                self.assertIn(row[key], (None, 0))

    def test_opposite_casts_still_count_even_when_they_average_out(self):
        plain = solid(120)
        cast = plain.copy()
        cast[::2, :, 2] += 40
        cast[1::2, :, 2] -= 40
        row = m.measure("sky", plain, cast, plain, plain)[0]
        self.assertGreater(row["response_error"], 15)
        self.assertGreater(row["d_detail_chroma"], 10)
        self.assertEqual(row["ref_d_detail_chroma"], 0)
        self.assertIsNone(row["dh_deg"])

    def test_fine_luma_pattern_and_clipping(self):
        base = solid(100)
        edit = base.copy()
        edit[:, ::2] = 255
        diff, _ = m.response(base[:8, :8], edit[:8, :8], False)
        self.assertGreater(diff["d_detail_luma"], 20)
        self.assertLess(diff["d_detail_chroma"], .001)
        self.assertEqual(diff["d_clip_pct"], 50)

    def test_signed_blue_shift_and_no_invented_reference(self):
        row = m.measure("sky", solid(100), solid((100, 100, 130)))[0]
        self.assertLess(row["db"], -10)
        self.assertGreater(row["dC"], 10)
        for name in ("dh_deg", "response_error", "ref_db", "d_halo"):
            self.assertIsNone(row[name])

    def test_shortest_hue_change_crosses_the_angle_cut(self):
        before = solid((80, 140, 127))
        after = solid((80, 140, 129))
        diff, _ = m.response(before[:8, :8], after[:8, :8], False)
        self.assertGreater(diff["dh_deg"], 0)
        self.assertLess(diff["dh_deg"], 6)

    def test_local_halo_and_fringe_survive_unchanged_plateaus(self):
        before = solid(80)
        x, y0, y1 = m.EDGES["detail"]["step"]
        before[:, x:] = 180
        after = before.copy()
        after[y0:y1, x-10:x-5] = (30, 35, 95)
        rows = m.measure("detail", before, after)
        edge = next(r for r in rows if r["region"] == "edge-step")
        self.assertEqual(edge["d_contrast"], 0)
        self.assertEqual(edge["d_halo_px"], 5)
        self.assertGreater(edge["d_halo"], 10)
        self.assertGreater(edge["d_fringe"], 15)

    def test_one_pixel_fringe_at_boundary(self):
        profile = np.zeros((4, 2*m.RADIUS, 3))
        profile[:, m.RADIUS:, 1] = 25
        profile[:, m.RADIUS, 2] = 10
        self.assertEqual(m.edge(profile)["d_fringe"], 10)

    def test_reject_misregistered_or_partial_reference(self):
        im = solid(110)
        for args in [(im, im[:-1]), (im, im, im), (im, im, None, im), (im, im, im, im.astype(float))]:
            with self.assertRaises(ValueError):
                m.measure("sky", *args)


if __name__ == "__main__":
    unittest.main()
