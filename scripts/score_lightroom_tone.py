"""Run local rpe parity for validated Lightroom tone batches and group the scores."""
import argparse
from collections import defaultdict
from pathlib import Path
import re
from statistics import mean
import subprocess
import sys

from lightroom_corpus import RAW, TONE, check, index, read_manifest

EDITS = {
    case: tuple(f"{key}={v}" for key, v in zip(("highlights", "shadows"), pair) if v)
    for case, pair in TONE.items()
}


def measure(exe, raw, reference, case):
    cmd = [exe, "parity", str(raw), str(reference)]
    for edit in EDITS[case]:
        cmd.extend(["--set", edit])
    output = subprocess.run(cmd, capture_output=True, encoding="utf-8", errors="replace")
    if output.returncode:
        raise ValueError(f"{raw.stem}/{case}: rpe exited {output.returncode}: {output.stderr.strip()}")
    # Only consume the parity block. Reject missing metrics instead of substituting zeros.
    report = output.stdout.rpartition("\nParity (")[2]
    result = []
    for label in ("ΔE", "tone", "color"):
        match = re.search(rf"^\s*{label}\s+[^:\n]+:\s+([0-9]+\.[0-9]+)", report, re.M)
        if not match:
            raise ValueError(f"{raw.stem}/{case}: missing parity metric {label}")
        result.append(float(match[1]))
    return result


def score(root, cases, exe):
    errors = check(root, cases)
    if errors:
        raise ValueError("\n".join(errors))
    rows = read_manifest(root / "manifest.csv")
    raws = index(root / "RAW", RAW, set(rows), errors)
    for case in cases:
        refs = index(root / "Exports" / case, {".jpg", ".jpeg"}, set(rows), errors)
        if errors:
            raise ValueError("\n".join(errors))
        groups = defaultdict(list)
        print(f"\n{case}   mean dE76 | tone RMS | color RMS", flush=True)
        for key, row in sorted(rows.items()):
            metrics = measure(exe, raws[key], refs[key], case)
            groups[row["camera"], row["split"]].append(metrics)
            print(f"{key}   " + " | ".join(f"{v:8.2f}" for v in metrics), flush=True)
        for (camera, split), scores in sorted(groups.items()):
            values = " | ".join(f"{mean(column):8.2f}" for column in zip(*scores))
            print(f"{camera} {split} (n={len(scores)})   {values}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--rpe", default="rpe", help="path to the built CLI")
    parser.add_argument("--case", choices=EDITS, action="append", help="repeat for a subset")
    args = parser.parse_args()
    try:
        score(args.root, args.case or ("default", "highlights-100", "shadows+100", "recovery"), args.rpe)
    except (OSError, ValueError, ImportError) as exc:
        sys.exit(str(exc))


if __name__ == "__main__":
    main()
