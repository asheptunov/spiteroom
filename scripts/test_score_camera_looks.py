"""Synthetic sRGB references and camera-look variants. No corpus is needed."""
import csv
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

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

    def cli(self, *args):
        command = [sys.executable, "-B", Path(__file__).with_name("score_camera_looks.py"),
                   self.root, "--engine", self.engines[0], "--engine", self.engines[1], *args]
        return subprocess.run(command, capture_output=True, text=True)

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

    def test_lens_retry_is_opt_in_and_only_passes_selected_original_to_engines(self):
        from tone_registration import register, stage
        self.save(self.engines[1], self.ref)
        raw = self.root / "RAW"
        raw.mkdir()
        selected = raw / "sr001.dNg"
        selected.write_bytes(b"invalid")
        (raw / "SR002.DNG").write_bytes(b"holdout")
        with patch("score_camera_looks.stage", wraps=stage) as opened:
            baseline = self.rows()
            self.assertTrue(all(call.kwargs.get("dng") is None for call in opened.call_args_list))
            opened.reset_mock()
            rows = list(measure(self.root, self.engines, dng_geometry=True))
            self.assertEqual([call.kwargs["dng"] for call in opened.call_args_list],
                             [None, selected, selected])
        self.assertEqual(rows, baseline)
        with patch("tone_registration.register", wraps=register) as registered:
            shared = list(measure(self.root, self.engines, shared_geometry=True, dng_geometry=True))
            calls = registered.call_args_list
            self.assertEqual([call.kwargs.get("dng") for call in calls], [selected, selected, None])
            self.assertTrue(calls[-1].kwargs["same_source"])
        self.assertTrue(all(r["status"] == "ok" for r in shared))
        result = self.cli("--dng-geometry")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_bad_lens_metadata_does_not_admit_a_bad_camera_look(self):
        self.save(self.engines[1], self.ref[:, ::-1])
        raw = self.root / "RAW"
        raw.mkdir()
        (raw / "SR001.DNG").write_bytes(b"invalid")
        for shared in (False, True):
            rows = list(measure(self.root, self.engines, dng_geometry=True, shared_geometry=shared))
            self.assertEqual(len(rows), 2)
            self.assertTrue(all(r["status"] == "rejected" and "geometry control" not in r["reason"]
                                for r in rows))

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

    def test_shared_geometry_samples_one_native_map_despite_color_dependent_registration(self):
        # Both looks have the same one-pixel green fringe. A gain change
        # alone moves the best Lightroom landmark match by a pixel.
        rng = np.random.default_rng(294)
        gray = rng.integers(32, 240, (80, 112), dtype=np.uint8).repeat(6, 0).repeat(6, 1)
        reference = np.stack([gray] * 3, axis=2)
        self.save(self.reference, reference)
        for folder, gain in zip(self.engines, (.62, .78)):
            green = (np.roll(gray, 1, axis=1) * gain).astype(np.uint8)
            variant = np.stack((gray, green, gray), axis=2)
            self.save(folder, variant)

        independent = [r for r in self.rows() if r["group"] == "all"]
        self.assertEqual([r["dx"] for r in independent], [0, 1])
        self.assertNotIn("geometry_control", independent[0])
        self.assertNotIn("independent_dx", independent[0])
        out = self.root / "shared.csv"
        result = self.cli("--shared-geometry", "--csv", out)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Geometry control baseline", result.stdout)
        with out.open(encoding="utf-8", newline="") as stream:
            shared = [r for r in csv.DictReader(stream) if r["group"] == "all"]
        self.assertEqual([r["independent_dx"] for r in shared], ["0", "1"])
        self.assertTrue(all(r["geometry_control"] == "baseline" and r["dx"] == "0"
                            and r["dy"] == "0" for r in shared))
        self.assertEqual([int(r["pixels"]) for r in shared], [480 * 671] * 2)
        self.assertEqual(float(shared[0]["de76"]), independent[0]["de76"])
        # Score the second look directly at the control coordinates.
        dl, da, db, _ = (a - b for a, b in zip(lab(variant[:, :-1]), lab(reference[:, :-1])))
        expected = np.sqrt(dl * dl + (da * da + db * db)).mean(dtype=np.float64)
        self.assertAlmostEqual(float(shared[1]["de76"]), expected)
        self.assertNotAlmostEqual(independent[1]["de76"], expected)
        reverse = list(measure(self.root, self.engines[::-1], shared_geometry=True))
        self.assertTrue(all(r["geometry_control"] == "new" and r["dx"] == 1 for r in reverse))

    def test_shared_geometry_rejects_changed_engine_framing_and_unsupported_inputs(self):
        for bad, reason in ((np.roll(self.ref, 1, axis=1), "framing changed"),
                            (self.ref[:, 2:], "dimensions changed")):
            self.save(self.engines[1], bad)
            self.assertTrue(all(r["status"] == "ok" for r in self.rows()))
            rows = list(measure(self.root, self.engines, shared_geometry=True, dng_geometry=True))
            self.assertEqual(len(rows), 2)
            self.assertTrue(all(r["status"] == "rejected" and r["geometry_control"] == "baseline"
                                and f"geometry control: {reason}" in r["reason"] for r in rows))
        alpha = np.full(self.ref.shape[:2], 255, dtype=np.uint8)
        alpha[-1, -1] = 0
        self.save(self.engines[1], np.dstack([self.ref, alpha]))
        rows = list(measure(self.root, self.engines, shared_geometry=True))
        self.assertEqual(len(rows), 2)
        self.assertTrue(all("transparent pixels" in r["reason"] for r in rows))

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

    def test_check_de76_detects_a_regression_hidden_by_the_average(self):
        with (self.root / "manifest.csv").open("a", encoding="utf-8") as manifest:
            manifest.write("SR003,A,100,train,chart,no\n")
        self.save(self.engines[1], self.ref + 1)
        self.save(self.reference, self.ref, "SR003")
        self.save(self.engines[0], self.ref + 10, "SR003")
        self.save(self.engines[1], self.ref, "SR003")
        self.assertEqual(self.cli("--shared-geometry").returncode, 0)
        out = self.root / "comparison.csv"
        result = self.cli("--check-de76", "--csv", out)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("Geometry control baseline", result.stdout)
        self.assertIn("SR001 new de76", result.stderr)
        self.assertNotIn("SR003", result.stderr)
        with out.open(encoding="utf-8", newline="") as stream:
            rows = [r for r in csv.DictReader(stream) if r["group"] == "all"]
        self.assertEqual(len(rows), 4)
        self.assertLess(sum(float(r["de76"]) for r in rows if r["engine"] == "new"),
                        sum(float(r["de76"]) for r in rows if r["engine"] == "baseline"))
        self.save(self.engines[1], self.ref)
        result = self.cli("--check-de76")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_check_de76_checks_every_candidate_and_rejects_missing_inputs(self):
        self.save(self.engines[1], self.ref)
        third = self.root / "third"
        (third / "default").mkdir(parents=True)
        result = self.cli("--check-de76", "--engine", third)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("third missing", result.stderr)
        self.save(third, self.ref + 2)
        result = self.cli("--check-de76", "--engine", third)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("SR001 third de76", result.stderr)

    def test_cli_splits_and_missing_files_never_bias_summary(self):
        gray = np.repeat(self.ref[:, :, 1:2], 3, axis=2)
        for folder in (self.reference, *self.engines):
            self.save(folder, gray, "SR002")
        out = self.root / "scores.csv"
        result = self.cli("--csv", out)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("SR001 new missing", result.stderr)
        self.assertIn("train A baseline all 0/0/1 n/a", result.stdout)
        self.assertNotIn("holdout", result.stdout)
        with out.open(encoding="utf-8", newline="") as stream:
            rows = list(csv.DictReader(stream))
        self.assertEqual(len(rows), 2)
        self.assertTrue(all(r["status"] == "rejected" and r["split"] == "train" for r in rows))

        held = self.root / "held.csv"
        result = self.cli("--split", "holdout", "--csv", held)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("train", result.stdout)
        self.assertIn("holdout B new all 1/1/1 0.000", result.stdout)
        self.assertIn("holdout B new saturated 0/1/1 n/a", result.stdout)
        with held.open(encoding="utf-8", newline="") as stream:
            rows = list(csv.DictReader(stream))
        self.assertEqual(len(rows), 2 * len(GROUPS))
        self.assertTrue(all(r["split"] == "holdout" for r in rows))
        self.assertNotIn("scene", rows[0])
        self.assertNotIn("lighting", rows[0])
        self.assertTrue(all(r["de76"] == "" for r in rows if r["status"] != "ok"))

    def test_only_requested_split_is_validated(self):
        self.save(self.engines[1], self.ref)
        # A broken held-out file must not affect the training sample.
        (self.reference / "default" / "SR002.jpg").touch()
        rows = list(measure(self.root, self.engines, group_by=("lighting",)))
        self.assertEqual({r["id"] for r in rows}, {"SR001"})
        self.assertEqual({r["lighting"] for r in rows}, {"unlabeled"})
        with self.assertRaisesRegex(ValueError, "empty file"):
            list(measure(self.root, self.engines, split="holdout"))
        with self.assertRaisesRegex(ValueError, "holdout split"):
            list(measure(self.root, self.engines, ["SR001"], split="holdout"))
        out = self.root / "mixed.csv"
        result = self.cli("--id", "SR001", "--id", "SR002", "--csv", out)
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertIn("train split", result.stderr)
        self.assertFalse(out.exists())
        (self.reference / "default" / "SR999.jpg").touch()
        with self.assertRaisesRegex(ValueError, "unexpected"):
            self.rows()

    def test_explicit_labels_preserve_coverage_and_missing_groups(self):
        (self.root / "manifest.csv").write_text(
            "id,camera,iso,split,scene,nr,lighting\n"
            "SR001,A,100,train,portrait,no, LED \n"
            "SR002,B,100,holdout,chart,no,daylight\n"
            "SR003,A,200,train,portrait,no,LED\n"
            "SR004,A,400,train,portrait,no,tungsten\n"
            "SR005,B,100,train,\"chart, outdoors\",no,\n", encoding="utf-8")
        self.save(self.engines[1], self.ref)
        for folder in (self.reference, *self.engines):
            self.save(folder, self.ref, "SR004")
        out = self.root / "labels.csv"
        result = self.cli("--group-by", "lighting", "--group-by", "scene", "--csv", out)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn('train A new "LED" "portrait" all 1/1/2 0.000', result.stdout)
        self.assertIn('train all baseline "tungsten" "portrait" neutral 1/1/1 0.000',
                      result.stdout)
        self.assertIn('train B new "unlabeled" "chart, outdoors" all 0/0/1 n/a', result.stdout)
        with out.open(encoding="utf-8", newline="") as stream:
            rows = list(csv.DictReader(stream))
        self.assertEqual({(r["id"], r["lighting"], r["scene"]) for r in rows}, {
            ("SR001", "LED", "portrait"), ("SR003", "LED", "portrait"),
            ("SR004", "tungsten", "portrait"), ("SR005", "unlabeled", "chart, outdoors")})
        self.assertTrue(all(r["de76"] == "" for r in rows if r["status"] == "rejected"))


if __name__ == "__main__":
    unittest.main()
