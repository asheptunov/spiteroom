"""Process memory, CPU and GPU use for one process id (#529).

Windows reads the process counters and the per-process "GPU Process Memory" and
"GPU Engine" performance counters. macOS reads `ps`, and the whole device's GPU
figures from `ioreg`, because it offers no per-process ones. A value that cannot
be read is left empty, never reported as zero.

`Stalls` and `pc_load` describe the whole PC, so a frozen window can be told
apart from a PC on which nothing ran.
"""

import re
import subprocess
import sys
import threading
import time

MIB = 1024 * 1024


def rounded(value):
    return "" if value is None else round(value, 1)


def screen_locked():
    """Whether this session is locked: True, False, or None if it cannot be
    told. A locked session does not paint its windows normally."""
    if sys.platform == "win32":
        return windows_locked()
    if sys.platform == "darwin":
        try:
            text = subprocess.check_output(["ioreg", "-n", "Root", "-d1"], text=True)
        except (subprocess.SubprocessError, OSError):
            return None
        return '"CGSSessionScreenIsLocked"=Yes' in text
    return None


def locked_from_flags(level, flags):
    """WTSINFOEX level 1: session flags 0 is locked, 1 is unlocked."""
    return flags == 0 if level == 1 and flags in (0, 1) else None


def windows_locked():
    import ctypes
    from ctypes import wintypes

    wts = ctypes.WinDLL("wtsapi32")
    wts.WTSQuerySessionInformationW.argtypes = [
        wintypes.HANDLE,
        wintypes.DWORD,
        ctypes.c_int,
        ctypes.POINTER(ctypes.c_void_p),
        ctypes.POINTER(wintypes.DWORD),
    ]
    wts.WTSFreeMemory.argtypes = [ctypes.c_void_p]
    buffer, size = ctypes.c_void_p(), wintypes.DWORD()
    current_session, info_ex = 0xFFFFFFFF, 25
    if not wts.WTSQuerySessionInformationW(
        None, current_session, info_ex, ctypes.byref(buffer), ctypes.byref(size)
    ):
        return None
    try:
        # Level, padding, then session id, connection state and flags.
        words = ctypes.cast(buffer, ctypes.POINTER(ctypes.c_int32))
        return locked_from_flags(words[0], words[4]) if size.value >= 20 else None
    finally:
        wts.WTSFreeMemory(buffer)


class Stalls:
    """How late a thread that only sleeps wakes up. It touches neither the app
    nor the GPU, so a long delay means other programs were held up too."""

    BEAT_SECONDS = 0.1

    def __init__(self, clock=time.monotonic):
        self.clock = clock
        self.lock = threading.Lock()
        self.last = clock()
        self.worst = 0.0
        self.closed = threading.Event()

    def start(self):
        threading.Thread(target=self.watch, daemon=True).start()
        return self

    def watch(self):
        while not self.closed.wait(self.BEAT_SECONDS):
            self.beat()

    def beat(self):
        with self.lock:
            now = self.clock()
            self.worst = max(self.worst, now - self.last - self.BEAT_SECONDS)
            self.last = now

    def take(self):
        """The longest delay since the last call, in seconds."""
        with self.lock:
            worst, self.worst = self.worst, 0.0
        return round(worst, 1)

    def close(self):
        self.closed.set()


