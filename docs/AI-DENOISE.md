# AI denoise

AI denoise is opt-in. The Develop setting is persisted in the catalog, and
the GUI and `rpe render` share the same full-resolution tiled plate path.

Set `RPE_AI_FDNCNN_MODEL` to a compiled Core ML FDnCNN model package before
enabling the control:

```sh
export RPE_AI_FDNCNN_MODEL=/path/to/fdncnn_color.mlmodelc
rpe render <asset-id>
```

The model must accept `image` (`1x3x256x256`) and `sigma` (`1x1x256x256`)
inputs and return a three-channel residual. Tiles use a 32-pixel overlap and
the residual is subtracted before the Amount blend. AI denoise is intentionally
restricted to full-resolution renders; proxy/downsampled previews remain on
the normal pipeline.

## Redistributable model option

Qualcomm publishes a 2.12 MB grayscale DnCNN checkpoint under MIT terms. It is
appropriate for this feature's lightweight fallback: the bridge detects the
one-channel Core ML model and runs it independently for R, G, and B.

Download the ONNX asset from the [Qualcomm DnCNN model card](https://huggingface.co/qualcomm/DnCNN),
then convert it without adding the weights to this repository:

```sh
python scripts/export_qualcomm_dncnn_coreml.py dncnn.onnx dncnn.mlpackage
xcrun coremlcompiler compile dncnn.mlpackage .
export RPE_AI_FDNCNN_MODEL=/path/to/dncnn.mlmodelc
```

The color FDnCNN exporter remains available for higher-quality, user-supplied
models. Record model provenance and retain the MIT notice when bundling the
Qualcomm checkpoint in a release.
