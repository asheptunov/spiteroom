#!/usr/bin/env python3
"""Tests for score_lr_asks.py on synthetic patches. Run: python scripts/test_score_lr_asks.py"""
from pathlib import Path
import sys
import tempfile
import unittest

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).parent))
import score_lr_asks as s  # noqa: E402

SIZE = 128


def patch(level=50.0, grain=0.0, seed=1):
    """A flat Lab patch with independent brightness noise."""
    out = np.zeros((SIZE, SIZE, 3))
    out[..., 0] = level + grain * np.random.default_rng(seed).standard_normal((SIZE, SIZE))
    return out


def slanted_edge():
    y, x = np.mgrid[0:SIZE, 0:SIZE]
    out = patch()
    out[..., 0] = 20 + 60 / (1 + np.exp(-(x - 64 + .3 * (y - 64)) * 1.5))
    return out


class Measures(unittest.TestCase):
    def test_equal_images_are_at_parity(self):
        noisy = patch(grain=2)
        noisy[..., 1:] = np.random.default_rng(3).standard_normal((SIZE, SIZE, 2))
        for name in ("lines", "spots", "color-blotch", "checker", "detail-2px", "chroma-1px"):
            self.assertAlmostEqual(s.MEASURES[name](noisy, noisy), 1, places=6, msg=name)
        for name in ("lightness", "red-green", "color-error", "speck-max", "speck-share"):
            self.assertAlmostEqual(s.MEASURES[name](noisy, noisy), 0, places=6, msg=name)

    def test_lines_find_a_short_line_cluster_but_not_more_grain_elsewhere(self):
        ref, ours = patch(grain=2), patch(grain=2, seed=2)
        self.assertLess(s.lines(ours, ref), 1.2)
        ours[60:69, 60:69:2, 0] += 8
        self.assertGreater(s.lines(ours, ref), 1.5)

    def test_spots_find_isolated_pixels(self):
        ref, ours = patch(grain=2), patch(grain=2, seed=2)
        self.assertLess(s.spots(ours, ref), 1.3)
        ours[40:90:10, 40:90:10, 0] += 15
        self.assertGreater(s.spots(ours, ref), 2)

    def test_edge_rough_finds_dots_along_an_edge(self):
        ref, ours = slanted_edge(), slanted_edge()
        y, x = np.mgrid[0:SIZE, 0:SIZE]
        near = np.abs(x - 64 + .3 * (y - 64)) < 2
        ours[..., 0] += np.where(near, 6 * (-1.) ** y, 0)
        self.assertAlmostEqual(s.edge_rough(ref, ref), 1, places=6)
        self.assertGreater(s.edge_rough(ours, ref), 2)

    def test_edge_rough_refuses_a_crop_without_an_edge(self):
        with self.assertRaises(ValueError):
            s.edge_rough(patch(), patch())

    def test_lost_color_is_found_in_a_patch_but_not_in_a_paler_photo(self):
        def beak(strength, blur=1):
            y, x = np.mgrid[0:SIZE, 0:SIZE]
            out = patch()
            inside = (np.hypot(y - 64, x - 64) < 12).astype(float)
            out[..., 1] = strength * s.nd.gaussian_filter(inside, blur)
            return out
        for strength, lost, kept in ((20, 0, 1), (14, 0, .7), (3, 80, .15)):
            self.assertAlmostEqual(s.patch_color(beak(strength), beak(20)), kept, places=2)
            self.assertGreaterEqual(s.color_lost(beak(strength), beak(20)), lost)
        self.assertEqual(s.color_lost(beak(14), beak(20)), 0)
        self.assertLess(s.color_edge(beak(20, 4), beak(20)), .7)
        self.assertGreater(s.color_edge(beak(20), beak(20, 4)), 1.4)
        for measure in (s.color_lost, s.patch_color):
            with self.assertRaises(ValueError):
                measure(patch(), patch())

    def test_color_blotch_sees_patches_and_ignores_pixel_noise(self):
        rng = np.random.default_rng(5)
        ref, blotchy, fine = patch(), patch(), patch()
        broad = s.nd.gaussian_filter(rng.standard_normal((SIZE, SIZE, 2)), (4, 4, 0)) * 20
        ref[..., 1:] = broad
        blotchy[..., 1:] = 2 * broad
        fine[..., 1:] = broad + .5 * rng.standard_normal((SIZE, SIZE, 2))
        self.assertAlmostEqual(s.color_blotch(blotchy, ref), 2, places=6)
        self.assertLess(s.color_blotch(fine, ref), 1.1)


    def test_cross_lines_find_a_grid_but_not_stronger_lines(self):
        x = np.arange(SIZE)
        upright = np.broadcast_to(4 * np.sin(2 * np.pi * x / 2.4), (SIZE, SIZE))
        ref, strong, grid = patch(grain=.2), patch(grain=.2), patch(grain=.2)
        ref[..., 0] += upright
        strong[..., 0] += 1.5 * upright
        grid[..., 0] += upright + .5 * upright.T
        self.assertAlmostEqual(s.cross_lines(ref, ref), 1, places=6)
        self.assertLess(s.cross_lines(strong, ref), 1.6)
        self.assertGreater(s.cross_lines(grid, ref), 5)
        with self.assertRaises(ValueError):
            s.cross_lines(patch(), patch())

    def test_bright_color_is_not_averaged_away_by_darker_areas(self):
        ref = patch(level=40)
        ref[50:60, 50:60, 0] = 90
        ours = ref.copy()
        ours[50:60, 50:60, 1] -= 4
        self.assertAlmostEqual(s.bright_color(ours, ref), 4, places=6)
        self.assertLess(s.MEASURES["color-error"](ours, ref), .5)

    def test_edge_noise_only_counts_noise_beside_the_edge(self):
        ref = slanted_edge() + patch(level=0, grain=1)
        near, far = ref.copy(), ref.copy()
        away = s.nd.distance_transform_edt(ref[..., 0] < 50)
        extra = patch(level=0, grain=3, seed=9)[..., 0]
        near[..., 0] += np.where((away > 2) & (away < 8), extra, 0)
        far[..., 0] += np.where(away > 14, extra, 0)
        self.assertGreater(s.edge_noise(near, ref), 2)
        self.assertLess(s.edge_noise(far, ref), 1.1)


class Runner(unittest.TestCase):
    def run_with(self, ours_level):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "Exports" / "case").mkdir(parents=True)
            (root / "ours").mkdir()
            Image.new("RGB", (96, 96), (120,) * 3).save(root / "Exports/case/a.jpg")
            Image.new("RGB", (96, 96), (ours_level,) * 3).save(root / "ours/a_case.png")
            (root / "lr-tracker.toml").write_text(
                '[LR-01]\nchecks = [{name = "x", photo = "a", case = "case", crop = [20, 20, 70, 70], '
                'measure = "lightness", target = [-1.0, 1.0]}]\n', encoding="utf-8")
            return s.main([str(root), str(root / "ours")])

    def test_exit_code_reports_missed_targets(self):
        self.assertEqual(self.run_with(120), 0)
        self.assertEqual(self.run_with(160), 1)


if __name__ == "__main__":
    unittest.main()
