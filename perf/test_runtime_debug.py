"""Deterministic checks for the CPU screen's load and unchanged validity bars."""
import unittest

from runtime_debug import BURST_NS, paced, summarize, verdict


class Pace(unittest.TestCase):
    def test_late_reply_does_not_start_a_catch_up_burst(self):
        now = 0
        starts = []

        def exchange(turn):
            nonlocal now
            starts.append((turn, now))
            now += [100_000, BURST_NS + 200_000, 100_000][turn - 1]

        def sleep(seconds):
            nonlocal now
            now += round(seconds * 1e9)

        self.assertEqual(paced(3, exchange, clock=lambda: now, sleep=sleep), 1)
        self.assertEqual(starts, [(1, 0), (2, BURST_NS), (3, 2 * BURST_NS + 200_000)])

    def test_sleep_that_loses_a_whole_slot_is_counted(self):
        now = 0

        def sleep(seconds):
            nonlocal now
            now += round(seconds * 1e9) + BURST_NS

        self.assertEqual(paced(1, lambda _: None, clock=lambda: now, sleep=sleep), 1)

    def test_lock_arm_has_its_own_validity_but_uses_the_same_duplicate(self):
        row = dict(off=(10, .2, 0), control=(10, .3, 0), on=(10.4, .4, 0), locks=(11, .4, 2))
        self.assertEqual(summarize([row], 'on', 100)['status'], 'pass')
        self.assertEqual(summarize([row], 'locks', 100)['status'], 'inconclusive')
        row['locks'] = (11, .4, 0)
        self.assertEqual(summarize([row], 'locks', 100)['status'], 'miss')

    def test_an_over_bar_ratio_only_misses_on_a_valid_host(self):
        self.assertEqual(verdict(1.05, .01, .40, 0), 'pass')
        self.assertEqual(verdict(1.051, .01, .40, 0), 'miss')
        for drift, client, late in ((.05, .40, 0), (.01, .85, 0), (.01, .40, .01)):
            self.assertEqual(verdict(1.20, drift, client, late), 'inconclusive')


if __name__ == '__main__':
    unittest.main()
