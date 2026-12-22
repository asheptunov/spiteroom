import tempfile
import unittest
from unittest.mock import patch
from pathlib import Path

from PIL import Image

from lightroom_corpus import CASES, EXTRA, SLIDERS, check, jpeg_size, main, verify_settings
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

    @staticmethod
    def settings_packets():
        packet = b'''<x xmlns:c="http://ns.adobe.com/camera-raw-settings/1.0/">
          <d c:RawFileName="SR001.RAF" c:WhiteBalance="As Shot" c:HasCrop="False"
             c:Highlights2012="0" c:Shadows2012="+50" c:Exposure2012="0.00"
             c:Whites2012="0" c:Blacks2012="0" c:Contrast2012="0"
             c:Sharpness="40" c:LuminanceSmoothing="0" c:ColorNoiseReduction="25"
             c:ColorNoiseReductionDetail="50" c:ColorNoiseReductionSmoothness="50">
            <c:Look><d c:Name="Adobe Color"/></c:Look>
          </d></x>'''
        baseline = packet.replace(b'"+50"', b'"0"').replace(
            b'<d c:RawFileName', b'<d c:Dehaze="0" c:Vibrance="0" c:Saturation="0" '
            b'c:Texture="0" c:Clarity2012="0" c:CameraProfile="Adobe Standard v2" c:RawFileName')
        return packet, baseline

    def test_lightroom_settings(self):
        packet, baseline = self.settings_packets()
        verify_settings(packet, "SR001", "shadows+50")
        verify_settings(baseline, "SR001", "default")
        with self.assertRaisesRegex(ValueError, "Adobe Standard"):
            verify_settings(baseline, "SR001", "adobe-standard")
        plain = baseline.replace(b'<c:Look><d c:Name="Adobe Color"/></c:Look>', b'')
        verify_settings(plain, "SR001", "adobe-standard")
        verify_settings(plain.replace(b"Standard v2", b"Standard"), "SR001", "adobe-standard")
        with self.assertRaisesRegex(ValueError, "Adobe Standard"):
            verify_settings(plain.replace(b"Standard v2", b"Neutral"), "SR001", "adobe-standard")
        with self.assertRaisesRegex(ValueError, "Adobe Color"):
            verify_settings(plain, "SR001", "default")
        for slider in ("Dehaze", "Vibrance", "Saturation"):
            for sign in ("+", "-"):
                edited = baseline.replace(f'{slider}="0"'.encode(), f'{slider}="{sign}50"'.encode())
                case = slider.lower() + sign + "50"
                self.assertIn(case, SLIDERS)
                verify_settings(edited, "SR001", case)
                with self.assertRaisesRegex(ValueError, slider):
                    verify_settings(baseline, "SR001", case)
                with self.assertRaisesRegex(ValueError, slider):
                    verify_settings(edited, "SR001", "default")
                opposite = "-" if sign == "+" else "+"
                with self.assertRaisesRegex(ValueError, slider):
                    verify_settings(edited, "SR001", slider.lower() + opposite + "50")
        for amount in (-100, 100):
            case = f"vibrance{amount:+d}"
            edited = baseline.replace(b'Vibrance="0"', f'Vibrance="{amount:+d}"'.encode())
            verify_settings(edited, "SR001", case)
            for wrong in (-amount, amount // 2):
                other = baseline.replace(b'Vibrance="0"', f'Vibrance="{wrong:+d}"'.encode())
                with self.assertRaisesRegex(ValueError, "Vibrance"):
                    verify_settings(other, "SR001", case)
            self.assertNotIn(f"saturation{amount:+d}", SLIDERS)
        mixed = baseline.replace(b'Saturation="0"', b'Saturation="+50"').replace(
            b'Vibrance="0"', b'Vibrance="-50"')
        with self.assertRaisesRegex(ValueError, "Vibrance"):
            verify_settings(mixed, "SR001", "saturation+50")
        with self.assertRaisesRegex(ValueError, "Saturation"):
            verify_settings(mixed, "SR001", "vibrance-50")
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

    def test_profile_identity_across_reference_batches(self):
        _, baseline = self.settings_packets()
        baseline = baseline.replace(b'<d c:Dehaze', b'<d c:CameraProfileDigest="ABC123" c:Dehaze')
        plain = baseline.replace(b'<c:Look><d c:Name="Adobe Color"/></c:Look>', b'')
        exports = self.root / "Exports"
        (exports / "adobe-standard").mkdir()
        (exports / "vibrance+50").mkdir()

        def save(case, packet):
            Image.new("RGB", (24, 16)).save(exports / case / "SR001.JPG", xmp=packet)

        def errors(*cases):
            return check(self.root, cases, settings=True, ids=["SR001"])

        save("default", baseline)
        save("adobe-standard", plain.replace(b"ABC123", b"abc123"))
        self.assertEqual(jpeg_size(exports / "default/SR001.JPG", "default"), (24, 16))
        self.assertEqual(errors("default", "adobe-standard"), [])
        save("adobe-standard", plain.replace(b"Standard v2", b"Standard"))
        self.assertEqual(errors("adobe-standard", "default"),
                         ["adobe-standard/SR001: CameraProfile differs from default"])
        self.assertEqual(check(self.root, ["default", "adobe-standard"], ids=["SR001"]), [])
        save("adobe-standard", plain.replace(b"ABC123", b"ABC124"))
        self.assertEqual(errors("default", "adobe-standard"),
                         ["adobe-standard/SR001: CameraProfileDigest differs from default"])
        save("adobe-standard", plain.replace(b' c:CameraProfileDigest="ABC123"', b''))
        self.assertEqual(errors("default", "adobe-standard"), [])
        slider = baseline.replace(b'Vibrance="0"', b'Vibrance="+50"')
        save("vibrance+50", slider.replace(b"Standard v2", b"Standard"))
        self.assertEqual(errors("default", "vibrance+50"),
                         ["vibrance+50/SR001: CameraProfile differs from default"])
        save("default", baseline.replace(b' c:CameraProfile="Adobe Standard v2"', b''))
        self.assertEqual(errors("default", "vibrance+50"), [])
        (exports / "default/SR001.JPG").unlink()
        self.assertEqual(errors("vibrance+50"), [])

    def test_vibrance_endpoints_are_optional(self):
        argv = ["lightroom_corpus.py", str(self.root), "--id", "SR001"]
        for case in ("vibrance-100", "vibrance+100"):
            folder = self.root / "Exports" / case
            folder.mkdir()
            Image.new("RGB", (24, 16)).save(folder / "SR001.jpg")
            argv.extend(["--case", case])
        with patch("sys.argv", argv):
            self.assertEqual(main(), 0)
        self.assertFalse(set(CASES + EXTRA) & {"vibrance-100", "vibrance+100"})

    def test_small_profile_batch_paired_with_complete_defaults(self):
        folder = self.root / "Exports/adobe-standard"
        folder.mkdir()
        cases = ["default", "adobe-standard"]
        self.assertEqual(check(self.root, cases, ids=["SR001"]), ["adobe-standard: missing SR001"])
        Image.new("RGB", (24, 16)).save(folder / "SR001.jpg")
        self.assertEqual(check(self.root, cases, ids=["SR001"]), [])
        self.assertEqual(check(self.root, cases), ["adobe-standard: missing SR002"])
        with self.assertRaisesRegex(ValueError, "unknown manifest"):
            check(self.root, cases, ids=["SR999"])
        Image.new("RGB", (23, 16)).save(folder / "SR001.jpg")
        self.assertIn("dimensions", check(self.root, cases, ids=["SR001"])[0])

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
