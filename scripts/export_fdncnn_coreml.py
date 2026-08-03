#!/usr/bin/env python3
"""Export the published color FDnCNN MATLAB weights to a Core ML package.

The upstream weights are downloaded separately from cszn/DnCNN. This script
does not fetch or redistribute them; callers must review the upstream terms
before packaging the generated model with an application.
"""

from __future__ import annotations

import argparse
from pathlib import Path

import h5py
import numpy as np
import torch
import torch.nn as nn
import coremltools as ct


class FDnCNN(nn.Module):
    def __init__(self, layers: list[nn.Module]) -> None:
        super().__init__()
        self.layers = nn.ModuleList(layers)

    def forward(self, image: torch.Tensor, sigma: torch.Tensor) -> torch.Tensor:
        value = torch.cat((image, sigma), 1)
        for layer in self.layers:
            value = layer(value)
        return value


def matlab_text(dataset: h5py.Dataset) -> str:
    return "".join(chr(value) for value in np.array(dataset).reshape(-1))


def load_layers(path: Path) -> list[nn.Module]:
    layers: list[nn.Module] = []
    with h5py.File(path) as source:
        for reference in source["net/layers"][:].reshape(-1):
            layer = source[reference]
            kind = matlab_text(layer["type"])
            if kind == "conv":
                weights = layer["weights"][:].reshape(-1)
                kernel = np.array(source[weights[0]], dtype=np.float32)
                bias = np.array(source[weights[1]], dtype=np.float32).reshape(-1)
                convolution = nn.Conv2d(kernel.shape[1], kernel.shape[0], 3, padding=1)
                convolution.weight.data.copy_(torch.from_numpy(kernel))
                convolution.bias.data.copy_(torch.from_numpy(bias))
                layers.append(convolution)
            elif kind == "relu":
                layers.append(nn.ReLU())
    return layers


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("weights", type=Path, help="FDnCNN_color.mat from cszn/DnCNN")
    parser.add_argument("output", type=Path, help="destination .mlpackage")
    args = parser.parse_args()

    model = FDnCNN(load_layers(args.weights)).eval()
    traced = torch.jit.trace(
        model,
        (torch.rand(1, 3, 256, 256), torch.full((1, 1, 256, 256), 25 / 255)),
    )
    converted = ct.convert(
        traced,
        inputs=[
            ct.TensorType(name="image", shape=(1, 3, 256, 256)),
            ct.TensorType(name="sigma", shape=(1, 1, 256, 256)),
        ],
        minimum_deployment_target=ct.target.macOS13,
        compute_precision=ct.precision.FLOAT16,
    )
    converted.save(args.output)


if __name__ == "__main__":
    main()
