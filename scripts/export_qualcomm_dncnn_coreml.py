#!/usr/bin/env python3
"""Export Qualcomm's MIT-licensed grayscale DnCNN checkpoint to Core ML.

The ONNX checkpoint is available from the Qualcomm DnCNN model card. It is
not downloaded or redistributed by this repository. The Rust/Swift bridge can
run this one-channel model independently for each RGB channel.
"""

from __future__ import annotations

import argparse
from pathlib import Path

import coremltools as ct
import onnx
import torch
import torch.nn as nn
from onnx import numpy_helper


def export(weights: Path, output: Path) -> None:
    graph = onnx.load(weights)
    initializers = {item.name: numpy_helper.to_array(item) for item in graph.graph.initializer}
    layers: list[nn.Module] = []
    for index in range(0, 33, 2):
        kernel = initializers[f"model.model.{index}.weight"]
        bias = initializers[f"model.model.{index}.bias"]
        convolution = nn.Conv2d(kernel.shape[1], kernel.shape[0], 3, padding=1)
        convolution.weight.data.copy_(torch.from_numpy(kernel.copy()))
        convolution.bias.data.copy_(torch.from_numpy(bias.copy()))
        layers.append(convolution)
        if index < 32:
            layers.append(nn.ReLU())

    model = nn.Sequential(*layers).eval()
    traced = torch.jit.trace(model, torch.rand(1, 1, 256, 256))
    converted = ct.convert(
        traced,
        inputs=[ct.TensorType(name="image", shape=(1, 1, 256, 256))],
        minimum_deployment_target=ct.target.macOS13,
        compute_precision=ct.precision.FLOAT16,
    )
    converted.save(output)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("weights", type=Path, help="Qualcomm DnCNN ONNX checkpoint")
    parser.add_argument("output", type=Path, help="destination .mlpackage")
    args = parser.parse_args()
    export(args.weights, args.output)


if __name__ == "__main__":
    main()
