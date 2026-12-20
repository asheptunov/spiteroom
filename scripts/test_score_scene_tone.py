"""Deterministic full-size registration and tone tests, no photo fixtures."""
import csv
from pathlib import Path
import tempfile
import unittest

import numpy as np
from PIL import Image

from score_scene_tone import edges, measure, read_timings, texture_statistics
from tone_registration import Unsupported, mapped_strip, overlap, register, stage


def chart():
    rng = np.random.default_rng(489)
    gray = rng.integers(35, 191, (80, 112), dtype=np.uint8).repeat(6, 0).repeat(6, 1)
    gray[:, 245:320] = 60
    gray[:, 320:395] = 175
    return np.repeat(gray[:, :, None], 3, axis=2)


class Alignment(unittest.TestCase):
    def test_radial_model_predicts_native_samples(self):
        # Generate a known correction from a 5 px random checkerboard.
        rng = np.random.default_rng(490)
        n = 1200
        a = rng.integers(35, 210, (n // 5, n // 5), dtype=np.uint8)
        a = a.repeat(5, axis=0).repeat(5, axis=1)
        y, x = np.ogrid[-600:600, -600:600]
        scale = 1 - .025 + .012 * ((x / 600) ** 2 + (y / 600) ** 2)
        corrected = a[np.rint(y * scale + 600).astype(int), np.rint(x * scale + 600).astype(int)]
        with tempfile.TemporaryDirectory() as tmp:
            ref = Path(tmp) / "reference.png"
            engine = Path(tmp) / "engine.png"
            Image.fromarray(a).convert("RGB").save(engine)
            Image.fromarray(corrected).convert("RGB").save(ref)
            with stage(ref) as lr, stage(engine, lr) as out:
                fit = out.alignment
                self.assertEqual(fit["model"], "radial")
                self.assertLessEqual(fit["held_out_max_px"], 2.)
                self.assertAlmostEqual(fit["scale"], -.025, delta=.003)
                self.assertAlmostEqual(fit["curve"], .012, delta=.003)
                box = overlap(lr.size, out)
                aligned, = mapped_strip(lr.size, fit, box, out)
                before = out.strip(*box)
                reference = lr.strip(*box)
                self.assertGreater(np.mean(aligned == reference), .8)
                self.assertLess(np.mean(before == reference), .3)

    def test_refuse_unreliable_geometry(self):
        a = chart()
        bend = a.copy()
        bend[:240] = np.roll(bend[:240], 9, axis=1)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "chart.png"
            Image.fromarray(a).save(path)
            with stage(path) as base:
                for bad in (a[:, ::-1], np.zeros_like(a), a[:, :-100], bend,
                            np.roll(a, 120, axis=0)):
                    with self.assertRaises(Unsupported):
                        register(base, Image.fromarray(bad))
                with self.assertRaises(Unsupported):
                    register(base, Image.fromarray(np.roll(a, 4, axis=1)), True)

    def test_texture_gain_excludes_flat_or_clipped_pixels_and_joins_strips(self):
        y, x = np.indices((60, 45))
        signal = (((x + y) % 2) * 10 - 5).astype(np.float32)
        images = (90 + signal, 140 + signal / 2, 120 + 2 * signal, 105 + 3 * signal)
        total = texture_statistics(*images, 0, 60)
        self.assertEqual(total[0], 54 * 39)
        self.assertAlmostEqual(total[1] / total[2], 0.5)
        self.assertAlmostEqual(total[3] / total[4], 1.5)
        parts = texture_statistics(*(a[:28] for a in images), 0, 25)
        parts += texture_statistics(*(a[22:] for a in images), 3, 35)
        np.testing.assert_allclose(parts, total)
        for empty in (np.full_like(signal, 70.), 5 + signal, 250 + signal):
            self.assertEqual(texture_statistics(empty, *images[1:], 0, 60)[0], 0)
            self.assertEqual(texture_statistics(*images[:2], empty, images[3], 0, 60)[0], 0)
        self.assertEqual(texture_statistics(*images, 0, 2)[0], 0)

    def test_known_halo_width_and_no_step(self):
        base = np.full((45, 80), 55., np.float32)
        self.assertEqual(edges(base, base, base, 0, 45), [])
        base[:, 40:] = 185.
        halo = base.copy()
        halo[:, 40:44] += 9.
        halo[:, 38:40] -= 6.
        for a, b in ((base, halo), (base.T, halo.T)):
            samples = edges(a, a, b, 0, len(a))
            self.assertEqual(len(samples), 45)
            self.assertEqual(set(samples), {(0, 4)})


class Pipeline(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        (self.root / "manifest.csv").write_text(
            "id,camera,iso,split,scene,nr\n"
            "SR001,chart,100,train,chart,yes\n"
            "SR002,other,800,holdout,chart,no\n", encoding="utf-8")
        self.engine = self.root / "trial"
        self.cases = ("default", "recovery")
        for folder in (self.root / "Exports", self.engine):
            for case in self.cases:
                (folder / case).mkdir(parents=True)
        self.chart = chart()
        self.save(self.chart, self.chart + 8)
        (self.engine / "timings.csv").write_text(
            "id,case,render_ms\nSR001,recovery,125.25\n", encoding="utf-8")

    def save(self, base, edited):
        for case, lr, out in zip(self.cases, (self.chart, self.chart + 12), (base, edited)):
            Image.fromarray(lr).save(self.root / "Exports" / case / "SR001.png")
            Image.fromarray(out).convert("RGBA").save(self.engine / case / "SR001.png")

    def rows(self):
        return list(measure(self.root, [self.engine], self.cases, ["SR001"]))

    def test_slider_responses_against_separate_defaults(self):
        for slider in ("dehaze-50", "dehaze+50", "vibrance-50", "vibrance+50"):
            self.cases = ("default", slider)
            for folder in (self.root / "Exports", self.engine):
                (folder / slider).mkdir()
            self.save(self.chart + 5, self.chart + 17)
            _, row = self.rows()
            self.assertEqual(row["case"], slider)
            self.assertAlmostEqual(row["response_mae"], 0., places=4)

    def test_native_crop_and_offsets(self):
        cropped = self.chart[6:-9, 9:-5]
        self.save(cropped + 20, cropped + 28)
        base, edit = self.rows()
        for row in (base, edit):
            self.assertEqual(row["status"], "ok", row)
            self.assertEqual((row["dx"], row["dy"]), (-9, -6))
            self.assertEqual(row["pixels"], np.prod(cropped.shape[:2]))
            self.assertEqual((row["camera"], row["split"]), ("chart", "train"))
            self.assertAlmostEqual(row["chroma_rms"], 0., places=4)
        self.assertAlmostEqual(base["luma_mae"], 20., places=4)
        self.assertIsNone(base["response_mae"])
        self.assertIsNone(base["render_ms"])
        self.assertNotIn("texture_gain_error", base)
        self.assertGreaterEqual(edit["texture_samples"], 100)
        self.assertAlmostEqual(edit["lr_texture_gain"], 1., places=4)
        self.assertAlmostEqual(edit["engine_texture_gain"], 1., places=4)
        self.assertAlmostEqual(edit["texture_gain_error"], 0., places=4)
        self.assertAlmostEqual(edit["response_mae"], 4., places=4)
        self.assertEqual(edit["render_ms"], 125.25)

    def test_clipping_and_chroma(self):
        altered = self.chart.copy()
        altered[:48, :, 2] = 255
        altered[-24:, :, 0] = 0
        altered[:12, :] = 255
        altered[-6:, :] = 0
        self.save(self.chart, altered)
        base, edit = self.rows()
        self.assertEqual(base["chroma_rms"], 0)
        self.assertGreater(edit["response_chroma_rms"], 10.)
        self.assertEqual(edit["extra_white_pct"], 10.)
        self.assertEqual(edit["extra_black_pct"], 5.)
        self.assertEqual(edit["extra_all_white_pct"], 2.5)
        self.assertEqual(edit["extra_all_black_pct"], 1.25)
        self.assertEqual(edit["lr_all_black_pct"], 0.)

    def test_reject_wrong_series_and_incomplete_input(self):
        self.save(self.chart, self.chart[1:])
        base, edit = self.rows()
        self.assertEqual(base["status"], "ok")
        self.assertEqual(edit["status"], "rejected")
        self.assertNotIn("response_mae", edit)
        with self.assertRaisesRegex(ValueError, "missing SR002"):
            list(measure(self.root, [self.engine], self.cases))

    def test_invalid_timing(self):
        with (self.engine / "timings.csv").open("a", newline="") as stream:
            csv.writer(stream).writerow(["SR001", "default", "nan"])
        with self.assertRaises(ValueError):
            read_timings(self.engine)


if __name__ == "__main__":
    unittest.main()
