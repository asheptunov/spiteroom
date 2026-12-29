#!/usr/bin/env python3
"""0.5.0 catalog upgrade and rollback rehearsal (#525). See README.md.

Works only on catalogs and copies of photos under --out, with the user profile
folders of every child process redirected there.

Exit status: 0 passed, 1 a check failed, 3 passed but an export changed and
needs an explanation.
"""

import argparse
import hashlib
import json
import os
import shutil
import sqlite3
import struct
import subprocess
import sys
import zlib
from pathlib import Path

CATALOG = "catalog.rpedb"
# Fixture, star rating, flag, colour label, tag, develop flags.
PHOTOS = [
    ("DSC00121.ARW", 5, "pick", "green", "trip", ["--exposure", "0.5", "--contrast", "20"]),
    ("canon.CR2", 3, "none", "yellow", "family", ["--profile", "monochrome"]),
    ("canon_r6.CR3", 1, "reject", "red", None, []),
    ("fuji_xt1.RAF", 4, "pick", "blue", "trip", ["--shadows", "35", "--wb-temp", "6500"]),
    ("sigma_fp.DNG", 2, "none", "purple", None, ["--highlights", "-40", "--dehaze", "15"]),
    ("canon_r6ii_roll.CR3", None, None, None, None, []),
    ("nikon_d2h.NEF", 4, "pick", "none", "gone", ["--exposure", "-0.25"]),
    ("_MG_2677.CR2", 0, "none", "none", None, []),
]
MISSING = ["nikon_d2h.NEF", "_MG_2677.CR2"]
failures = []
review = []


def check(ok, message):
    print(("ok    " if ok else "FAIL  ") + message)
    if not ok:
        failures.append(message)
    return ok


def run(out, *command, expect_failure=False):
    """Runs a command with its profile folders inside `out`."""
    env = dict(os.environ)
    home = out / "profile"
    for name in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA"):
        (home / name).mkdir(parents=True, exist_ok=True)
        env[name] = str(home / name)
    command = [str(part) for part in command]
    done = subprocess.run(command, env=env, capture_output=True, text=True,
                          encoding="utf-8", errors="replace")
    if not expect_failure and done.returncode != 0:
        sys.exit(f"command failed ({done.returncode}): {command}\n{done.stdout}{done.stderr}")
    return done


def rpe(out, exe, catalog, *args, **kwargs):
    return run(out, exe, "--catalog", catalog, *args, **kwargs)


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def database(path):
    return sqlite3.connect(f"{Path(path).resolve().as_uri()}?mode=ro", uri=True)


def schema_version(path):
    db = database(path)
    try:
        return db.execute("PRAGMA user_version").fetchone()[0]
    finally:
        db.close()


def tables(path):
    """Every row of every table, in a stable order."""
    db = database(path)
    try:
        names = [r[0] for r in db.execute(
            "SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")]
        return {
            name: sorted((list(row) for row in db.execute(f'SELECT * FROM "{name}"')), key=repr)
            for name in names
        }
    finally:
        db.close()


def same_records(expected, path, label):
    actual = tables(path)
    changed = [name for name, rows in expected.items() if actual.get(name) != rows]
    check(not changed, f"{label}: records match the baseline" + (f" (changed: {changed})" if changed else ""))
    return sorted(set(actual) - set(expected))


