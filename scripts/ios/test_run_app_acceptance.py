#!/usr/bin/env python3
"""Host checks for the running-app evidence collector's acceptance and ownership guards."""
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from run_app_acceptance import COAST, HILLS, MODEL, Runner, catalog_snapshot, checkpoints


class RunningAppAcceptanceTests(unittest.TestCase):
    def test_requires_all_checkpoints_in_order(self):
        one = 'ACCEPTANCE {"checkpoint":"one", "text":["rating"]}'
        two = 'ACCEPTANCE {"checkpoint":"two", "text":["rating"]}'
        self.assertEqual(len(checkpoints(f"{one}\n{two}", ("one", "two"))), 2)
        for log in ("", one, f"{two}\n{one}", f"{one}\n{two}\n{two}"):
            with self.assertRaises(ValueError):
                checkpoints(log, ("one", "two"))

    def test_catalog_check_is_read_only_and_checks_other_photo(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "catalog.rpedb"
            with sqlite3.connect(path) as connection:
                connection.execute("CREATE TABLE assets(id, filename, content_hash, rating, flag, label)")
                connection.executemany("INSERT INTO assets VALUES (?, ?, ?, ?, ?, ?)",
                                       [(1, COAST, "a", 5, 0, "none"), (2, HILLS, "b", 3, 0, "none")])
            self.assertEqual([row["rating"] for row in catalog_snapshot(path, (5, 0, "none"))], [5, 3])
            with self.assertRaises(ValueError):
                catalog_snapshot(path, (4, 0, "none"))
            with sqlite3.connect(path) as connection:
                connection.execute("UPDATE assets SET flag=-1, label='blue' WHERE id=1")
            self.assertEqual(catalog_snapshot(path, (5, -1, "blue"))[0]["label"], "blue")
            for unexpected in ((5, 0, "blue"), (5, -1, "red")):
                with self.assertRaises(ValueError):
                    catalog_snapshot(path, unexpected)
            with sqlite3.connect(path) as connection:
                connection.execute("UPDATE assets SET rating=5 WHERE id=2")
            with self.assertRaises(ValueError):
                catalog_snapshot(path, (5, -1, "blue"))
            with self.assertRaises(sqlite3.OperationalError):
                catalog_snapshot(Path(directory) / "absent", (0, 0, "none"))
            self.assertFalse((Path(directory) / "absent").exists())

    def test_cleanup_guard_refuses_unowned_or_wrong_simulator(self):
        with patch("run_app_acceptance.git", return_value="revision"):
            runner = Runner(Path("out"), 1)
        with self.assertRaises(RuntimeError):
            runner.sim("delete")
        runner.udid = "synthetic-id"
        device = {"name": runner.name, "udid": runner.udid, "deviceTypeIdentifier": MODEL}
        for changed in ({"name": "existing device"}, {"deviceTypeIdentifier": "wrong model"}, {"udid": "other"}):
            with patch.object(runner, "run", return_value=json.dumps({"devices": {"runtime": [dict(device, **changed)]}})):
                with self.assertRaises(ValueError):
                    runner.confirm_owner("check")


if __name__ == "__main__":
    unittest.main()
