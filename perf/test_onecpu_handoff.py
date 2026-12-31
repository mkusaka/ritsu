"""Synthetic kernel histories; no timing or scheduler assumptions."""
from contextlib import redirect_stdout
from io import StringIO
import unittest

from onecpu_handoff import replay, shorten
from quota_trace import schedule


class Handoff(unittest.TestCase):
    def test_only_observed_sleep_returns(self):
        switches = [(10, 1, 2, 1), (40, 2, 1, 256), (50, 1, 2, 0),
                    (60, 2, 1, 1), (80, 1, 2, 1), (90, 2, 1, 0)]
        wakes = {1: [5, 20, 30, 95], 2: [45]}
        sleeps = []
        schedule({0: switches}, wakes, {1, 2}, sleeps)
        self.assertEqual(sleeps, [(1, 10, 20, 40)])

    def test_late_arrival_and_different_poller(self):
        rows = {1: (80, 5, 10, 20, 15, 0, 30, 1, 2, 0, 35),
                2: (80, 0, 0, 20, 0, 30, 30, None, 2, 0, 35)}
        self.assertEqual(shorten(rows, {1: [(20, 40)], 2: [(60, 70)]}), [65, 80])

    def test_only_first_boundary_after_kernel_wake_counts(self):
        out = StringIO()
        with redirect_stdout(out):
            replay({1: (100000, 20000, 10000, 0, 0, 0, 70000, 1, 1, 0, 20000)},
                   [(x, 0, 2, 'E') for x in (15000, 30000, 35000)],
                   switches=[(10000, 1, 2, 1), (40000, 2, 1, 0)], sleeps=[(1, 10000, 20000, 40000)],
                   threads={'1': {'name': 'io'}, '2': {'name': 'cpu'}}, returns=[], first=0, last=100000)
        self.assertIn('boundary p99/p99.9 us=90.00/90.00', out.getvalue())
        self.assertIn('instant p99/p99.9 us=80.00/80.00', out.getvalue())


if __name__ == '__main__':
    unittest.main()
