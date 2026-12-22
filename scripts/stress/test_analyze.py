"""`python -m unittest discover -s scripts/stress` (#529)."""

import unittest

import analyze

DONE = {"exit_code": 0, "finished": True, "hung": False}


def run(cycles=4, memory=lambda cycle: 500, stuck=0, fps=60):
    rows = []
    for cycle in range(cycles):
        active = ["browse", "jumps", "alternate", "strokes", "import"]
        phases = [p for p in active for _ in range(2)] + ["idle"] * 12
        for second, phase in enumerate(phases):
            row = {column: "0" for column in analyze.QUEUES}
            row.update(
                cycle=str(cycle),
                phase=phase,
                elapsed_s=str(cycle * 100 + second),
                frames=str((cycle * 100 + second) * fps),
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

    def test_work_that_never_drains_fails(self):
        failures = analyze.judge(DONE, run(stuck=2))
        self.assertTrue(any("never drained" in f for f in failures))

    def test_growth_across_cycles_fails_but_warm_up_does_not(self):
        failures = analyze.judge(DONE, run(cycles=5, memory=lambda c: 500 + 200 * c))
        self.assertTrue(any("grew" in f for f in failures))
        warm_up = run(cycles=5, memory=lambda c: 200 if c == 0 else 900)
        self.assertEqual(analyze.judge(DONE, warm_up), [])


if __name__ == "__main__":
    unittest.main()
