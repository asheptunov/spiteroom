"""Independent synthetic DNG geometry tests. All charts are generated in memory."""
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch

import numpy as np
from PIL import Image

import test_score_scene_tone as charts
import tone_dng
import tone_registration as tr


LENS = (1.031, -.15, .05, .01)
CENTER = (.511, .493)
ROTATION = {1: 0, 3: 2, 6: -1, 8: 1}


def chart():
    # Sparse details away from template centers expose local scale bias.
    rng = np.random.default_rng(492)
    gray = np.full((1600, 2000), 105, np.uint8)
    for y in range(16, len(gray) - 72, 84):
        for x in range(16, gray.shape[1] - 72, 84):
            if rng.random() < .6:
                continue
            j, i = y + rng.integers(24), x + rng.integers(24)
            p, q = rng.integers(12, 45, 2)
            gray[j:j+p, i:i+q] = rng.choice([32, 200])
            gray[j+4:j+p-3, i+3:i+q-4] = rng.uniform(80, 160)
    return gray


def corrected(gray, shift=(1., -1.), scale=1., lens=LENS):
    """Independent bilinear reference, before applying the EXIF rotation."""
    cx, cy = CENTER[0] * 2015 - 8, CENTER[1] * 1615 - 8
    radius2 = max(cx + 8, 2007 - cx)**2 + max(cy + 8, 1607 - cy)**2
    a, b, c, d = lens
    rx = np.arange(gray.shape[1]) - cx
    result = np.empty_like(gray)
    for top in range(0, len(gray), 100):
        ry = np.arange(top, top + 100)[:, None] - cy
        r = (rx**2 + ry**2) / radius2
        mag = scale * (a + b*r + c*r**2 + d*r**3)
        x = (cx + mag * rx + shift[0]).clip(0, gray.shape[1] - 1.001)
        y = (cy + mag * ry + shift[1]).clip(0, gray.shape[0] - 1.001)
        i, j = x.astype(int), y.astype(int)
        u, v = x - i, y - j
        result[top:top+100] = np.rint(
            (1-v) * ((1-u) * gray[j, i] + u * gray[j, i+1])
            + v * ((1-u) * gray[j+1, i] + u * gray[j+1, i+1]))
    return result


def frames(gray, orientation, **options):
    def rotate(pixels):
        return Image.fromarray(np.ascontiguousarray(np.rot90(pixels, ROTATION[orientation])))

    base = rotate(corrected(gray, **options))
    reserve = []
    anchors = tr.landmarks(base, reserve)
    return tr.Frame(base.size, None, anchors, {}, reserve), rotate(gray)


