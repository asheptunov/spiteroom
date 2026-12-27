#!/usr/bin/env python3
"""Stage verified SCUNet model files for Windows and Mac, converting to FP16 on Windows.

Windows build-time dependencies only: onnx==1.23.2, onnxconverter-common==1.16.0,
numpy==2.5.3. The installed application has no Python dependency.
"""
import argparse
import shutil
import hashlib
from pathlib import Path
import urllib.request
import warnings

REVISION = "6d11417ee2fbcc73783c502a238ac115097754fe"
PINS = {
    "scunet_color_real_psnr.onnx": "231be201ab413dbc999d7951caa9844846b93a12a40a41e037d6b5888ed4e88c",
    "scunet_color_real_psnr.onnx.data": "98825ea1210b641c71e5f052f582c70c49fd44b35387ebe2c034268c17df3feb",
}
OUTPUT_SHA = "6ab5f92c932e1a7d8eed0a713fa3d5e6fa9145c6c51dd21d3f2d5e75e0d00161"


def digest(path):
    with path.open("rb") as stream:
        digestor = hashlib.sha256()
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digestor.update(chunk)
        return digestor.hexdigest()


def prepare(source, output):
    source, output = source.resolve(), output.resolve()
    if output.parent == source or output.name != "scunet-fp16.onnx":
        raise ValueError("Use a separate output directory and the pinned scunet-fp16.onnx name")
    stage_base(source, output.parent)
    if output.exists():
        if digest(output) != OUTPUT_SHA:
            raise ValueError("Refusing to overwrite a different graph")
        return
    convert(source, output)


def stage_base(source, destination):
    """Both installers use the same pinned pair, including when FP16 is cached."""
    if source.resolve() == destination.resolve():
        raise ValueError("Use a separate staging directory")
    source.mkdir(parents=True, exist_ok=True)
    for name, expected in PINS.items():
        path = source / name
        if not path.exists():
            temporary = source / (name + ".download")
            try:
                urllib.request.urlretrieve(f"https://huggingface.co/Heliosoph/scunet-onnx/resolve/{REVISION}/{name}", temporary)
                if digest(temporary) != expected:
                    raise ValueError(f"Invalid source graph/weights: {name}")
                temporary.rename(path)
            finally:
                temporary.unlink(missing_ok=True)
        if digest(path) != expected:
            raise ValueError(f"Invalid source graph/weights: {name}")
    destination.mkdir(parents=True, exist_ok=True)
    for name, expected in PINS.items():
        target = destination / name
        if target.exists():
            if digest(target) != expected:
                raise ValueError(f"Refusing to replace a different model: {name}")
            continue
        shutil.copyfile(source / name, target)
        if digest(target) != expected:
            raise ValueError(f"Incorrect staged model: {name}")


def convert(source, output):
    import onnx
    from onnxconverter_common import float16
    model = onnx.load(source / "scunet_color_real_psnr.onnx")
    onnx.external_data_helper.convert_model_from_external_data(model)
    for tensor in list(model.graph.input) + list(model.graph.output):
        for dim, value in zip(tensor.type.tensor_type.shape.dim, [1, 3, 512, 512]):
            dim.ClearField("dim_param")
            dim.dim_value = value
    with warnings.catch_warnings():
        # The pinned conversion's small-value clipping is already part of the accepted graph.
        warnings.filterwarnings("ignore", category=UserWarning, module="onnxconverter_common.float16")
        converted = float16.convert_float_to_float16(model, keep_io_types=True)
    output.parent.mkdir(parents=True, exist_ok=True)
    temporary = output.with_suffix(".preparing")
    try:
        onnx.save(converted, temporary)
        if digest(temporary) != OUTPUT_SHA:
            raise ValueError("Conversion differs from the photographically accepted graph")
        temporary.rename(output)
    finally:
        temporary.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--output", type=Path)
    mode.add_argument("--base-only", type=Path)
    args = parser.parse_args()
    if args.base_only:
        stage_base(args.source, args.base_only)
        return
    prepare(args.source, args.output)
    print(f"Verified SCUNet FP16 bundle graph: {args.output} ({OUTPUT_SHA})")


if __name__ == "__main__":
    main()
