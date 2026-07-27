#!/usr/bin/env python3
"""Export the ADE20K semantic segmentation model pinned by `rpe_ai::SEMANTIC_MODEL`.

The upstream release ships PyTorch checkpoints, not ONNX, so the artifact we pin
is produced here. Keep this script alongside the spec: the pinned SHA-256 is only
meaningful if the export is reproducible.

    python3 -m venv .venv && .venv/bin/pip install torch onnx
    .venv/bin/python scripts/export-semantic-onnx.py --out ade20k-resnet50-ppm.onnx
    shasum -a 256 ade20k-resnet50-ppm.onnx   # must match SEMANTIC_MODEL.sha256

Source: MIT CSAIL `semantic-segmentation-pytorch` (BSD-3-Clause), checkpoint
`ade20k-resnet50dilated-ppm_deepsup`. NOTE: the ADE20K *images* the checkpoint was
trained on are licensed for non-commercial research/education only
(https://ade20k.csail.mit.edu/terms/); see SEMANTIC_MODEL's doc comment.

The exported graph fuses encoder + decoder and emits `[1, 150, SIDE, SIDE]`
**probabilities** — the decoder's `use_softmax=True` path already interpolates to
the output grid and softmaxes, so consumers only sum the class planes they want.
"""

import argparse
import os
import subprocess
import sys
import urllib.request

import torch
import torch.nn as nn

REPO = "https://github.com/CSAILVision/semantic-segmentation-pytorch.git"
# Pinned so a re-export uses the same model definitions.
REPO_COMMIT = "6353bf0"
BASE = "http://sceneparsing.csail.mit.edu/model/pytorch/ade20k-resnet50dilated-ppm_deepsup"

# The PPM decoder adaptive-pools at scales 1/2/3/6 over a SIDE/8 feature map, so
# SIDE/8 must be divisible by 6: 512/8 = 64 fails to export at all, 576/8 = 72 works.
SIDE = 576
NUM_CLASSES = 150
FC_DIM = 2048


class SegNet(nn.Module):
    """Encoder + decoder as one graph, so the ONNX has a single input/output."""

    def __init__(self, encoder, decoder, side):
        super().__init__()
        self.encoder = encoder
        self.decoder = decoder
        self.side = side

    def forward(self, x):
        feats = self.encoder(x, return_feature_maps=True)
        return self.decoder(feats, segSize=(self.side, self.side))


def fetch(url, path):
    if os.path.exists(path):
        return
    print(f"downloading {url}")
    urllib.request.urlretrieve(url, path)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default="ade20k-resnet50-ppm.onnx")
    ap.add_argument("--workdir", default=".semantic-export")
    args = ap.parse_args()

    os.makedirs(args.workdir, exist_ok=True)
    src = os.path.join(args.workdir, "csail")
    if not os.path.isdir(src):
        subprocess.run(["git", "clone", "--quiet", REPO, src], check=True)
        subprocess.run(["git", "-C", src, "checkout", "--quiet", REPO_COMMIT], check=True)
    sys.path.insert(0, src)
    from mit_semseg.models import ModelBuilder  # noqa: E402  (needs the clone first)

    enc_path = os.path.join(args.workdir, "encoder.pth")
    dec_path = os.path.join(args.workdir, "decoder.pth")
    fetch(f"{BASE}/encoder_epoch_20.pth", enc_path)
    fetch(f"{BASE}/decoder_epoch_20.pth", dec_path)

    encoder = ModelBuilder.build_encoder(
        arch="resnet50dilated", fc_dim=FC_DIM, weights=enc_path
    )
    decoder = ModelBuilder.build_decoder(
        arch="ppm_deepsup",
        fc_dim=FC_DIM,
        num_class=NUM_CLASSES,
        weights=dec_path,
        use_softmax=True,
    )
    net = SegNet(encoder, decoder, SIDE).eval()

    dummy = torch.randn(1, 3, SIDE, SIDE)
    with torch.no_grad():
        out = net(dummy)
    assert tuple(out.shape) == (1, NUM_CLASSES, SIDE, SIDE), out.shape
    total = out[0, :, 0, 0].sum().item()
    assert abs(total - 1.0) < 1e-3, f"output should already be softmaxed, got {total}"

    torch.onnx.export(
        net,
        (dummy,),
        args.out,
        input_names=["input"],
        output_names=["probs"],
        opset_version=17,
        dynamo=False,
    )
    print(f"exported {args.out} ({os.path.getsize(args.out)} bytes)")


if __name__ == "__main__":
    main()
