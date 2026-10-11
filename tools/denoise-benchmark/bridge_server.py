"""Fixed-shape binary diagnostic bridge; stdout is exclusively binary protocol."""
import json
import ctypes
import os
from pathlib import Path
import struct
import sys
import time

# Native provider failures belong in the diagnostic log, never a Windows popup.
ctypes.windll.kernel32.SetErrorMode(0x0001 | 0x0002)

import numpy as np
import onnxruntime as ort

config = json.loads(Path(sys.argv[1]).read_text())
handle = os.add_dll_directory(str(Path(config["plugin"]).resolve().parent))
ort.register_execution_provider_library("NvTensorRTRTXExecutionProvider", str(Path(config["plugin"]).resolve()))
options = ort.SessionOptions()
options.intra_op_num_threads = 2
options.enable_mem_pattern = False
options.add_provider_for_devices([d for d in ort.get_ep_devices() if "TensorRT" in d.ep_name],
    {"enable_cuda_graph":"0", "nv_persistent_context_memory":"1", "nv_runtime_cache_path":str(Path(config["cache"]).resolve())})
started = time.perf_counter()
session = ort.InferenceSession(config["graph"], sess_options=options)
session.disable_fallback()
assert session.get_inputs()[0].shape == [1,3,512,512]
sys.stdout.buffer.write(struct.pack("<d",time.perf_counter()-started))
sys.stdout.buffer.flush()
while True:
    payload = sys.stdin.buffer.read(3*512*512*4)
    if not payload:
        break
    assert len(payload) == 3*512*512*4
    values = np.frombuffer(payload,dtype="<f4").reshape(1,3,512,512)
    started = time.perf_counter()
    prediction = session.run(None,{session.get_inputs()[0].name:values})[0]
    elapsed = time.perf_counter()-started
    assert prediction.shape == (1,3,512,512) and np.isfinite(prediction).all()
    sys.stdout.buffer.write(struct.pack("<d",elapsed))
    sys.stdout.buffer.write(prediction.astype("<f4").tobytes())
    sys.stdout.buffer.flush()
