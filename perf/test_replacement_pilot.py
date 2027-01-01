"""The pilot must not turn unavailable software counters into zero."""
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from defaults import Failure
from replacement_burst_trial import collect as collect_trial
from replacement_cost import PMU, futex_wakes, perf_values, thread_deltas
from replacement_pilot import collect, stat_counts


class PerfStat(unittest.TestCase):
    def test_read_only_completed_software_counts(self):
        found = stat_counts('# started\n1042,,context-switches,1,100.00,,\n0,,cpu-migrations,1,100.00,,\n')
        self.assertEqual(found, {'context-switches': 1042, 'cpu-migrations': 0})

    def test_reject_unsupported_counter(self):
        with self.assertRaisesRegex(Failure, 'both software counters'):
            stat_counts('<not supported>,,context-switches,0,0.00,,\n0,,cpu-migrations,1,100.00,,\n')


class BurstCost(unittest.TestCase):
    def test_pmu_missing_or_multiplexed_is_not_zero(self):
        data = ('10,,cycles:u,42000,100.00,,\n<not supported>,,cycles:k,0,0.00,,\n'
                '100,,instructions:u,1000,95.00,,\n0,,instructions:k,1,100.00,,\n')
        self.assertEqual(perf_values(data, PMU), {'cycles:u': 10, 'instructions:k': 0})

    def test_futex_wake_return_distinguishes_absent_waiter_from_error(self):
        with tempfile.TemporaryDirectory() as path:
            trace = Path(path) / 'futex.1'
            trace.write_text('futex(0x1, FUTEX_WAIT_PRIVATE, 0, NULL) = 0\n'
                             'futex(0x2, FUTEX_WAKE_PRIVATE, 1) = 0\n'
                             'futex(0x2, FUTEX_WAKE, 1) = 1\n'
                             'futex(0x2, FUTEX_WAKE_BITSET_PRIVATE, 1, 0xffffffff) = -1 EINVAL (Invalid argument)\n')
            self.assertEqual(futex_wakes([trace]), dict(futex_wakes=3, futex_wake_zero=1, futex_wake_errors=1))
            trace.write_text('futex(0x2, FUTEX_WAKE_PRIVATE, 1) = ?\n')
            with self.assertRaisesRegex(Failure, 'without a recorded return'):
                futex_wakes([trace])

    def test_thread_time_and_idle_residencies_have_different_scopes(self):
        before = {'12': dict(name='worker', start=42, user_ticks=4, kernel_ticks=1, cpu_ns=53_000_000)}
        after = {'12': dict(before['12'], kernel_ticks=3, cpu_ns=75_000_000)}
        total, workers = thread_deltas(before, after, {'0/state0': 25}, {'0/state0': 35})
        self.assertEqual(workers['12'], dict(user_ticks=0, kernel_ticks=2, cpu_ns=22_000_000))
        self.assertEqual(total['cpu_ns'], 22_000_000)
        self.assertEqual(total['cpu_idle_exits'], 10)
        with self.assertRaisesRegex(Failure, 'identity changed'):
            thread_deltas(before, {'12': dict(after['12'], start=43)}, {}, {})
        total, _ = thread_deltas(before, after, {}, {})
        self.assertNotIn('cpu_idle_exits', total)

    def test_cost_rotates_three_arms_and_keeps_fallback_separate(self):
        timing = dict(replies=50_000, max_us=200, per_second=5000, near=.8, client_lag_us=10)
        with tempfile.TemporaryDirectory() as path, \
             patch('replacement_pilot.b.socket_sample', return_value=timing) as untraced, \
             patch('replacement_pilot.count_sample', return_value=(50_000, {'sample': 1})) as counted:
            out = Path(path)
            self.assertFalse(collect(out, out, ([0, 2], [1, 3]), 1, 'burst-cost', ('cycles:u',)))
            self.assertEqual([call.args[1] for call in untraced.call_args_list],
                             ['tokio', 'proto-candidate', 'ritsu', 'proto-candidate', 'ritsu', 'tokio',
                              'ritsu', 'tokio', 'proto-candidate'])
            self.assertEqual([call.args[1] for call in counted.call_args_list if call.args[4] == 'callgrind'],
                             ['proto-candidate', 'ritsu', 'tokio'])
            self.assertEqual([call.args[1] for call in counted.call_args_list if call.args[4] == 'scheduler'],
                             ['proto-candidate', 'tokio'])


class BurstTrial(unittest.TestCase):
    def test_covers_four_cells_and_keeps_held_miss(self):
        def timing(case, *_args, **_kwargs):
            return dict(replies=50_000, max_us=100, per_second=5000, client_lag_us=10,
                        near=.8 if case[0].startswith('burst') else .01)

        def help_probe(*_args, probes):
            arm, _ = probes[0]
            return [('help-one-cpu', arm, 200, {'held_p99_us': 3001 if arm == 'reuse-steal' else 2000})]

        with tempfile.TemporaryDirectory() as path, \
             patch('replacement_burst_trial.b.socket_sample', side_effect=timing) as untraced, \
             patch('replacement_burst_trial.count_sample', return_value=(50_000, {'alloc_ops': 1})) as counted, \
             patch('replacement_burst_trial.help_rows', side_effect=help_probe):
            out = Path(path)
            self.assertTrue(collect_trial(out, out, ([0, 2], [1, 3]), 1, 'reuse-steal'))
            self.assertEqual(untraced.call_count, 4 * 5 * 4)
            self.assertEqual([call.args[1] for call in counted.call_args_list], ['proto-candidate', 'reuse-steal'])
            self.assertIn('exceeds 3000 us', (out / 'failures.log').read_text())


class HelpPlacement(unittest.TestCase):
    def test_only_server_cpus_go_to_each_help_probe(self):
        with tempfile.TemporaryDirectory() as path, \
             patch('replacement_pilot.b.rescue_probe', return_value={'p99_us': 900}) as rescue, \
             patch('swap_checks.help_sample', return_value={'lost': 0, 'held_p99_us': 600}) as held:
            out = Path(path)
            self.assertFalse(collect(out, out, ([0, 2], [1, 3]), 1, 'help'))
            self.assertEqual([call.args[2] for call in rescue.call_args_list], [[0, 2]] * 4)
            self.assertEqual([call.args[2] for call in held.call_args_list], [[0]] * 2)
            self.assertEqual((out / 'samples.csv').read_text().count('held_p99_us'), 2)


if __name__ == '__main__':
    unittest.main()
