#!/usr/bin/env python3
"""Unit tests for scripts/ci/run_cov_tests.py."""
from __future__ import annotations

import argparse
import random
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "ci"))
import run_cov_tests  # noqa: E402


class RunCovTestsUnitTest(unittest.TestCase):
    def test_parse_show_env(self) -> None:
        raw = (
            "info: something\n"
            "LLVM_PROFILE_FILE=D:/t/app-%p.profraw\n"
            '__CARGO_LLVM_COV_RUSTC_WRAPPER="1"\n'
            "EMPTY=\n"
        )
        parsed = run_cov_tests.parse_show_env(raw)
        self.assertEqual(parsed["LLVM_PROFILE_FILE"], "D:/t/app-%p.profraw")
        self.assertEqual(parsed["__CARGO_LLVM_COV_RUSTC_WRAPPER"], "1")
        self.assertEqual(parsed["EMPTY"], "")
        self.assertNotIn("info: something", parsed)

    def test_parse_terse_list(self) -> None:
        raw = "foo::bar: test\nbaz: benchmark\nalpha::beta: test\n"
        self.assertEqual(run_cov_tests.parse_terse_list(raw), ["foo::bar", "alpha::beta"])

    def test_shard_test_names_preserves_every_test_and_bounds_cmdline(self) -> None:
        tests = [f"module_{i % 5}::long_test_name_number_{i:04d}" for i in range(120)]
        shards = run_cov_tests.shard_test_names(tests, max_shards=5, max_cmdline_chars=400)
        self.assertGreaterEqual(len(shards), 5)
        flat = [t for s in shards for t in s]
        self.assertEqual(sorted(flat), sorted(tests))
        for s in shards:
            self.assertLessEqual(sum(len(t) + 1 for t in s), 400)

    def test_resolve_cov_target_dir_does_not_double_nest(self) -> None:
        root = Path("/repo")
        p1 = run_cov_tests.resolve_cov_target_dir(root, {"CARGO_TARGET_DIR": "/t/ci"})
        self.assertTrue(p1.endswith("llvm-cov-target"))
        p2 = run_cov_tests.resolve_cov_target_dir(root, {"CARGO_TARGET_DIR": p1})
        self.assertEqual(p1, p2)

    def test_parse_args_no_coverage_omits_report_flags(self) -> None:
        args = run_cov_tests.parse_args(["--repo-root", "/repo", "--no-coverage"])
        self.assertTrue(args.no_coverage)
        self.assertEqual(args.cobertura_out, "")
        with self.assertRaises(SystemExit):
            run_cov_tests.parse_args(["--repo-root", "/repo"])

    def test_parse_partition(self) -> None:
        self.assertEqual(run_cov_tests.parse_partition("2/3"), (2, 3))
        for bad in ("0/2", "3/2", "2", "1/0", "a/b", "1/2/3", ""):
            with self.assertRaises(argparse.ArgumentTypeError, msg=bad):
                run_cov_tests.parse_partition(bad)

    def test_partition_needs_no_coverage(self) -> None:
        cov = ["--repo-root", "/r", "--cobertura-out", "c", "--ignore-filename-regex", "x"]
        run_cov_tests.parse_args(cov)
        with self.assertRaises(SystemExit):
            run_cov_tests.parse_args([*cov, "--partition", "1/2"])

    def test_partitions_run_every_shard_exactly_once_in_any_build_order(self) -> None:
        def shards() -> list[run_cov_tests.TestShard]:
            out = []
            for package, target, n in (
                ("rpe-core", "core_suite", 4),
                ("rpe-gui", "rpe_gui", 8),
                ("rpe-core", "same_name", 1),
                ("rpe-gui", "same_name", 1),
                ("rpe-ai", "denoise_worker_process", 1),
            ):
                binary = run_cov_tests.TestBinary(package, target, f"/{package}/{target}", "/")
                for i in range(n):
                    prio = run_cov_tests.PRIORITY_WEIGHT.get(target, 10)
                    out.append(run_cov_tests.TestShard(binary, i, n, [f"t{i}"], 0, prio))
            return out

        def ids(items: list[run_cov_tests.TestShard]) -> list[tuple[str, str, int]]:
            return [(s.binary.package, s.binary.target_name, s.shard_index) for s in items]

        for count in (1, 2, 3, 20):
            seen: list[tuple[str, str, int]] = []
            for index in range(1, count + 1):
                # Each machine may see the binaries in a different order.
                mine = shards()
                random.Random(index).shuffle(mine)
                seen += ids(run_cov_tests.select_partition(mine, index, count))
            self.assertEqual(sorted(seen), sorted(ids(shards())), f"{count} parts")

        first = ids(run_cov_tests.select_partition(shards(), 1, 2))
        self.assertEqual(sum(t == "core_suite" for _, t, _ in first), 2)
        self.assertEqual(sum(t == "rpe_gui" for _, t, _ in first), 4)


if __name__ == "__main__":
    unittest.main()
