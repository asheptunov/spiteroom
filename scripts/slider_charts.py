"""Synthetic slider targets. Coordinates are in native pixels, end exclusive."""
import numpy as np
from PIL import TiffTags
from PIL.TiffImagePlugin import IFDRational, ImageFileDirectory_v2

WIDTH, HEIGHT = 960, 640
# Equal linear sRGB luminance to within 0.00002. Keep all targets below
# the field in at least one channel so the field sets the haze estimate.
SKY = (48, 81, 109)
GRAY = (78, 78, 78)
WOOD = {"dark": (15, 14, 12), "warm": (113, 66, 23), "neutral": (40, 40, 40), "black": (0, 0, 0)}
COLORS = {"red": (255, 0, 0), "orange": (255, 128, 0), "yellow": (255, 255, 0),
          "green": (0, 255, 0), "aqua": (0, 255, 255), "blue": (0, 0, 255),
          "purple": (128, 0, 255), "magenta": (255, 0, 255)}


def scene(field):
    rgb = np.full((HEIGHT, WIDTH, 3), field, dtype=np.uint8)
    for i, color in enumerate(WOOD.values()):
        y = 160 * i
        rgb[y + 16:y + 144, 320:704] = color
    return rgb


def ramp():
    rgb = np.zeros((HEIGHT, WIDTH, 3), dtype=np.uint8)
    for i in range(16):
        rgb[:320, i * 60:(i + 1) * 60] = 17 * i
    for i, color in enumerate(COLORS.values()):
        x = i * 120
        rgb[320:480, x:x + 120] = color
        rgb[480:, x:x + 120] = (np.array(color) + 128) // 2
    return rgb


def detail():
    rgb = np.full((HEIGHT, WIDTH, 3), 128, dtype=np.uint8)
    rgb[:320, :480] = 64
    rgb[:320, 480:] = 192
    rng = np.random.default_rng(487)
    # Each 4×4 block covers four complete Bayer cells.
    noise = rng.integers(-24, 25, (80, 60, 1)).repeat(4, axis=0).repeat(4, axis=1)
    rgb[320:, 240:480] = 128 + noise
    # Vary chroma while preserving linear luminance to within quantization.
    channels = (128 + noise * [1, 0, -1]) / 255
    linear = ((channels + .055) / 1.055) ** 2.4
    neutral = ((128 / 255 + .055) / 1.055) ** 2.4
    linear[:, :, 1] = (neutral - linear @ [.2126, 0., .0722]) / .7152
    rgb[320:, 480:720] = np.rint(255 * (1.055 * linear ** (1 / 2.4) - .055))
    rgb[320:, 720:] = (96 + 64 * (np.arange(240) // 2 % 2))[:, None]
    return rgb


def mask():
    # Keep each column constant down the frame. Brighter surroundings give
    # Dehaze a distinct target, so we can see its full gradient on the center.
    rgb = np.full((HEIGHT, WIDTH, 3), 172, dtype=np.uint8)
    rgb[:, 240:720] = 86
    return rgb


CHARTS = {
    "sky": lambda: scene(SKY), "gray": lambda: scene(GRAY), "ramp": ramp, "detail": detail,
    "mask": mask,
}
REGIONS = {
    # Centerline bins resolve the 20% linear feather and both halves of the radial.
    "mask": {f"y{y:03}": (468, y - 4, 492, y + 4) for y in range(4, HEIGHT, 8)},
    "ramp": {f"step{i:02}": (60 * i + 12, 32, 60 * i + 48, 288) for i in range(16)},
    "detail": {name: (240 * i + 32, 352, 240 * i + 208, 608)
               for i, name in enumerate(("flat", "luma", "chroma", "bars"))},
}
EDGES = {"mask": {}, "ramp": {}, "detail": {"step": (480, 48, 272)}}
for chart in ("sky", "gray"):
    REGIONS[chart] = {"field": (48, 48, 192, 592)}
    EDGES[chart] = {}
    for row, name in enumerate(WOOD):
        top = row * 160 + 48
        REGIONS[chart][name] = (416, top, 608, top + 64)
        EDGES[chart][name] = (320, top, top + 64)
for column, name in enumerate(COLORS):
    left = 120 * column + 24
    REGIONS["ramp"][name] = (left, 344, left + 72, 456)
    REGIONS["ramp"][name + "-muted"] = (left, 504, left + 72, 616)


def write_dng(path, rgb):
    """16-bit RGGB Bayer DNG with sRGB primaries."""
    if rgb.dtype != np.uint8 or rgb.ndim != 3 or rgb.shape[2] != 3:
        raise ValueError("expected H×W×3 sRGB bytes")
    height, width, _ = rgb.shape
    v = rgb[:, :, 1].copy()
    v[::2, ::2] = rgb[::2, ::2, 0]
    v[1::2, 1::2] = rgb[1::2, 1::2, 2]
    v = v / 255
    linear = np.where(v <= .04045, v / 12.92, ((v + .055) / 1.055) ** 2.4)
    pixels = np.rint(linear * 65535).astype("<u2")
    tags = ImageFileDirectory_v2()
    # Pillow adds the end of the directory to strip offset 0.
    tags.update({254: 0, 256: width, 257: height, 258: 16, 259: 1, 262: 32803,
                 271: "Spiteroom", 272: "Slider probe", 273: (0,), 274: 1, 277: 1,
                 278: height, 279: pixels.nbytes, 284: 1,
                 700: b'<x:xmpmeta xmlns:x="adobe:ns:meta/"/>',  # render_lightroom_cases.embed
                 33421: (2, 2), 33422: bytes([0, 1, 1, 2]),
                 50706: bytes([1, 4, 0, 0]), 50707: bytes([1, 1, 0, 0]),
                 50708: "Spiteroom Slider probe", 50717: 65535, 50720: (width, height),
                 50728: (IFDRational(1),) * 3, 50778: 21})  # D65, as-shot neutral
    # DNG ColorMatrix1 maps XYZ at the calibration illuminant to camera RGB.
    tags.tagtype[50721] = TiffTags.SIGNED_RATIONAL
    tags[50721] = tuple(IFDRational(n, 1000000) for n in (
        3240454, -1537139, -498531, -969266, 1876011, 41556, 55643, -204026, 1057225))
    with path.open("wb") as stream:
        tags.save(stream)
        stream.write(pixels.tobytes())
