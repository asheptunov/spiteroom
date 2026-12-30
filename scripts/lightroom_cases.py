"""The slider cases that `render_lightroom_cases.py` and `score_lightroom_cases.py` share.

A case has a name such as `shadows+100`, Camera Raw settings, and a photo group.
Which photos exist is private: SET/photos.toml lists them. `docs/lightroom-corpus.md`
describes that file.
"""
from dataclasses import dataclass, field
from pathlib import Path
import re
import tomllib

MASKS = {
    # Camera Raw's mask, and the same one in Spiteroom's saved edits.
    "linear": (
        '<rdf:li crs:What="Mask/Gradient" crs:MaskActive="true" crs:MaskName="Linear Gradient 1" '
        'crs:MaskBlendMode="0" crs:MaskInverted="false" crs:MaskSyncID="0F1E2D3C4B5A69788796A5B4C3D2E1F0" '
        'crs:MaskValue="1" crs:ZeroX="0.5" crs:ZeroY="0.6" crs:FullX="0.5" crs:FullY="0.4"/>',
        {"type": "linear", "start": [.5, .6], "end": [.5, .4]}, False),
    "background": (
        '<rdf:li crs:What="Mask/CircularGradient" crs:MaskActive="true" crs:MaskName="Radial Gradient 1" '
        'crs:MaskBlendMode="0" crs:MaskInverted="true" crs:MaskSyncID="1F1E2D3C4B5A69788796A5B4C3D2E1F0" '
        'crs:MaskValue="1" crs:Top="0.25" crs:Left="0.3" crs:Bottom="0.75" crs:Right="0.7" crs:Angle="0" '
        'crs:Midpoint="50" crs:Roundness="0" crs:Feather="50" crs:Flipped="true" crs:Version="2"/>',
        {"type": "radial", "center": [.5, .5], "radius": [.2, .25], "feather": .5, "angle": 0.}, True),
}
GRADING = {  # Hue, saturation, luminance. Camera Raw keeps older names for some of them.
    "shadows": ("SplitToningShadowHue", "SplitToningShadowSaturation", "ColorGradeShadowLum"),
    "midtones": ("ColorGradeMidtoneHue", "ColorGradeMidtoneSat", "ColorGradeMidtoneLum"),
    "highlights": ("SplitToningHighlightHue", "SplitToningHighlightSaturation", "ColorGradeHighlightLum"),
    "global": ("ColorGradeGlobalHue", "ColorGradeGlobalSat", "ColorGradeGlobalLum"),
}


@dataclass
class Case:
    settings: dict = field(default_factory=dict)
    group: str = "all"
    mask: str = ""
    local: dict = field(default_factory=dict)  # Camera Raw's own scale, usually -1 to 1
    curve: tuple = ()  # (channel, points)
    quality: int = 10  # Photoshop JPEG quality; 12 keeps fine noise


def signed(value):
    return f"{value:+d}" if value else "0"


