"""Synthetic controls for locating marked screenshots, no photo fixtures."""
from contextlib import redirect_stderr, redirect_stdout
import io
from pathlib import Path
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import numpy as np
from PIL import Image, ImageDraw
from scipy import ndimage as nd

from locate_screenshot import COARSE, add_checks, at_zoom, color, gray, locate, main, marks, to_photo

TRACKER = '''# private notes stay as they are
[LR-01]
raised = ["R1"]
checks = [
  {photo="P1", case="default", name="old", crop=[20, 20, 60, 60], measure="speck-max", target=[0, 6]},
]

[LR-02]
raised = ["R2"]
'''


def scene():
    noise = np.random.default_rng(7).normal(size=(700, 900, 3))
    texture = sum(nd.gaussian_filter(noise, (s, s, 0)) * s * 28 for s in (2, 6))
    return np.clip(125 + texture, 60, 185).astype(np.uint8)


def shot(photo, box, zoom, circle, ink=(255, 0, 255)):
    x0, y0, x1, y1 = box
    image = Image.fromarray(photo[y0:y1, x0:x1])
    image = image.resize((round((x1 - x0) * zoom), round((y1 - y0) * zoom)), Image.Resampling.NEAREST)
    if circle:
        ImageDraw.Draw(image).ellipse([round(v) for v in circle], outline=ink, width=5)
    return image


class LocateTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        (self.root / "Exports/default").mkdir(parents=True)
        self.photo = scene()
        Image.fromarray(self.photo).save(self.root / "Exports/default/P1.jpg", quality=98)
        (self.root / "lr-tracker.toml").write_text(TRACKER, encoding="utf-8")

    def run_main(self, image, *extra):
        image.save(self.root / "shot.png")
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            code = main([str(self.root), str(self.root / "shot.png"), "--photo", "P1", "--case", "default", *extra])
        return code, out.getvalue(), err.getvalue()

    def test_circle_is_saved_at_its_place_in_the_photo(self):
        # The zoom is deliberately not one of the listed steps.
        zoom = 2.1
        picture = shot(self.photo, (300, 200, 540, 380), zoom, (100 * zoom, 60 * zoom, 160 * zoom, 110 * zoom))
        code, _, _ = self.run_main(picture, "--ask", "LR-02", "--measure", "speck-max", "--name", "mark")
        self.assertEqual(code, 0)
        check = tomllib.loads((self.root / "lr-tracker.toml").read_text(encoding="utf-8"))["LR-02"]["checks"][0]
        for got, want in zip(check["crop"], (400, 260, 460, 310)):
            self.assertAlmostEqual(got, want, delta=5)
        self.assertEqual(check["target"], [0, 6])

    def test_lucky_match_at_high_zoom_does_not_hide_the_real_place(self):
        plane = gray(self.photo)
        found = gray(np.asarray(shot(self.photo, (300, 200, 540, 380), 1.5, None)))

        def fake(image, picture, zoom, step):
            if step == COARSE:
                return (.7, 1.5, 300, 200) if zoom == 1.5 else (.99, zoom, 0, 0) if zoom > 2.5 else (.1, zoom, 0, 0)
            return at_zoom(image, picture, zoom, step)

        with patch("locate_screenshot.at_zoom", fake):
            score, zoom, x, y = locate(plane, found)
        self.assertGreater(score, .9)
        self.assertAlmostEqual(zoom, 1.5, delta=.01)
        self.assertAlmostEqual(x, 300, delta=1)
        self.assertAlmostEqual(y, 200, delta=1)

    def test_window_frame_and_scroll_bar_are_ignored(self):
        picture = np.asarray(shot(self.photo, (300, 200, 540, 380), 3, None)).copy()
        picture[:14] = picture[:, :14] = 0
        picture[-20:] = picture[:, -20:] = 255
        score, zoom, x, y = locate(gray(self.photo), gray(picture))
        self.assertGreater(score, .9)
        self.assertAlmostEqual(zoom, 3, delta=.05)
        self.assertAlmostEqual(x, 300, delta=2)
        self.assertAlmostEqual(y, 200, delta=2)

    def test_wrong_photo_is_refused_and_nothing_is_written(self):
        other = np.random.default_rng(1).integers(0, 255, (200, 260, 3)).astype(np.uint8)
        code, _, err = self.run_main(Image.fromarray(other), "--ask", "LR-02", "--measure", "speck-max", "--name", "x")
        self.assertEqual(code, 1)
        self.assertIn("No reliable match", err)
        self.assertEqual((self.root / "lr-tracker.toml").read_text(encoding="utf-8"), TRACKER)

    def test_only_closed_shapes_in_the_marker_colors_count(self):
        image = Image.new("RGB", (300, 200), (90, 90, 90))
        draw = ImageDraw.Draw(image)
        draw.ellipse((20, 20, 80, 80), outline=(255, 0, 255), width=4)
        draw.rectangle((120, 30, 190, 90), outline=(0, 255, 255), width=4)
        draw.ellipse((210, 20, 280, 80), outline=(255, 0, 0), width=4)
        draw.rectangle((20, 120, 80, 180), fill=(255, 0, 255))
        draw.line((120, 150, 200, 150), fill=(255, 0, 255), width=4)
        boxes, ink = marks(np.asarray(image))
        self.assertEqual(len(boxes), 2)
        self.assertTrue(ink[50, 21])
        self.assertFalse(ink[150, 50])

    def test_another_ink_color_can_be_chosen(self):
        image = Image.new("RGB", (200, 120), (90, 90, 90))
        ImageDraw.Draw(image).ellipse((20, 20, 80, 80), outline=(253, 85, 0), width=4)
        picture = np.asarray(image)
        self.assertEqual(marks(picture)[0], [])
        self.assertEqual(len(marks(picture, (color("#fd5500"),))[0]), 1)

    def test_small_circle_grows_and_stays_inside_the_photo(self):
        x0, y0, x1, y1 = to_photo((0, 40, 8, 48), 2, 0, 100, (900, 700))
        self.assertGreaterEqual(x0, 16)
        self.assertEqual(y1 - y0, 32)

    def test_checks_are_appended_without_touching_other_lines(self):
        line = TRACKER.splitlines()[4].strip().rstrip(",").replace("old", "new")
        changed = add_checks(TRACKER, "LR-01", [line])
        self.assertEqual([c["name"] for c in tomllib.loads(changed)["LR-01"]["checks"]], ["old", "new"])
        self.assertEqual([v for v in changed.splitlines() if '"new"' not in v], TRACKER.splitlines())
        with self.assertRaises(ValueError):
            add_checks(TRACKER, "LR-99", [line])


if __name__ == "__main__":
    unittest.main()
