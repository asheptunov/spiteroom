"""End-to-end checks on synthetic files. No Photoshop or private catalog needed."""
import csv
from io import StringIO
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from xml.etree import ElementTree

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).parent))
import slider_adobe as acr  # noqa: E402
import slider_probes as probes  # noqa: E402
from slider_charts import CHARTS, write_dng  # noqa: E402


class ProbeChecks(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def test_silent_fallback_to_default(self):
        image = CHARTS["sky"]()
        with self.assertRaisesRegex(ValueError, "unchanged"):
            probes.check_response("sky", self.root, "dehaze-100", image, image)
        probes.check_response("sky", self.root, "nr-0", image, image)

    def test_controls_and_selection(self):
        self.assertEqual(probes.with_controls(["nr-50-detail-0", "nr-50-contrast-100"]),
                         ["nr-50", "nr-50-detail-0", "nr-50-contrast-100"])
        paired = set(probes.cases(".*"))
        adobe = set(probes.cases(".*", "adobe"))
        ours = set(probes.cases(".*", "render"))
        self.assertEqual(adobe & ours, paired)
        self.assertEqual(adobe | ours, set(probes.CASES) - {"default"})
        self.assertIn("mask-background-vibrance+50", ours - adobe)
        self.assertIn("texture+50", adobe - ours)
        for group in (adobe, ours):
            self.assertLessEqual(set(probes.with_controls(sorted(group))), group | {"default"})
        with self.assertRaises(ValueError):
            probes.cases("not-a-case")

    def test_local_grade_has_matching_control(self):
        name = "mask-background-grade-blending100"
        self.assertEqual(probes.baseline(name), "mask-background-grade-split")
        edit = dict(process_version="v2", color_grade={"shadows": {}, "highlights": {}})
        probes.configure(edit, name)
        grade = edit["masks"][0]["adjustments"]["color_grade"]
        self.assertEqual(grade["blending"], 100)
        self.assertEqual(grade["shadows"]["hue"], 210)
        self.assertEqual(edit["color_grade"]["shadows"], {})

    def test_adobe_packets_and_lossless_batch(self):
        source = self.root / "sky.dng"
        write_dng(source, CHARTS["sky"]())
        original = source.read_bytes()
        names = ["default", "dehaze-100", "dehaze+100", "mask-linear-shadows+50", "curve-point-blue-up"]
        for name in probes.cases(".*", "adobe"):
            ElementTree.fromstring(acr.sidecar(acr.DEFAULTS, acr.CURVES, probes.CASES[name]))

        def inspect(script, application):
            self.assertIn("PNGSaveOptions", script.read_text(encoding="utf8"))
            for name in names:
                data = (script.parent / f"{name}.dng").read_bytes()
                self.assertIn(b"<x:xmpmeta", data[len(original):])
                if name.startswith("dehaze"):
                    self.assertIn(f'crs:Dehaze="{name[6:]}"'.encode(), data[len(original):])
                (self.root / f"{name}.png").touch()
            return ["fake-photoshop"]

        with patch.object(acr, "photoshop_command", inspect), patch.object(acr.subprocess, "run"):
            acr.adobe(source, self.root, names, None)
        self.assertEqual(source.read_bytes(), original)

    def test_score_uses_each_engines_control_and_rejects_misalignment(self):
        ours, ref = self.root / "ours", self.root / "refs"
        for root, value, mode in ((ours, 32, "RGBA"), (ref, 64, "RGB")):
            (root / "sky").mkdir(parents=True)
            for case in ("wb-neutral", "temp-4500"):
                Image.new(mode, (960, 640), (value,)*3).save(root / "sky" / f"{case}.png")
        stream = StringIO()
        probes.score(ours, ref, ["sky"], ["temp-4500"], stream)
        rows = list(csv.DictReader(StringIO(stream.getvalue())))
        self.assertTrue(rows)
        self.assertTrue(all(float(r["response_error"]) == 0 for r in rows))
        for array in (np.zeros((640, 960, 4), np.uint8), np.full((320, 480, 4), 255, np.uint8)):
            Image.fromarray(array).save(ref / "sky/temp-4500.png")
            with self.assertRaises(ValueError):
                probes.score(ours, ref, ["sky"], ["temp-4500"], StringIO())


if __name__ == "__main__":
    unittest.main()
