import tempfile
import unittest
from unittest.mock import patch
from pathlib import Path

from PIL import Image

from lightroom_corpus import CASES, EXTRA, check, verify_settings
from score_lightroom_tone import EDITS, score


class CorpusTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.manifest = self.root / "manifest.csv"
        self.manifest.write_text(
            "id,camera,iso,split,scene,nr\n"
            "SR001,A,800,train,feathers,yes\nSR002,B,100,holdout,sky,no\n",
            encoding="utf-8-sig",
        )
        (self.root / "RAW").mkdir()
        for name in ("SR001.ARW", "SR002.raf"):
            (self.root / "RAW" / name).write_bytes(b"inventory only")
        for case in CASES:
            folder = self.root / "Exports" / case
            folder.mkdir(parents=True)
            Image.new("RGB", (24, 16)).save(folder / "SR001.JPG")
            if not case.startswith("nr-"):
                Image.new("RGB", (16, 24)).save(folder / "SR002.jpeg")

    def test_full_and_partial(self):
        self.assertEqual(check(self.root, CASES), [])
        (self.root / "Exports/nr-50/SR001.JPG").unlink()
        self.assertEqual(check(self.root, ("default",)), [])
        self.assertEqual(check(self.root, CASES), ["nr-50: missing SR001"])

    def test_bad_exports(self):
        folder = self.root / "Exports/nr-0"
        Image.new("RGB", (16, 24)).save(folder / "SR001.JPG")
        Image.new("RGB", (16, 24)).save(folder / "SR002.jpg")
        (self.root / "Exports/nr-25/SR001.JPG").write_bytes(b"invalid")
        errors = check(self.root, CASES)
        self.assertEqual(len(errors), 3)
        for fragment in ("dimensions", "unexpected", "nr-25/SR001"):
            self.assertTrue(any(fragment in error for error in errors))

    def test_optional_cases(self):
        self.assertEqual(len(check(self.root, EXTRA)), 3)
        for case in EXTRA:
            folder = self.root / "Exports" / case
            folder.mkdir()
            Image.new("RGB", (24, 16)).save(folder / "SR001.jpg")
            if not case.startswith("nr-"):
                Image.new("RGB", (16, 24)).save(folder / "SR002.jpg")
        self.assertEqual(check(self.root, CASES + EXTRA), [])
        self.assertEqual(EDITS["highlights-50"], ("highlights=-50",))
        self.assertEqual(EDITS["shadows+50"], ("shadows=50",))
        self.assertIn("missing Lightroom XMP", check(self.root, ["nr-0"], settings=True)[0])

    def test_lightroom_settings(self):
        packet = b'''<x xmlns:c="http://ns.adobe.com/camera-raw-settings/1.0/">
          <d c:RawFileName="SR001.RAF" c:WhiteBalance="As Shot" c:HasCrop="False"
             c:Highlights2012="0" c:Shadows2012="+50" c:Exposure2012="0.00"
             c:Whites2012="0" c:Blacks2012="0" c:Contrast2012="0"
             c:Sharpness="40" c:LuminanceSmoothing="0" c:ColorNoiseReduction="25"
             c:ColorNoiseReductionDetail="50" c:ColorNoiseReductionSmoothness="50">
            <c:Look><d c:Name="Adobe Color"/></c:Look>
          </d></x>'''
        verify_settings(packet, "SR001", "shadows+50")
        with self.assertRaisesRegex(ValueError, "source ID"):
            verify_settings(packet, "SR002", "shadows+50")
        with self.assertRaisesRegex(ValueError, "Shadows2012"):
            verify_settings(packet, "SR001", "default")
        nr = packet.replace(b'"+50"', b'"0"').replace(b'"40"', b'"0"')
        verify_settings(nr, "SR001", "nr-0")
        with self.assertRaisesRegex(ValueError, "ColorNoiseReduction"):
            verify_settings(nr, "SR001", "nr-color-0")
        verify_settings(nr.replace(b'"25"', b'"0"'), "SR001", "nr-color-0")
        with self.assertRaisesRegex(ValueError, "LuminanceNoiseReductionDetail"):
            verify_settings(nr.replace(b'Smoothing="0"', b'Smoothing="25"'), "SR001", "nr-25")

    def test_bad_inputs(self):
        (self.root / "RAW/SR002.dng").write_bytes(b"duplicate")
        (self.root / "RAW/SR001.ARW").write_bytes(b"")
        errors = check(self.root, [])
        self.assertTrue(any("duplicate" in error for error in errors))
        self.assertTrue(any("empty" in error for error in errors))

    def test_bad_manifest(self):
        original = self.manifest.read_text(encoding="utf-8-sig")
        for old, new in [("SR002", "SR001"), ("SR002", "../x"),
                         ("holdout", "train"), ("800", "-1"), ("yes", "1")]:
            with self.subTest(new=new):
                self.manifest.write_text(original.replace(old, new), encoding="utf-8")
                with self.assertRaises(ValueError):
                    check(self.root, [])

    @patch("score_lightroom_tone.subprocess.run")
    def test_recovery_settings_and_metric_validation(self, run):
        run.return_value.returncode = 0
        run.return_value.stdout = (
            "Loading reference ...\nParity (24x16 render vs 24x16 reference):\n"
            "  ΔE  mean / p95 / max : 1.10 / 2.00 / 5.00\n"
            "  tone  (ΔL* RMS) : 0.80\n  color (Δa*b* RMS) : 1.00\n"
        )
        score(self.root, ["recovery"], "local cli")
        self.assertEqual(run.call_count, 2)
        self.assertEqual(run.call_args.args[0][-4:],
                         ["--set", "highlights=-100", "--set", "shadows=100"])
        run.return_value.stdout = "missing measurements"
        with self.assertRaisesRegex(ValueError, "missing parity metric"):
            score(self.root, ["default"], "local cli")


if __name__ == "__main__":
    unittest.main()
