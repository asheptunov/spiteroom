"""Deterministic full-size registration and tone tests, no photo fixtures."""
import csv
import struct
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import numpy as np
from PIL import Image

import tone_dng

from score_scene_tone import DEHAZE, edges, main, measure, read_timings, texture_statistics
from tone_registration import HALF, Unsupported, mapped_strip, overlap, radial, register, stage


def chart():
    rng = np.random.default_rng(489)
    gray = rng.integers(35, 191, (80, 112), dtype=np.uint8).repeat(6, 0).repeat(6, 1)
    gray[:, 245:320] = 60
    gray[:, 320:395] = 175
    return np.repeat(gray[:, :, None], 3, axis=2)


class LensMap(unittest.TestCase):
    @staticmethod
    def original(order="<", orientation=1, planes=1, k=(1.02, -.085, .016, .019, 0., 0.)):
        # Minimal TIFF directory. Opcode payload is big endian for both orders.
        payload = struct.pack(">6I", 1, 1, 0x01030000, 1, 20 + 48*planes, planes)
        payload += struct.pack(">" + "6d"*planes + "2d", *(k*planes), .5, .5)
        fields = [(256, 4, (2016,)), (257, 4, (1616,)), (274, 3, (orientation,)),
                  (50706, 1, (1, 4, 0, 0)), (50719, 3, (8, 8)), (50720, 3, (2000, 1600))]
        pack = lambda fmt, *args: struct.pack(order + fmt, *args)
        n = len(fields) + 1
        data = (b"II" if order == "<" else b"MM") + pack("HIH", 42, 8, n)
        for tag, kind, values in fields:
            data += pack("HHI", tag, kind, len(values))
            data += pack({1: "B", 3: "H", 4: "I"}[kind]*len(values), *values).ljust(4, b"\0")
        return data + pack("HHIII", 51022, 7, len(payload), 14 + 12*n, 0) + payload

    def test_lens_restricts_geometry_and_metadata(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "sample.dng"
            for order in ("<", ">"):
                for direction in (1, 3, 6, 8):
                    p.write_bytes(self.original(order, direction, 3))
                    size = (1600, 2000) if direction in (6, 8) else (2000, 1600)
                    lens = tone_dng.lens(p, size)
                    self.assertAlmostEqual(lens["cx"], (size[0]-1)/2)
                    self.assertEqual(lens["sextic"], .019)
                    self.assertIsNone(tone_dng.lens(p, size[::-1]))
            for bad in (b"", self.original()[:-1], self.original(orientation=2),
                        self.original(k=(.97, 0., 0., 0., 0., 0.)),
                        self.original(k=(1., .0, .0, .0, .001, 0.)),
                        self.original(k=(1., -.2, -.2, 0., 0., 0.)),
                        self.original(k=(float("nan"), 0., 0., 0., 0., 0.))):
                p.write_bytes(bad)
                self.assertIsNone(tone_dng.lens(p, (2000, 1600)))

    def test_lens_fallback_preserves_matches_and_same_source_checks(self):
        from unittest.mock import patch
        size = (2000, 1600)
        x, y = np.meshgrid(np.linspace(110, 1890, 7), np.linspace(120, 1480, 7))
        xy = np.column_stack((x.ravel(), y.ravel()))
        delta = xy - [999.5, 799.5]
        r = (delta**2).sum(axis=1) / (1007.5**2 + 807.5**2)
        shifts = delta * (.02 - .085*r + .016*r**2 + .019*r**3)[:, None]
        hits = np.column_stack((xy, np.rint(shifts), np.full(len(xy), .97)))
        class Frame:
            anchors = []
            reserve = []

            def strip(self, x, y, w, h):
                return np.stack(np.meshgrid(np.arange(x, x+w), np.arange(y, y+h)), axis=-1)
        ref = Frame()
        ref.size = size
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "sample.dng"
            p.write_bytes(self.original())
            with patch("tone_registration._matches", return_value=hits.tolist()):
                with self.assertRaises(Unsupported):
                    register(ref, ref)
                with self.assertRaises(Unsupported):
                    register(ref, ref, same_source=True, dng=p)
                ref.alignment = register(ref, ref, dng=p)
            self.assertEqual(ref.alignment["model"], "dng")
            self.assertLess(ref.alignment["held_out_max_px"], 1.)
            left, top, width, height = overlap(size, ref)
            for row in [top, top + height - 1]:
                mapped, = mapped_strip(size, ref.alignment, (left, row, width, 1), ref)
                self.assertEqual(mapped.shape, (1, width, 2))
                for i in [0, width-1]:
                    point = np.array([left+i, row])
                    v = point - [999.5, 799.5]
                    r = (v@v) / (1007.5**2 + 807.5**2)
                    expected = point + v * (.02 - .085*r + .016*r**2 + .019*r**3)
                    self.assertLess(np.abs(mapped[0, i] - expected).max(), 1.)
            lens = tone_dng.lens(p, size)
            bad = hits.copy()
            bad[-1, 2] += 5
            for data in (bad, hits[:8], hits[:14], hits + [0., 0., 7., 0., 0.]):
                self.assertIsNone(tone_dng.validate(lens, data, size))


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

    def test_distinct_patches_rescue_sparse_matches_without_ignoring_bad_edits(self):
        rng = np.random.default_rng(492)
        detail = rng.integers(10, 240, (240, 320), dtype=np.uint8)
        chart = detail.repeat(5, 0).repeat(5, 1)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "chart.png"
            Image.fromarray(chart).convert("RGB").save(path)
            with stage(path) as base:
                self.assertGreater(len(base.reserve), 10)
                used = list(base.anchors)
                for x, y, patch in base.reserve:
                    self.assertTrue(all(max(abs(x - i), abs(y - j)) >= 2 * HALF
                                        for i, j, _ in used))
                    used.append((x, y, patch))
                # A strong tone adjustment clips the original high-contrast details.
                clipped = chart.copy()
                for x, y, _ in base.anchors:
                    clipped[y - HALF:y + HALF, x - HALF:x + HALF] = 255
                shifted = np.roll(clipped, (7, -4), axis=(0, 1))
                result = register(base, Image.fromarray(shifted))
                self.assertEqual((result["dx"], result["dy"]), (-4, 7))
                self.assertGreater(result["inliers"], 10)
                self.assertEqual(register(base, Image.fromarray(clipped), True)["dx"], 0)
                with self.assertRaises(Unsupported):
                    register(base, Image.fromarray(shifted), True)
                # A handful of contradictory primary matches must not
                # disappear among many undisturbed backup patches.
                dispute = clipped.copy()
                for i, (x, y, _) in enumerate(base.anchors[:6]):
                    zone = np.s_[y - HALF:y + HALF, x - HALF:x + HALF]
                    dispute[zone] = np.roll(chart[zone], 6 * (i % 2), axis=1)
                with self.assertRaises(Unsupported):
                    register(base, Image.fromarray(dispute))
                with self.assertRaises(Unsupported):
                    register(base, Image.fromarray(dispute), True)
                bend = clipped.copy()
                bend[:600] = np.roll(bend[:600], 11, axis=1)
                with self.assertRaises(Unsupported):
                    register(base, Image.fromarray(bend))
                cluster = np.zeros_like(clipped)
                cluster[500:700, 700:900] = clipped[500:700, 700:900]
                with self.assertRaises(Unsupported):
                    register(base, Image.fromarray(cluster))

    def test_dense_radial_leave_one_out_and_rejection_controls(self):
        size = (6000, 4000)
        grid = np.stack(np.meshgrid(np.linspace(-2700., 2700., 10),
                                    np.linspace(-1750., 1750., 10)), axis=-1).reshape(-1, 2)
        r2 = np.sum((grid / 3000.) ** 2, axis=1)

        def observations(q):
            offsets = grid * (-.03 + .014 * r2 + q * r2 ** 2)[:, None] + [1., -1.]
            return np.column_stack((grid + np.asarray(size) / 2,
                                    np.rint(offsets), np.full(len(grid), .9)))

        hits = observations(.007)
        with self.assertRaises(Unsupported):
            radial(size, hits)
        fit = radial(size, hits, dense=True)
        self.assertAlmostEqual(fit["quartic"], .007, delta=.001)
        self.assertLess(fit["held_out_max_px"], 1.)
        bad = hits.copy()
        bad[0, 2] += 7
        for invalid in (bad, hits[::4], observations(.013)):
            with self.assertRaises(Unsupported):
                radial(size, invalid, dense=True)

    def test_higher_order_positive_expansion_and_mapping(self):
        class Coordinates:
            size = (500, 400)
            alignment = dict(model="radial", scale=-.01, curve=.013, quartic=.009,
                             dx=.4, dy=-.4)

            def strip(self, x, y, w, h):
                return np.stack(np.meshgrid(np.arange(x, x + w), np.arange(y, y + h)), axis=-1)

        frame = Coordinates()
        rect = overlap(frame.size, frame)
        result, = mapped_strip(frame.size, frame.alignment, rect, frame)
        x, y, w, h = rect
        self.assertEqual(result.shape, (h, w, 2))
        for i, j in ((0, 0), (w - 1, h - 1), (w // 2, h // 2)):
            point = np.array([x + i, y + j])
            offset = point - np.asarray(frame.size) / 2
            r2 = sum((offset / 250.) ** 2)
            expected = point + [.4, -.4] + offset * (-.01 + .013 * r2 + .009 * r2 ** 2)
            np.testing.assert_array_equal(result[j, i], np.rint(expected))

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
        for slider in ("dehaze-50", "dehaze+50", "vibrance-50", "vibrance+50",
                       "vibrance-100", "vibrance+100", "saturation-50", "saturation+50"):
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

    def dehaze_inputs(self):
        self.chart[:, 320:395] = 205
        other = self.root / "other"
        for folder, bias in ((self.root / "Exports", 0), (self.engine, 5), (other, 10)):
            base = self.chart + bias
            if folder == other:
                base[:100, :150] = 120
            for case, delta in zip(("default", *DEHAZE), (0, -12, 12)):
                (folder / case).mkdir(parents=True, exist_ok=True)
                img = base.astype(np.int16) + delta
                if folder == other and delta > 0:
                    img = (img + 120) // 2
                    img[:, 320:324] += 12
                Image.fromarray(img.astype(np.uint8)).save(folder / case / "SR001.png")
        return other

    def test_dehaze_cli_skips_missing_references_without_reading_holdout(self):
        csv_path = self.root / "scores.csv"
        argv = ["score_scene_tone.py", str(self.root), "--engine", str(self.engine),
                "--dehaze", "--csv", str(csv_path)]
        with patch("sys.argv", argv), patch("builtins.print"):
            self.assertEqual(main(), 0)
        with csv_path.open(encoding="utf-8") as stream:
            rows = list(csv.DictReader(stream))
        self.assertEqual([r["status"] for r in rows], ["skipped"] * 2)
        self.assertEqual({r["split"] for r in rows}, {"train"})

    def test_dehaze_halo_growth_excludes_existing_halos_and_reference_growth(self):
        self.dehaze_inputs()
        for folder, case, width in ((self.engine, "default", 2),
                                    (self.root / "Exports", "dehaze-50", 3),
                                    (self.engine, "dehaze-50", 6)):
            frame = self.chart.copy()
            frame[:, 320:320+width] += 14
            Image.fromarray(frame).save(folder / case / "SR001.png")
        first, second = measure(self.root, [self.engine], dehaze_split="train")
        self.assertEqual(first["engine_sky_halo_growth_p95_px"], 4.)
        self.assertEqual(first["lr_sky_halo_growth_p95_px"], 3.)
        self.assertEqual(first["extra_sky_halo_growth_p95_px"], 1.)
        self.assertEqual(second["extra_sky_halo_growth_p95_px"], 0.)

    def test_dehaze_common_support_signed_baselines_and_added_halo(self):
        other = self.dehaze_inputs()
        (self.root / "RAW").mkdir()
        original = self.root / "RAW/SR001.DNG"
        original.write_bytes(b"only for fallback")
        with patch("score_scene_tone.stage", wraps=stage) as calls:
            rows = list(measure(self.root, [self.engine, other], dng_geometry=True,
                                dehaze_split="train"))
        self.assertEqual([c.kwargs["dng"] for c in calls.call_args_list if "dng" in c.kwargs],
                         [original])
        self.assertEqual([r["status"] for r in rows], ["ok"] * 4, rows)
        self.assertEqual([r["case"] for r in rows], [DEHAZE[0]] * 2 + [DEHAZE[1]] * 2)
        for key in ("texture_samples", "sky_edge_samples", "pixels", "correlation"):
            self.assertEqual(len({r[key] for r in rows}), 1)
        for r, signed in zip(rows, (-12, -12, 12, 12)):
            self.assertEqual(r["split"], "train")
            self.assertAlmostEqual(r["lr_luma_change"], signed, places=4)
            if r is not rows[-1]:
                self.assertAlmostEqual(r["engine_luma_change"], signed, places=4)
                self.assertAlmostEqual(r["response_mae"], 0., places=4)
                self.assertAlmostEqual(r["texture_shortfall"], 0., places=4)
                self.assertEqual(r["extra_sky_halo_growth_p95_px"], 0.)
        self.assertAlmostEqual(rows[-1]["texture_shortfall"], .5, delta=.02)
        self.assertEqual(rows[-1]["extra_sky_halo_growth_p95_px"], 4.)

    def test_dehaze_skip_unavailable_and_reject_changed_geometry_together(self):
        # Missing optional references need no engine exports.
        none = list(measure(self.root, [self.root / "absent"], dehaze_split="train"))
        self.assertEqual([r["status"] for r in none], ["skipped"] * 2)
        other = self.dehaze_inputs()
        engines = [self.engine, other]
        (self.root / "Exports/dehaze-50/SR001.png").unlink()
        Image.fromarray(self.chart[1:]).save(other / "dehaze+50/SR001.png")
        rows = list(measure(self.root, engines, dehaze_split="train"))
        self.assertEqual([r["status"] for r in rows], ["skipped"] * 2 + ["rejected"] * 2)
        self.assertFalse(any("response_mae" in row for row in rows))
        Image.fromarray(np.roll(self.chart, 4, axis=1)).save(other / "default/SR001.png")
        rows = list(measure(self.root, engines, dehaze_split="train"))
        self.assertTrue(all(r["reason"].startswith("default:") for r in rows[2:]))

    def test_dehaze_reads_one_split_and_requires_common_engine_coverage(self):
        with self.assertRaisesRegex(ValueError, "split"):
            list(measure(self.root, [self.engine], ids=["SR002"], dehaze_split="train"))
        with self.assertRaisesRegex(ValueError, "differ"):
            list(measure(self.root, [self.root / "Exports"], dehaze_split="train"))
        other = self.dehaze_inputs()
        (self.root / "Exports/dehaze+50/SR002.png").touch()
        (other / "dehaze-50/SR001.png").unlink()
        rows = list(measure(self.root, [self.engine, other], dehaze_split="train"))
        self.assertEqual([r["status"] for r in rows], ["rejected"] * 2 + ["ok"] * 2)
        self.assertEqual({r["id"] for r in rows}, {"SR001"})

    def test_invalid_timing(self):
        with (self.engine / "timings.csv").open("a", newline="") as stream:
            csv.writer(stream).writerow(["SR001", "default", "nan"])
        with self.assertRaises(ValueError):
            read_timings(self.engine)


if __name__ == "__main__":
    unittest.main()
