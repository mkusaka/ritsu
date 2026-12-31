import unittest

from ws_counts import CASES, SIZES, TARGET_CASE, count_summary, instructions, syscalls


class Counts(unittest.TestCase):
    def test_only_self_cost_and_compressed_names(self):
        profile = '''events: Ir
fn=(1) Decode
10 7
cfn=(2) Copy
calls=2 1
* 12
+1 3
fn=(2)
1 12
fn=(1)
1 2
totals: 24
'''
        self.assertEqual(instructions(profile.splitlines()), {'Decode': 12, 'Copy': 12, 'TOTAL': 24})
        with self.assertRaisesRegex(ValueError, 'incomplete'):
            instructions(profile.replace('totals: 24', 'totals: 25').splitlines())

    def test_syscalls(self):
        trace = 'syscall calls\n---- ----\nread 12\nwrite 8\n---- ----\ntotal 20\n'
        self.assertEqual(syscalls(trace.splitlines()), {'read': 12, 'write': 8, 'TOTAL': 20})
        with self.assertRaisesRegex(ValueError, 'incomplete'):
            syscalls(trace.replace('total 20', 'total 30').splitlines())

    def test_target_uses_stable_unrounded_late_slopes(self):
        arms = ('candidate', 'tokio')
        totals = {(case, arm): (100, 100) for case in CASES for arm in arms}
        receives = {(case, arm): tuple(n // 4 for n in SIZES) if case == TARGET_CASE else SIZES
                    for case in CASES for arm in arms}

        def target(early, late, outcome):
            totals[TARGET_CASE, 'candidate'] = (early, late)
            self.assertIn(f'**1.20× target ({TARGET_CASE}): {outcome}.**',
                          list(count_summary(totals, receives, arms)))

        target(120, 120, 'met')
        target(120, 120.01, 'not met')
        target(120, 111, 'no verdict (unstable instruction slope)')
        target(-120, 120, 'no verdict (unstable instruction slope)')
        receives[TARGET_CASE, 'tokio'] = (1, 1, 1)
        target(120, 120, 'met')
        for invalid in ((0, 0, 0), (1, 2, 1), (33, 66, 132), (40, 80, 140)):
            receives[TARGET_CASE, 'tokio'] = invalid
            target(120, 120, 'no verdict (train did not demonstrate read amortization)')


if __name__ == '__main__':
    unittest.main(verbosity=2)