def png_pixels(path):
    """Decodes a non-interlaced 8 or 16 bit PNG without third-party packages."""
    data = Path(path).read_bytes()
    offset, idat = 8, b""
    while offset < len(data):
        length, kind = struct.unpack(">I4s", data[offset:offset + 8])
        body = data[offset + 8:offset + 8 + length]
        if kind == b"IHDR":
            width, height, depth, color, _, _, interlace = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            idat += body
        offset += 12 + length
    channels = {0: 1, 2: 3, 4: 2, 6: 4}[color]
    if depth not in (8, 16) or interlace:
        sys.exit(f"unsupported PNG layout: {path}")
    step = channels * depth // 8
    stride = width * step
    raw = zlib.decompress(idat)
    out = bytearray()
    previous = bytearray(stride)
    for y in range(height):
        start = y * (stride + 1)
        kind, line = raw[start], bytearray(raw[start + 1:start + 1 + stride])
        for x in range(stride):
            a = line[x - step] if x >= step else 0
            b = previous[x]
            if kind == 1:
                line[x] = (line[x] + a) & 255
            elif kind == 2:
                line[x] = (line[x] + b) & 255
            elif kind == 3:
                line[x] = (line[x] + (a + b) // 2) & 255
            elif kind == 4:
                c = previous[x - step] if x >= step else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                line[x] = (line[x] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        out += line
        previous = line
    return (width, height, depth, channels), bytes(out)


def export(out, exe, catalog, asset, folder):
    """Renders one asset; returns its file and decoded pixel hashes."""
    target = folder / f"asset-{asset}.png"
    done = rpe(out, exe, catalog, "render", asset, "--out", target, "--max-dim", "1024",
               expect_failure=True)
    if done.returncode != 0 or not target.exists():
        return {"error": (done.stderr.strip().splitlines() or ["no file"])[-1]}
    layout, pixels = png_pixels(target)
    return {
        "file": target.name,
        "file_sha256": sha256(target),
        "layout": list(layout),
        "pixel_sha256": hashlib.sha256(pixels).hexdigest(),
    }


def compare_export(asset, old, new, old_folder, new_folder):
    if "error" in old or "error" in new:
        if ("error" in old) != ("error" in new):
            review.append(f"asset {asset}: render outcome changed: {old} -> {new}")
            return {"asset": asset, "result": "outcome changed", "old": old, "new": new}
        return {"asset": asset, "result": "neither renders", "old": old, "new": new}
    if old["pixel_sha256"] == new["pixel_sha256"]:
        same_file = old["file_sha256"] == new["file_sha256"]
        return {"asset": asset, "result": "identical file" if same_file else "identical pixels"}
    result = {"asset": asset, "result": "pixels differ", "old": old["layout"], "new": new["layout"]}
    if old["layout"] == new["layout"]:
        _, a = png_pixels(old_folder / old["file"])
        _, b = png_pixels(new_folder / new["file"])
        deltas = [abs(x - y) for x, y in zip(a, b)]
        result.update(mean_delta=sum(deltas) / len(deltas), max_delta=max(deltas),
                      changed_fraction=sum(map(bool, deltas)) / len(deltas))
    review.append(f"asset {asset}: {result}")
    return result


def fresh(folder):
    if folder.exists() and any(folder.iterdir()):
        sys.exit(f"{folder} is not empty; choose a new folder")
    folder.mkdir(parents=True, exist_ok=True)
    return folder.resolve()


def asset_ids(catalog):
    db = database(catalog)
    try:
        rows = db.execute("SELECT id, filename, frame_index FROM assets ORDER BY id").fetchall()
    finally:
        db.close()
    return {(name, frame): asset for asset, name, frame in rows}


def baseline(args):
    out = fresh(args.out)
    originals = out / "originals"
    originals.mkdir()
    for photo, *_ in PHOTOS:
        shutil.copy2(args.samples / photo, originals / photo)
    catalog = out / CATALOG
    old = args.rpe.resolve()
    rpe(out, old, catalog, "import", originals)
    ids = asset_ids(catalog)
    for photo, rating, flag, label, tag, develop in PHOTOS:
        if rating is None:
            continue
        asset = ids[(photo, 0)]
        rpe(out, old, catalog, "rate", asset, rating)
        rpe(out, old, catalog, "flag", asset, flag)
        rpe(out, old, catalog, "label", asset, label)
        if tag:
            rpe(out, old, catalog, "tag", asset, "add", tag)
            rpe(out, old, catalog, "note", asset, f"note for {photo}")
        if develop:
            rpe(out, old, catalog, "develop", "set", asset, *develop)
    burst = [asset for (name, _), asset in ids.items() if name == "canon_r6ii_roll.CR3"]
    check(len(burst) == 3, f"the burst imported as 3 frames ({len(burst)})")
    rpe(out, old, catalog, "rate", burst[1], "5")
    rpe(out, old, catalog, "develop", "set", burst[2], "--exposure", "1.0")
    run(out, args.seed.resolve(), catalog, ids[("DSC00121.ARW", 0)],
        ids[("fuji_xt1.RAF", 0)], ids[("canon.CR2", 0)])
    for photo in MISSING:
        (originals / photo).rename(out / f"moved-{photo}")
    rpe(out, old, catalog, "rescan")
    rpe(out, old, catalog, "catalog", "check", "--deep")

    records = tables(catalog)
    exports_dir = out / "exports"
    exports_dir.mkdir()
    assets = []
    for (name, frame), asset in sorted(ids.items(), key=lambda item: item[1]):
        assets.append({
            "id": asset,
            "filename": name,
            "frame": frame,
            "original_sha256": None if name in MISSING else sha256(originals / name),
            "info": rpe(out, old, catalog, "info", asset).stdout,
            "export": export(out, old, catalog, asset, exports_dir),
        })
    check(not Path(f"{catalog}-wal").exists(), "the catalog closed cleanly")
    check(schema_version(catalog) == 7, "0.5.0 wrote schema 7")
    pristine = out / "pristine"
    pristine.mkdir()
    shutil.copy2(catalog, pristine / CATALOG)
    manifest = {
        "note": "Built with a locally compiled 0.5.0, not the released installer.",
        "rpe_version": run(out, old, "--version").stdout.strip(),
        "rpe_commit": args.rpe_commit,
        "rpe_sha256": sha256(old),
        "platform": sys.platform,
        "schema_version": schema_version(catalog),
        "catalog_sha256": sha256(catalog),
        "counts": {name: len(rows) for name, rows in records.items()},
        "assets": assets,
        "tables": records,
    }
    (out / "baseline.json").write_text(json.dumps(manifest, indent=1), encoding="utf-8")
    print(f"baseline: {out / 'baseline.json'}")


def files(folder):
    """Hashes of the catalog data. An empty write-ahead log and SQLite's -shm
    index hold none, and come and go when anything reads the catalog."""
    return {
        str(p.relative_to(folder)): sha256(p)
        for p in sorted(folder.rglob("*"))
        if p.is_file() and not p.name.endswith("-shm")
        and not (p.name.endswith("-wal") and p.stat().st_size == 0)
    }


def old_refuses(out, old, catalog, label):
    before = files(catalog.parent)
    for command in (["catalog", "check"], ["list"], ["develop", "show", "1"], ["catalog", "backup"]):
        done = rpe(out, old, catalog, *command, expect_failure=True)
        check(done.returncode != 0 and "newer than" in done.stderr,
              f"{label}: 0.5.0 refuses `{' '.join(command)}`: {done.stderr.strip()[:300]}")
    check(files(catalog.parent) == before, f"{label}: the refusals left the catalog and backups byte-identical")


def premigration_backups(catalog):
    return sorted((catalog.parent / "backups").glob("*-premigration.rpedb"))


def rehearse(args):
    base = args.baseline.resolve()
    manifest = json.loads((base / "baseline.json").read_text(encoding="utf-8"))
    expected = manifest["tables"]
    out = fresh(args.out)
    new, old = args.rpe.resolve(), args.old_rpe.resolve()
    pristine = base / "pristine" / CATALOG
    check(sha256(pristine) == manifest["catalog_sha256"], "the untouched copy is untouched")
    for asset in manifest["assets"]:
        if asset["original_sha256"]:
            original = base / "originals" / asset["filename"]
            check(sha256(original) == asset["original_sha256"], f"original {original.name} is unchanged")
    report = {"rpe_version": run(out, new, "--version").stdout.strip(), "platform": sys.platform}

    if args.migrated:
        # A copy of the pristine catalog that the installed app already opened.
        catalog = args.migrated.resolve()
    else:
        work = out / "work"
        work.mkdir()
        catalog = work / CATALOG
        shutil.copy2(pristine, catalog)
        rpe(out, new, catalog, "catalog", "check")
    version = schema_version(catalog)
    report["upgraded_schema"] = version
    check(version == 8, f"upgraded to format 8 (found {version})")
    report["new_tables"] = same_records(expected, catalog, "after upgrade")
    rpe(out, new, catalog, "catalog", "check", "--deep")

    backups = premigration_backups(catalog)
    if not check(len(backups) == 1, f"one pre-upgrade backup ({len(backups)})"):
        return finish(out, report)
    backup = backups[0]
    report["backup"] = str(backup)
    check(schema_version(backup) == 7, "the backup is still format 7")
    same_records(expected, backup, "pre-upgrade backup")

    exports_dir = out / "exports"
    exports_dir.mkdir()
    report["exports"] = [
        compare_export(a["id"], a["export"], export(out, new, catalog, a["id"], exports_dir),
                       base / "exports", exports_dir)
        for a in manifest["assets"]
    ]
    for asset in manifest["assets"]:
        rpe(out, new, catalog, "info", asset["id"])

    ids = [str(a["id"]) for a in manifest["assets"][:3]]
    report["collections"] = run(out, args.collections.resolve(), catalog, *ids).stdout.splitlines()
    rpe(out, new, catalog, "catalog", "check", "--deep")
    listed = tables(catalog)
    check(len(listed["collections"]) == 2 and len(listed["collection_assets"]) == len(ids),
          "collections added after the upgrade are present on reopen")
    same_records(expected, catalog, "after adding collections")

    old_refuses(out, old, catalog, "format 8")

    # The first V2 save, on its own copy.
    v2_dir = out / "v2"
    v2_dir.mkdir()
    v2 = v2_dir / CATALOG
    shutil.copy2(catalog, v2)
    rpe(out, new, v2, "develop", "set", ids[0], "--upgrade-v2", "--exposure", "0.1")
    check(schema_version(v2) == 10, "the first V2 save moves to format 10")
    before_v2 = premigration_backups(v2)
    check(len(before_v2) == 1 and schema_version(before_v2[0]) == 8, "and backs up format 8 first")
    old_refuses(out, old, v2, "format 10")

    # Roll back: restore the pre-upgrade backup somewhere else and use 0.5.0.
    restored_dir = out / "restored"
    restored_dir.mkdir()
    restored = restored_dir / CATALOG
    migrated_before = sha256(catalog)
    rpe(out, old, restored, "catalog", "restore", "--from", backup)
    rpe(out, old, restored, "catalog", "check", "--deep")
    check(schema_version(restored) == 7, "the restored catalog is format 7")
    same_records(expected, restored, "restored in 0.5.0")
    check("collections" not in tables(restored), "post-upgrade collections are only in the newer catalog")
    restored_exports = out / "restored-exports"
    restored_exports.mkdir()
    for a in manifest["assets"]:
        info = rpe(out, old, restored, "info", a["id"]).stdout
        check(info == a["info"], f"restored asset {a['id']}: 0.5.0 shows the same details")
        again = export(out, old, restored, a["id"], restored_exports)
        check(again.get("pixel_sha256") == a["export"].get("pixel_sha256"),
              f"restored asset {a['id']}: 0.5.0 exports the same pixels")
    check(sha256(catalog) == migrated_before, "restoring elsewhere left the upgraded catalog alone")
    finish(out, report)


def finish(out, report):
    report.update(failures=failures, needs_review=review)
    (out / "report.json").write_text(json.dumps(report, indent=1), encoding="utf-8")
    print(f"report: {out / 'report.json'}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    build = commands.add_parser("baseline", help="build the 0.5.0 catalog")
    build.add_argument("--rpe", type=Path, required=True, help="the 0.5.0 rpe binary")
    build.add_argument("--rpe-commit", required=True)
    build.add_argument("--seed", type=Path, required=True, help="the built seed_v050 example")
    build.add_argument("--samples", type=Path, required=True)
    build.add_argument("--out", type=Path, required=True)
    build.set_defaults(action=baseline)
    again = commands.add_parser("rehearse", help="upgrade a copy and roll it back")
    again.add_argument("--baseline", type=Path, required=True)
    again.add_argument("--rpe", type=Path, required=True, help="the candidate rpe binary")
    again.add_argument("--collections", type=Path, required=True,
                       help="the built rehearsal_collections example")
    again.add_argument("--old-rpe", type=Path, required=True)
    again.add_argument("--migrated", type=Path,
                       help="a copy of pristine/catalog.rpedb the installed app already opened")
    again.add_argument("--out", type=Path, required=True)
    again.set_defaults(action=rehearse)
    args = parser.parse_args()
    args.action(args)
    for item in review:
        print(f"REVIEW {item}")
    print(f"{len(failures)} failure(s), {len(review)} export difference(s)")
    sys.exit(1 if failures else 3 if review else 0)


if __name__ == "__main__":
    main()
