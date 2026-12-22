"""Check local, private Lightroom reference batches. See docs/lightroom-corpus.md."""
import argparse
import csv
from collections import Counter
from pathlib import Path
import re
import sys
from xml.etree import ElementTree

CASES = ("default", "highlights-100", "shadows+100", "recovery",
         "nr-0", "nr-25", "nr-50", "nr-100")
EXTRA = ("highlights-50", "shadows+50", "nr-color-0")
SLIDERS = {f"{name.lower()}{value:+d}": (name, value)
           for name in ("Dehaze", "Vibrance", "Saturation") for value in (-50, 50)}
SLIDERS.update({f"vibrance{value:+d}": ("Vibrance", value) for value in (-100, 100)})
PROFILE = "adobe-standard"
TONE = {
    "default": (0, 0), "highlights-100": (-100, 0), "shadows+100": (0, 100),
    "recovery": (-100, 100), "highlights-50": (-50, 0), "shadows+50": (0, 50),
}
FIELDS = {"id", "camera", "iso", "split", "scene", "nr"}
RAW = {".arw", ".raf", ".dng", ".cr2", ".cr3", ".nef", ".rw2", ".orf", ".pef", ".srw"}


def read_manifest(path):
    records = {}
    with path.open(encoding="utf-8-sig", newline="") as stream:
        reader = csv.DictReader(stream, strict=True)
        if not FIELDS.issubset(reader.fieldnames or []):
            raise ValueError("missing manifest fields: " + ", ".join(sorted(FIELDS)))
        for row in reader:
            key = row["id"]
            if not all((row[f] or "").strip() for f in FIELDS):
                raise ValueError(f"blank field on manifest line {reader.line_num}")
            if not re.fullmatch(r"SR[0-9]{3}", key) or key == "SR000" or key in records:
                raise ValueError(f"invalid or duplicate ID on manifest line {reader.line_num}")
            if row["split"] not in ("train", "holdout") or row["nr"] not in ("yes", "no"):
                raise ValueError(f"{key}: invalid split or nr")
            if not row["iso"].isdecimal() or int(row["iso"]) <= 0:
                raise ValueError(f"{key}: invalid ISO")
            records[key] = row
    if {r["split"] for r in records.values()} != {"train", "holdout"}:
        raise ValueError("supply separate train and holdout scenes")
    return records


def index(folder, extensions, expected, errors, *, skip_ids=()):
    files = {}
    if not folder.is_dir():
        errors.append(f"missing folder {folder.name}")
        return files
    for path in sorted(folder.iterdir()):
        key = path.stem.upper()
        if key in skip_ids or path.suffix.lower() not in extensions or not path.is_file():
            continue
        if key not in expected or key in files:
            errors.append(f"{folder.name}: unexpected or duplicate file {path.name}")
        elif not path.stat().st_size:
            errors.append(f"{folder.name}: empty file {path.name}")
        else:
            files[key] = path
    for key in sorted(expected - files.keys()):
        errors.append(f"{folder.name}: missing {key}")
    return files


def verify_settings(packet, key, case):
    """Check Lightroom Classic's Camera Raw XMP and return its underlying profile."""
    crs = "{http://ns.adobe.com/camera-raw-settings/1.0/}"
    if not packet:
        raise ValueError("missing Lightroom XMP")
    root = ElementTree.fromstring(packet)
    develop = root.find(f".//*[@{crs}RawFileName]")
    if develop is None or Path(develop.get(crs + "RawFileName")).stem.upper() != key:
        raise ValueError("missing or mismatched XMP source ID")
    # Adobe Color can sit on top of the same Adobe Standard camera profile.
    # Checking CameraProfile alone would accept a copy of the default export.
    looks = [node.get(crs + "Name") for node in
             develop.findall(f".//{crs}Look//*[@{crs}Name]")]
    if case == PROFILE:
        standard = ("Adobe Standard", "Adobe Standard v2")
        if develop.get(crs + "CameraProfile") not in standard or any(
                name not in standard for name in looks):
            raise ValueError("expected Adobe Standard without an added look")
    elif "Adobe Color" not in looks:
        raise ValueError("expected Adobe Color look")
    nr = case.startswith("nr-")
    highlights, shadows = TONE.get(case, (0, 0))
    luma = int(case.split("-")[1]) if nr and case != "nr-color-0" else 0
    expected = {
        "Highlights2012": highlights, "Shadows2012": shadows,
        "Whites2012": 0, "Blacks2012": 0, "Exposure2012": 0, "Contrast2012": 0,
        "Sharpness": 0 if nr else 40, "LuminanceSmoothing": luma,
        "ColorNoiseReduction": 0 if case == "nr-color-0" else 25,
    }
    slider, amount = SLIDERS.get(case, (None, 0))
    for name in ("Dehaze", "Vibrance", "Saturation", "Texture", "Clarity2012"):
        if case in SLIDERS or case == PROFILE or crs + name in develop.attrib:
            expected[name] = amount if name == slider else 0
    if luma:
        expected.update(LuminanceNoiseReductionDetail=50, LuminanceNoiseReductionContrast=0)
    if case != "nr-color-0":
        expected.update(ColorNoiseReductionDetail=50, ColorNoiseReductionSmoothness=50)
    for name, value in expected.items():
        actual = develop.get(crs + name)
        if actual is None or float(actual) != value:
            raise ValueError(f"expected {name} = {value}, got {actual}")
    for name, value in (("WhiteBalance", "As Shot"), ("HasCrop", "False")):
        if develop.get(crs + name) != value:
            raise ValueError(f"expected {name} = {value}")
    return {
        "CameraProfile": develop.get(crs + "CameraProfile", "").strip(),
        "CameraProfileDigest": develop.get(crs + "CameraProfileDigest", "").strip().lower(),
    }


