"""Synthetic controls for the optional native halo diagnostic, no photo fixtures."""
import csv
from contextlib import redirect_stderr, redirect_stdout
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import numpy as np
from PIL import Image

from score_persistent_halos import FIELDS, bands, compare, main, measure, run_width, score_strip
from score_scene_tone import halo
from test_score_scene_tone import chart
from tone_registration import Unsupported


def step(rows=11):
    a = np.full((rows, 96), 60., np.float32)
    a[:, 48:] = 185.
    return a


def score(out, *, base=None, ref=None, lr=None):
    if base is None:
        base = step()
    if ref is None:
        ref = base
    if lr is None:
        lr = ref
    totals = dict.fromkeys(FIELDS, 0)
    score_strip((ref, base, lr, out), 0, len(out), totals)
    return totals


class Scanlines(unittest.TestCase):
    def test_near_width_matches_existing_primitive(self):
        rng = np.random.default_rng(492)
        rays = rng.uniform(-6, 6, size=(120, 2, 32)).astype(np.float32)
        rays[:, 0] += 60
        rays[:, 1] += 190
        for i in range(120):
            rays[i, 0, :i % 13] -= 10
            rays[i, 1, :i % 7] += 14
        old_profiles = np.concatenate((rays[:, 0, 15::-1], rays[:, 1, :16]), axis=1)
        _, _, over = bands(rays, np.ones(len(rays), np.float32))
        np.testing.assert_array_equal(run_width(over[:, :, 0]).max(axis=1), halo(old_profiles))

    def test_requires_overshoot_against_both_medians(self):
        out = step()
        out[:, 48:55] += 5
        out[:, 72:80] += 2.5
        result = score(out)
        self.assertEqual(result["comparable_flanks"], 18)
        self.assertEqual(result["engine_only"], 0)

    def test_known_growth_on_both_axes_and_both_polarities(self):
        for inverse in (False, True):
            base = step()
            if inverse:
                base = 255 - base
            out = base.copy()
            out[:, 49:56] += -9 if inverse else 9
            out[:, 42:48] += 12 if inverse else -12
            for transpose in (False, True):
                a, b = (base.T, out.T) if transpose else (base, out)
                stats = score(b, base=a)
                self.assertEqual(stats, dict(eligible_flanks=18, comparable_flanks=18,
                                             lr_new=0, engine_new=18,
                                             engine_only=18, max_growth_px=7,
                                             x=1 if transpose else 48, y=48 if transpose else 1,
                                             flank="down" if transpose else "right"))

    def test_same_flank_growth_relative_to_distinct_defaults(self):
        base = step()
        base[:, 48:50] += 7
        out = base + 12
        out[:, 48:55] += 11
        self.assertEqual(score(out, base=base, ref=step())["max_growth_px"], 5)
        # A matching Lightroom event is not engine-only. An ambiguous
        # 4-pixel Lightroom event also prevents an engine-only claim.
        for width, expected in ((7, 9), (4, 0)):
            lr = step()
            lr[:, 48:48+width] += 10
            stats = score(out, base=base, ref=step(), lr=lr)
            self.assertEqual(stats["engine_new"], 9)
            self.assertEqual(stats["lr_new"], expected)
            self.assertEqual(stats["engine_only"], 0)
            self.assertNotIn("max_growth_px", stats)
        lr = step()
        lr[:, 42:48] -= 10
        self.assertEqual(score(out, base=base, ref=step(), lr=lr)["engine_only"], 9)

    def test_defaults_and_small_threshold_crossings(self):
        out = step()
        out[:, 48:56] += 10
        self.assertEqual(score(out, base=out, ref=step())["eligible_flanks"], 9)
        self.assertEqual(score(out, ref=out)["engine_new"], 0)
        self.assertEqual(score(out + 15, base=out)["engine_new"], 0)
        faint = step()
        faint[:, 48:56] += 2
        crossing = faint.copy()
        crossing[:, 48:56] += 2
        self.assertEqual(score(crossing, base=faint)["engine_new"], 0)
        narrow = step()
        narrow[:, 48:53] += 10
        self.assertEqual(score(narrow)["engine_new"], 0)

    def test_unstable_shoulders_or_wrong_direction(self):
        out = step()
        out[:, 48:56] += 12
        for shape in (np.arange(20), np.tile([-6, 6], 10)):
            bad = step()
            bad[:, 60:80] += shape
            self.assertEqual(score(out, ref=bad)["engine_only"], 0)
            self.assertEqual(score(out, base=bad)["engine_only"], 0)
            self.assertEqual(score(out, lr=bad)["engine_only"], 0)
            self.assertEqual(score(out + bad - step())["engine_new"], 0)
        inward = step()
        inward[:, 48:56] -= 12
        self.assertEqual(score(inward)["engine_new"], 0)
        flat = np.zeros_like(out)
        self.assertEqual(score(out, ref=flat)["eligible_flanks"], 0)
        self.assertEqual(score(out, base=flat)["eligible_flanks"], 0)

    def test_needs_neighbors_on_both_sides_without_wraparound(self):
        for rows, n in (([2], 0), ([2, 3], 0), ([0, 1, 10], 0), ([3, 4, 5], 1)):
            out = step()
            out[rows, 48:55] += 10
            self.assertEqual(score(out)["engine_only"], n)
        for alternating in ("polarity", "flank", "location"):
            base = step()
            if alternating == "polarity":
                base[1::2] = 255 - base[1::2]
            if alternating == "location":
                base[1::2] = np.roll(base[1::2], 2, axis=1)
            out = base.copy()
            out[::2, 48:55] += 11
            if alternating == "flank":
                out[1::2, 41:48] -= 11
            else:
                out[1::2, 50:57] += -11 if alternating == "polarity" else 11
            self.assertEqual(score(out, base=base)["engine_only"], 0)

    def test_edited_contrast_loss_reports_insufficient_support(self):
        out = step()
        out[:, 48:55] += 11
        stats = score(out, lr=step() / 5)
        self.assertEqual(stats, dict(eligible_flanks=18, comparable_flanks=0,
                                     lr_new=0, engine_new=0, engine_only=0))

    def test_engine_neighbors_must_agree_too(self):
        base = step()
        out = base.copy()
        out[:, 48:55] += 11
        for image in (base, out):
            image[1::2] = np.roll(image[1::2], 2, axis=1)
        self.assertEqual(score(out, base=base, ref=step())["eligible_flanks"], 0)

    def test_diagonal_and_engine_recentering(self):
        base = step()
        out = base.copy()
        out[:, 48:54] += 10
        ref = step()
        for i in range(len(base)):
            base[i] = np.roll(base[i], i//2)
            out[i] = np.roll(out[i], i//2)
            ref[i] = np.roll(ref[i], i//2 - 2)
        self.assertEqual(score(out, base=base, ref=ref)["engine_only"], 9)
        self.assertEqual(score(out, base=base, ref=np.roll(ref, -1, axis=1))["engine_only"], 0)

    def test_strips_match_whole_frame_across_boundaries(self):
        class Frame:
            alignment = dict(model="shift", dx=0, dy=0)

            def __init__(self, gray):
                self.size = gray.shape[::-1]
                self.rgb = np.repeat(gray[..., None], 3, axis=2)

            def strip(self, x, y, w, h):
                return self.rgb[y:y+h, x:x+w]

        a = step(96)
        b = a.copy()
        b[47:50, 48:54] += 10
        for x, y in ((a, b), (a.T, b.T)):
            frames = Frame(x), Frame(x), Frame(x), Frame(y)
            whole = compare(*frames)
            self.assertEqual(whole["engine_only"], 1)
            for height in (16, 47, 49):
                self.assertEqual(compare(*frames, strip_height=height), whole)
        flat = Frame(np.full_like(a, 80.))
        result = compare(flat, flat, flat, flat)
        self.assertEqual(result["comparable_flanks"], 0)
        self.assertIsNone(result["engine_only"])
        frames[1].alignment = dict(model="shift", dx=14, dy=0)
        with self.assertRaisesRegex(Unsupported, "90%"):
            compare(*frames)


class Pipeline(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.engine = self.root / "trial"
        (self.root / "manifest.csv").write_text(
            "id,camera,iso,split,scene,nr\n"
            "SR001,chart,100,train,chart,yes\n"
            "SR002,other,800,holdout,chart,no\n", encoding="utf-8")
        base = chart()
        out = base.copy()
        out[:, 320:327] += 10
        for folder in (self.root / "Exports", self.engine):
            for case in ("default", "shadows+100"):
                (folder / case).mkdir(parents=True)
                img = out if folder == self.engine and case == "shadows+100" else base
                Image.fromarray(img).save(folder / case / "SR001.png")
                # Files from the other split must never be opened.
                (folder / case / "SR002.png").touch()

    def test_strict_registration_rejects_moved_or_missing_edits(self):
        with self.assertRaisesRegex(ValueError, "split"):
            list(measure(self.root, self.engine, ids=["SR002"]))
        with self.assertRaisesRegex(ValueError, "differ"):
            list(measure(self.root, self.root / "Exports"))
        path = self.engine / "shadows+100/SR001.png"
        Image.fromarray(np.roll(chart(), 8, axis=0)).save(path)
        row, = measure(self.root, self.engine)
        self.assertEqual(row["status"], "rejected")
        self.assertNotIn("engine_only", row)
        path.unlink()
        row, = measure(self.root, self.engine)
        self.assertEqual(row["status"], "rejected")
        self.assertIn("missing", row["reason"])

    def test_explicit_other_split_and_missing_pair_exit(self):
        for folder in (self.root / "Exports", self.engine):
            for case in ("default", "shadows+100"):
                Image.fromarray(chart()).save(folder / case / "SR002.png")
        row, = measure(self.root, self.engine, split="holdout")
        self.assertEqual((row["id"], row["status"]), ("SR002", "ok"))
        self.assertGreater(row["comparable_flanks"], 0)
        self.assertEqual(row["engine_only"], 0)
        (self.engine / "default/SR002.png").unlink()
        argv = ["scorer", str(self.root), "--engine", str(self.engine), "--split", "holdout"]
        with patch("sys.argv", argv), redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
            self.assertEqual(main(), 1)

    def test_command_writes_private_report_once(self):
        path = self.root / "result.csv"
        argv = ["scorer", str(self.root), "--engine", str(self.engine), "--csv", str(path)]
        with patch("sys.argv", argv), redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
            self.assertEqual(main(), 0)
            with path.open(encoding="utf-8", newline="") as stream:
                row, = csv.DictReader(stream)
            self.assertEqual((row["id"], row["case"], row["status"]), ("SR001", "shadows+100", "ok"))
            self.assertEqual(int(row["engine_only"]), 478)
            self.assertEqual(int(row["max_growth_px"]), 7)
            self.assertEqual(int(row["x"]), 320)
            with self.assertRaises(SystemExit):
                main()


if __name__ == "__main__":
    unittest.main()
