#!/usr/bin/env python3
"""Fast regression checks for the functional parity evidence runner."""
import unittest
from unittest.mock import patch
from pathlib import Path
from tempfile import TemporaryDirectory

from check_parity import ROOT, PARITY, PARITY_HEADER, read_csv
from run_parity import CHECKS, passing_tests, run_check, validate_inventory


class ParityRunnerTests(unittest.TestCase):
    def test_inventory_references(self):
        validate_inventory(read_csv(ROOT / PARITY, PARITY_HEADER))

    def test_requires_successful_expected_test(self):
        expected = ("replays_tablet_develop_recipe",)
        success = "test replays_tablet_develop_recipe ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"
        self.assertTrue(passing_tests(success, expected))
        self.assertFalse(passing_tests(success.replace("replays_tablet_develop_recipe", "other"), expected))
        self.assertFalse(passing_tests(success.replace("1 passed", "0 passed"), expected))
        self.assertFalse(passing_tests(success.replace("0 ignored", "1 ignored"), expected))
        self.assertFalse(passing_tests(success.splitlines()[0], expected))
        self.assertFalse(passing_tests(success.replace("0 failed", "1 failed"), expected))
        self.assertFalse(passing_tests(success + "\n" + success, expected))
        self.assertTrue(passing_tests(success.replace("test replays", "test module::replays"), expected))

    def test_cargo_zero_tests_is_failure_even_on_success_exit(self):
        def capture(_args, path, _timeout, _env):
            path.write_text("test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out")
            return 0

        with TemporaryDirectory() as directory, patch("run_parity.capture", capture):
            result = run_check(CHECKS[0], Path(directory), 1, {})
            self.assertEqual(result["status"], "failed")
            self.assertFalse(result["checks"][0]["passed"])


if __name__ == "__main__":
    unittest.main()
