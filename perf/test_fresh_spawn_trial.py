import unittest

from defaults import Failure
from fresh_spawn_trial import NamedTail, fresh_join
from quota_trace import probes


class FreshSpawnTests(unittest.TestCase):
    def test_named_trace_has_one_end_and_clears_its_map(self):
        trace = NamedTail.__new__(NamedTail)
        trace.server = (0, 1)
        script = probes(trace.server, 20000, [10], trace.end_action) + trace.extra_probes({10: {}})
        self.assertEqual(script.count('END {'), 1)
        self.assertIn('END { clear(@named);', script)

    def test_join_keeps_unmatched_and_ambiguous_wakes_unassigned(self):
        marks = ['S 16 20 1 0', 'A 16 10 1 0', 'P 16 40 2 1',
                 'A 17 50 1 1', 'S 17 60 1 1', 'P 17 100 2 0',
                 'A 18 110 1 0', 'S 18 120 1 0', 'P 18 150 2 0']
        kernel = ['start', 'R 35 2 1', 'D 30 2 0', 'D 80 2 0', 'D 90 2 0', 'R 94 2 0', 'end']
        rows = fresh_join(marks, kernel, 16, 3)
        self.assertEqual(rows[0]['first_run'], (35, 1))
        self.assertEqual(rows[0]['acceptor_wake'], (30, 0))
        self.assertIsNone(rows[1]['first_run'])
        self.assertIsNone(rows[2]['first_run'])
        with self.assertRaises(Failure):
            fresh_join(marks[:-1], kernel, 16, 3)


if __name__ == '__main__':
    unittest.main()
