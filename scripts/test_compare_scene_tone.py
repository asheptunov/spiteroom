import io
from pathlib import Path
import tempfile
import unittest

from PIL import Image

from compare_scene_tone import TONE, measure


class ResponseTest(unittest.TestCase):
    def test_baseline_difference_cancels(self):
        with tempfile.TemporaryDirectory() as tmp:
            frames = io.BytesIO()
            refs = {}
            for case in TONE:
                edited = int(case != "default")
                frames.write(f"{case} 12 8\n".encode("ascii"))
                for x in (60 + 10 * edited, 60 + 15 * edited):
                    frames.write(bytes([x, x, x, 255]) * 96)
                refs[case] = Path(tmp) / (case + ".jpg")
                y = 100 + 15 * edited
                Image.new("RGB", (24, 16), (y, y, y)).save(refs[case], quality=100)
            frames.seek(0)
            scores = measure(frames, refs)
            self.assertEqual(set(scores), set(TONE) - {"default"})
            for old, candidate in scores.values():
                self.assertAlmostEqual(old, 5., places=3)
                self.assertAlmostEqual(candidate, 0., places=3)

    def test_refuse_misordered_stream(self):
        with self.assertRaisesRegex(ValueError, "sequence"):
            measure(io.BytesIO(b"recovery 12 8\n"), {"recovery": None})


if __name__ == "__main__":
    unittest.main()
