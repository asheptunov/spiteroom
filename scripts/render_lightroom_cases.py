#!/usr/bin/env python3
"""Render Lightroom references with Photoshop's Camera Raw, without exporting by hand (#704).

    python scripts/render_lightroom_cases.py SET --case "shadows.*" [--photo ID]...

Writes the settings of each case next to a copy of the RAW file, lets Photoshop open it, and saves
SET/References/<case>/<photo>.jpg. Files that exist are skipped, so a stopped run can go on later.
Settings start from the photo's own Lightroom export in SET/Exports/default. Needs Python 3.11+ and
Photoshop on Windows or macOS. Camera Raw must read sidecar files. Keep the results private.
"""
import argparse
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys

from lightroom_cases import CASES, MASKS, PhotoSet, select

BATCH = 8
SCRIPT = """
(function (inDir, outDir, quality) {
  app.displayDialogs = DialogModes.NO;
  var log = [], files = new Folder(inDir).getFiles(/\\.(arw|raf|dng|nef|cr2|cr3)$/i);
  for (var i = 0; i < files.length; i++) {
    var name = decodeURI(files[i].name).replace(/\\.[^.]+$/, '');
    try {
      var open = new CameraRAWOpenOptions();
      open.settings = CameraRAWSettingsType.SELECTEDIMAGE;
      open.bitsPerChannel = BitsPerChannelType.EIGHT;
      open.colorSpace = ColorSpaceType.SRGB;
      var doc = app.open(files[i], open), save = new JPEGSaveOptions();
      save.quality = quality;
      save.embedColorProfile = true;
      save.formatOptions = FormatOptions.STANDARDBASELINE;
      doc.saveAs(new File(outDir + '/' + name + '.jpg'), save, true, Extension.LOWERCASE);
      doc.close(SaveOptions.DONOTSAVECHANGES);
    } catch (e) { log.push(name + ': ' + e); }
  }
  app.purge(PurgeTarget.ALLCACHES);
  return log.join('\\n');
})(%s, %s, %d);
"""


def sidecar(settings, inner, case):
    """The XMP packet of one case."""
    attributes = {**settings, **{k: str(v) for k, v in case.settings.items()}}
    if case.curve:
        channel, points = case.curve
        tag = f"crs:ToneCurvePV2012{channel}"
        seq = "".join(f"<rdf:li>{x}, {y}</rdf:li>" for x, y in points)
        inner, count = re.subn(rf"<{tag}>.*?</{tag}>", f"<{tag}><rdf:Seq>{seq}</rdf:Seq></{tag}>",
                               inner, count=1, flags=re.S)
        if not count:
            raise ValueError(f"the default export has no {tag}")
    if case.mask:
        local = " ".join(f'crs:{k}="{v}"' for k, v in case.local.items())
        inner = (
            '<crs:MaskGroupBasedCorrections><rdf:Seq><rdf:li><rdf:Description crs:What="Correction" '
            'crs:CorrectionAmount="1" crs:CorrectionActive="true" crs:CorrectionName="Mask 1" '
            f'crs:CorrectionSyncID="A1B2C3D4E5F60718293A4B5C6D7E8F90" {local}><crs:CorrectionMasks><rdf:Seq>'
            f"{MASKS[case.mask][0]}</rdf:Seq></crs:CorrectionMasks></rdf:Description></rdf:li></rdf:Seq>"
            "</crs:MaskGroupBasedCorrections>") + inner
    listed = "\n".join(f'   crs:{k}="{v}"' for k, v in attributes.items())
    return ('<x:xmpmeta xmlns:x="adobe:ns:meta/">\n'
            ' <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">\n'
            '  <rdf:Description rdf:about=""\n    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"\n'
            f"{listed}>\n   {inner}</rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n")


def embed(path, xmp):
    """DNG files carry their settings inside. Append the packet and point tag 700 to it."""
    data = bytearray(path.read_bytes())
    order = "<" if data[:2] == b"II" else ">"
    directory, = struct.unpack_from(order + "I", data, 4)
    count, = struct.unpack_from(order + "H", data, directory)
    packet = ('<?xpacket begin="\ufeff" id="W5M0MpCehiHzreSzNTczkc9d"?>\n' + xmp + '<?xpacket end="w"?>').encode()
    data += b"\0" * (len(data) % 2)
    for i in range(count):
        at = directory + 2 + 12 * i
        if struct.unpack_from(order + "H", data, at)[0] == 700:
            struct.pack_into(order + "HHII", data, at, 700, 1, len(packet), len(data))
            path.write_bytes(data + packet)
            return
    raise ValueError(f"{path.name} has no settings tag")


