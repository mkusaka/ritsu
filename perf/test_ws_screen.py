import contextlib
import csv
import io
import itertools
from pathlib import Path
import tempfile
import unittest

import ws_screen as screen


class Screen(unittest.TestCase):
    def test_wire_lengths_and_client_mask(self):
        self.assertEqual(screen.frame(b'*', 2, True, b'\x01\x02\x03\x04'),
                         b'\x82\x81\x01\x02\x03\x04+')
        self.assertEqual(screen.frame(b'0' * 126, 1, True)[:4], b'\x81\x7e\x00\x7e')
        self.assertEqual(screen.frame(b'0' * 65536, 0, True)[:10],
                         b'\x80\x7f\x00\x00\x00\x00\x00\x01\x00\x00')
        for case in screen.CASES:
            self.assertNotEqual(*[reply for _, reply in screen.fixtures(case)])

    def judge(self, changed=None, absent=None):
        with tempfile.TemporaryDirectory() as tmp, contextlib.redirect_stdout(io.StringIO()):
            path = Path(tmp) / 'samples.csv'
            with path.open('w') as stream:
                writer = csv.writer(stream)
                writer.writerow(screen.FIELDS)
                for key in itertools.product(('x86_64', 'aarch64'), ('1', '2', '3'),
                                             screen.CASES, range(screen.ROUNDS), screen.ARMS):
                    if key == absent:
                        continue
                    arch, _, case, _, arm = key
                    cpu = 90 if arm == 'candidate' else 100
                    values = [6000, 2000, cpu, 40_000, .3, 20_000]
                    if changed:
                        changed(arch, case, arm, values)
                    writer.writerow((*key, *values))
            return screen.judge([path])

    def test_paired_screen(self):
        self.assertEqual(self.judge(), 0)

        def regression(arch, case, arm, row):
            if arch == 'aarch64' and case == 'paced-64' and arm == 'candidate':
                row[3] *= 1.10

        self.assertEqual(self.judge(changed=regression), 1)
        with self.assertRaisesRegex(ValueError, 'incomplete'):
            self.judge(absent=('x86_64', '2', 'text-64', 0, 'present'))

    def test_drift_and_client_capacity_invalidate_the_result(self):
        def drift(arch, case, arm, row):
            if arm == 'duplicate':
                row[2] += 10

        with self.assertRaisesRegex(ValueError, 'duplicate drift'):
            self.judge(changed=drift)

        def limit(arch, case, arm, row):
            if arm == 'tungstenite':
                row[4] = .9

        with self.assertRaisesRegex(ValueError, 'peer could not drive'):
            self.judge(changed=limit)


if __name__ == '__main__':
    unittest.main(verbosity=2)
