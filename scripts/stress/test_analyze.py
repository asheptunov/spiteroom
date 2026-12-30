"""`python -m unittest discover -s scripts/stress` (#529)."""

import contextlib
import io
from pathlib import Path
import sqlite3
import sys
import tempfile
import unittest
from unittest import mock

import analyze
import denoise_memory
import probes
import run as driver

DONE = {"exit_code": 0, "finished": True, "hung": False}


def run(cycles=4, memory=lambda cycle: 500, stuck=0, fps=60):
    rows = []
    for cycle in range(cycles):
        active = ["browse", "jumps", "alternate", "strokes", "import"]
        phases = [p for p in active for _ in range(2)] + ["idle"] * 12
        for second, phase in enumerate(phases, cycle * len(phases)):
            row = {column: "0" for column in analyze.QUEUES}
            row.update(
                cycle=str(cycle),
                phase=phase,
                elapsed_s=str(second),
                frames=str(second * fps),
                first_thumb_ms="12",
                private_mib=str(memory(cycle)),
                cpu_percent="3",
            )
            if phase == "idle":
                row["thumbs_in_flight"] = str(stuck)
            rows.append(row)
    return rows


class Judge(unittest.TestCase):
    def test_a_steady_run_passes(self):
        self.assertEqual(analyze.judge(DONE, run()), [])

    def test_crash_and_hang_fail(self):
        crashed = {"exit_code": 101, "finished": False, "hung": False}
        self.assertIn("did not finish", analyze.judge(crashed, run())[0])
        hung = {"exit_code": 1, "finished": False, "hung": True}
        self.assertIn("hang", analyze.judge(hung, run())[0])

    def test_a_throttled_window_fails(self):
        self.assertIn("4 frames a second", analyze.judge(DONE, run(fps=4))[0])

    def test_a_window_that_stops_painting_for_seconds_fails(self):
        rows = run()
        for row in rows[30:]:
            row["elapsed_s"] = str(float(row["elapsed_s"]) + 16)
        failures = analyze.judge(DONE, rows)
        self.assertEqual(len(failures), 1)
        self.assertIn("froze 1 times, for up to 17 seconds (cycle 1, strokes", failures[0])
        # A locked session paints rarely, so its gaps say nothing.
        self.assertEqual(analyze.judge({**DONE, "screen_locked": True}, rows), [])

    def test_freezes_are_read_from_the_apps_own_rows(self):
        # The driver missed eight seconds of a window that kept painting.
        painted = run()
        samples = painted[:23] + painted[31:]
        self.assertIn("froze", analyze.judge(DONE, samples)[0])
        self.assertEqual(analyze.judge(DONE, samples, painted), [])

    def test_a_freeze_says_whether_the_whole_pc_stalled(self):
        def judge(stall):
            painted, samples = run(), run()
            for row in painted + samples:
                late = 5 if float(row["elapsed_s"]) >= 30 else 0
                row["elapsed_s"] = str(float(row["elapsed_s"]) + late)
                row["unix_s"] = str(1000 + float(row["elapsed_s"]))
                row["sampled_unix_s"], row["pc_stall_s"] = row["unix_s"], "0.0"
            samples[30]["pc_stall_s"] = stall
            return analyze.judge(DONE, samples, painted)

        # Either way the run fails.
        self.assertIn("the whole PC stalled during 1 of them", judge("4.8")[0])
        self.assertIn("the whole PC stalled during 0 of them", judge("0.2")[0])

    def test_app_rows_leave_out_the_done_line_and_a_cut_row(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder, "app.csv")
            self.assertIsNone(analyze.app_rows(path))
            for end in ("done", "3"):
                path.write_text(f"elapsed_s,phase\n1,idle\n2,idle\n{end}\n", encoding="utf-8")
                self.assertEqual([r["elapsed_s"] for r in analyze.app_rows(path)], ["1", "2"])

    def test_a_stall_is_the_delay_beyond_the_sleep_and_is_reported_once(self):
        now = [0.0]
        stalls = probes.Stalls(clock=lambda: now[0])
        for step in (0.1, 4.1, 0.1):
            now[0] += step
            stalls.beat()
        self.assertEqual(stalls.take(), 4.0)
        self.assertEqual(stalls.take(), 0.0)

    def test_every_run_starts_from_the_first_catalog(self):
        with tempfile.TemporaryDirectory() as folder:
            database = Path(folder, "catalog.rpedb")

            def edits(sql=None):
                with contextlib.closing(sqlite3.connect(database)) as db:
                    if sql:
                        db.execute(sql)
                        db.commit()
                    return db.execute("SELECT count(*) FROM edits").fetchone()[0]

            with contextlib.closing(sqlite3.connect(database)) as db:
                db.execute("PRAGMA journal_mode=WAL")
                db.execute("CREATE TABLE edits (id INTEGER)")
            driver.restore_start(database)
            self.assertEqual(edits("INSERT INTO edits VALUES (1)"), 1)
            driver.restore_start(database)
            self.assertEqual(edits(), 0)

    def test_a_locked_session_is_not_measured_rather_than_failed(self):
        locked = {**DONE, "screen_locked": True}
        self.assertEqual(analyze.judge(locked, run(fps=4)), [])
        failures = analyze.judge(locked, run(fps=4, stuck=2))
        self.assertTrue(any("never drained" in f for f in failures))
        self.assertFalse(any("frames a second" in f for f in failures))

    def test_only_a_known_locked_flag_counts_as_locked(self):
        self.assertIs(probes.locked_from_flags(1, 0), True)
        self.assertIs(probes.locked_from_flags(1, 1), False)
        self.assertIsNone(probes.locked_from_flags(1, -1))
        self.assertIsNone(probes.locked_from_flags(0, 0))

    def test_a_locked_session_at_the_start_launches_nothing(self):
        with tempfile.TemporaryDirectory() as folder:
            database = Path(folder, "local", driver.APP_DIR, "catalog.rpedb")
            database.parent.mkdir(parents=True)
            database.touch()
            out = Path(folder, "out")
            argv = ["run.py", "--catalog", folder, "--binary", "app", "--out", str(out)]
            with mock.patch.object(sys, "argv", argv), mock.patch.object(
                probes, "screen_locked", return_value=True
            ), mock.patch("subprocess.Popen") as launch, contextlib.redirect_stdout(
                io.StringIO()
            ):
                self.assertEqual(driver.main(), analyze.NOT_MEASURED_EXIT)
            launch.assert_not_called()
            verdict = (out / "verdict.txt").read_text(encoding="utf-8")
            self.assertEqual(verdict.strip(), "not measured: screen locked")

    def test_work_that_never_drains_fails(self):
        failures = analyze.judge(DONE, run(stuck=2))
        self.assertTrue(any("never drained" in f for f in failures))

    def test_growth_across_cycles_fails_but_warm_up_does_not(self):
        failures = analyze.judge(DONE, run(cycles=5, memory=lambda c: 500 + 200 * c))
        self.assertTrue(any("grew" in f for f in failures))
        warm_up = run(cycles=5, memory=lambda c: 200 if c == 0 else 900)
        self.assertEqual(analyze.judge(DONE, warm_up), [])


class DenoiseMemory(unittest.TestCase):
    def test_each_phase_reports_its_peak_and_end(self):
        rows = [
            {"phase": "preview", "private_mib": value, "gpu_dedicated_mib": ""}
            for value in (100.0, 900.0, 400.0)
        ]
        self.assertEqual(
            denoise_memory.peaks(rows), {"preview": {"private_mib": (900.0, 400.0)}}
        )


if __name__ == "__main__":
    unittest.main()
