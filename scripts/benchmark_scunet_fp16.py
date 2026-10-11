#!/usr/bin/env python3
"""Prepare a diagnostic FP16 SCUNet graph from the pinned model pair.

Requires onnx and onnxconverter-common. Keeps application inputs/outputs FP32;
internal operations use FP16 except the converter's default block list. Does
not change the app's graph, download pins, or installed models. Conversion can
change numerical results, so benchmark and compare images before adopting it.
"""
from __future__ import annotations
import argparse
import hashlib
from pathlib import Path
import onnx
from onnxconverter_common import float16
from convert_scunet_onnx import GRAPH_SHA256, DATA_SHA256, MODEL_REVISION, SIDE, digest


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path, help="Pinned scunet_color_real_psnr.onnx")
    parser.add_argument("output", type=Path, help="New diagnostic model, outside installed model directory")
    args = parser.parse_args()
    sidecar = args.input.with_suffix(args.input.suffix + ".data")
    if (digest(args.input), digest(sidecar)) != (GRAPH_SHA256, DATA_SHA256):
        raise SystemExit("input hashes do not match the pinned SCUNet model pair")
    if args.output.resolve().parent == args.input.resolve().parent:
        raise SystemExit("keep diagnostic output outside the source model directory")
    if args.output.resolve() in (args.input.resolve(), sidecar.resolve()) or args.output.exists():
        raise SystemExit("refusing to overwrite an input or existing output")
    model = onnx.load(args.input, load_external_data=True)
    for value in (*model.graph.input, *model.graph.output):
        dims = value.type.tensor_type.shape.dim
        if len(dims) != 4:
            raise SystemExit(f"expected rank-four NCHW input/output for {value.name}")
        dims[0].dim_value = 1
        dims[2].dim_value = SIDE
        dims[3].dim_value = SIDE
    model = float16.convert_float_to_float16(model, keep_io_types=True)
    onnx.checker.check_model(model, full_check=True)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    onnx.save_model(model, args.output, save_as_external_data=False)
    print(f"revision={MODEL_REVISION}")
    print(f"sha256={hashlib.sha256(args.output.read_bytes()).hexdigest()}")
    print(f"bytes={args.output.stat().st_size}")


if __name__ == "__main__":
    main()
