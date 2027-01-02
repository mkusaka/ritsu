import csv
from pathlib import Path
import tempfile
import unittest

from defaults import Failure
from fresh_sites import site_csv, summarize
from fresh_spawn_trial import NamedTail, fresh_join
from quota_trace import probes


class FreshSpawnTests(unittest.TestCase):
    def test_same_atomic_site_in_two_phases_keeps_both_counts(self):
        with tempfile.TemporaryDirectory() as tmp:
            raw = Path(tmp) / 'sample.txt'
            raw.with_suffix('.sites').write_text('0x10 add 2\ncall\na.rs:1\n0x10 add 5\ncall\na.rs:1\n')
            site_csv(raw, {'add': 7}, ['spawn', 'close'])
            with raw.with_suffix('.csv').open() as f:
                self.assertEqual([(r['phase'], r['count']) for r in csv.DictReader(f)],
                                 [('spawn', '2'), ('close', '5')])

    def test_futex_calls_are_not_delivered_wakes(self):
        events = ['start', 'X 2 7 242 9', 'C 3 7 98 129', 'W 4 7 8 0', 'X 5 7 98 1',
                  'B 12 7 0 0', 'C 6 8 98 129', 'X 7 8 98 0', 'C 8 8 98 137', 'X 9 8 98 0', 'end']
        counts = summarize(events + ['', ''], 7)
        self.assertEqual((counts['accept4'], counts['wait'], counts['wake']), (1, 1, 2))
        self.assertEqual((counts['kernel_targets'], counts['woken']), (1, 1))
        self.assertEqual(counts['acceptor_next_block_median_ns'], 7)
        self.assertIsNone(counts['other_next_block_median_ns'])
        with self.assertRaises(ValueError):
            summarize(events[:-1], 7)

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
