"""Exercise the archived-arm routing without running any benchmarks."""
import csv
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import baseline


class Price(unittest.TestCase):
    def test_separate_timing_and_attribution(self):
        with patch.object(baseline, "run", return_value="320,680,910,499,0\n"):
            self.assertEqual(baseline.rescue_probe("proto-lazy", [0, 1], False),
                             {"p50_us": 320, "p99_us": 680, "p999_us": 910})
            self.assertEqual(baseline.rescue_probe("proto-lazy", [0, 1], True),
                             {"looked": 499, "called": 0})

    def test_only_watched_prototypes_enter_rescue(self):
        control = "proto-lazy+aaaaaaaa"
        watched = {"proto-lazy", "proto-lazy+bbbbbbbb@h32"}
        arms = watched | {"ritsu", "tokio"}
        with (
            TemporaryDirectory() as out,
            patch.dict(baseline.os.environ, TRAFFIC_CONTROL=control),
            patch.object(baseline.sys, "argv", ["baseline.py", "lookout", "--out", out,
                         "--only", "single-5000", "--rounds", "1", "--runtimes", ",".join(sorted(arms))]),
            patch.object(baseline, "build"), patch.object(baseline, "build_prototypes"),
            patch.object(baseline, "processors", return_value=([0, 1], [2, 3])),
            patch.object(baseline, "prototype_work"),
            patch.object(baseline, "price_sample", return_value={"value": 1}),
            patch.object(baseline, "rescue_probe") as probe,
            patch.object(baseline, "run"),
        ):
            self.assertFalse(baseline.main())
            with (Path(out) / "lookout.csv").open() as source:
                rows = list(csv.DictReader(source))
            for case in ("single-5000", "idle", "rescue"):
                actual = {r["runtime"] for r in rows if r["scenario"] == case}
                self.assertEqual(actual, watched if case == "rescue" else arms | {control})
            self.assertEqual({call.args[0] for call in probe.call_args_list}, watched)


if __name__ == "__main__":
    unittest.main()
