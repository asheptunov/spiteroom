"""Windows diagnostic sampler; process memory and whole-device GPU allocation."""
import ctypes
from ctypes import wintypes
import subprocess
import threading
import time


class Counters(ctypes.Structure):
    _fields_ = [("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD)] + [
        (name, ctypes.c_size_t) for name in ["PeakWorkingSetSize", "WorkingSetSize",
        "QuotaPeakPagedPoolUsage", "QuotaPagedPoolUsage", "QuotaPeakNonPagedPoolUsage",
        "QuotaNonPagedPoolUsage", "PagefileUsage", "PeakPagefileUsage", "PrivateUsage"]]


class Monitor:
    def __init__(self):
        self.samples = []
        self.stopped = threading.Event()
        self.thread = threading.Thread(target=self.run, daemon=True)

    def run(self):
        ctypes.windll.kernel32.GetCurrentProcess.restype = wintypes.HANDLE
        ctypes.windll.psapi.GetProcessMemoryInfo.argtypes = [wintypes.HANDLE, ctypes.POINTER(Counters), wintypes.DWORD]
        while not self.stopped.is_set():
            counter = Counters()
            counter.cb = ctypes.sizeof(counter)
            ctypes.windll.psapi.GetProcessMemoryInfo(ctypes.windll.kernel32.GetCurrentProcess(), ctypes.byref(counter), counter.cb)
            try:
                text = subprocess.check_output(["C:/Windows/System32/nvidia-smi.exe",
                    "--query-gpu=utilization.gpu,memory.used", "--format=csv,noheader,nounits"],
                    creationflags=0x08000000, text=True, timeout=5)
                utilization, gpu = map(int, text.strip().split(","))
            except (OSError, subprocess.SubprocessError, ValueError):
                utilization, gpu = None, None
            self.samples.append(dict(time=time.time(), working_set=counter.WorkingSetSize,
                                     private_bytes=counter.PrivateUsage, gpu_mib=gpu, gpu_utilization=utilization))
            self.stopped.wait(1)

    def start(self):
        self.thread.start()

    def stop(self):
        self.stopped.set()
        self.thread.join(timeout=6)
        return self.samples