def pc_load():
    """A function returning the whole PC's CPU use since its last call and its
    free memory. Both are empty outside Windows."""
    if sys.platform != "win32":
        return lambda: {"pc_cpu_percent": "", "pc_free_mib": ""}
    import ctypes
    from ctypes import wintypes

    class Memory(ctypes.Structure):
        _fields_ = [("length", wintypes.DWORD), ("load", wintypes.DWORD)] + [
            (name, ctypes.c_uint64)
            for name in "total free page_total page_free virtual_total virtual_free extra".split()
        ]

    kernel = ctypes.WinDLL("kernel32")
    kernel.GetSystemTimes.argtypes = [ctypes.POINTER(wintypes.FILETIME)] * 3
    kernel.GlobalMemoryStatusEx.argtypes = [ctypes.POINTER(Memory)]
    previous = None

    def load():
        nonlocal previous
        percent = free = None
        times = [wintypes.FILETIME() for _ in range(3)]
        if kernel.GetSystemTimes(*(ctypes.byref(t) for t in times)):
            # Kernel time includes idle time.
            idle, system, user = ((t.dwHighDateTime << 32) + t.dwLowDateTime for t in times)
            if previous and system + user > previous[1]:
                spent = system + user - previous[1]
                percent = 100 * (1 - (idle - previous[0]) / spent)
            previous = (idle, system + user)
        memory = Memory()
        memory.length = ctypes.sizeof(memory)
        if kernel.GlobalMemoryStatusEx(ctypes.byref(memory)):
            free = memory.free / MIB
        return {"pc_cpu_percent": rounded(percent), "pc_free_mib": rounded(free)}

    return load


class MacProbe:
    def __init__(self, pid):
        self.pid = pid

    def sample(self):
        try:
            text = subprocess.check_output(
                ["ps", "-o", "rss=,%cpu=", "-p", str(self.pid)], text=True
            ).split()
            resident, cpu = int(text[0]) / 1024, float(text[1])
        except (subprocess.SubprocessError, OSError, IndexError, ValueError):
            return None
        memory = percent = None
        try:
            stats = subprocess.check_output(
                ["ioreg", "-r", "-d", "1", "-c", "IOAccelerator"], text=True
            )
            used = [int(n) for n in re.findall(r'"In use system memory"=(\d+)', stats)]
            busy = [int(n) for n in re.findall(r'"Device Utilization %"=(\d+)', stats)]
            memory = sum(used) / MIB if used else None
            percent = max(busy) if busy else None
        except (subprocess.SubprocessError, OSError):
            pass
        return {
            "private_mib": rounded(resident),
            "working_set_mib": rounded(resident),
            "cpu_percent": rounded(cpu),
            "gpu_dedicated_mib": "",
            "gpu_shared_mib": rounded(memory),
            "gpu_percent": rounded(percent),
            "gpu_adapters": "whole device",
            "pc_gpu_dedicated_mib": "",
        }

    def close(self):
        pass


