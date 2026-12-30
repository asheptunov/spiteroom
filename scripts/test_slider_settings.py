"""Check the shared Camera Raw and V2 slider probe settings."""
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).parent))
from lightroom_cases import CASES as PHOTO_CASES, GRADING  # noqa: E402
from slider_settings import CASES, baseline, configure, supported  # noqa: E402


def edit_for(name):
    edit = {"process_version": "v2", "white_balance": {"mode": "as_shot"}, "sharpen": {},
            "color_grade": {area: {} for area in GRADING}, "masks": []}
    configure(edit, name)
    return edit


class SliderSettings(unittest.TestCase):
    def test_manual_sliders_have_sweeps(self):
        values = {}

        def collect(edit, prefix=""):
            for key, value in edit.items():
                if isinstance(value, dict):
                    collect(value, prefix + key + ".")
                elif isinstance(value, float):
                    values.setdefault(prefix + key, set()).add(value)

        for name in CASES:
            if supported(name):
                self.assertTrue(supported(baseline(name)), name)
                if name != "default":
                    self.assertNotEqual(baseline(name), name)
                collect(edit_for(name))
        expected = set("exposure contrast highlights shadows whites blacks dehaze vibrance saturation "
                       "white_balance.temperature white_balance.tint color_grade.blending color_grade.balance "
                       "sharpen.amount sharpen.radius sharpen.detail sharpen.masking color_nr color_detail "
                       "color_smoothness luma_nr luma_detail luma_contrast".split())
        expected.update(f"color_grade.{area}.{field}" for area in GRADING for field in ("hue", "sat", "luma"))
        self.assertEqual(expected, set(values))
        for field, sweep in values.items():
            self.assertGreaterEqual(len(sweep), 2, field)

    def test_white_balance_pins_the_other_axis_only_on_charts(self):
        self.assertEqual(edit_for("temp-4500")["white_balance"], dict(mode="custom", temperature=4500, tint=0))
        self.assertEqual(edit_for("tint+40")["white_balance"], dict(mode="custom", temperature=6504, tint=40))
        self.assertEqual(baseline("tint+40"), "wb-neutral")
        self.assertNotIn("Temperature", PHOTO_CASES["tint+40"].settings)

    def test_controls_hold_companion_sliders_fixed(self):
        for name, key in (("grade-balance-50", "SplitToningBalance"), ("grade-blending100", "ColorGradeBlending"),
                          ("grade-shadows-hue210", "SplitToningShadowHue"), ("sharpen-radius-0.5", "SharpenRadius"),
                          ("nr-50-detail-0", "LuminanceNoiseReductionDetail"), ("nr-25", "LuminanceSmoothing")):
            settings = CASES[name].settings
            control = CASES[baseline(name)].settings
            self.assertEqual({k for k in settings.keys() | control.keys() if settings.get(k) != control.get(k)},
                             {key}, name)
        self.assertEqual(edit_for("combo-exposure+1-highlights-80")["highlights"], -80)
        self.assertEqual(edit_for("grade-global-hue210")["color_grade"]["global"], {"hue": 210, "sat": 60})

    def test_mask_units_and_v2_noise(self):
        linear = edit_for("mask-linear-dehaze-50")["masks"][0]
        self.assertEqual(linear["adjustments"], {"dehaze": -50})
        self.assertFalse(linear["invert"])
        exposure = edit_for("mask-background-exposure+50")["masks"][0]
        self.assertTrue(exposure["invert"])
        self.assertEqual(exposure["adjustments"], {"exposure": 2})
        noise = edit_for("mask-background-noise+50")["masks"][0]
        self.assertEqual(noise["adjustments"], {"noise": 50, "blend_noise": True})

    def test_no_silent_fallback_to_default(self):
        for name in ("mask-background-noise-50", "mask-background-sharpness-50", "curve-point-s",
                     "mixer-red-hue+100", "clarity+50", "texture-50", "lens-ca", "grain-50"):
            self.assertFalse(supported(name))
            with self.assertRaises(ValueError):
                edit_for(name)
        with self.assertRaises(ValueError):
            configure({"process_version": "v1"}, "dehaze-50")


if __name__ == "__main__":
    unittest.main()
