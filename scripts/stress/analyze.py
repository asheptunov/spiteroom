"""Judge one stress run (#529): `python scripts/stress/analyze.py <results>`.

Fails on a crash, a hang, a window that freezes, idle work that never drains, or
memory that keeps growing across identical cycles. It compares a run with itself only; comparing
with a recorded known-good run is a human step.
"""

import csv
import json
from pathlib import Path
import statistics
import sys

# The end of an idle phase must have had this long to drain.
SETTLED_SECONDS = 5
QUEUES = ["thumbs_pending", "thumbs_in_flight", "edited_pending", "developing", "import_left"]
# Percent of one core an idle app may still use, sampling included.
IDLE_CPU_PERCENT = 50
MEMORY = ["private_mib", "working_set_mib", "gpu_dedicated_mib", "gpu_shared_mib", "texture_mib"]
# Growth below both of these is noise: MiB, and a fraction of the start.
GROWTH_MIB = 150
GROWTH_FRACTION = 0.10
# The first cycle warms caches up; a trend needs three cycles after it.
WARMUP_CYCLES = 1
TREND_CYCLES = 3
# A visible window paints far faster than this while being driven.
MIN_ACTIVE_FPS = 15
# The app reports once a second, so a jump this long between two reports means
# the window stood still for about a second less.
FREEZE_SECONDS = 3
# A program that only sleeps, delayed this long, means the whole PC stood still.
PC_STALL_SECONDS = 1
# A locked session does not paint normally, so anything timed by frames means
# nothing. Exit code 2: not measured, which is neither a pass nor a failure.
LOCKED = "not measured: screen locked"
FRAME_TIMED = ["input_p95_ms", "first_thumb_ms"]
NOT_MEASURED_EXIT = 2


def number(value):
    try:
        return float(value)
    except (TypeError, ValueError):
        return None


def idle_tails(rows):
    """The settled samples at the end of each cycle's idle phase."""
    cycles = {}
    for row in rows:
        if row["phase"] == "idle":
            cycles.setdefault(int(row["cycle"]), []).append(row)
    tails = {}
    for cycle, idle in sorted(cycles.items()):
        start = float(idle[0]["elapsed_s"])
        tails[cycle] = [r for r in idle if float(r["elapsed_s"]) - start >= SETTLED_SECONDS]
    return tails


def median(rows, column):
    values = [v for v in (number(r.get(column)) for r in rows) if v is not None]
    return statistics.median(values) if values else None