def build():
    cases = {"default": Case()}

    def sweep(name, key, values, group="all", quality=10):
        for v in values:
            cases[f"{name}{signed(v)}"] = Case({key: signed(v)}, group, quality=quality)

    sweep("dehaze", "Dehaze", (-100, -75, -50, -25, -10, 10, 25, 50, 75, 100))
    sweep("shadows", "Shadows2012", (100, 50, 25, -25, -50, -100))
    sweep("highlights", "Highlights2012", (-100, -50, -25, 25, 50, 100))
    for mask in MASKS:
        for v in (-100, -50, -25, 50):
            cases[f"mask-{mask}-dehaze{v:+d}"] = Case({}, "mixed", mask, {"LocalDehaze": v / 100})
        for slider in ("Highlights", "Shadows"):
            for v in (-100, -50, 50, 100):
                cases[f"mask-{mask}-{slider.lower()}{v:+d}"] = Case(
                    {}, "mixed", mask, {f"Local{slider}2012": v / 100})
    for slider in ("Blacks", "Whites", "Contrast"):
        sweep(slider.lower(), f"{slider}2012", (100, 50, -50, -100))
    # Half and full travel alone miss overshoot between the two anchors.
    sweep("whites", "Whites2012", (60, 75, 90, 95))
    for v in (-2, -1, 1, 2, 3):
        cases[f"exposure{v:+d}"] = Case({"Exposure2012": f"{v:+.2f}"})
    for slider in ("Vibrance", "Saturation"):
        sweep(slider.lower(), slider, (100, 50, 25, -25, -50, -100))
    for v in (3200, 4500, 7500, 10000):
        cases[f"temp-{v}"] = Case({"WhiteBalance": "Custom", "Temperature": v})
    for v in (-40, 40):
        cases[f"tint{v:+d}"] = Case({"WhiteBalance": "Custom", "Tint": signed(v)})
    combos = {
        "recovery": dict(Highlights2012="-100", Shadows2012="+100"),
        "recovery-half": dict(Highlights2012="-50", Shadows2012="+50"),
        "dehaze+30-shadows+40": dict(Dehaze="+30", Shadows2012="+40"),
        "dehaze-30-highlights-60": dict(Dehaze="-30", Highlights2012="-60"),
        "exposure+1-highlights-80": dict(Exposure2012="+1.00", Highlights2012="-80"),
        "exposure-1-shadows+80": dict(Exposure2012="-1.00", Shadows2012="+80"),
        "contrast+30-blacks-30-whites+30": dict(Contrast2012="+30", Blacks2012="-30", Whites2012="+30"),
        "vibrance+40-saturation-15": dict(Vibrance="+40", Saturation="-15"),
        "everyday": dict(Exposure2012="+0.40", Highlights2012="-60", Shadows2012="+35", Whites2012="+15",
                         Blacks2012="-15", Dehaze="+10", Vibrance="+15"),
    }
    cases.update({f"combo-{name}": Case(settings) for name, settings in combos.items()})
    for area, (hue, saturation, light) in GRADING.items():
        for v in (30, 210):
            cases[f"grade-{area}-hue{v}"] = Case({hue: v, saturation: 60}, "color")
        sweep(f"grade-{area}-light", light, (-50, 50), "color")
    noise_cases(cases)
    missing_features(cases, sweep)
    return cases


def noise_cases(cases):
    """Noise and sharpening. Judge these at full size; `slider-error` averages them away."""
    def add(name, **settings):
        cases[name] = Case(settings, "noise", quality=12)

    for v in (0, 80, 120, 150):
        add(f"sharpen-{v}", Sharpness=v)
    for v in (.5, 2, 3):
        add(f"sharpen-radius-{v}", Sharpness=80, SharpenRadius=f"+{v:.1f}")
    for v in (0, 50, 100):
        add(f"sharpen-detail-{v}", Sharpness=80, SharpenDetail=v)
    for v in (25, 50, 80):
        add(f"sharpen-masking-{v}", Sharpness=80, SharpenEdgeMasking=v)
    for v in (10, 25, 50, 75, 100):
        add(f"nr-{v}", Sharpness=0, LuminanceSmoothing=v)
    add("nr-0", Sharpness=0)
    for detail, contrast in ((0, 0), (100, 0), (50, 50), (50, 100)):
        name = f"contrast-{contrast}" if contrast else f"detail-{detail}"
        add(f"nr-50-{name}", Sharpness=0, LuminanceSmoothing=50, LuminanceNoiseReductionDetail=detail,
            LuminanceNoiseReductionContrast=contrast)
    for v in (0, 10, 50, 100):
        add(f"color-nr-{v}", ColorNoiseReduction=v)
    for v in (0, 100):
        add(f"color-nr-detail-{v}", ColorNoiseReductionDetail=v)
        add(f"color-nr-smoothness-{v}", ColorNoiseReductionSmoothness=v)


