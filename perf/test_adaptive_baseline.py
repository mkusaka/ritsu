"""Check baseline gates and split rescue plumbing without starting a benchmark."""
from contextlib import redirect_stdout
from io import StringIO
from contextlib import redirect_stdout
import csv
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import baseline
from busy_tail_shards import free_depth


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
            control = baseline.ADAPTIVE + "+fcaaafa0@w2"
            self.assertEqual(baseline.rescue_probe(scene, control, None, counters=True), result)
            self.assertFalse(baseline.is_adaptive("proto-lazy+fcaaafa0@w2"))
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

    def test_report_pairs_the_two_joined_revisions(self):
        old = baseline.SHARDS + "+base"
        with TemporaryDirectory() as folder:
            root = Path(folder)
            host = root / "baseline-any-1"
            host.mkdir()
            (host / "any.csv").write_text(
                "scenario,runtime,round,metric,value\n"
                f"rest-burst-64,{old},0,cpu_us,10\n"
                f"rest-burst-64,{baseline.SHARDS},0,cpu_us,8\n"
                f"rest-burst-64,{old},0,p99_us,50\n"
                f"rest-burst-64,{baseline.SHARDS},0,p99_us,45\n")
            with redirect_stdout(StringIO()) as printed:
                baseline.compare(SimpleNamespace(root=root, runtimes=(old, baseline.SHARDS)))
            self.assertIn("(base 0.80-0.80)", printed.getvalue())
            self.assertIn("(base 0.90-0.90)", printed.getvalue())

    def test_recalibration_needs_three_valid_hosts_for_each_depth(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            arms = ("ritsu", "tokio", "proto-lazy", baseline.ADAPTIVE,
                    baseline.ADAPTIVE + "@w2", baseline.SHARDS)
            paths = []
            revision = "a" * 64
            for arch, machine in (("x64", "x86_64"), ("arm64", "aarch64")):
                for host in range(1, 4):
                    path = root / arch / f"baseline-any-{host}" / "any.csv"
                    path.parent.mkdir(parents=True)
                    path.with_name("environment.txt").write_text(
                        f"{revision}\nhost: {machine}-unknown-linux-gnu\nrelease: 1.101.0\n")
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
            env = bad.with_name("environment.txt")
            metadata = env.read_text()
            env.write_text(metadata.replace(revision, "b" * 64))
            with self.assertRaisesRegex(ValueError, 'checkout .+ differs from'):
                free_depth(root)
            env.write_text(metadata.replace('aarch64', 'x86_64'))
            with self.assertRaisesRegex(ValueError, 'need checkout and stable 1.101.0 host metadata'):
                free_depth(root)
            env.write_text(metadata)
            rows = bad.read_text()
            bad.write_text(rows + rows.splitlines()[1] + '\n')
            with self.assertRaisesRegex(ValueError, 'repeated ritsu round 0 metric counts'):
                free_depth(root)
            bad.write_text(rows.replace('client_busiest,0.89', 'client_busiest,0.9', 1))
            with self.assertRaisesRegex(ValueError, 'only 2 valid common rounds'):
                free_depth(root)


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
