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

The repository does not redistribute third-party weights. Before bundling a
generated model, review the upstream weight and training-data terms and record
the provenance in the release artifacts.
