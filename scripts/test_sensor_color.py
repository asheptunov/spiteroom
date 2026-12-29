#!/usr/bin/env python3
"""Tests for sensor_color.py on a synthetic mosaic. Run: python scripts/test_sensor_color.py"""
from pathlib import Path
import sys
import unittest

import numpy as np
from PIL import Image
from scipy import ndimage as nd

sys.path.insert(0, str(Path(__file__).parent))
import sensor_color as s  # noqa: E402

SIZE = 1200
EDGE = 600
BORDER = (12, 16)
# A purple-gray subject below a green background of the same brightness.
SUBJECT, GREEN = np.array([.105, .088, .118]), np.array([.075, .1, .07])


def scene():
    """Linear colors, with patches of other colors and brightness so that a map can be fitted."""
    y, x = np.mgrid[0:SIZE, 0:SIZE]
    light = 1 + .5 * np.sin(x / 90) * np.cos(y / 110) * (np.abs(y - EDGE) > 60)
    return np.where((y > EDGE)[..., None], SUBJECT, GREEN) * light[..., None]


def mosaic(linear, noise=0.):
    """Bayer samples with a border, as [`load_raw`] returns them."""
    full = np.pad(linear, [(v, s.SHIFT) for v in BORDER] + [(0, 0)], mode="edge")
    colors = np.ones(full.shape[:2], np.uint8)
    colors[::2, ::2], colors[1::2, 1::2] = 0, 2
    samples = np.take_along_axis(full, colors[..., None].astype(int), -1)[..., 0] * 16000
    samples += noise * np.sqrt(samples) * np.random.default_rng(1).standard_normal(samples.shape)
    return samples.astype(np.float32), colors


def render(linear):
    """A picture with its own profile and tone curve."""
    profile = np.array([[1.5, -.4, -.1], [-.2, 1.4, -.2], [0, -.3, 1.3]])
    v = np.clip(linear @ profile.T, 0, 1) ** .8
    v = np.where(v <= .0031308, 12.92 * v, 1.055 * np.maximum(v, 1e-9) ** (1 / 2.4) - .055)
    return Image.fromarray(np.round(np.clip(v, 0, 1) * 255).astype(np.uint8))


def shift(raw, box, plain, image):
    return float(np.hypot(*s.color_shifts(raw, box, plain, [image])[0]))


class SensorColor(unittest.TestCase):
    inside = (560, EDGE + 8, 680, EDGE + 32)

    def test_a_profile_and_a_tone_curve_are_no_error(self):
        linear = scene()
        self.assertLess(shift(mosaic(linear), self.inside, render(linear), render(linear)), .5)

    def test_sensor_noise_is_no_error(self):
        linear = scene()
        self.assertLess(shift(mosaic(linear, noise=3.), self.inside, render(linear), render(linear)), 1)

    def test_color_from_across_an_edge_is_found_only_where_it_is(self):
        linear = scene()
        bright = linear.sum(-1, keepdims=True)
        bled = nd.gaussian_filter(linear / bright, (20, 20, 0)) * bright
        raw, plain, image = mosaic(linear), render(linear), render(bled)
        self.assertGreater(shift(raw, self.inside, plain, image), 5)
        self.assertLess(shift(raw, (560, EDGE + 200, 680, EDGE + 248), plain, image), 1)

    def test_a_tiny_box_is_refused(self):
        linear = scene()
        with self.assertRaises(ValueError):
            shift(mosaic(linear), (600, 600, 620, 620), render(linear), render(linear))


if __name__ == "__main__":
    unittest.main()
