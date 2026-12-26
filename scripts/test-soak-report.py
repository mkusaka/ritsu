"""Exercise both native scheduler gates without a kernel ring."""
import pathlib
import runpy
import unittest

report = runpy.run_path(str(pathlib.Path(__file__).with_name("soak-report.py")))["report"]
SAMPLE = """scheduler=ticket-stealing
post_warmup_samples=2 rss_kib_per_hour=Some(1.5)
backend=Native ms=7200000 rounds=1 jobs=16 files=24 aborted_jobs=8 cancelled_files=4 fd_before=Some(5) fd_after=Some(5)
"""


class Summary(unittest.TestCase):
    def test_scheduler(self):
        self.assertIn("ticket-stealing", report(SAMPLE, 7200))
        atomic = SAMPLE.replace("ticket", "atomic")
        self.assertIn("atomic-stealing", report(atomic, 7200, "atomic-stealing"))
        with self.assertRaises(ValueError):
            report(atomic, 7200)

    def test_stall_policy(self):
        bounded = SAMPLE + "stall_ms=3000\n"
        self.assertIn("3000", report(bounded, 7200, stall_ms="3000"))
        for log in (SAMPLE, bounded + "stall_ms=3000\n", bounded.replace("3000", "50")):
            with self.subTest(log=log), self.assertRaises(ValueError):
                report(log, 7200, stall_ms=3000)

    def test_invalid_runs(self):
        for broken in (
            SAMPLE.replace("Native", "Blocking"),
            SAMPLE.replace("7200000", "7199999"),
            SAMPLE.replace("files=24", "files=23"),
            SAMPLE.replace("fd_after=Some(5)", "fd_after=Some(6)"),
            SAMPLE.replace("Some(1.5)", "Some(nan)"),
            SAMPLE + "scheduler=atomic-stealing\n",
        ):
            with self.subTest(log=broken), self.assertRaises(ValueError):
                report(broken, 7200)


if __name__ == "__main__":
    unittest.main()