def prepare(photo_set, photo, name, folder):
    raw = photo_set.raw(photo)
    copy = folder / f"{photo}_{name}{raw.suffix}"
    xmp = sidecar(*photo_set.settings(photo), CASES[name])
    if raw.suffix.lower() == ".dng":
        shutil.copyfile(raw, copy)
        embed(copy, xmp)
        return
    try:
        os.link(raw, copy)
    except OSError:  # another drive, or a file system without hard links
        shutil.copyfile(raw, copy)
    copy.with_suffix(".xmp").write_text(xmp, encoding="utf8", newline="\n")


def photoshop_command(script, application=None):
    """The command that runs a script file in Photoshop."""
    if sys.platform == "darwin":
        target = f'application "{application}"' if application else 'application id "com.adobe.Photoshop"'
        return ["osascript", "-e", "with timeout of 1200 seconds",
                "-e", f"tell {target} to do javascript (read POSIX file {quoted(script)} as «class utf8»)",
                "-e", "end timeout"]
    if sys.platform != "win32":
        raise SystemExit("Photoshop runs on Windows and macOS only")
    runner = Path(script).with_suffix(".vbs")
    runner.write_text(f'WScript.Echo CreateObject("{application or windows_application()}")'
                      ".DoJavaScriptFile(WScript.Arguments(0))\n")
    return ["cscript", "//nologo", str(runner), str(script)]


def windows_application():
    """Newest registered Photoshop. Some installers register only the name with a version number."""
    import winreg
    names, i = [], 0
    try:
        while True:
            names.append(winreg.EnumKey(winreg.HKEY_CLASSES_ROOT, i))
            i += 1
    except OSError:
        pass
    versions = [int(m[1]) for n in names if (m := re.fullmatch(r"Photoshop\.Application\.(\d+)", n))]
    if not versions:
        raise SystemExit("Photoshop is not installed")
    return f"Photoshop.Application.{max(versions)}"


def quoted(path):
    return '"' + Path(path).as_posix().replace('"', '\\"') + '"'


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("root", type=Path, metavar="SET")
    parser.add_argument("--case", default=".*", help="regular expression for whole case names")
    parser.add_argument("--photo", action="append", default=[])
    parser.add_argument("--out", type=Path, help="default: SET/References")
    parser.add_argument("--photoshop", help="application name (macOS) or ProgID (Windows), if several are installed")
    parser.add_argument("--keep-free-gb", type=float, default=50, help="stop when less disk space is free")
    args = parser.parse_args()
    photo_set, out = PhotoSet(args.root), (args.out or args.root / "References").resolve()
    todo = [(c, p) for c, p in select(photo_set, args.case, args.photo) if not (out / c / f"{p}.jpg").exists()]
    todo.sort(key=lambda job: CASES[job[0]].quality)
    print(len(todo), "to render", flush=True)
    out.mkdir(parents=True, exist_ok=True)
    work = out / "work"
    failed = 0
    while todo:
        if shutil.disk_usage(out).free < args.keep_free_gb * 1e9:
            raise SystemExit(f"stopped: less than {args.keep_free_gb:g} GB free")
        quality = CASES[todo[0][0]].quality
        batch = [job for job in todo[:BATCH] if CASES[job[0]].quality == quality]
        todo = todo[len(batch):]
        try:
            work.mkdir()
        except FileExistsError:
            raise SystemExit(f"{work} exists: another run is active, or one was interrupted. Delete it if none is.")
        try:
            (work / "in").mkdir()
            (work / "out").mkdir()
            for name, photo in batch:
                prepare(photo_set, photo, name, work / "in")
            script = work / "run.jsx"
            script.write_text(SCRIPT % (quoted(work / "in"), quoted(work / "out"), quality), encoding="utf8")
            result = subprocess.run(photoshop_command(script, args.photoshop), capture_output=True, text=True,
                                    timeout=1200)
            good = 0
            for name, photo in batch:
                image = work / "out" / f"{photo}_{name}.jpg"
                if image.exists():
                    (out / name).mkdir(exist_ok=True)
                    image.replace(out / name / f"{photo}.jpg")
                    good += 1
            failed += len(batch) - good
            if good < len(batch):
                print((result.stdout + result.stderr).strip(), file=sys.stderr)
            if not good:
                raise SystemExit("Photoshop rendered nothing")
        finally:
            shutil.rmtree(work, ignore_errors=True)
        print(len(todo), "left", flush=True)
    return failed > 0


if __name__ == "__main__":
    raise SystemExit(main())