class WarpedSearch(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.gray = chart()
        cls.reference, cls.engine = frames(cls.gray, 6)

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name) / "sample.dng"
        self.write_lens(6)

    def write_lens(self, orientation, lens=LENS):
        data = charts.LensMap.original(orientation=orientation, k=(*lens, 0., 0.))
        self.path.write_bytes(data[:-16] + struct.pack(">2d", *CENTER))

    def test_no_retry_on_success_or_for_an_edit(self):
        # Even an explicit original cannot replace an accepted translation.
        image = self.engine
        ref = tr.Frame(image.size, None, tr.landmarks(image), {})
        expected = tr.register(ref, image)
        with patch.object(tr, "_dng_retry", side_effect=AssertionError):
            self.assertEqual(tr.register(ref, image, dng=self.path), expected)
            with self.assertRaises(tr.Unsupported):
                tr.register(self.reference, image, same_source=True, dng=self.path)
            with self.assertRaises(tr.Unsupported):
                tr.register(self.reference, image.crop((0, 0, 1599, 2000)), dng=self.path)
            mild = (.971, .066, -.009, 0.)
            self.write_lens(1, mild)
            ref, image = frames(self.gray, 1, lens=mild)
            old = tr._matches(ref.anchors, image, 0, 0, tr.SEARCH)
            expected = tone_dng.validate(tone_dng.lens(self.path, ref.size), old, ref.size)
            self.assertIsNotNone(expected)
            self.assertEqual(tr.register(ref, image, dng=self.path), expected)

    def test_known_lens_and_shift_with_rotated_sensor(self):
        for orientation, shift in ((1, (1., -1.)), (6, (1., 1.)), (8, (-1., -1.))):
            self.write_lens(orientation)
            ref, image = frames(self.gray, orientation)
            lens = tone_dng.lens(self.path, ref.size)
            old = tr._matches(ref.anchors, image, 0, 0, tr.SEARCH)
            self.assertGreaterEqual(len(old), 20)
            self.assertIsNone(tone_dng.validate(lens, old, ref.size))
            with self.assertRaises(tr.Unsupported):
                tr.register(ref, image)
            fit = tr.register(ref, image, dng=self.path)
            self.assertEqual((fit["model"], fit["landmark_retry"]), ("dng", "warped"))
            self.assertEqual(fit["matches"], len(ref.anchors))
            self.assertAlmostEqual(fit["dx"], shift[0], delta=.1)
            self.assertAlmostEqual(fit["dy"], shift[1], delta=.1)
            self.assertLess(fit["held_out_max_px"], .3)

    def test_reject_wrong_crop_scale_and_metadata(self):
        for kwargs in ({"shift": (8, -5)}, {"shift": (2.2, 0)}, {"scale": 1.006}):
            ref, image = frames(self.gray, 6, **kwargs)
            with self.assertRaises(tr.Unsupported):
                tr.register(ref, image, dng=self.path)
        self.write_lens(8)
        with self.assertRaises(tr.Unsupported):
            tr.register(self.reference, self.engine, dng=self.path)

    def test_fractional_crop_cannot_hide_behind_a_whole_pixel_peak(self):
        ref, image = frames(self.gray, 6, shift=(2.2, 0))
        lens = tone_dng.lens(self.path, ref.size)
        old = tr._matches(ref.anchors, image, 0, 0, tr.SEARCH)
        check = tone_dng.validate
        with patch.object(tone_dng, "validate", wraps=check) as calls:
            self.assertIsNone(tr._dng_retry(ref, image, lens, old))
        coarse, refined = (call.args for call in calls.call_args_list)
        self.assertIsNotNone(check(*coarse))
        self.assertIsNone(check(*refined))
        self.assertEqual([p[:2] for p in coarse[1]], [p[:2] for p in refined[1]])

    def test_old_landmarks_must_survive_and_agree(self):
        ref, image = self.reference, self.engine
        old = tr._matches(ref.anchors, image, 0, 0, tr.SEARCH)
        lens = tone_dng.lens(self.path, ref.size)
        i = min(range(len(old)), key=lambda i: abs(old[i][0]-800) + abs(old[i][1]-1000))
        x, y, dx, dy, score = old[i]
        wrong = old.copy()
        wrong[i] = x, y, dx + 12, dy, score
        self.assertIsNone(tr._dng_retry(ref, image, lens, wrong))
        a, b = tone_dng.displacement(lens, x, y)
        u, v = round(x + a), round(y + b)
        missing = image.copy()
        missing.paste(120, (u-90, v-90, u+90, v+90))
        self.assertIsNone(tr._dng_retry(ref, missing, lens, old))
        moved = image.copy()
        moved.paste(image.crop((u-84, v-84, u+84, v+84)), (u-75, v-84))
        with self.assertRaises(tr.Unsupported):
            tr.register(ref, moved, dng=self.path)

    def test_include_prior_reserve_matches_once(self):
        ref, image = self.reference, self.engine
        old = tr._matches(ref.anchors + ref.reserve, image, 0, 0, tr.SEARCH)
        self.assertGreater(len(old), len(ref.anchors))
        lens = tone_dng.lens(self.path, ref.size)
        fit = tr._dng_retry(ref, image, lens, old)
        self.assertGreaterEqual(fit["matches"], len(old))
        self.assertLessEqual(fit["matches"], len(ref.anchors) + len(ref.reserve))

    def test_no_unbounded_crop_from_untrusted_lens_data(self):
        image = self.engine
        lens = tone_dng.lens(self.path, image.size)
        with patch.object(image, "crop", side_effect=AssertionError):
            for scale in (float("nan"), 1e50, 2.):
                self.assertIsNone(tone_dng.search_patch(dict(lens, scale=scale), image, 800, 1000, 96))
            self.assertIsNone(tone_dng.search_patch(lens, image, 0, 0, 96))


if __name__ == "__main__":
    unittest.main()
