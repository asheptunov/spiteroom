#!/usr/bin/env python3
"""Unit tests for scripts/ci/run_cov_tests.py."""
from __future__ import annotations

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


if __name__ == "__main__":
    unittest.main()