def missing_features(cases, sweep):
    """Lightroom features and mask sliders that `score_lightroom_cases.py` doesn't compare."""
    sweep("texture", "Texture", (-100, -50, 50, 100), "mixed", 12)
    sweep("clarity", "Clarity2012", (-100, -50, 50, 100), "mixed", 12)
    for name, key in (("texture", "LocalTexture"), ("clarity", "LocalClarity2012")):
        for v in (-100, 100):
            cases[f"mask-background-{name}{v:+d}"] = Case({}, "mixed", "background", {key: v / 100}, quality=12)
    for name, key in (("exposure", "LocalExposure2012"), ("contrast", "LocalContrast2012"),
                      ("saturation", "LocalSaturation"), ("temp", "LocalTemperature"), ("tint", "LocalTint"),
                      ("sharpness", "LocalSharpness"), ("noise", "LocalLuminanceNoise")):
        for v in (-50, 50):
            cases[f"mask-background-{name}{v:+d}"] = Case({}, "color", "background", {key: v / 100})
    for color in ("Red", "Orange", "Yellow", "Green", "Aqua", "Blue", "Purple", "Magenta"):
        for part in ("Hue", "Saturation", "Luminance"):
            sweep(f"mixer-{color.lower()}-{part.lower()}", f"{part}Adjustment{color}", (-100, 100), "color")
    for part in ("Shadows", "Darks", "Lights", "Highlights"):
        sweep(f"curve-{part.lower()}", f"Parametric{part}", (-50, 50), "color")
    up = ((0, 0), (128, 155), (255, 255))
    for name, channel, points in (
            ("faded", "", ((0, 40), (64, 80), (192, 192), (255, 240))),
            ("s", "", ((0, 0), (64, 45), (192, 212), (255, 255))),
            ("mids-up", "", ((0, 0), (128, 165), (255, 255))),
            ("red-up", "Red", up), ("green-up", "Green", up), ("blue-up", "Blue", up)):
        cases[f"curve-point-{name}"] = Case({"ToneCurveName2012": "Custom"}, "color", curve=(channel, points))
    cases["lens-profile"] = Case(dict(LensProfileEnable=1, LensProfileSetup="LensDefaults"))
    cases["lens-ca"] = Case(dict(AutoLateralCA=1))
    for v in (25, 50, 100):
        cases[f"grain-{v}"] = Case(dict(GrainAmount=v, GrainSize=25, GrainFrequency=50), "color", quality=12)
    for v in (-50, 50):
        cases[f"vignette{v:+d}"] = Case(dict(
            PostCropVignetteAmount=signed(v), PostCropVignetteMidpoint=50, PostCropVignetteFeather=50,
            PostCropVignetteRoundness=0, PostCropVignetteStyle=1, PostCropVignetteHighlightContrast=0), "color")
    for channel in ("Red", "Green", "Blue"):
        for part in ("Hue", "Saturation"):
            sweep(f"calibration-{channel.lower()}-{part.lower()}", f"{channel}{part}", (-50, 50), "color")


CASES = build()


class PhotoSet:
    """The private photos of SET/photos.toml."""

    def __init__(self, root):
        self.root = Path(root)
        with open(self.root / "photos.toml", "rb") as file:
            self.photos = tomllib.load(file)["photos"]

    def group(self, name):
        return [p for p, info in self.photos.items() if name == "all" or name in info.get("groups", ())]

    def raw(self, photo):
        if "raw" in self.photos[photo]:
            return self.root / self.photos[photo]["raw"]
        found = [p for p in sorted((self.root / "RAW").glob(f"{photo}.*")) if p.suffix.lower() != ".xmp"]
        if len(found) != 1:
            raise FileNotFoundError(f"expected one RAW file for {photo}, found {len(found)}")
        return found[0]

    def reference(self, photo, case):
        """Lightroom's own exports are preferred for the default, Photoshop's renders for the rest."""
        folders = ("Exports", "References") if case == "default" else ("References", "Exports")
        paths = [self.root / folder / case / f"{photo}.jpg" for folder in folders]
        return next((p for p in paths if p.exists()), None)

    def settings(self, photo):
        """Camera Raw settings of the photo's default export: attributes, and the XML inside."""
        source = self.photos[photo].get("settings_from", photo)
        data = (self.root / "Exports/default" / f"{source}.jpg").read_bytes()
        start, end = data.find(b"<x:xmpmeta"), data.find(b"</x:xmpmeta>")
        if start < 0 or end < 0:
            raise ValueError(f"the default export of {source} has no Camera Raw settings")
        packet = data[start:end].decode("utf8")
        found = dict(re.findall(r'\bcrs:(\w+)="([^"]*)"', packet.split("<crs:", 1)[0]))
        for key in ("RawFileName", "AlreadyApplied", "HasCrop"):
            found.pop(key, None)
        if source != photo:  # Another photo's white balance would be wrong.
            found.pop("Temperature", None)
            found.pop("Tint", None)
        inner = packet[packet.index("<crs:ToneCurvePV2012>"):packet.rindex("</rdf:Description>")]
        return found, inner


def select(photo_set, pattern, photos=()):
    """(case, photo) pairs whose case name matches the whole pattern."""
    unknown = set(photos) - set(photo_set.photos)
    if unknown:
        raise SystemExit(f"not in photos.toml: {', '.join(sorted(unknown))}")
    return [(name, p) for name, case in CASES.items() if re.fullmatch(pattern, name)
            for p in photo_set.group(case.group) if not photos or p in photos]
