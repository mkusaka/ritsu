"""Check the split rescue plumbing without starting a benchmark."""
import unittest
from unittest.mock import patch

import baseline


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


if __name__ == "__main__":
    unittest.main()
