"""Diagnostic ONNX comparisons using inputs from the denoise_exchange example.

Install exactly one ONNX Runtime wheel per process. CUDA dependencies and the
TensorRT RTX plugin are isolated experimental dependencies, not app dependencies.
"""
import argparse
import collections
import hashlib
import json
import os
from pathlib import Path
import statistics
import time
import ctypes

# Keep native-provider failure reporting console-free in this Windows diagnostic.
ctypes.windll.kernel32.SetErrorMode(0x0001 | 0x0002)

import numpy as np
import onnxruntime as ort
from PIL import Image
from monitor_memory import Monitor


def origins(length, side, stride):
    return [p for p in range(0, length, stride)
            if p == 0 or p - stride + side < length]


def camera_to_srgb(image, metadata):
    srgb_xyz = np.array([[0.4124564,0.3575761,0.1804375],
                         [0.2126729,0.7151522,0.0721750],
                         [0.0193339,0.1191920,0.9503041]], dtype=np.float32)
    rgb_cam = np.asarray(metadata["camera_matrix"], dtype=np.float32) @ srgb_xyz
    rgb_cam /= rgb_cam.sum(axis=1, keepdims=True)
    wb = np.asarray(metadata["wb"][:3], dtype=np.float32) / metadata["wb"][1]
    linear = np.clip((image*wb) @ np.linalg.inv(rgb_cam).T, 0, 1)
    return np.where(linear <= 0.0031308, 12.92*linear, 1.055*linear**(1/2.4)-0.055)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("graph", type=Path)
    parser.add_argument("input", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--provider", choices=["cuda", "dml", "trt", "cpu"], required=True)
    parser.add_argument("--plugin", type=Path)
    parser.add_argument("--raw", action="store_true")
    parser.add_argument("--crop", help="x,y,width,height in full-resolution pixels")
    parser.add_argument("--trials", type=int, default=3)
    parser.add_argument("--profile", action="store_true")
    parser.add_argument("--prediction", action="store_true", help="Save full float prediction for Rust rendering")
    parser.add_argument("--runtime-cache", type=Path)
    parser.add_argument("--cuda-graph", action="store_true")
    parser.add_argument("--compile-context", type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    metadata = json.loads((args.input / "metadata.json").read_text())
    h, w = metadata["height"], metadata["width"]
    prep = time.perf_counter()
    if args.raw:
        sh, sw = metadata["sensor_height"], metadata["sensor_width"]
        mosaic = np.memmap(args.input / "sensor.u16", dtype="<u2", mode="r", shape=(sh, sw))
        x, y, cw, ch = metadata["crop"]
        assert (cw, ch) == (w, h) and x % 2 == y % 2 == 0
        # The tested Sony files are RGGB. Reject rather than guess another CFA orientation.
        assert metadata["cfa"] == "RGGB", metadata["cfa"]
        channels = []
        for i, j in [(0, 0), (0, 1), (1, 0), (1, 1)]:
            black = metadata["black"][(i * 2 + j) % len(metadata["black"])]
            plane = mosaic[y+i:y+ch:2, x+j:x+cw:2].astype(np.float32)
            channels.append(np.clip((plane - black) / (metadata["white"] - black), 0, 1))
        source = np.stack(channels, axis=-1)
        scale = 2
    else:
        source = np.memmap(args.input / "srgb.f32", dtype="<f4", mode="r", shape=(h, w, 3))
        scale = 1
    crop = None
    if args.crop:
        x, y, cw, ch = map(int, args.crop.split(","))
        assert all(v % scale == 0 for v in [x, y, cw, ch])
        crop = [x, y, cw, ch]
        source = source[y//scale:(y+ch)//scale, x//scale:(x+cw)//scale]
    prep_seconds = time.perf_counter() - prep
    providers = {"cuda": "CUDAExecutionProvider", "dml": "DmlExecutionProvider", "cpu": "CPUExecutionProvider"}
    if args.provider == "cuda":
        # Search pip-installed NVIDIA DLLs; never rely on the old system CUDA toolkit.
        dll_handles = []
        import sys
        for entry in sys.path:
            root = Path(entry) / "nvidia"
            if root.is_dir():
                for directory in root.glob("*/bin"):
                    dll_handles.append(os.add_dll_directory(str(directory.resolve())))
        ort.preload_dlls(directory="")
        # cuDNN 9.27 dynamically loads sublibraries by basename. Preload the
        # isolated wheel's DLLs explicitly so it never finds another toolkit.
        cudnn_handles = []
        for entry in sys.path:
            for library in (Path(entry) / "nvidia" / "cudnn" / "bin").glob("*.dll"):
                cudnn_handles.append(ctypes.WinDLL(str(library.resolve())))
    if args.provider == "trt":
        assert args.plugin
        dll_handle = os.add_dll_directory(str(args.plugin.resolve().parent))
        ort.register_execution_provider_library("NvTensorRTRTXExecutionProvider", str(args.plugin.resolve()))
    results = []
    monitor = Monitor()
    monitor.start()
    for trial in range(1, args.trials + 1):
        options = ort.SessionOptions()
        options.intra_op_num_threads = 2
        options.execution_mode = ort.ExecutionMode.ORT_SEQUENTIAL
        options.enable_mem_pattern = False
        options.log_severity_level = 3
        if args.profile:
            options.enable_profiling = True
            options.profile_file_prefix = str(args.output / f"profile-{trial}")
        requested = providers.get(args.provider)
        if args.provider == "trt":
            devices = [d for d in ort.get_ep_devices() if "TensorRT" in d.ep_name]
            assert devices, "No TensorRT RTX EP device registered"
            provider_options = {"enable_cuda_graph": "1" if args.cuda_graph else "0", "nv_persistent_context_memory": "1"}
            if args.runtime_cache:
                args.runtime_cache.mkdir(parents=True, exist_ok=True)
                provider_options["nv_runtime_cache_path"] = str(args.runtime_cache.resolve())
            options.add_provider_for_devices(devices, provider_options)
            selected = None
        else:
            assert requested in ort.get_available_providers(), ort.get_available_providers()
            selected = [(requested, {"cudnn_conv_algo_search": "HEURISTIC"})] if args.provider == "cuda" else [requested]
        start = time.perf_counter()
        graph = args.graph
        compilation = None
        if args.compile_context:
            assert args.provider == "trt"
            graph = args.compile_context
            if not graph.exists():
                compiler = ort.ModelCompiler(options, str(args.graph), embed_compiled_data_into_model=True)
                compiler.compile_to_file(str(graph))
                compilation = time.perf_counter() - start
                start = time.perf_counter()
        print(json.dumps(dict(stage="session_create", trial=trial, graph=str(graph))), flush=True)
        session = ort.InferenceSession(str(graph), sess_options=options, providers=selected)
        session.disable_fallback()
        if requested:
            assert requested in session.get_providers(), session.get_providers()
        load = time.perf_counter() - start
        print(json.dumps(dict(stage="session_ready", trial=trial, seconds=load)), flush=True)
        inp, out = session.get_inputs()[0], session.get_outputs()[0]
        side = inp.shape[-1]
        assert isinstance(side, int) and inp.shape[-2] == side
        assert inp.shape[1] == source.shape[-1], (inp.shape, source.shape)
        output_side = scale * side
        assert not isinstance(out.shape[-1], int) or out.shape[-1] == output_side, (inp.shape, out.shape)
        overlap = 32 if args.raw else 64
        stride = side - overlap
        ih, iw = source.shape[:2]
        ys, xs = origins(ih, side, stride), origins(iw, side, stride)
        edge = np.minimum(np.arange(output_side), np.arange(output_side)[::-1])
        feather = np.maximum(1, np.minimum(np.minimum(edge[:, None], edge[None, :]), overlap*scale)*255//(overlap*scale)).astype(np.float32)
        start = time.perf_counter()
        accumulated = np.zeros((ih*scale, iw*scale, 3), dtype=np.float32)
        weights = np.zeros((ih*scale, iw*scale, 1), dtype=np.float32)
        native = 0.0
        first = None
        gains, extrema = [], []
        for y in ys:
            for x in xs:
                tile = np.asarray(source[y:y+side, x:x+side])
                ph, pw = tile.shape[:2]
                tile = np.pad(tile, ((0, side-ph), (0, side-pw), (0, 0)), mode="reflect" if args.raw else "edge")
                nchw = np.ascontiguousarray(tile.transpose(2, 0, 1)[None])
                tick = time.perf_counter()
                predicted = session.run([out.name], {inp.name: nchw})[0]
                elapsed = time.perf_counter() - tick
                if first is None:
                    first = elapsed
                native += elapsed
                assert predicted.shape == (1, 3, output_side, output_side)
                assert np.isfinite(predicted).all(), "nonfinite model output"
                if args.raw:
                    gain = float(nchw.mean()) / float(predicted.mean())
                    assert np.isfinite(gain) and gain > 0, gain
                    gains.append(gain)
                    predicted *= gain
                extrema.append([float(predicted.min()), float(predicted.max())])
                rgb = predicted[0].transpose(1, 2, 0)[:ph*scale, :pw*scale]
                weight = feather[:ph*scale, :pw*scale, None]
                oy, ox = y*scale, x*scale
                accumulated[oy:oy+ph*scale, ox:ox+pw*scale] += rgb*weight
                weights[oy:oy+ph*scale, ox:ox+pw*scale] += weight
        accumulated /= weights
        processing = time.perf_counter() - start
        result = dict(trial=trial, session_seconds=load, input_preparation_seconds=prep_seconds,
                      compilation_seconds=compilation,
                      tiled_processing_seconds=processing, native_seconds=native,
                      first_tile_seconds=first, assembly_and_transfers_seconds=processing-native,
                      input_side=side, overlap=overlap, tiles=len(xs)*len(ys),
                      providers=session.get_providers(), output_shape=list(accumulated.shape),
                      min=float(accumulated.min()), max=float(accumulated.max()),
                      gain_range=[min(gains), max(gains)] if gains else None)
        if args.profile:
            profile = session.end_profiling()
            events = json.loads(Path(profile).read_text())
            result["operator_placement"] = dict(collections.Counter(e.get("args", {}).get("provider") for e in events if e.get("args", {}).get("provider")))
        if trial == args.trials:
            if args.prediction:
                accumulated.astype("<f4").tofile(args.output / "prediction.f32")
            screen = camera_to_srgb(accumulated, metadata) if args.raw else accumulated
            Image.fromarray((np.clip(screen, 0, 1)*255).round().astype(np.uint8)).save(args.output / "screen.png")
            if not args.raw and args.crop:
                Image.fromarray((np.clip(np.asarray(source), 0, 1)*255).round().astype(np.uint8)).save(args.output / "input.png")
        results.append(result)
        print(json.dumps(result), flush=True)
        del session, accumulated, weights
    report = dict(runtime=ort.__version__, provider=args.provider, raw=args.raw, crop=crop,
                  cuda_graph=args.cuda_graph, runtime_cache=str(args.runtime_cache), compiled_context=str(args.compile_context),
                  graph_sha256=hashlib.sha256(args.graph.read_bytes()).hexdigest(),
                  graph=str(args.graph), input=str(args.input), trials=results,
                  median_processing_seconds=statistics.median(r["tiled_processing_seconds"] for r in results))
    samples = monitor.stop()
    report["memory_samples"] = samples
    report["peak_working_set_bytes"] = max((s["working_set"] for s in samples), default=None)
    report["peak_private_bytes"] = max((s["private_bytes"] for s in samples), default=None)
    report["peak_whole_gpu_mib"] = max((s["gpu_mib"] or 0 for s in samples), default=None)
    (args.output / "results.json").write_text(json.dumps(report, indent=2)+"\n")


if __name__ == "__main__":
    main()
