import tempfile
import unittest
from pathlib import Path

from PIL import Image

from lightroom_corpus import CASES, check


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


if __name__ == "__main__":
    unittest.main()
