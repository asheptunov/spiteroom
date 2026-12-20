"""Check local, private Lightroom reference batches. See docs/lightroom-corpus.md."""
import argparse
import csv
from collections import Counter
from pathlib import Path
import re
import sys

CASES = ("default", "highlights-100", "shadows+100", "recovery",
         "nr-0", "nr-25", "nr-50", "nr-100")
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


def index(folder, extensions, expected, errors):
    files = {}
    if not folder.is_dir():
        errors.append(f"missing folder {folder.name}")
        return files
    for path in sorted(folder.iterdir()):
        if path.suffix.lower() not in extensions or not path.is_file():
            continue
        key = path.stem.upper()
        if key not in expected or key in files:
            errors.append(f"{folder.name}: unexpected or duplicate file {path.name}")
        elif not path.stat().st_size:
            errors.append(f"{folder.name}: empty file {path.name}")
        else:
            files[key] = path
    for key in sorted(expected - files.keys()):
        errors.append(f"{folder.name}: missing {key}")
    return files


def jpeg_size(path):
    from PIL import Image

    with Image.open(path) as image:
        if image.format != "JPEG" or image.mode != "RGB":
            raise ValueError("expected RGB JPEG")
        if image.getexif().get(274, 1) != 1:
            raise ValueError("bake rotation into exported pixels")
        image.load()  # Detect truncated scans even when the header is intact.
        return image.size


def check(root, cases):
    rows = read_manifest(root / "manifest.csv")
    errors = []
    index(root / "RAW", RAW, set(rows), errors)
    groups = Counter((row["camera"], row["split"]) for row in rows.values())
    for (camera, split), count in sorted(groups.items()):
        print(f"{camera} {split}: {count}")
    sizes = {}
    for case in cases:
        expected = {k for k, row in rows.items()
                    if not case.startswith("nr-") or row["nr"] == "yes"}
        if not expected:
            errors.append(f"{case}: no NR subset selected")
            continue
        files = index(root / "Exports" / case, {".jpg", ".jpeg"}, expected, errors)
        print(f"{case}: {len(files)}/{len(expected)} paired")
        for key, path in files.items():
            try:
                size = jpeg_size(path)
            except (OSError, ValueError, SyntaxError) as exc:
                errors.append(f"{case}/{key}: {exc}")
                continue
            if size != sizes.setdefault(key, size):
                errors.append(f"{case}/{key}: dimensions {size} differ from {sizes[key]}")
    return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--raw-only", action="store_true", help="check manifest and RAW inventory")
    group.add_argument("--case", choices=CASES, action="append", help="repeat to check a subset")
    args = parser.parse_args()
    try:
        errors = check(args.root, [] if args.raw_only else args.case or CASES)
    except (csv.Error, ValueError, OSError, ImportError) as exc:
        parser.error(str(exc))
    for error in errors:
        print(error, file=sys.stderr)
    if not errors:
        print("Inventory checks passed." if args.raw_only else "Reference checks passed.")
    return int(bool(errors))


if __name__ == "__main__":
    sys.exit(main())
