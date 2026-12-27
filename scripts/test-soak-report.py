"""Exercise the native scheduler gates without a kernel ring."""
import pathlib
import runpy
import unittest

report = runpy.run_path(str(pathlib.Path(__file__).with_name("soak-report.py")))["report"]
SAMPLE = """scheduler=ticket-stealing
ms=32000 rounds=256 file_cancel=3 sampled_peak_fd=6 rss_kib=Some(2000)
ms=2432000 rounds=512 file_cancel=4 sampled_peak_fd=7 rss_kib=Some(2001)
post_warmup_samples=2 rss_kib_per_hour=Some(1.5) first_kib=Some(2000) latest_kib=Some(2001)
backend=Native ms=7200000 rounds=512 jobs=8192 files=12288 aborted_jobs=4096 cancelled_files=4 fd_before=Some(5) fd_after=Some(5) sampled_peak_fd=7 sampled_peak_rss_kib=Some(2001)
"""


class Summary(unittest.TestCase):
    def test_interrupted_marker_archive(self):
        root = pathlib.Path(__file__).resolve().parents[1]
        check = runpy.run_path(str(root / "scripts/fault-report.py"))
        records = (root / "perf/uring-recovery-1bc057b5.txt").read_text()
        self.assertIn("7,946 six-lane waves", check["report"](records, 1800))
        self.assertIn("15,892 recoveries", check["pressure_report"](records, 1800, True))

    def test_mixed_recovery_archive(self):
        root = pathlib.Path(__file__).resolve().parents[1]
        check = runpy.run_path(str(root / "scripts/fault-report.py"))
        records = (root / "perf/uring-recovery-b4d4298e.txt").read_text()
        self.assertEqual(records.count("fault_progress waves="), 30)
        self.assertIn("7,920 six-lane waves", check["report"](records, 1800, checkpoints=True))
        missing = "\n".join(line for line in records.splitlines()
                            if not line.startswith("fault_progress "))
        with self.assertRaisesRegex(ValueError, "Missing recovery checkpoint"):
            check["report"](missing, 1800, checkpoints=True)
        self.assertIn("31,680 recoveries", check["pressure_report"](records, 1800, mixed=True))
        with self.assertRaises(ValueError):
            check["report"](records.split("\n", 1)[1], 1800)

    def test_ordered_reaper_archive(self):
        root = pathlib.Path(__file__).resolve().parents[1]
        check = runpy.run_path(str(root / "scripts/fault-report.py"))
        records = (root / "perf/uring-recovery-39692a19.txt").read_text()
        self.assertIn("7,932 six-lane waves", check["report"](records, 1800, checkpoints=True))
        self.assertIn("31,728 recoveries", check["pressure_report"](records, 1800, mixed=True))

    def test_scheduler(self):
        self.assertIn("ticket-stealing", report(SAMPLE, 7200))
        default = SAMPLE.replace("ticket-stealing", "work-stealing")
        self.assertIn("work-stealing", report(default, 7200, "work-stealing"))
        with self.assertRaises(ValueError):
            report(default.replace("fd_after=Some(5)", "fd_after=Some(7)"), 7200, "work-stealing")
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
            SAMPLE.replace("files=12288", "files=23"),
            SAMPLE.replace("rounds=256", "rounds=255"),
            SAMPLE.replace("file_cancel=3", "file_cancel=5"),
            SAMPLE.replace("sampled_peak_fd=6", "sampled_peak_fd=8"),
            SAMPLE.replace("rss_kib=Some(2000)", "rss_kib=Some(2002)"),
            SAMPLE.replace("ms=32000", "ms=32000 ms=32000"),
            SAMPLE.replace("latest_kib=Some(2001)", "latest_kib=Some(0)"),
            SAMPLE.replace("samples=2", "samples=3"),
            SAMPLE.replace("fd_after=Some(5)", "fd_after=Some(6)"),
            SAMPLE.replace("Some(1.5)", "Some(nan)"),
            SAMPLE.replace("Some(1.5)", "Some(0.5)"),
            SAMPLE + "scheduler=atomic-stealing\n",
        ):
            with self.subTest(log=broken), self.assertRaises(ValueError):
                report(broken, 7200)


class RecoveryReport(unittest.TestCase):
    def test_descriptor_exhaustion(self):
        parse = runpy.run_path(str(pathlib.Path(__file__).with_name("fault-report.py")))["pressure_report"]
        log = ("descriptor pressure checked requests=300 elapsed_ms=62000 "
               "worst_ms=241 peak_idle_fd=4 before=(4, 2) after=(4, 2)")
        self.assertIn("300 recoveries", parse(log, 60))
        mixed = "mixed waves=75 reaper_lost=75 reaper_delayed=75 local_lost=75 local_delayed=75\n"
        self.assertIn("75 waves", parse(mixed + log, 60, mixed=True))
        for bad in ("", mixed * 2, mixed.replace("75", "74"), mixed.replace("local_lost=75", "local_lost=76")):
            with self.assertRaises(ValueError):
                parse(bad + log, 60, mixed=True)
        pair = "paired waves=150 lost=150 delayed=150\n"
        self.assertIn("150 pairs", parse(pair + log, 60, True))
        for bad in ("", pair * 2, pair.replace("150", "149"),
                    pair.replace("lost=150", "lost=151")):
            with self.assertRaises(ValueError):
                parse(bad + log, 60, True)
        for bad in (
            "",
            log + "\n" + log,
            log + " trailing",
            log + "\ndescriptor pressure checked incomplete",
            mixed + log,
            log.replace("300", "0"),
            log.replace("62000", "59000"),
            log.replace("241", "0"),
            log.replace("241", "62001"),
            log.replace("idle_fd=4", "idle_fd=5"),
            log.replace("after=(4, 2)", "after=(4, 3)"),
            log.replace("after=(4, 2)", "after=(5, 2)"),
        ):
            with self.subTest(log=bad), self.assertRaises(ValueError):
                parse(bad, 60)

    def test_mixed_paths(self):
        parse = runpy.run_path(str(pathlib.Path(__file__).with_name("fault-report.py")))["report"]
        log = """fault_progress waves=256 worst_ms=241 resources=(9, 3)
wave_ms p50=205 p95=211 p99=215 overflow=0
fault_max_ms lost=240 lost_denied=230 delayed=106 delayed_denied=110 delayed_requests=600
double_loss waves=300 requests=1200 worst_ms=241 elapsed_ms=62000 before=(6, 2) after=(6, 2)
"""
        self.assertIn("300 six-lane waves", parse(log, 60))
        short = (log.split("\n", 1)[1].replace("waves=300", "waves=255")
                 .replace("requests=1200", "requests=1020")
                 .replace("delayed_requests=600", "delayed_requests=510"))
        self.assertIn("255 six-lane waves", parse(short, 60, checkpoints=True))
        for bad in (
            log + log,
            log.replace("62000", "59000"),
            log.replace("waves=256", "waves=257"),
            log.replace("resources=(9, 3)", "resources=(0, 3)"),
            log.replace("worst_ms=241 resources", "worst_ms=242 resources"),
            log.replace("overflow=0", "overflow=4").replace("worst_ms=241 elapsed", "worst_ms=10000 elapsed"),
            log.replace("600", "599"),
            log.replace("1200", "1199"),
            log.replace("p95=211", "p95=220"),
            log.replace("overflow=0", "overflow=2"),
            log.replace("lost=240", "lost=242"),
            log.replace("after=(6, 2)", "after=(6, 3)"),
        ):
            with self.subTest(log=bad), self.assertRaises(ValueError):
                parse(bad, 60)


if __name__ == "__main__":
    unittest.main()