def windows_probe(pid):
    import ctypes
    from ctypes import wintypes

    class Counters(ctypes.Structure):
        _fields_ = [("cb", wintypes.DWORD), ("faults", wintypes.DWORD)] + [
            (name, ctypes.c_size_t)
            for name in (
                "peak_working_set working_set peak_paged paged peak_nonpaged "
                "nonpaged pagefile peak_pagefile private"
            ).split()
        ]

    class Value(ctypes.Structure):
        _fields_ = [("status", wintypes.DWORD), ("value", ctypes.c_double)]

    class Item(ctypes.Structure):
        _fields_ = [("name", wintypes.LPWSTR), ("counter", Value)]

    kernel = ctypes.WinDLL("kernel32")
    psapi = ctypes.WinDLL("psapi")
    pdh = ctypes.WinDLL("pdh")
    kernel.OpenProcess.restype = wintypes.HANDLE
    kernel.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    kernel.GetProcessTimes.argtypes = [wintypes.HANDLE] + [
        ctypes.POINTER(wintypes.FILETIME)
    ] * 4
    kernel.CloseHandle.argtypes = [wintypes.HANDLE]
    psapi.GetProcessMemoryInfo.argtypes = [
        wintypes.HANDLE,
        ctypes.POINTER(Counters),
        wintypes.DWORD,
    ]
    pdh.PdhOpenQueryW.argtypes = [
        wintypes.LPCWSTR,
        ctypes.c_size_t,
        ctypes.POINTER(wintypes.HANDLE),
    ]
    pdh.PdhAddEnglishCounterW.argtypes = [
        wintypes.HANDLE,
        wintypes.LPCWSTR,
        ctypes.c_size_t,
        ctypes.POINTER(wintypes.HANDLE),
    ]
    pdh.PdhCollectQueryData.argtypes = [wintypes.HANDLE]
    pdh.PdhGetFormattedCounterArrayW.argtypes = [
        wintypes.HANDLE,
        wintypes.DWORD,
        ctypes.POINTER(wintypes.DWORD),
        ctypes.POINTER(wintypes.DWORD),
        ctypes.c_void_p,
    ]
    pdh.PdhCloseQuery.argtypes = [wintypes.HANDLE]

    class WindowsProbe:
        def __init__(self):
            # PROCESS_QUERY_LIMITED_INFORMATION
            self.handle = kernel.OpenProcess(0x1000, False, pid)
            self.query = wintypes.HANDLE()
            pdh.PdhOpenQueryW(None, 0, ctypes.byref(self.query))
            self.counters = {}
            self.cpu = None

        def array(self, path):
            """(instance name, value) pairs. Counters for a process appear only
            once it has used the GPU, so a missing one is added again later."""
            if path not in self.counters:
                handle = wintypes.HANDLE()
                if pdh.PdhAddEnglishCounterW(self.query, path, 0, ctypes.byref(handle)):
                    return []
                self.counters[path] = handle
            size, count = wintypes.DWORD(0), wintypes.DWORD(0)
            double = 0x00000200  # PDH_FMT_DOUBLE
            handle = self.counters[path]
            pdh.PdhGetFormattedCounterArrayW(
                handle, double, ctypes.byref(size), ctypes.byref(count), None
            )
            if not size.value:
                return []
            buffer = ctypes.create_string_buffer(size.value)
            if pdh.PdhGetFormattedCounterArrayW(
                handle, double, ctypes.byref(size), ctypes.byref(count), buffer
            ):
                return []
            items = ctypes.cast(buffer, ctypes.POINTER(Item))
            return [
                (items[i].name, items[i].counter.value)
                for i in range(count.value)
                if items[i].counter.status in (0, 1)
            ]

        def cpu_percent(self):
            times = [wintypes.FILETIME() for _ in range(4)]
            if not kernel.GetProcessTimes(self.handle, *(ctypes.byref(t) for t in times)):
                return None
            busy = sum((t.dwHighDateTime << 32) + t.dwLowDateTime for t in times[2:]) / 1e7
            now, previous = time.monotonic(), self.cpu
            self.cpu = (now, busy)
            if previous is None:
                return None
            return 100 * (busy - previous[1]) / max(now - previous[0], 1e-3)

        def sample(self):
            counters = Counters()
            counters.cb = ctypes.sizeof(counters)
            if not psapi.GetProcessMemoryInfo(
                self.handle, ctypes.byref(counters), counters.cb
            ):
                return None
            pdh.PdhCollectQueryData(self.query)
            prefix = rf"\GPU Process Memory(pid_{pid}_*)"
            dedicated = self.array(prefix + r"\Dedicated Usage")
            shared = self.array(prefix + r"\Shared Usage")
            engines = self.array(rf"\GPU Engine(pid_{pid}_*)\Utilization Percentage")
            # Every program's use, to show when another one fills the card.
            everyone = self.array(r"\GPU Adapter Memory(*)\Dedicated Usage")
            adapters = {
                match.group(1)
                for name, value in dedicated + shared
                if value > 0 and (match := re.search(r"luid_(0x\w+_0x\w+)", name))
            }
            total = lambda rows: sum(v for _, v in rows) / MIB if rows else None
            return {
                "private_mib": rounded(counters.private / MIB),
                "working_set_mib": rounded(counters.working_set / MIB),
                "cpu_percent": rounded(self.cpu_percent()),
                "gpu_dedicated_mib": rounded(total(dedicated)),
                "gpu_shared_mib": rounded(total(shared)),
                "gpu_percent": rounded(max((v for _, v in engines), default=None)),
                "gpu_adapters": " ".join(sorted(adapters)),
                "pc_gpu_dedicated_mib": rounded(total(everyone)),
            }

        def close(self):
            pdh.PdhCloseQuery(self.query)
            kernel.CloseHandle(self.handle)

    return WindowsProbe()


def Probe(pid):
    if sys.platform == "win32":
        return windows_probe(pid)
    if sys.platform == "darwin":
        return MacProbe(pid)
    raise SystemExit("process probes are implemented for Windows and macOS only")
