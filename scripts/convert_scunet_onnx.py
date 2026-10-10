#!/usr/bin/env python3
"""Create a standalone SCUNet ONNX file for diagnostic conversion experiments.

Model provenance
----------------
The input pair is Heliosoph/scunet-onnx revision
6d11417ee2fbcc73783c502a238ac115097754fe, re-exported under Apache-2.0
from cszn/SCUNet's published ``scunet_color_real_psnr.pth`` checkpoint.
The model card records PyTorch 2.4, opset 17, and the upstream checkpoint
provenance. This script changes no operators or weights: it fixes the dynamic
image dimensions to 512 and embeds the external tensor sidecar in one ONNX
file. The application loads the original graph and external weights directly,
with fixed dimensions supplied to ONNX Runtime; it does not use this output.

Keep ``MODEL_REVISION`` and the input digests aligned with
``rpe_ai::denoise::{GRAPH, WEIGHTS}``. Output digests identify diagnostic files;
they are not the application's download pins.
"""

from __future__ import annotations

import argparse
import hashlib
from pathlib import Path

import onnx

MODEL_REVISION = "6d11417ee2fbcc73783c502a238ac115097754fe"
GRAPH_SHA256 = "231be201ab413dbc999d7951caa9844846b93a12a40a41e037d6b5888ed4e88c"
DATA_SHA256 = "98825ea1210b641c71e5f052f582c70c49fd44b35387ebe2c034268c17df3feb"
SIDE = 512


def digest(path: Path) -> str:
    hasher = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            hasher.update(chunk)
    return hasher.hexdigest()


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("input", type=Path, help="scunet_color_real_psnr.onnx")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()

    sidecar = args.input.with_suffix(args.input.suffix + ".data")
    observed = (digest(args.input), digest(sidecar))
    expected = (GRAPH_SHA256, DATA_SHA256)
    if observed != expected:
        raise SystemExit(
            "input digest mismatch; expected the pinned Heliosoph export at "
            f"{MODEL_REVISION}, got graph={observed[0]} data={observed[1]}"
        )

    model = onnx.load(args.input, load_external_data=True)
    for value_info in (*model.graph.input, *model.graph.output):
        dims = value_info.type.tensor_type.shape.dim
        if len(dims) != 4:
            raise SystemExit(f"expected NCHW rank 4 for {value_info.name!r}")
        dims[0].dim_value = 1
        dims[2].dim_value = SIDE
        dims[3].dim_value = SIDE

    onnx.checker.check_model(model, full_check=True)
    onnx.save_model(model, args.output, save_as_external_data=False)
    print(f"revision={MODEL_REVISION}")
    print(f"sha256={digest(args.output)}")
    print(f"bytes={args.output.stat().st_size}")


if __name__ == "__main__":
    main()
