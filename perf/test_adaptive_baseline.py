"""Check the split rescue plumbing without starting a benchmark."""
import csv
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import baseline
from busy_tail_shards import free_depth


class RescueProbe(unittest.TestCase):
    def test_first_and_series_are_separate_uninstrumented_commands(self):
        with patch.object(baseline, "run", return_value="100,200,300,0,0") as run:
            for part in ("first", "series"):
                result = baseline.rescue_probe(f"blocked-worker-{part}", baseline.ADAPTIVE, [2, 3])
                command = run.call_args.args
                self.assertEqual(command[:3], ("taskset", "-c", "2,3"))
                self.assertEqual(command[-2:], (f"rescue-{part}", 500))
                self.assertNotIn("-counters", str(command[3]))
                self.assertEqual(result["p99_us"], 200)

    def test_attribution_gates_are_opposite_for_the_two_policies(self):
        scene = "blocked-worker-first"
        with patch.object(baseline, "run", return_value="100,200,300,10,490") as run:
            result = baseline.rescue_probe(scene, baseline.ADAPTIVE, None, counters=True)
            self.assertIn("-counters", str(run.call_args.args[0]))
            self.assertEqual(result, {"patrol_fraction": 0.02, "call_fraction": 0.98})
            with self.assertRaises(baseline.defaults.Failure):
                baseline.rescue_probe(scene, "proto-lazy", None, counters=True)
        with patch.object(baseline, "run", return_value="100,200,300,490,10"):
            result = baseline.rescue_probe(scene, "proto-lazy", None, counters=True)
            self.assertEqual(result, {"patrol_fraction": 0.98, "call_fraction": 0.02})
            with self.assertRaises(baseline.defaults.Failure):
                baseline.rescue_probe(scene, baseline.ADAPTIVE, None, counters=True)


class JoinedScreen(unittest.TestCase):
    def test_same_binary_switches_only_the_join(self):
        shared = baseline.program("server", baseline.ADAPTIVE)
        joined = baseline.program("server", baseline.SHARDS)
        self.assertEqual(joined, ["env", "PROTO_OWN_EVENT_QUEUES=1", *shared])
        with patch.object(baseline, "run") as run:
            baseline.build_prototypes((baseline.ADAPTIVE, baseline.SHARDS))
            run.assert_called_once()
            self.assertIn("proto-shards", run.call_args.args)

    def test_recalibration_needs_three_valid_hosts_for_each_depth(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            arms = ("ritsu", "tokio", "proto-lazy", baseline.ADAPTIVE,
                    baseline.ADAPTIVE + "@w2", baseline.SHARDS)
            paths = []
            for arch in ("x64", "arm64"):
                for host in range(1, 4):
                    path = root / arch / f"baseline-any-{host}" / "any.csv"
                    path.parent.mkdir(parents=True)
                    paths.append(path)
                    with path.open("w", newline="") as file:
                        writer = csv.writer(file)
                        writer.writerow(("scenario", "runtime", "round", "metric", "value"))
                        for scene in baseline.DEPTH:
                            for i in range(3):
                                for arm in arms:
                                    values = dict(counts=1, client_busiest=.89, busy_workers=1.9,
                                                  fewest_of_a_connection=1, cpu_us=4, p99_us=400,
                                                  mean_us=375, per_second=500_000)
                                    writer.writerows((scene, arm, i, key, value) for key, value in values.items())
            rows, passed = free_depth(root)
            self.assertTrue(passed)
            self.assertEqual(len(rows), 12)
            self.assertEqual({(r['target'], r['cell']) for r in rows},
                             {(8, 'closed-250-64'), (12, 'closed-166-64')})
            bad = paths[-1]
            bad.write_text(bad.read_text().replace('client_busiest,0.89', 'client_busiest,0.9', 1))
            with self.assertRaisesRegex(ValueError, 'only 2 valid common rounds'):
                free_depth(root)


if __name__ == "__main__":
    unittest.main()
