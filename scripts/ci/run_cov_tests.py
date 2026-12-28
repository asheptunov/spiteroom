#!/usr/bin/env python3
"""Run workspace coverage tests across parallel single-threaded processes.

Why this exists (#592):
  Rust 1.96 emits atomic `lock incq` instructions for `-C instrument-coverage`
  counters. Running many threads inside one test binary causes severe cross-core
  cache-line contention on the shared `__profc_*` counters: a single-threaded
  process (`RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1`) finishes pixel-heavy
  `rpe-core` harnesses nearly 2x faster than a 5x5 multi-threaded process, and
  running N independent OS processes gives each core L1-exclusive ownership of
  its own private `.bss` counter pages.

  This runner uses `cargo llvm-cov show-env`, builds the workspace test targets
  once with `cargo test --workspace --no-run --message-format=json`, shards
  large libtest binaries across up to `RUST_TEST_THREADS` concurrent 1-thread
  processes, and delegates report generation to `cargo llvm-cov report`.
"""
from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import re
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path

# Test targets that must run as a single unsharded process:
# - `denoise_worker_process`: `harness = false` (does not accept libtest flags)
# - `texture_cleanup`: measures process-wide allocations (#591)
UNSHARDED_TARGETS = frozenset({"denoise_worker_process", "texture_cleanup"})

# Keep per-shard command lines well under Windows's 32,767-char CreateProcess limit.
MAX_CMDLINE_CHARS = 14000

# Heavy harnesses are scheduled first so they never create a tail straggler.
PRIORITY_WEIGHT = {
    "rpe_catalog": 105,
    "core_suite": 100,
    "denoise_worker_process": 98,
    "xtrans_highlights": 95,
    "demosaic": 90,
    "rpe_core": 85,
    "rpe_gui": 80,
    "catalog_suite": 78,
    "cli_suite": 75,
    "viewport": 60,
    "denoise_real_model": 50,
    "dcp_transform": 45,
}

RESULT_RE = re.compile(
    r"test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;"
)


@dataclass
class TestBinary:
    package: str
    target_name: str
    executable: str
    manifest_dir: str
    harness: bool = True


@dataclass
class TestShard:
    binary: TestBinary
    shard_index: int
    shard_count: int
    tests: list[str] | None  # None = run whole binary without filter
    ignored_count: int
    priority: int


@dataclass
class ShardResult:
    shard: TestShard
    returncode: int
    elapsed: float
    passed: int
    failed: int
    ignored: int
    output: str


def parse_show_env(stdout: str) -> dict[str, str]:
    """Parse `KEY=VALUE` lines from `cargo llvm-cov show-env`."""
    env: dict[str, str] = {}
    for line in stdout.splitlines():
        line = line.strip()
        if not line or "=" not in line:
            continue
        key, val = line.split("=", 1)
        if key.isidentifier():
            if len(val) >= 2 and val[0] == val[-1] and val[0] in ("'", '"'):
                val = val[1:-1]
            env[key] = val
    return env


