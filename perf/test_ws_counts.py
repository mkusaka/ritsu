import unittest

from ws_counts import instructions, syscalls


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


if __name__ == '__main__':
    unittest.main(verbosity=2)