def drained(tails):
    failures = []
    for cycle, tail in tails.items():
        if not tail:
            failures.append(f"cycle {cycle}: idle phase too short to judge")
            continue
        final = tail[-3:]
        for column in QUEUES:
            if any(number(r[column]) for r in final):
                failures.append(f"cycle {cycle}: {column} never drained")
        cpu = median(tail[len(tail) // 2 :], "cpu_percent")
        if cpu is not None and cpu > IDLE_CPU_PERCENT:
            failures.append(f"cycle {cycle}: idle CPU stayed at {cpu:.0f}%")
    return failures


def growth(tails):
    """Memory at the end of comparable cycles must level off."""
    failures = []
    for column in MEMORY:
        ends = [median(tail, column) for c, tail in tails.items() if c >= WARMUP_CYCLES]
        ends = [v for v in ends if v is not None]
        if len(ends) < TREND_CYCLES:
            continue
        third = max(1, len(ends) // 3)
        early, late = statistics.median(ends[:third]), statistics.median(ends[-third:])
        if late - early > max(GROWTH_MIB, early * GROWTH_FRACTION):
            failures.append(f"{column} grew from {early:.0f} to {late:.0f} MiB across cycles")
    return failures


def throttled(rows):
    """Windows and macOS slow a hidden window to a few frames a second, which
    would let a run pass without doing its scripted work."""
    rates = []
    for before, after in zip(rows, rows[1:]):
        seconds = (number(after["elapsed_s"]) or 0) - (number(before["elapsed_s"]) or 0)
        if before["phase"] == after["phase"] != "idle" and seconds >= 0.5:
            rates.append((int(after["frames"]) - int(before["frames"])) / seconds)
    if rates and statistics.median(rates) < MIN_ACTIVE_FPS:
        return [
            f"the app painted {statistics.median(rates):.0f} frames a second while active; "
            "the window was hidden or locked, or drawing is too slow (check cpu_percent)"
        ]
    return []


def pc_stalls(freezes, samples):
    """How many freezes happened while an unrelated program was held up too, or
    None for a run that did not record it."""
    stalls = [(number(s.get("sampled_unix_s")), number(s.get("pc_stall_s"))) for s in samples]
    stalls = [(at, late) for at, late in stalls if at is not None and late is not None]
    if not stalls:
        return None
    count = 0
    for gap, row in freezes:
        start = float(row["unix_s"])
        # A stall is recorded by the first sample after it, about a second later.
        count += any(
            late >= PC_STALL_SECONDS and start <= at <= start + gap + 2 for at, late in stalls
        )
    return count


def frozen(rows, samples=()):
    """Seconds when the app painted nothing, shorter than a hang. A freeze fails
    the run whatever caused it; the PC's own stalls only help explain it."""
    freezes = []
    for before, after in zip(rows, rows[1:]):
        gap = (number(after["elapsed_s"]) or 0) - (number(before["elapsed_s"]) or 0)
        if gap >= FREEZE_SECONDS:
            freezes.append((gap, before))
    if not freezes:
        return []
    gap, row = max(freezes, key=lambda freeze: freeze[0])
    stalled = pc_stalls(freezes, samples)
    cause = "" if stalled is None else f"; the whole PC stalled during {stalled} of them"
    return [
        f"the window froze {len(freezes)} times, for up to {gap:.0f} seconds "
        f"(cycle {row['cycle']}, {row['phase']}, at {float(row['elapsed_s']):.0f} s){cause}"
    ]


def judge(outcome, rows, painted=None):
    """`rows` are the driver's samples, `painted` every row the app wrote."""
    failures = []
    if outcome.get("hung"):
        failures.append("the app stopped painting (hang)")
    elif not outcome.get("finished") or outcome.get("exit_code") != 0:
        failures.append(f"the app did not finish (exit code {outcome.get('exit_code')})")
    if not rows:
        return failures + ["no samples were recorded"]
    tails = idle_tails(rows)
    if not tails:
        failures.append("no idle phase was sampled")
    for phase in ("browse", "jumps", "alternate", "strokes", "import"):
        if not any(r["phase"] == phase for r in rows):
            failures.append(f"the {phase} phase was never sampled")
    if not outcome.get("screen_locked"):
        if not any(number(r["first_thumb_ms"]) is not None for r in rows):
            failures.append("no thumbnail appeared after any jump")
        failures += throttled(rows) + frozen(painted or rows, rows)
    return failures + drained(tails) + growth(tails)


def summary(rows, locked=False):
    lines = []
    columns = MEMORY + ["gpu_percent", "cpu_percent", "textures", "thumbs_pending",
                        "thumbs_in_flight", "input_p95_ms", "first_thumb_ms",
                           "pc_gpu_dedicated_mib", "pc_cpu_percent", "pc_stall_s"]
    for column in columns:
        if locked and column in FRAME_TIMED:
            lines.append(f"  {column}: {LOCKED}")
            continue
        values = [v for v in (number(r.get(column)) for r in rows) if v is not None]
        if values:
            lines.append(f"  {column}: median {statistics.median(values):.1f}, max {max(values):.1f}")
        else:
            lines.append(f"  {column}: not measured")
    adapters = sorted({r.get("adapter", "") for r in rows} - {""})
    lines.append(f"  adapter: {', '.join(adapters) or 'unknown'}")
    return lines


def app_rows(path):
    """Every row the app wrote, without its `done` line or a row cut short."""
    if not path.is_file():
        return None
    lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    return [r for r in csv.DictReader(lines) if None not in r.values()]


def report(folder):
    folder = Path(folder)
    outcome = json.loads((folder / "run.json").read_text(encoding="utf-8"))
    with open(folder / "samples.csv", newline="") as samples:
        rows = list(csv.DictReader(samples))
    failures = judge(outcome, rows, app_rows(folder / "app.csv"))
    verdict = [f"{len(rows)} samples, mode {outcome['mode']}, ui {outcome['ui']}"]
    locked = bool(outcome.get("screen_locked"))
    verdict += summary(rows, locked)
    verdict += [f"FAIL: {f}" for f in failures]
    if locked:
        verdict.append(f"frame rate and latency {LOCKED}")
    elif not failures:
        verdict.append("PASS")
    text = "\n".join(verdict)
    (folder / "verdict.txt").write_text(text + "\n", encoding="utf-8")
    print(text)
    if failures:
        return 1
    return NOT_MEASURED_EXIT if locked else 0


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    sys.exit(report(sys.argv[1]))
