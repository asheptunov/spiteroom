"""Controlled synthetic variants of the photo corpus cases for the V2 and Camera Raw sliders.

Use a fresh V2 develop edit for every case. The optional AI model is outside the
manual sliders. Unsupported Camera Raw cases stay in the table for reference renders.
"""
from copy import deepcopy

from lightroom_cases import CASES as PHOTO_CASES, GRADING, MASKS, Case
from score_lightroom_cases import LOCAL, OPTIONS

# OPTIONS already maps the Adobe keys to rpe command line switches. In the
# catalog, sharpening lives in its own object and other switches use underscores.
FIELDS = {key: value.replace("-", "_").replace("sharpen_", "sharpen.") for key, value in OPTIONS.items()}
FIELDS.update({"SplitToningBalance": "color_grade.balance", "ColorGradeBlending": "color_grade.blending",
               "Temperature": "white_balance.temperature", "Tint": "white_balance.tint"})
for wheel, keys in GRADING.items():
    for key, field in zip(keys, ("hue", "sat", "luma"), strict=True):
        FIELDS[key] = f"color_grade.{wheel}.{field}"

LOCAL_FIELDS = {**LOCAL, "LocalExposure2012": "exposure", "LocalContrast2012": "contrast",
                "LocalWhites2012": "whites", "LocalBlacks2012": "blacks", "LocalHue": "hue",
                "LocalTemperature": "temp", "LocalTint": "tint", "LocalSaturation": "saturation",
                "LocalSharpness": "sharpness", "LocalLuminanceNoise": "noise"}


def _cases():
    cases = deepcopy(PHOTO_CASES)
    # The chart's D65 white point. Pin the other axis so an application
    # cannot substitute a remembered value or recalculate it from As Shot.
    neutral = dict(WhiteBalance="Custom", Temperature=6504, Tint=0)
    for case in cases.values():
        if "WhiteBalance" in case.settings:
            case.settings = {**neutral, **case.settings}
    cases["wb-neutral"] = Case(neutral)
    for name, case in cases.items():
        if name.startswith("nr-"):
            case.settings = {"LuminanceNoiseReductionDetail": 50, "LuminanceNoiseReductionContrast": 0,
                             **case.settings}
    for area, (hue, sat, _) in GRADING.items():
        cases[f"grade-{area}-hue0"] = Case({hue: 0, sat: 60}, "color")
        for value in (25, 100):
            cases[f"grade-{area}-sat{value}"] = Case({hue: 30, sat: value}, "color")
    # Balance and blending do nothing with neutral wheels.
    split = dict(SplitToningShadowHue=210, SplitToningShadowSaturation=60,
                 SplitToningHighlightHue=30, SplitToningHighlightSaturation=60,
                 ColorGradeBlending=50, SplitToningBalance=0)
    cases["grade-split"] = Case(split, "color")
    for name, key, values in (("blending", "ColorGradeBlending", (0, 100)),
                              ("balance", "SplitToningBalance", (-50, 50))):
        for value in values:
            suffix = f"{value:+d}" if name == "balance" else str(value)
            cases[f"grade-{name}{suffix}"] = Case({**split, key: value}, "color")
    for name, key in (("whites", "LocalWhites2012"), ("blacks", "LocalBlacks2012"), ("hue", "LocalHue")):
        for value in (-50, 50):
            cases[f"mask-background-{name}{value:+d}"] = Case({}, "color", "background", {key: value / 100})
    return cases


CASES = _cases()

# Spiteroom also offers the global grading controls and vibrance under a
# mask. Reuse the global controls for these within-engine measurements.
LOCAL_ONLY = {"mask-background-" + key: key for key in CASES if key.startswith(("vibrance", "grade-"))}
CASES.update({name: Case(mask="background") for name in LOCAL_ONLY})


def supported(name):
    """Reject the entire case if any field would be ignored or clamped away."""
    case = CASES[name]
    if case.curve or set(case.settings) - FIELDS.keys() - {"WhiteBalance"} or set(case.local) - LOCAL_FIELDS.keys():
        return False
    return all(case.local.get(k, 0) >= 0 for k in ("LocalSharpness", "LocalLuminanceNoise"))


def baseline(name):
    """Hold companion controls fixed when measuring a slider's effect."""
    if name in LOCAL_ONLY:
        control = baseline(LOCAL_ONLY[name])
        return "default" if control == "default" else "mask-background-" + control
    case = CASES[name]
    if name.startswith(("sharpen-radius-", "sharpen-detail-", "sharpen-masking-")):
        return "sharpen-80"
    if name.startswith("nr-50-"):
        return "nr-50"
    if name.startswith("nr-"):
        return "sharpen-0" if name == "nr-0" else "nr-0"
    if name.startswith(("grade-blending", "grade-balance")):
        return "grade-split"
    if name.startswith("grade-") and name.endswith(("-hue30", "-hue210")):
        return name.rsplit("-", 1)[0] + "-hue0"
    if "WhiteBalance" in case.settings and name != "wb-neutral":
        return "wb-neutral"
    return "default"


def configure(edit, name):
    """Apply the named probe to a new V2 catalog edit in place."""
    if edit.get("process_version") != "v2":
        raise ValueError("expected a V2 develop edit")
    if not supported(name):
        raise ValueError(f"no Spiteroom equivalent for {name}")
    case = CASES[name]
    for key, value in case.settings.items():
        if key == "WhiteBalance":
            edit["white_balance"]["mode"] = "custom"
            continue
        out = edit
        *parents, field = FIELDS[key].split(".")
        for parent in parents:
            out = out[parent]
        out[field] = float(value)
    if case.mask:
        _, geometry, invert = MASKS[case.mask]
        # XMP stores local exposure as a fraction of four stops.
        adjustments = {LOCAL_FIELDS[k]: v * (4 if k == "LocalExposure2012" else 100)
                       for k, v in case.local.items()}
        if name in LOCAL_ONLY:
            nested = {"process_version": "v2", "color_grade": deepcopy(edit["color_grade"])}
            configure(nested, LOCAL_ONLY[name])
            key = "vibrance" if "vibrance" in nested else "color_grade"
            adjustments[key] = nested[key]
        if "noise" in adjustments:
            adjustments["blend_noise"] = True
        edit["masks"] = [{"components": [{"geometry": deepcopy(geometry), "mode": "add"}],
                          "opacity": 1., "invert": invert, "adjustments": adjustments}]