def shard_test_names(
    tests: list[str],
    max_shards: int,
    min_per_shard: int = 12,
    max_cmdline_chars: int = MAX_CMDLINE_CHARS,
) -> list[list[str]]:
    """Distribute test names round-robin across shards, respecting cmdline limits."""
    if not tests:
        return []
    if max_shards <= 1 or len(tests) < min_per_shard:
        shards = [list(tests)]
    else:
        n_shards = min(max_shards, max(2, (len(tests) + min_per_shard - 1) // min_per_shard))
        shards = [tests[i::n_shards] for i in range(n_shards)]
        shards = [s for s in shards if s]

    bounded: list[list[str]] = []
    for chunk in shards:
        cur: list[str] = []
        cur_len = 0
        for name in chunk:
            add_len = len(name) + 1
            if cur and cur_len + add_len > max_cmdline_chars:
                bounded.append(cur)
                cur = [name]
                cur_len = add_len
            else:
                cur.append(name)
                cur_len += add_len
        if cur:
            bounded.append(cur)
    return bounded


def parse_terse_list(stdout: str) -> list[str]:
    """Extract test names from `<bin> --list --format terse` output."""
    names: list[str] = []
    for line in stdout.splitlines():
        line = line.strip()
        if line.endswith(": test"):
            names.append(line[: -len(": test")])
    return names


def resolve_cov_target_dir(repo_root: Path, base_env: dict[str, str]) -> str:
    base = base_env.get("CARGO_TARGET_DIR")
    if not base:
        base = str(repo_root / "target")
    base_path = Path(base)
    if base_path.name == "llvm-cov-target":
        return str(base_path)
    return str(base_path / "llvm-cov-target")


def discover_binaries(
    repo_root: Path, build_env: dict[str, str]
) -> tuple[list[TestBinary], dict[str, str]]:
    """Build all workspace test targets (`--no-run`) and return executables + bin map."""
    cmd = ["cargo", "test", "--workspace", "--no-run", "--message-format=json-render-diagnostics"]
    proc = subprocess.Popen(
        cmd,
        cwd=str(repo_root),
        env=build_env,
        stdout=subprocess.PIPE,
        stderr=None,  # stream Cargo's diagnostics directly to stderr
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    assert proc.stdout is not None
    binaries: list[TestBinary] = []
    seen_exes: set[str] = set()
    bin_exes: dict[str, str] = {}

    for line in proc.stdout:
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            msg = json.loads(line)
        except json.JSONDecodeError:
            continue
        if msg.get("reason") != "compiler-artifact":
            continue
        exe = msg.get("executable")
        if not exe:
            continue
        target = msg.get("target") or {}
        kinds = target.get("kind") or []
        name = target.get("name") or ""
        profile = msg.get("profile") or {}
        is_test = bool(profile.get("test"))
        if "bin" in kinds and not is_test:
            bin_exes[name] = exe
            continue
        if not is_test:
            continue
        if exe in seen_exes:
            continue
        seen_exes.add(exe)
        manifest_path = msg.get("manifest_path") or ""
        manifest_dir = str(Path(manifest_path).parent) if manifest_path else str(repo_root)
        pkg_id = msg.get("package_id") or ""
        pkg = Path(manifest_dir).name if manifest_path else pkg_id
        binaries.append(
            TestBinary(
                package=pkg,
                target_name=name,
                executable=exe,
                manifest_dir=manifest_dir,
                harness=(name not in UNSHARDED_TARGETS),
            )
        )

    rc = proc.wait()
    if rc != 0:
        raise RuntimeError(f"cargo test --workspace --no-run failed with exit code {rc}")
    return binaries, bin_exes


def build_shards(
    binaries: list[TestBinary],
    base_env: dict[str, str],
    max_workers: int,
    tmp_dir: str,
    set_llvm_profile: bool = True,
) -> list[TestShard]:
    list_env = dict(base_env)
    if set_llvm_profile:
        list_env["LLVM_PROFILE_FILE"] = os.path.join(tmp_dir, "list-%p.profraw")
    list_env["RUST_TEST_THREADS"] = "1"
    list_env["RAYON_NUM_THREADS"] = "1"

    shards: list[TestShard] = []
    for b in binaries:
        prio = PRIORITY_WEIGHT.get(b.target_name, 10)
        if not b.harness:
            shards.append(
                TestShard(
                    binary=b,
                    shard_index=0,
                    shard_count=1,
                    tests=None,
                    ignored_count=0,
                    priority=prio,
                )
            )
            continue

        all_res = subprocess.run(
            [b.executable, "--list", "--format", "terse"],
            cwd=b.manifest_dir,
            env=list_env,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        if all_res.returncode != 0:
            # Non-libtest binary (e.g. custom harness): run unsharded.
            shards.append(
                TestShard(
                    binary=b,
                    shard_index=0,
                    shard_count=1,
                    tests=None,
                    ignored_count=0,
                    priority=prio,
                )
            )
            continue

        all_tests = parse_terse_list(all_res.stdout)
        ign_res = subprocess.run(
            [b.executable, "--list", "--format", "terse", "--ignored"],
            cwd=b.manifest_dir,
            env=list_env,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        ignored_set = set(parse_terse_list(ign_res.stdout)) if ign_res.returncode == 0 else set()
        runnable = [t for t in all_tests if t not in ignored_set]

        if not runnable:
            if ignored_set:
                shards.append(
                    TestShard(
                        binary=b,
                        shard_index=0,
                        shard_count=1,
                        tests=[],
                        ignored_count=len(ignored_set),
                        priority=0,
                    )
                )
            continue

        # Run small binaries unsharded so --exact isn't needed for 1-11 tests.
        if len(runnable) < 12 or max_workers <= 1:
            shards.append(
                TestShard(
                    binary=b,
                    shard_index=0,
                    shard_count=1,
                    tests=None,
                    ignored_count=len(ignored_set),
                    priority=prio,
                )
            )
            continue

        groups = shard_test_names(runnable, max_shards=max_workers)
        for idx, group in enumerate(groups):
            shards.append(
                TestShard(
                    binary=b,
                    shard_index=idx,
                    shard_count=len(groups),
                    tests=group,
                    ignored_count=len(ignored_set) if idx == 0 else 0,
                    priority=prio,
                )
            )

    # Heaviest shards first so long suites start at t=0.
    shards.sort(key=lambda s: (-s.priority, s.binary.target_name, s.shard_index))
    return shards


def parse_partition(value: str) -> tuple[int, int]:
    """Parse `INDEX/COUNT` (1-based), e.g. `1/2` for the first of two machines."""
    m = re.fullmatch(r"([1-9]\d*)/([1-9]\d*)", value)
    if not m or int(m.group(1)) > int(m.group(2)):
        raise argparse.ArgumentTypeError(f"expected INDEX/COUNT with 1 <= INDEX <= COUNT, got {value!r}")
    return int(m.group(1)), int(m.group(2))


def select_partition(shards: list[TestShard], index: int, count: int) -> list[TestShard]:
    """Pick this machine's shards, keeping the heaviest-first order.

    Every machine builds the full list and takes every COUNT-th entry, so the
    order must not depend on the order Cargo reported the binaries in. Shards of
    one binary are neighbors, which spreads each large suite over the machines.
    """
    ordered = sorted(
        shards,
        key=lambda s: (-s.priority, s.binary.package, s.binary.target_name, s.shard_index),
    )
    return ordered[index - 1 :: count]


def run_shard(
    shard: TestShard,
    base_env: dict[str, str],
    bin_exes: dict[str, str],
) -> ShardResult:
    if shard.tests is not None and len(shard.tests) == 0:
        return ShardResult(shard, 0, 0.0, 0, 0, shard.ignored_count, "")

    env = dict(base_env)
    env["RUST_TEST_THREADS"] = "1"
    env["RAYON_NUM_THREADS"] = "1"
    env["CARGO_MANIFEST_DIR"] = shard.binary.manifest_dir
    for name, path in bin_exes.items():
        env[f"CARGO_BIN_EXE_{name}"] = path

    cmd = [shard.binary.executable]
    if shard.binary.harness:
        cmd.extend(["--quiet", "--test-threads=1"])
        if shard.tests is not None:
            cmd.append("--exact")
            cmd.extend(shard.tests)

    t0 = time.monotonic()
    res = subprocess.run(
        cmd,
        cwd=shard.binary.manifest_dir,
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    elapsed = time.monotonic() - t0
    combined = (res.stdout or "") + (res.stderr or "")

    passed = failed = ignored = 0
    m = RESULT_RE.search(combined)
    if m:
        passed, failed, ignored = int(m.group(1)), int(m.group(2)), int(m.group(3))
        if shard.tests is not None:
            # With --exact filters, libtest reports 0 ignored; preserve the true count once.
            ignored = shard.ignored_count
    elif not shard.binary.harness:
        passed = 1 if res.returncode == 0 else 0
        failed = 0 if res.returncode == 0 else 1

    return ShardResult(shard, res.returncode, elapsed, passed, failed, ignored, combined)


def record_timing(timing_file: str | None, label: str, secs: float, status: str) -> None:
    if not timing_file:
        return
    with open(timing_file, "a", encoding="utf-8") as fh:
        fh.write(f"step\ttest\t{label}\t{int(round(secs))}\t{status}\n")


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo-root", required=True)
    parser.add_argument("--no-coverage", action="store_true")
    parser.add_argument("--cobertura-out", default="")
    parser.add_argument("--ignore-filename-regex", default="")
    parser.add_argument("--timing-file", default="")
    parser.add_argument("--jobs", type=int, default=0)
    parser.add_argument(
        "--partition",
        type=parse_partition,
        default=(1, 1),
        metavar="INDEX/COUNT",
        help="run only this machine's part of the tests; the parts together cover all of them",
    )
    args = parser.parse_args(argv)
    if args.partition[1] > 1 and not args.no_coverage:
        parser.error("--partition needs --no-coverage: one part alone cannot report full coverage")
    if not args.no_coverage and (not args.cobertura_out or not args.ignore_filename_regex):
        parser.error("--cobertura-out and --ignore-filename-regex are required unless --no-coverage is set")
    return args


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    timing_file = args.timing_file or None

    repo_root = Path(args.repo_root).resolve()
    jobs = args.jobs
    if jobs <= 0:
        jobs = int(os.environ.get("RUST_TEST_THREADS") or os.environ.get("CARGO_BUILD_JOBS") or "2")
    jobs = max(1, jobs)
    part_index, part_count = args.partition

    base_env = dict(os.environ)
    if args.no_coverage:
        run_env = base_env
        build_label = "cargo test build (no cov)"
        tests_label = f"cargo test ({jobs}x1T, no cov)"
        runner_tag = "test-runner"
    else:
        cov_target = resolve_cov_target_dir(repo_root, base_env)
        base_env["CARGO_TARGET_DIR"] = cov_target

        show = subprocess.run(
            ["cargo", "llvm-cov", "show-env"],
            cwd=str(repo_root),
            env=base_env,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        if show.returncode != 0:
            sys.stderr.write(show.stderr)
            return show.returncode

        run_env = dict(base_env)
        run_env.update(parse_show_env(show.stdout))
        run_env["CARGO_TARGET_DIR"] = cov_target

        # Clear stale .profraw files while keeping compiled artifacts intact.
        clean = subprocess.run(
            ["cargo", "llvm-cov", "clean", "--profraw-only"],
            cwd=str(repo_root),
            env=run_env,
        )
        if clean.returncode != 0:
            return clean.returncode
        build_label = "llvm-cov build"
        tests_label = f"llvm-cov tests ({jobs}x1T)"
        runner_tag = "cov-runner"

    t_build = time.monotonic()
    try:
        binaries, bin_exes = discover_binaries(repo_root, run_env)
    except RuntimeError as exc:
        record_timing(timing_file, build_label, time.monotonic() - t_build, "FAIL")
        sys.stderr.write(f"{exc}\n")
        return 1
    build_secs = time.monotonic() - t_build
    record_timing(timing_file, build_label, build_secs, "PASS")
    print(
        f"[{runner_tag}] built {len(binaries)} test binaries in {build_secs:.1f}s; "
        f"running across {jobs} single-threaded worker processes",
        flush=True,
    )

    with tempfile.TemporaryDirectory(prefix="rpe-cov-list-") as list_tmp:
        shards = build_shards(
            binaries,
            run_env,
            max_workers=jobs * part_count,
            tmp_dir=list_tmp,
            set_llvm_profile=not args.no_coverage,
        )
    if part_count > 1:
        total = len(shards)
        shards = select_partition(shards, part_index, part_count)
        print(f"[{runner_tag}] part {part_index} of {part_count}: {len(shards)} of {total} shards", flush=True)

    t_run = time.monotonic()
    results: list[ShardResult] = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as pool:
        futs = [pool.submit(run_shard, s, run_env, bin_exes) for s in shards]
        for fut in concurrent.futures.as_completed(futs):
            res = fut.result()
            results.append(res)
            tag = (
                f"{res.shard.binary.package}/{res.shard.binary.target_name}"
                if res.shard.shard_count == 1
                else f"{res.shard.binary.package}/{res.shard.binary.target_name}[{res.shard.shard_index + 1}/{res.shard.shard_count}]"
            )
            status = "ok" if res.returncode == 0 else "FAILED"
            if res.returncode != 0 or res.elapsed >= 2.0:
                print(
                    f"  {status:6s} {res.elapsed:6.2f}s  "
                    f"({res.passed} passed, {res.failed} failed, {res.ignored} ignored)  {tag}",
                    flush=True,
                )

    run_secs = time.monotonic() - t_run
    total_passed = sum(r.passed for r in results)
    total_failed = sum(r.failed for r in results)
    total_ignored = sum(r.ignored for r in results)
    failed_shards = [r for r in results if r.returncode != 0]

    for r in failed_shards:
        sys.stderr.write(
            f"\n--- FAILED: {r.shard.binary.package}/{r.shard.binary.target_name} "
            f"[{r.shard.shard_index + 1}/{r.shard.shard_count}] (exit {r.returncode}) ---\n"
        )
        sys.stderr.write(r.output)
        if not r.output.endswith("\n"):
            sys.stderr.write("\n")

    print(
        f"[{runner_tag}] test result: {'ok' if not failed_shards else 'FAILED'}. "
        f"{total_passed} passed; {total_failed} failed; {total_ignored} ignored; "
        f"wall {run_secs:.2f}s ({len(shards)} shards across {jobs} workers)",
        flush=True,
    )
    record_timing(
        timing_file,
        tests_label,
        run_secs,
        "PASS" if not failed_shards else "FAIL",
    )
    if failed_shards or args.no_coverage:
        return 1 if failed_shards else 0

    t_rep = time.monotonic()
    rep = subprocess.run(
        [
            "cargo",
            "llvm-cov",
            "report",
            "--ignore-filename-regex",
            args.ignore_filename_regex,
            "--cobertura",
            "--output-path",
            args.cobertura_out,
        ],
        cwd=str(repo_root),
        env=run_env,
    )
    rep_secs = time.monotonic() - t_rep
    record_timing(
        timing_file,
        "llvm-cov report (cobertura)",
        rep_secs,
        "PASS" if rep.returncode == 0 else "FAIL",
    )
    print(f"[cov-runner] cobertura report generated in {rep_secs:.1f}s", flush=True)
    return rep.returncode


if __name__ == "__main__":
    raise SystemExit(main())
