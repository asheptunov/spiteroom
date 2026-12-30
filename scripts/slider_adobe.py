"""Lossless Camera Raw reference renders for the synthetic slider charts."""
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from render_lightroom_cases import BATCH, embed, photoshop_command, quoted, sidecar
from slider_settings import CASES

# Do not depend on the user's current raw defaults, a camera-specific DCP,
# or a previous open document. Request sRGB explicitly for the Lab scorer.
DEFAULTS = dict(Version="19.1", ProcessVersion="15.4", HasSettings="True", WhiteBalance="As Shot",
                Exposure2012="0.00", Contrast2012=0, Highlights2012=0, Shadows2012=0, Whites2012=0,
                Blacks2012=0, Texture=0, Clarity2012=0, Dehaze=0, Vibrance=0, Saturation=0,
                Sharpness=40, SharpenRadius="1.0", SharpenDetail=25, SharpenEdgeMasking=0,
                LuminanceSmoothing=0, LuminanceNoiseReductionDetail=50, LuminanceNoiseReductionContrast=0,
                ColorNoiseReduction=25, ColorNoiseReductionDetail=50, ColorNoiseReductionSmoothness=50,
                ColorGradeBlending=50, SplitToningBalance=0, ToneCurveName2012="Linear")
CURVES = "".join(f"<crs:ToneCurvePV2012{channel}><rdf:Seq><rdf:li>0, 0</rdf:li>"
                 f"<rdf:li>255, 255</rdf:li></rdf:Seq></crs:ToneCurvePV2012{channel}>"
                 for channel in ("", "Red", "Green", "Blue"))

SCRIPT = """
(function (input, output) {
  var saved = app.displayDialogs;
  try {
    app.displayDialogs = DialogModes.NO;
    var files = new Folder(input).getFiles(/\\.dng$/i);
    var opts = new CameraRAWOpenOptions();
    opts.settings = CameraRAWSettingsType.SELECTEDIMAGE;
    opts.bitsPerChannel = BitsPerChannelType.EIGHT;
    opts.colorSpace = ColorSpaceType.SRGB;
    for (var i = 0; i < files.length; i++) {
      var name = decodeURI(files[i].name).replace(/\\.dng$/i, '.png');
      var doc = app.open(files[i], opts);
      try {
        doc.saveAs(new File(output + '/' + name), new PNGSaveOptions(), true, Extension.LOWERCASE);
      } finally {
        doc.close(SaveOptions.DONOTSAVECHANGES);
      }
    }
  } finally {
    app.displayDialogs = saved;
  }
})(%s, %s);
"""


def adobe(source, out, names, application):
    """Embed settings in disposable DNG copies. Leave only the PNG results."""
    for i in range(0, len(names), BATCH):
        batch = names[i:i+BATCH]
        with TemporaryDirectory() as temp:
            folder = Path(temp)
            for name in batch:
                copy = folder / f"{name}.dng"
                shutil.copyfile(source, copy)
                embed(copy, sidecar(DEFAULTS, CURVES, CASES[name]))
            script = folder / "run.jsx"
            script.write_text(SCRIPT % (quoted(folder), quoted(out)), encoding="utf8")
            subprocess.run(photoshop_command(script, application), check=True, timeout=1200)
            for name in batch:
                if not (out / f"{name}.png").is_file():
                    raise RuntimeError(f"Camera Raw did not render {out.name}/{name}")
