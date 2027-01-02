"""Check baseline gates and split rescue plumbing without starting a benchmark."""
from contextlib import redirect_stdout
from io import StringIO
import unittest
from unittest.mock import patch

import baseline


class CountLimits(unittest.TestCase):
    def test_arm_reports_unqualified_instructions_but_rejects_extra_allocations(self):
        instructions = "instructions/spawn_and_join"
        opens = "http_connection/open/allocations"
        limits = {instructions: 3312.9, opens: 10.5}
        rows = [(instructions, "ritsu", 3816), (opens, "ritsu", 11.325)]
        with patch.object(baseline, "LINUX", True), patch.object(baseline, "read_limits", side_effect=limits.copy), redirect_stdout(StringIO()):
            for arm, expected in ((True, [opens]), (False, [instructions, opens])):
                with patch.object(baseline, "ARM", arm):
                    self.assertEqual([line.split()[0] for line in baseline.check(rows)], expected)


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


class HoldProbe(unittest.TestCase):
    def test_arms_are_separate_builds_not_runtime_environment(self):
        with patch.object(baseline, "run") as run:
            baseline.build_prototypes(baseline.HOLD_ARMS, counters=True)
        settings = [(call.args[-1], call.kwargs["env"]["RITSU_TRIAL_LOOKOUT_HOLD"])
                    for call in run.call_args_list]
        self.assertEqual(settings, [(baseline.built(arm, True), hold)
                                    for arm, hold in baseline.HOLD_ARMS.items()])
        for arm in baseline.HOLD_ARMS:
            self.assertEqual(baseline.program("probe", arm)[-1], "proto")

    def test_rest_cell_includes_the_late_child_in_its_tail(self):
        text = ("seed,rest,9000,0\ncounts,rest,90,1,3,2,0.2\n"
                "attempt,rest,40,40100,1400,0\nattempt,rest,80,81000,4600,1\n")
        row = baseline.hold_rows("blocked-worker-rest", text, 2, 0, False)
        self.assertEqual(row, {"rest_p50_us": 1400, "rest_p99_us": 4600,
                               "rest_p999_us": 4600, "rest_max_us": 4600, "rest_missed": 1, "rest_seed_us": 9000})
        self.assertEqual(baseline.hold_rows("blocked-worker-rest", text, 2, 0, True),
                         {"rest_looks_per_second": 90, "rest_finds": 1, "rest_retries": 3, "rest_rests": 2})
        with self.assertRaises(baseline.defaults.Failure):
            baseline.hold_rows("blocked-worker-rest", text.replace(",3,2,", ",3,0,"), 2, 0, True)
        with self.assertRaises(baseline.defaults.Failure):
            baseline.hold_rows("blocked-worker-rest", text.rsplit("attempt", 1)[0], 2, 0, False)

    def test_rare_cost_and_find_rate_are_checked_separately(self):
        text = "counts,rare,190,20,20,0,20.0\nrare,20,0\n"
        self.assertEqual(baseline.hold_rows("lookout-rare", text, 20, 0.01, False),
                         {"cpu_us_per_second": 500, "missed": 0})
        self.assertEqual(baseline.hold_rows("lookout-rare", text, 20, 0, True)["rare_finds"], 20)
        with self.assertRaises(baseline.defaults.Failure):
            baseline.hold_rows("lookout-rare", text.replace(",20,20,", ",5,20,"), 20, 0, True)


if __name__ == "__main__":
    unittest.main()