def jpeg_info(path, settings_case=None):
    from PIL import Image

    with Image.open(path) as image:
        if image.format != "JPEG" or image.mode != "RGB":
            raise ValueError("expected RGB JPEG")
        if image.getexif().get(274, 1) != 1:
            raise ValueError("bake rotation into exported pixels")
        profile = None
        if settings_case:
            profile = verify_settings(image.info.get("xmp"), path.stem.upper(), settings_case)
        image.load()  # Detect truncated scans even when the header is intact.
        return image.size, profile


def jpeg_size(path, settings_case=None):
    """Keep the dimensions-only interface used by offline comparison scripts."""
    return jpeg_info(path, settings_case)[0]


def check(root, cases, *, settings=False, ids=None):
    rows = read_manifest(root / "manifest.csv")
    selected = set(ids or rows)
    if selected - rows.keys():
        raise ValueError("unknown manifest ID")
    errors = []
    index(root / "RAW", RAW, set(rows), errors)
    groups = Counter((row["camera"], row["split"]) for row in rows.values())
    for (camera, split), count in sorted(groups.items()):
        print(f"{camera} {split}: {count}")
    sizes = {}
    profiles = {}
    for case in cases:
        expected = {k for k, row in rows.items()
                    if not case.startswith("nr-") or row["nr"] == "yes"}
        if not expected:
            errors.append(f"{case}: no NR subset selected")
            continue
        folder = root / "Exports" / case
        extensions = {".jpg", ".jpeg"}
        if ids:
            # Other manifest photos can coexist with a subset (e.g. default).
            present = {p.stem.upper() for p in folder.glob("*") if p.suffix.lower() in extensions}
            expected &= selected | present
        files = index(folder, extensions, expected, errors)
        files = {k: p for k, p in files.items() if k in selected}
        if not expected & selected:
            errors.append(f"{case}: no matching IDs selected")
        print(f"{case}: {len(files)}/{len(expected & selected)} paired")
        for key, path in files.items():
            try:
                size, profile = jpeg_info(path, case if settings else None)
            except (OSError, ValueError, SyntaxError) as exc:
                errors.append(f"{case}/{key}: {exc}")
                continue
            if size != sizes.setdefault(key, size):
                errors.append(f"{case}/{key}: dimensions {size} differ from {sizes[key]}")
            if profile is not None:
                profiles[key, case] = profile
    # Compare only requested pairs, in either order. Removing the Adobe Color
    # look should leave the underlying camera calibration unchanged.
    for (key, case), profile in profiles.items():
        default = profiles.get((key, "default"))
        if case == "default" or default is None:
            continue
        for field, value in profile.items():
            if value and default[field] and value != default[field]:
                errors.append(f"{case}/{key}: {field} differs from default")
    return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--raw-only", action="store_true", help="check manifest and RAW inventory")
    group.add_argument("--case", choices=CASES + EXTRA + (PROFILE,) + tuple(SLIDERS),
                       action="append", help="repeat to check a subset")
    group.add_argument("--extended", action="store_true", help="also require midpoint and Color 0 batches")
    parser.add_argument("--settings", action="store_true", help="require Lightroom Classic XMP on each JPEG")
    parser.add_argument("--id", action="append", help="repeat to select manifest IDs for JPEG checks")
    args = parser.parse_args()
    if args.raw_only and (args.settings or args.id):
        parser.error("--settings and --id need JPEG exports")
    try:
        cases = CASES + EXTRA if args.extended else args.case or CASES
        errors = check(args.root, [] if args.raw_only else cases, settings=args.settings, ids=args.id)
    except (csv.Error, ValueError, OSError, ImportError) as exc:
        parser.error(str(exc))
    for error in errors:
        print(error, file=sys.stderr)
    if not errors:
        print("Inventory checks passed." if args.raw_only else "Reference checks passed.")
    return int(bool(errors))


if __name__ == "__main__":
    sys.exit(main())
